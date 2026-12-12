import { chromium, expect, test, type Browser } from "@playwright/test";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { resolve } from "node:path";
import { openCallSignalingHost } from "./helpers/call-signaling-host";
import { prepareCallMedia } from "./helpers/call-media-harness";

test.skip(
  process.env.MESH_TALK_TURN_MEDIA !== "1",
  "Requires Docker and two isolated TURN sites.",
);
test.describe.configure({ mode: "default" });

const docker = (...args: string[]) =>
  execFileSync("docker", args, { encoding: "utf8", timeout: 60_000 }).trim();

const sdkBinary = process.env.MESH_TALK_TURN_SDK_HOST;
for (const blocked of [false, true]) {
  test(`${sdkBinary ? "SDK-signaled" : "Isolated"} dual TURN sites with ${blocked ? "blocked" : "reachable"} relay peers`, async ({
    baseURL,
  }, testInfo) => {
    test.setTimeout(240_000);
    const token = `mt-media-${randomUUID()}`;
    const networks: string[] = [];
    const containers: string[] = [];
    const browsers: Browser[] = [];
    let host: ReturnType<typeof openCallSignalingHost> | undefined;
    const address = (container: string, network: string) =>
      docker(
        "inspect",
        "-f",
        `{{(index .NetworkSettings.Networks "${network}").IPAddress}}`,
        container,
      );
    try {
      for (const name of ["transit", "a", "b"]) {
        const network = `${token}-${name}`;
        docker("network", "create", "--internal", network);
        networks.push(network);
      }
      const sites: {
        id: string;
        relay: string;
        client: string;
        credential: string;
        listener: string;
        peer: string;
      }[] = [];
      for (const [index, id] of ["a", "b"].entries()) {
        const network = networks[index + 1];
        const relay = `${token}-turn-${id}`,
          client = `${token}-browser-${id}`;
        for (const [name, image] of [
          [
            relay,
            process.env.MESH_TALK_TEST_TURN_IMAGE ?? "coturn/coturn:4.6.3",
          ],
          [
            client,
            process.env.MESH_TALK_TEST_BROWSER_IMAGE ??
              "mcr.microsoft.com/playwright:v1.49.1-jammy",
          ],
        ]) {
          docker(
            "create",
            "--name",
            name,
            "--network",
            network,
            "--shm-size",
            "256m",
            "--entrypoint",
            "sleep",
            image,
            "infinity",
          );
          containers.push(name);
          docker("start", name);
        }
        docker("network", "connect", networks[0], relay);
        sites.push({
          id,
          relay,
          client,
          credential: randomUUID(),
          listener: address(relay, network),
          peer: address(relay, networks[0]),
        });
      }
      if (sdkBinary) {
        host = openCallSignalingHost(sdkBinary, sites);
        const ids = await host.ids;
        for (const [index, site] of sites.entries()) site.id = ids[index];
      }
      for (const [index, site] of sites.entries()) {
        const peer = sites[1 - index].peer;
        docker(
          "exec",
          "-d",
          site.relay,
          "turnserver",
          "-n",
          "--no-cli",
          "--no-tls",
          "--no-dtls",
          "--no-multicast-peers",
          "--fingerprint",
          "--realm=media.test",
          ...(host
            ? ["--use-auth-secret", `--static-auth-secret=${site.credential}`]
            : ["--lt-cred-mech", `--user=fixture:${site.credential}`]),
          `--listening-ip=${site.listener}`,
          `--relay-ip=${site.peer}`,
          "--min-port=49160",
          "--max-port=49200",
          "--denied-peer-ip=0.0.0.0-255.255.255.255",
          ...(blocked ? [] : [`--allowed-peer-ip=${peer}`]),
        );
        browsers.push(
          await chromium.launch({
            executablePath: resolve("e2e/helpers/docker-chromium.sh"),
            env: { ...process.env, MESH_TALK_TEST_BROWSER: site.client },
            args: [
              "--use-fake-device-for-media-stream",
              "--use-fake-ui-for-media-stream",
              "--autoplay-policy=no-user-gesture-required",
            ],
          }),
        );
      }
      const pages = await Promise.all(
        browsers.map((browser) =>
          browser.newPage({ permissions: ["microphone", "camera"] }),
        ),
      );
      const negotiated = new Set<string>();
      const issued = new Set<number>();
      for (const [index, page] of pages.entries()) {
        // Serve the host Vite modules over the debugging pipe. Only browser
        // HTTP requests matching this origin are forwarded. ICE stays isolated.
        await page.route(`${baseURL}/**`, async (route) => {
          const response = await page.request.get(route.request().url());
          await route.fulfill({ response });
        });
        if (host) {
          const sdk = host;
          await page.exposeFunction("__getCallIceServers", async () => {
            const servers = await sdk.ice(index);
            expect(servers).toHaveLength(1);
            const [expiry, device] = servers[0].username!.split(":");
            expect(device).toBe(sites[index].id);
            expect(Number(expiry)).toBeGreaterThan(Date.now() / 1000);
            expect(servers[0].urls).toEqual([
              `turn:${sites[index].listener}:3478?transport=udp`,
            ]);
            issued.add(index);
            return servers;
          });
        }
        await page.exposeFunction(
          "__deliverCallSignal",
          async ({ target, payload }: { target: string; payload: string }) => {
            expect(target).toBe(sites[1 - index].id);
            const { kind, sdp } = JSON.parse(payload);
            if (kind === "offer" || kind === "answer") {
              const relayAddresses = String(sdp)
                .split("\r\n")
                .filter(
                  (line) =>
                    line.startsWith("a=candidate:") &&
                    line.includes(" typ relay"),
                )
                .map((line) => line.split(" ")[4]);
              expect(relayAddresses).toContain(sites[index].peer);
              negotiated.add(kind);
            }
            const received = host
              ? await host.signal(index, target, payload)
              : { from: sites[index].id, payload };
            await pages[1 - index].evaluate(
              ({ from, payload }) =>
                window.__callMediaHarness.signal(from, payload),
              received,
            );
          },
        );
        await prepareCallMedia(
          page,
          baseURL!,
          sites[index].id,
          false,
          false,
          undefined,
          host
            ? []
            : [
                {
                  urls: [`turn:${sites[index].listener}:3478?transport=udp`],
                  username: "fixture",
                  credential: sites[index].credential,
                },
              ],
        );
      }
      await pages[0].evaluate(
        (target) => window.__callMediaHarness.start(target),
        sites[1].id,
      );
      await expect
        .poll(() => pages[1].evaluate(() => window.__callMediaHarness.phase()))
        .toBe("incoming");
      await pages[1].getByTestId("call-accept").click();
      await expect.poll(() => negotiated.size).toBe(2);
      if (host) expect(issued.size).toBe(2);
      if (blocked) {
        await expect
          .poll(
            async () => {
              const states = await Promise.all(
                pages.map((page) =>
                  page.evaluate(() => window.__callMediaHarness.phase()),
                ),
              );
              return states;
            },
            { timeout: 30_000 },
          )
          .toEqual(["idle", "idle"]);
        for (const page of pages) {
          expect(
            await page.evaluate(() =>
              window.__callMediaHarness.everConnected(),
            ),
          ).toBe(false);
          const stats = await page.evaluate(() =>
            window.__callMediaHarness.stats(),
          );
          expect([stats.audioReceived, stats.videoReceived]).toEqual([0, 0]);
        }
      } else {
        for (const [index, page] of pages.entries()) {
          await page.evaluate(() =>
            window.__callMediaHarness.waitForConnection(),
          );
          const sample = () =>
            page.evaluate(() => window.__callMediaHarness.stats());
          const before = await sample();
          await expect
            .poll(
              async () => {
                const now = await sample();
                return [
                  "audioSent",
                  "videoSent",
                  "audioReceived",
                  "videoReceived",
                  "audioSamples",
                  "videoFrames",
                ].every((key) => Number(now[key]) > Number(before[key]));
              },
              { timeout: 15_000 },
            )
            .toBe(true);
          await expect
            .poll(() =>
              page.evaluate(() => window.__callMediaHarness.playback()),
            )
            .toEqual({ playing: true, players: 1, videoTracks: 1 });
          const after = await sample();
          expect(after).toMatchObject({
            dtls: true,
            localType: "relay",
            remoteType: "relay",
            localAddress: sites[index].peer,
            remoteAddress: sites[1 - index].peer,
          });
          await testInfo.attach(`media-${sites[index].id}`, {
            body: JSON.stringify({ before, after }),
            contentType: "application/json",
          });
        }
        await pages[0].getByTestId("call-hangup").click();
      }
      for (const page of pages) {
        await expect
          .poll(() => page.evaluate(() => window.__callMediaHarness.cleaned()))
          .toBe(true);
      }
    } finally {
      await Promise.allSettled(browsers.map((browser) => browser.close()));
      try {
        if (containers.length) docker("rm", "-f", ...containers);
      } finally {
        try {
          if (networks.length) docker("network", "rm", ...networks);
        } finally {
          await host?.close();
        }
      }
    }
  });
}
