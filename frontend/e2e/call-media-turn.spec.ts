import { chromium, expect, test, type Browser } from "@playwright/test";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { randomUUID } from "node:crypto";
import { writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { installDisplayTarget, displayColor } from "./helpers/linked-display";
import { openCallSignalingHost } from "./helpers/call-signaling-host";
import {
  expectLinkedResources,
  readLinkedActivity,
  prepareCallMedia,
} from "./helpers/call-media-harness";

test.skip(
  process.env.MESH_TALK_TURN_MEDIA !== "1",
  "Opt-in TURN media fixture.",
);
test.describe.configure({ mode: "default" });

const docker = (...args: string[]) =>
  execFileSync("docker", args, { encoding: "utf8", timeout: 60_000 }).trim();

const linked = process.env.MESH_TEST_LINKED_VIEW === "1";
const loopback = linked && process.env.MESH_TEST_TURN_LOOPBACK === "1";
const sdkBinary = process.env.MESH_TALK_TURN_SDK_HOST;
const xvfb = process.env.MESH_TEST_XVFB_CHROMIUM;
if (xvfb && (!loopback || !sdkBinary))
  throw Error("The virtual display requires the linked loopback SDK fixture");
const natImage = process.env.MESH_TALK_TEST_NAT_IMAGE;
if (natImage && (loopback || !linked || !sdkBinary))
  throw Error("Dual NAT needs linked Docker mode and the SDK signaling host");

const address = (container: string, network: string) =>
  docker(
    "inspect",
    "-f",
    `{{(index .NetworkSettings.Networks "${network}").IPAddress}}`,
    container,
  );

// A browser has only its own LAN interface. Give it a route to one TURN
// listener through a test gateway. Neither browser gets NET_ADMIN.
function installGateway(
  image: string,
  client: string,
  lan: string,
  transit: string,
  listener: string,
  protocol: string,
  containers: string[],
) {
  const gateway = client + "-gateway";
  docker(
    "create",
    "--pull=never",
    "--name",
    gateway,
    "--network",
    lan,
    "--cap-add=NET_ADMIN",
    "--sysctl",
    "net.ipv4.ip_forward=1",
    "--entrypoint",
    "sleep",
    image,
    "infinity",
  );
  containers.push(gateway);
  docker("start", gateway);
  docker("network", "connect", transit, gateway);
  const inside = address(client, lan);
  const outside = address(gateway, transit);
  const rule = (...args: string[]) =>
    docker("exec", gateway, "iptables", ...args);
  const outbound = [
    "-s",
    inside,
    "-d",
    listener,
    "-p",
    protocol,
    "--dport",
    "3478",
  ];
  rule("-P", "FORWARD", "DROP");
  rule("-A", "FORWARD", ...outbound, "-j", "ACCEPT");
  rule(
    "-A",
    "FORWARD",
    "-s",
    listener,
    "-d",
    inside,
    "-p",
    protocol,
    "--sport",
    "3478",
    "-m",
    "conntrack",
    "--ctstate",
    "ESTABLISHED",
    "-j",
    "ACCEPT",
  );
  rule(
    "-t",
    "nat",
    "-A",
    "POSTROUTING",
    ...outbound,
    "-j",
    "SNAT",
    "--to-source",
    outside,
  );
  docker(
    "run",
    "--rm",
    "--pull=never",
    "--network",
    "container:" + client,
    "--cap-add=NET_ADMIN",
    "--entrypoint",
    "ip",
    image,
    "route",
    "add",
    listener + "/32",
    "via",
    address(gateway, lan),
  );
  // Docker may prepend its own DNS rules. Match the actual test flow
  // rather than assuming stable positions in either chain.
  function packets(
    table: string,
    chain: string,
    target: string,
    src: string,
    dst: string,
  ) {
    const rows = rule("-t", table, "-nvxL", chain)
      .split("\n")
      .map((line) => line.trim().split(/\s+/))
      .filter(
        (fields) =>
          fields[2] === target && fields[7] === src && fields[8] === dst,
      );
    expect(rows).toHaveLength(1);
    if (target === "SNAT") expect(rows[0]).toContain("to:" + outside);
    expect(rows[0][0]).toMatch(/^\d+$/);
    return Number(rows[0][0]);
  }
  return () => ({
    inside,
    outside,
    listener,
    protocol,
    translatedFlows: packets("nat", "POSTROUTING", "SNAT", inside, listener),
    returnPackets: packets("filter", "FORWARD", "ACCEPT", listener, inside),
  });
}

// With separate client networks, keep the browser's default ICE policy.
// Prove that the same topology cannot connect without relay credentials.
const paths = xvfb
  ? ["display"]
  : linked && !loopback
    ? ["isolated", "reachable", "tcp", "blocked"]
    : [
        ...(loopback
          ? ["direct", "capture-loss", ...(sdkBinary ? ["quota"] : [])]
          : []),
        "reachable",
        "blocked",
      ];
for (const path of paths) {
  const quota = path === "quota";
  const captureLoss = path === "capture-loss";
  const direct = path === "direct" || captureLoss || path === "display";
  const noRelay = direct || path === "isolated";
  const blocked = path === "blocked" || path === "isolated";
  const transport = path === "tcp" ? "tcp" : "udp";
  const scenario = noRelay
    ? `${path} without ICE servers`
    : `dual TURN sites with ${path} relay peers`;
  test(`${natImage ? "Dual NAT " : loopback ? "Loopback " : ""}${sdkBinary ? "SDK-signaled" : "fixture-signaled"} ${linked ? "linked view" : "call"} ${scenario}`, async ({
    baseURL,
  }, testInfo) => {
    test.setTimeout(240_000);
    const token = `mt-media-${randomUUID()}`;
    const networks: string[] = [];
    const containers: string[] = [];
    const relays: ChildProcess[] = [];
    let restoreCapacity: (() => Promise<void>) | undefined;
    const browsers: Browser[] = [];
    let host: ReturnType<typeof openCallSignalingHost> | undefined;
    const gateways: ReturnType<typeof installGateway>[] = [];
    try {
      for (const name of loopback ? [] : ["transit", "a", "b"]) {
        const network = `${token}-${name}`;
        docker("network", "create", "--internal", network);
        networks.push(network);
      }
      const sites: {
        id: string;
        relay: string;
        client: string;
        credential: string;
        url: string;
        listener: string;
        peer: string;
      }[] = [];
      for (const [index, id] of ["a", "b"].entries()) {
        if (loopback) {
          sites.push({
            id,
            relay: "",
            client: "",
            credential: randomUUID(),
            listener: "127.0.0.1",
            peer: "127.0.0.1",
            url: `turn:127.0.0.1:${34790 + index}?transport=udp`,
          });
          continue;
        }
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
            natImage && name === relay ? networks[0] : network,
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
        if (!natImage) docker("network", "connect", networks[0], relay);
        const listener = address(relay, natImage ? networks[0] : network);
        if (natImage)
          gateways.push(
            installGateway(
              natImage,
              client,
              network,
              networks[0],
              listener,
              transport,
              containers,
            ),
          );
        sites.push({
          id,
          relay,
          client,
          credential: randomUUID(),
          listener,
          url: `turn:${listener}:3478?transport=${transport}`,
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
        const args = [
          "-n",
          "--no-cli",
          "--no-tls",
          ...(loopback ? [] : ["--no-dtls"]),
          ...(transport === "tcp" ? ["--no-udp"] : []),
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
        ];
        if (loopback && !direct) {
          const startRelay = async (limited: boolean) => {
            const relay = spawn(
              "turnserver",
              [
                ...args,
                ...(limited ? ["--total-quota=1"] : []),
                "--no-tcp",
                "--allow-loopback-peers",
                "--pidfile=",
                "--log-file=stdout",
                "--relay-threads=1",
                `--listening-port=${34790 + index}`,
              ],
              { stdio: "ignore" },
            );
            relays.push(relay);
            await new Promise<void>((resolve, reject) => {
              relay.once("error", reject);
              relay.once("spawn", resolve);
            });
            return relay;
          };
          const limited = quota && index === 0;
          const relay = await startRelay(limited);
          if (limited)
            restoreCapacity = async () => {
              // Closing the holder need not free every interface allocation
              // immediately. Restore normal capacity on the same listener.
              const stopped = new Promise<void>((resolve) =>
                relay.once("exit", () => resolve()),
              );
              expect(relay.kill()).toBe(true);
              await stopped;
              await startRelay(false);
            };
        } else if (!noRelay)
          docker("exec", "-d", site.relay, "turnserver", ...args);
        // Chromium loops this single YUV420 frame. Require the same dark
        // and light halves to survive several control heartbeats.
        const still =
          !xvfb && direct && index === 1
            ? testInfo.outputPath("still.y4m")
            : undefined;
        if (still) {
          const pixels = Buffer.alloc((640 * 360 * 3) / 2, 128);
          pixels.fill(64, 0, 640 * 180);
          pixels.fill(192, 640 * 180, 640 * 360);
          writeFileSync(
            still,
            Buffer.concat([
              Buffer.from(
                "YUV4MPEG2 W640 H360 F10:1 Ip A1:1 C420jpeg\nFRAME\n",
              ),
              pixels,
            ]),
          );
        }
        browsers.push(
          await chromium.launch({
            headless: !xvfb || index === 0,
            executablePath: loopback
              ? xvfb
              : resolve("e2e/helpers/docker-chromium.sh"),
            env: { ...process.env, MESH_TALK_TEST_BROWSER: site.client },
            args: xvfb
              ? ["--autoplay-policy=no-user-gesture-required"]
              : [
                  "--use-fake-device-for-media-stream",
                  ...(still
                    ? [`--use-file-for-fake-video-capture=${still}`]
                    : []),
                  "--use-fake-ui-for-media-stream",
                  "--autoplay-policy=no-user-gesture-required",
                ],
          }),
        );
      }
      const pages = await Promise.all(
        browsers.map((browser, index) =>
          browser.newPage(
            xvfb && index === 1
              ? {
                  viewport: null,
                  deviceScaleFactor: undefined,
                  isMobile: undefined,
                }
              : { permissions: ["microphone", "camera"] },
          ),
        ),
      );
      const negotiated = new Set<string>();
      const issued = new Set<number>();
      let viewerRequests = 0;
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
            if (noRelay) return [];
            if (index === 0) viewerRequests++;
            const servers = await sdk.ice(index);
            expect(servers).toHaveLength(1);
            const [expiry, device] = servers[0].username!.split(":");
            expect(device).toBe(sites[index].id);
            expect(Number(expiry)).toBeGreaterThan(Date.now() / 1000);
            expect(servers[0].urls).toEqual([sites[index].url]);
            issued.add(index);
            return servers;
          });
        }
        await page.exposeFunction(
          "__deliverCallSignal",
          async ({ target, payload }: { target: string; payload: string }) => {
            expect(target).toBe(sites[1 - index].id);
            const prefix = "linked-view/1 ";
            if (linked) expect(payload.startsWith(prefix)).toBe(true);
            const message = JSON.parse(
              linked ? payload.slice(prefix.length) : payload,
            );
            const kind = linked ? message.type : message.kind;
            const { sdp } = message;
            if (kind === "offer" || kind === "answer") {
              const relayAddresses = String(sdp)
                .split("\r\n")
                .filter(
                  (line) =>
                    line.startsWith("a=candidate:") &&
                    line.includes(" typ relay"),
                )
                .map((line) => line.split(" ")[4]);
              if (noRelay) expect(relayAddresses).toHaveLength(0);
              else expect(relayAddresses).toContain(sites[index].peer);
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
          host || noRelay
            ? []
            : [
                {
                  urls: [sites[index].url],
                  username: "fixture",
                  credential: sites[index].credential,
                },
              ],
          !!xvfb,
          !!xvfb && index === 1,
        );
      }
      if (xvfb) await installDisplayTarget(pages[1]);
      // Force TURN for relay cases. Docker additionally isolates the hosts.
      if (loopback && !direct)
        for (const page of pages)
          await page.evaluate(() => {
            const PC = window.RTCPeerConnection;
            window.RTCPeerConnection = class extends PC {
              constructor(config?: RTCConfiguration) {
                super({ ...config, iceTransportPolicy: "relay" });
              }
            };
          });
      if (quota && host) {
        const [viewer, source] = pages;
        const receiver = sites[0].id;
        const peer = sites[1].id;
        // Hold the site's only allocation from a different browser context.
        const holder = await browsers[0].newPage();
        await holder.evaluate(
          async (iceServers) => {
            const pc = new RTCPeerConnection({
              iceServers,
              iceTransportPolicy: "relay",
            });
            pc.createDataChannel("busy");
            const allocated = new Promise<void>((resolve, reject) => {
              pc.onicecandidate = ({ candidate }) => {
                if (candidate?.type === "relay") resolve();
                else if (!candidate) reject(new Error("No reservation"));
              };
            });
            await pc.setLocalDescription(await pc.createOffer());
            await allocated;
            Object.assign(window, { reservation: pc });
          },
          await host.ice(0),
        );
        expect(
          await source.evaluate(
            (id) => window.__callMediaHarness.linked(id, true),
            receiver,
          ),
        ).toBe(true);
        const request = () =>
          viewer.evaluate(
            (id) => window.__callMediaHarness.linked(id, false, true),
            peer,
          );
        const status = () =>
          viewer.evaluate(() => window.__callMediaHarness.linkedStatus());
        const sdk = host;
        const [started, delivered] = await Promise.all([
          request(),
          (async () => {
            await expect.poll(() => viewerRequests).toBe(1);
            return sdk.native(0, "check_linked_traffic", {});
          })(),
        ]);
        expect(started).toBe(true);
        expect(delivered).toBe(true);
        expect(await status()).toMatchObject({
          phase: "failed",
          endReason: "relayQuota",
        });
        expect(negotiated.size).toBe(0);
        await expectLinkedResources(pages[0], pages[1], "prepared");
        expect(
          await source.evaluate(() => window.__callMediaHarness.inputLog()),
        ).toEqual([]);
        expect(
          await viewer.evaluate(() =>
            window.__callMediaHarness.everConnected(),
          ),
        ).toBe(false);
        expect(await readLinkedActivity(viewer)).toEqual([]);
        expect(await readLinkedActivity(source)).toEqual([]);
        await holder.evaluate(() =>
          (
            window as unknown as { reservation: RTCPeerConnection }
          ).reservation.close(),
        );
        await holder.close();
        await restoreCapacity!();
        // Verify the rejection is stable until an explicit new request.
        expect(await status()).toMatchObject({
          phase: "failed",
          endReason: "relayQuota",
        });
        expect(viewerRequests).toBe(1);
        expect(await request()).toBe(true);
        await expect
          .poll(status, { timeout: 30000 })
          .toMatchObject({ phase: "viewing" });
        expect(viewerRequests).toBe(2);
        await expect
          .poll(() => viewer.evaluate(() => window.__callMediaHarness.stats(1)))
          .toMatchObject({
            dtls: true,
            localType: "relay",
            remoteType: "relay",
          });
        await expect
          .poll(() =>
            viewer.evaluate(async () =>
              Number((await window.__callMediaHarness.stats(1)).videoFrames),
            ),
          )
          .toBeGreaterThan(0);
        await source.evaluate(() => window.__callMediaHarness.revoke());
        await expect
          .poll(status, { timeout: 30000 })
          .toMatchObject({ phase: "ended", endReason: "peerEnded" });
        await expect
          .poll(() =>
            source.evaluate(() => window.__callMediaHarness.cleaned()),
          )
          .toBe(true);
        await expectLinkedResources(pages[0], pages[1], "idle");
        return;
      }
      if (linked) {
        await expectLinkedResources(pages[0], pages[1], "idle");
        for (const index of [1, 0]) {
          expect(
            await pages[index].evaluate(
              ({ peer, host, control }) =>
                window.__callMediaHarness.linked(peer, host, control),
              {
                peer: sites[1 - index].id,
                host: index === 1,
                control: blocked && index === 0,
              },
            ),
          ).toBe(true);
        }
        // A denied TURN permission can fail ICE before the host sends its answer.
        await expect
          .poll(
            async () =>
              negotiated.size === 2 ||
              (blocked &&
                negotiated.has("offer") &&
                (await pages[1].evaluate(() =>
                  window.__callMediaHarness.iceFailed(),
                ))),
            { timeout: 30000 },
          )
          .toBe(true);
        if (host) expect(issued.size).toBe(noRelay ? 0 : 2);
        const phase = () =>
          pages[0].evaluate(() => window.__callMediaHarness.phase());
        const sample = () =>
          pages[0].evaluate(() => window.__callMediaHarness.stats());
        if (blocked) {
          await expect
            .poll(phase, { timeout: 70000 })
            .toMatch(/^(failed|ended)$/);
          expect(
            await pages[0].evaluate(() =>
              window.__callMediaHarness.everConnected(),
            ),
          ).toBe(false);
          expect(
            await pages[1].evaluate(() => window.__callMediaHarness.inputLog()),
          ).toEqual([]);
          expect(await sample()).toMatchObject({
            videoReceived: 0,
            videoFrames: 0,
          });
        } else {
          await expect.poll(phase, { timeout: 30000 }).toBe("viewing");
          const before = await sample();
          const route = direct
            ? { localType: "host", remoteType: "host" }
            : {
                relayProtocol: transport,
                localType: "relay",
                remoteType: "relay",
                localAddress: sites[0].peer,
                remoteAddress: sites[1].peer,
              };
          expect(before).toMatchObject({
            dtls: true,
            ...route,
            audioReceived: 0,
            videoSent: 0,
          });
          await expect
            .poll(async () => Number((await sample()).videoFrames))
            .toBeGreaterThan(Number(before.videoFrames));
          // A disabled source can still deliver advancing black frames.
          const livePicture = () =>
            pages[0].evaluate(() => {
              const video = document.querySelector("video");
              if (!video?.videoWidth) return false;
              const context = document
                .createElement("canvas")
                .getContext("2d")!;
              context.drawImage(video, 0, 0, 16, 16);
              return context
                .getImageData(0, 0, 16, 16)
                .data.some((value, index) => index % 4 !== 3 && value > 40);
            });
          await expect.poll(livePicture).toBe(true);
          expect(
            await pages[1].evaluate(() => window.__callMediaHarness.inputLog()),
          ).toEqual([]);
          const reconnectForControl = async (endOnHost = false) => {
            if (endOnHost) {
              expect(
                await pages[1].evaluate(() =>
                  window.__callMediaHarness.disconnectHost(),
                ),
              ).toBe(true);
              await expect
                .poll(
                  () =>
                    pages[0].evaluate(() =>
                      window.__callMediaHarness.linkedStatus(),
                    ),
                  { timeout: 30000 },
                )
                .toMatchObject({ phase: "ended", endReason: "peerEnded" });
            } else {
              await pages[0].evaluate(() =>
                window.__callMediaHarness.disconnectViewer(),
              );
            }
            await expect
              .poll(
                () =>
                  pages[1].evaluate(() => window.__callMediaHarness.phase()),
                { timeout: 30000 },
              )
              .toBe("ready");
            await expectLinkedResources(pages[0], pages[1], "prepared");
            if (endOnHost) {
              for (const [index, page] of pages.entries()) {
                expect(await readLinkedActivity(page)).toEqual([
                  {
                    correctBinding: true,
                    validTimes: true,
                    host: index === 1,
                    control: false,
                    route: direct ? "direct" : "turn",
                    outcome: index === 1 ? "ended" : "peerEnded",
                  },
                ]);
              }
            }
            expect(
              await pages[0].evaluate(
                (peer) => window.__callMediaHarness.linked(peer, false, true),
                sites[1].id,
              ),
            ).toBe(true);
            await expect.poll(phase, { timeout: 30000 }).toBe("viewing");
            await expect.poll(livePicture).toBe(true);
          };
          await reconnectForControl(true);
          // Stats for connection 0 belong to the closed read-only visit.
          const reconnected = () =>
            pages[0].evaluate(() => window.__callMediaHarness.stats(1));
          await expect
            .poll(reconnected)
            .toMatchObject({ dtls: true, ...route });
          await expect
            .poll(async () => Number((await reconnected()).videoFrames))
            .toBeGreaterThan(0);
          const video = pages[0].locator("video");
          await expect(video).toHaveAttribute("data-active", "true");
          if (direct) {
            const sampleStill = () =>
              xvfb
                ? displayColor(pages[0], "red")
                : video.evaluate((element: HTMLVideoElement) => {
                    const ctx = document
                      .createElement("canvas")
                      .getContext("2d")!;
                    ctx.drawImage(element, 0, 0, 2, 2);
                    const rgba = ctx.getImageData(0, 0, 2, 2).data;
                    return (
                      rgba[0] > 30 &&
                      rgba[0] < 90 &&
                      rgba[8] > 165 &&
                      rgba[8] < 235
                    );
                  });
            await expect.poll(sampleStill).toBe(true);
            const start = performance.now();
            const frames = Number((await reconnected()).videoFrames);
            await expect
              .poll(
                async () =>
                  performance.now() - start >= 4000 &&
                  Number((await reconnected()).videoFrames) > frames,
                { timeout: 10000 },
              )
              .toBe(true);
            expect(await sampleStill()).toBe(true);
            await expect(video).toHaveAttribute("data-active", "true");
          }
          // Half-size with letterboxing. A 50 px drag must move 100 display pixels.
          if (xvfb)
            await video.evaluate((element: HTMLVideoElement) => {
              element.style.cssText =
                "width:512px;height:400px;object-fit:contain";
            });
          const rect = await video.boundingBox();
          const x = rect!.x + rect!.width / 2;
          const y = rect!.y + rect!.height / 2;
          const { mouse, keyboard } = pages[0];
          await mouse.move(x, y);
          await mouse.down();
          await mouse.move(x + 50, y);
          await mouse.up();
          if (xvfb)
            await expect.poll(() => displayColor(pages[0], "green")).toBe(true);
          await mouse.wheel(0, 20);
          await keyboard.press("k");
          if (xvfb) {
            await expect(pages[1].locator("textarea")).toHaveValue("k");
            await expect.poll(() => displayColor(pages[0], "blue")).toBe(true);
          }
          const inputs = () =>
            pages[1].evaluate(() => window.__callMediaHarness.inputLog());
          await expect
            .poll(inputs)
            .toEqual(
              expect.arrayContaining(["begin", "down", "up", "wheel", "k"]),
            );
          await expectLinkedResources(pages[0], pages[1], "controlling");
          // Pause just the player on the direct route. The receiver track
          // and data channel remain live. On TURN, interrupt the relay.
          {
            await mouse.down();
            await mouse.move(x + 70, y);
            await expect
              .poll(
                async () =>
                  (await inputs()).filter((event) => event === "down").length,
              )
              .toBe(2);
            if (captureLoss) {
              expect(
                await pages[1].evaluate(() =>
                  window.__callMediaHarness.endVisitTrack(),
                ),
              ).toBe(true);
            } else if (direct) {
              expect(
                await video.evaluate((element: HTMLVideoElement) => {
                  element.pause();
                  const [track] = (
                    element.srcObject as MediaStream
                  ).getVideoTracks();
                  return (
                    element.paused &&
                    track.readyState === "live" &&
                    !track.muted
                  );
                }),
              ).toBe(true);
            } else if (loopback) expect(relays[0].kill("SIGSTOP")).toBe(true);
            else docker("pause", sites[0].relay);
            try {
              await keyboard.press("q");
              await expect
                .poll(async () => (await inputs()).slice(-1)[0], {
                  timeout: 10000,
                })
                .toBe("end");
              await expect
                .poll(phase, { timeout: 30000 })
                .toMatch(/^(ended|failed)$/);
              expect(
                (await inputs()).filter((event) => event === "up"),
              ).toHaveLength(1);
            } finally {
              if (!direct) {
                if (loopback) relays[0].kill("SIGCONT");
                else docker("unpause", sites[0].relay);
              }
              await mouse.up();
            }
            if (captureLoss) {
              expect(await inputs()).not.toContain("q");
              await expect
                .poll(() =>
                  pages[1].evaluate(() => window.__callMediaHarness.cleaned()),
                )
                .toBe(true);
              expect(
                await pages[1].evaluate(() =>
                  window.__callMediaHarness.phase(),
                ),
              ).toBe("idle");
              await expectLinkedResources(pages[0], pages[1], "idle");
              return;
            }
            await reconnectForControl();
            await expect(video).toHaveAttribute("data-active", "true");
            await expect
              .poll(() =>
                pages[0].evaluate(() => window.__callMediaHarness.stats(2)),
              )
              .toMatchObject({ dtls: true, ...route });
            await video.click({ timeout: 5000 });
            await keyboard.press("j");
            await expect.poll(inputs).toContain("j");
            expect(await inputs()).not.toContain("q");
            expect(
              (await inputs()).filter((event) => event === "begin"),
            ).toHaveLength(2);
          }
          if (direct) {
            // Simulate a WebView refusing capture for a real pointerdown.
            // No down may reach the host if we cannot track the release.
            const downs = (await inputs()).filter((event) => event === "down");
            await video.evaluate((element: HTMLVideoElement) => {
              element.setPointerCapture = () => {
                throw new DOMException("Pointer unavailable", "NotFoundError");
              };
            });
            await mouse.move(x, y);
            await mouse.down();
            try {
              await expect.poll(phase).toBe("ended");
              await expect
                .poll(async () => (await inputs()).slice(-1)[0])
                .toBe("end");
              expect(
                (await inputs()).filter((event) => event === "down"),
              ).toEqual(downs);
            } finally {
              await mouse.up();
            }
            await reconnectForControl();
            await expect(video).toHaveAttribute("data-active", "true");
            await video.click();
            await keyboard.press("r");
            await expect.poll(inputs).toContain("r");
          }
          await pages[1].evaluate(() => window.__callMediaHarness.pauseInput());
          await expect(video).toHaveAttribute("data-active", "false");
          await keyboard.press("b");
          expect(await inputs()).not.toContain("b");
          expect(await phase()).toBe("viewing");

          // A fresh control request must not restore the retired grant.
          const afterDowngrade = await inputs();
          await reconnectForControl();
          await expect(video).toHaveAttribute("data-active", "false");
          await video.click({ timeout: 5000 });
          await keyboard.press("x");
          const downgradedVisit = () =>
            pages[0].evaluate(
              (index) => window.__callMediaHarness.stats(index),
              direct ? 4 : 3,
            );
          await expect
            .poll(downgradedVisit)
            .toMatchObject({ dtls: true, ...route });
          await expect
            .poll(async () => Number((await downgradedVisit()).videoFrames))
            .toBeGreaterThan(1);
          expect(await inputs()).toEqual(afterDowngrade);
          if (xvfb)
            await expect.poll(() => displayColor(pages[0], "blue")).toBe(true);
          expect(await phase()).toBe("viewing");
        }
        if (natImage) {
          const translations = gateways.map((read) => read());
          await testInfo.attach("nat-counters", {
            body: JSON.stringify(translations),
            contentType: "application/json",
          });
          expect(new Set(translations.map((site) => site.outside)).size).toBe(
            2,
          );
          for (const site of translations) {
            expect(site.outside).not.toBe(site.inside);
            for (const count of [site.translatedFlows, site.returnPackets]) {
              if (noRelay) expect(count).toBe(0);
              else expect(count).toBeGreaterThan(0);
            }
          }
        }
        if (direct)
          await pages[1].evaluate(() =>
            window.__callMediaHarness.removeLinkedPeer(),
          );
        else await pages[1].evaluate(() => window.__callMediaHarness.revoke());
        if (!blocked)
          await expect
            .poll(
              () =>
                pages[0].evaluate(() =>
                  window.__callMediaHarness.linkedStatus(),
                ),
              { timeout: 30000 },
            )
            .toMatchObject({ phase: "ended", endReason: "peerEnded" });
        await expect
          .poll(() =>
            pages[1].evaluate(() => window.__callMediaHarness.cleaned()),
          )
          .toBe(true);
        await expectLinkedResources(pages[0], pages[1], "idle");
        return;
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
      for (const relay of relays) relay.kill();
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
