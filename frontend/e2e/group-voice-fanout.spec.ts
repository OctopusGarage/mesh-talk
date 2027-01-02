import { expect, test } from "@playwright/test";
import { devices, offices } from "./helpers/group-fanout-network";

test.use({
  launchOptions: {
    args: [
      "--autoplay-policy=no-user-gesture-required",
      "--disable-audio-output",
      "--use-fake-device-for-media-stream",
    ],
  },
});

test.beforeEach(async ({ page }) => {
  await page.goto("/e2e/helpers/group-fanout-room.html");
  await expect
    .poll(
      () => page.evaluate(() => window.fanoutFixture?.endpoints.size ?? 0),
      { timeout: 30000 },
    )
    .toBe(8);
});

test("eight group members hear all remote tracks through two offices and recover after an office stops", async ({
  page,
}) => {
  test.info().setTimeout(120_000);
  const member = (i: number) =>
    page.frameLocator('iframe[name="' + devices[i] + '"]');
  const frames = () => devices.map((id) => page.frame({ name: id })!);
  async function expectAudible(count: number) {
    await expect
      .poll(
        async () =>
          Promise.all(
            frames()
              .slice(0, count)
              .map((f) => f.evaluate(() => window.playedTones())),
          ),
        { timeout: 30000 },
      )
      .toEqual(
        devices
          .slice(0, count)
          .map((_, i) =>
            Array.from({ length: count }, (_, j) => j).filter((j) => j !== i),
          ),
      );
  }
  function expectTopology(count: number, timeout: number) {
    return expect
      .poll(
        () =>
          page.evaluate(() => {
            const net = window.fanoutFixture;
            return {
              allocations: net.grants.size,
              handles: net.handles.size,
              branches: [...net.grants].filter((g) => g.upstream).length,
            };
          }),
        { timeout },
      )
      .toEqual({
        allocations: count * 2,
        handles: count * count,
        branches: count,
      });
  }
  await member(0)
    .getByRole("button", { name: /groupVoice.start|Start group voice/i })
    .click();
  for (let i = 1; i < 8; i++) {
    await member(i)
      .getByRole("button", { name: /groupVoice.join|Join group voice/i })
      .click();
    await expect(member(i).getByRole("status")).toContainText(
      /call.inCall|In call/i,
      { timeout: 15000 },
    );
  }
  await expectAudible(8);
  await expectTopology(8, 18000);
  await page.evaluate(() => (window.fanoutFixture.measure = true));
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          [...window.fanoutFixture.counts.values()].filter(
            (c) => c.uploads >= 10,
          ).length,
      ),
    )
    .toBe(8);
  const measured = await page.evaluate(() => {
    const f = window.fanoutFixture;
    f.measure = false;
    return {
      counts: [...f.counts.values()],
      control: [...f.observed],
      unsafeGrants: f.unsafeGrants,
      memberOpens: f.memberRelayOpens,
      peak: f.peakGenerations,
    };
  });
  await test.info().attach("two-site-traffic", {
    contentType: "application/json",
    body: JSON.stringify(measured.counts),
  });
  expect(measured.control).toEqual(
    expect.arrayContaining(["want", "allocate", "allocated", "receive"]),
  );
  expect(measured.unsafeGrants).toBe(0);
  expect(measured.memberOpens).toBe(0);
  expect(measured.peak).toBeLessThanOrEqual(2);
  for (const c of measured.counts) {
    expect(c.crossings).toBe(c.uploads);
    expect(c.deliveries).toBe(7 * c.uploads);
  }
  const publisherStream = await page.evaluate(
    ([publisher, receiver]) => {
      const net = window.fanoutFixture;
      net.impairedListener = { publisher, receiver };
      return [...net.grants].find(
        (g) => g.publisherDevice === publisher && !g.upstream,
      )!.stream;
    },
    [devices[0], devices[6]],
  );
  await expect
    .poll(() => page.evaluate(() => window.fanoutFixture.uploadsAfterReport), {
      timeout: 15000,
    })
    .toBeGreaterThan(220);
  await expect
    .poll(() =>
      page.evaluate(
        ([id, stream]) => {
          const net = window.fanoutFixture;
          return [...net.handles.values()].some(
            (b) =>
              b.device === id &&
              b.mode === "publish" &&
              b.grant.stream === stream,
          );
        },
        [devices[0], publisherStream],
      ),
    )
    .toBe(true);
  await page.evaluate(() => {
    window.fanoutFixture.impairedListener = undefined;
  });
  await member(7)
    .getByRole("button", { name: /groupVoice.leave|^Leave$/i })
    .click();
  await expectAudible(7);
  await expect
    .poll(() =>
      page.evaluate(() =>
        [...window.fanoutFixture.handles.values()].some(
          (h) => h.device === "8".repeat(32),
        ),
      ),
    )
    .toBe(false);
  await page.evaluate(
    (office) => window.fanoutFixture.stopOffice(office),
    offices[1],
  );
  await expect
    .poll(
      () =>
        page.evaluate(
          () =>
            [...window.fanoutFixture.grants].filter(
              (g) => g.host === "d".repeat(32) && !g.upstream,
            ).length,
        ),
      { timeout: 30000 },
    )
    .toBe(7);
  await expectAudible(7);
  await page.evaluate(
    (office) => window.fanoutFixture.offline.delete(office),
    offices[1],
  );
  await expectTopology(7, 35000);
  await expectAudible(7);
  await member(0)
    .getByRole("button", { name: /groupVoice.end|End meeting/i })
    .click();
  await expect
    .poll(() =>
      page.evaluate(() => [
        window.fanoutFixture.grants.size,
        window.fanoutFixture.handles.size,
        window.fanoutFixture.memberRelayOpens,
      ]),
    )
    .toEqual([0, 0, 0]);
  for (const frame of frames())
    expect(await frame.evaluate(() => window.captureEnded())).toBe(true);
});

test("a publisher accepts a downstream grant across two office refresh windows", async ({
  page,
}) => {
  const member = (i: number) =>
    page.frameLocator('iframe[name="' + devices[i] + '"]');
  await page.evaluate(() => {
    const net = window.fanoutFixture;
    const deliver = net.signal.bind(net);
    net.signal = (from, to, data) => {
      const control = JSON.parse(data).control;
      const delayed =
        (from === "1".repeat(32) && control?.op === "allocate") ||
        (to === "1".repeat(32) && control?.op === "allocated");
      if (delayed) setTimeout(() => deliver(from, to, data), 4500);
      else deliver(from, to, data);
    };
  });
  await member(0)
    .getByRole("button", { name: /groupVoice.start|Start group voice/i })
    .click();
  for (const i of [4, 5]) {
    await member(i)
      .getByRole("button", { name: /groupVoice.join|Join group voice/i })
      .click();
  }
  await expect
    .poll(
      () =>
        page.evaluate(
          ([source, office]) =>
            [...window.fanoutFixture.handles.values()].filter(
              (h) =>
                h.mode === "subscribe" &&
                h.grant.publisherDevice === source &&
                h.grant.host === office &&
                !!h.grant.upstream,
            ).length,
          [devices[0], offices[1]],
        ),
      { timeout: 24000 },
    )
    .toBe(2);
});

test("sharing consent is visible and reversible while the host waits alone", async ({
  page,
}) => {
  await page.goto("/e2e/helpers/group-fanout-room.html");
  const host = page.frameLocator('iframe[name="' + devices[0] + '"]');
  await page
    .locator("iframe")
    .first()
    .evaluate((el) => (el.style.height = "400px"));
  await expect
    .poll(() => page.evaluate(() => window.fanoutFixture?.endpoints.size ?? 0))
    .toBe(8);
  await host
    .getByRole("button", { name: /groupVoice.start|Start group voice/i })
    .click();
  const status = host.getByRole("status");
  await expect(status).toHaveText(/groupVoice.waiting|Waiting for others/i);
  await expect(
    host.getByText(/Someone can’t join|groupVoice.retryCompatible/),
  ).toBeVisible();
  await expect(host.getByRole("switch")).toBeHidden();
  await host.locator("summary").click();
  const share = host.getByRole("switch", {
    name: /groupVoice.relayMeeting|Share for this meeting/i,
  });
  const thumbOffset = () =>
    share.evaluate((el) => {
      const thumb = el.querySelector("span > span")!;
      return (
        thumb.getBoundingClientRect().left - el.getBoundingClientRect().left
      );
    });
  await expect(share).not.toBeChecked();
  const off = await thumbOffset();
  await host.getByText("Share for this meeting", { exact: true }).click();
  await expect(share).toBeChecked();
  await expect.poll(thumbOffset).toBeGreaterThan(off + 10);
  await expect(status).toHaveText(/groupVoice.waiting|Waiting for others/i);
  await share.press("Space");
  await expect(share).not.toBeChecked();
  await expect.poll(thumbOffset).toBeCloseTo(off, 0);
});

test("without publication routes a large group can reach a mesh-only listener on the first invitation", async ({
  page,
}) => {
  await page.context().grantPermissions(["microphone"]);
  const pair = devices.slice(0, 2).map((id) => page.frame({ name: id })!);
  await page.evaluate(() => {
    const net = window.fanoutFixture;
    const invoke = net.invoke.bind(net);
    net.invoke = (self, command, args) =>
      command === "group_voice_fanout_candidates" ||
      command === "call_ice_servers"
        ? []
        : invoke(self, command, args);
    const signal = net.signal.bind(net);
    net.signal = (from, to, data) => {
      const packet = JSON.parse(data);
      if (packet.kind === "announce") net.observed.add(packet.protocol);
      // An older app ignores unknown protocols and sends no capability hint.
      if (packet.protocol !== "group-voice-1") return;
      delete packet.supportsDistributed;
      signal(from, to, JSON.stringify(packet));
    };
  });
  for (const frame of pair)
    await frame.evaluate(() => {
      const peers: RTCPeerConnection[] = [];
      window.RTCPeerConnection = class extends RTCPeerConnection {
        constructor(config?: RTCConfiguration) {
          super(config);
          peers.push(this);
        }
      };
      Reflect.set(window, "samples", async () => {
        let samples = 0;
        for (const pc of peers)
          (await pc.getStats()).forEach((s) => {
            if (s.type === "inbound-rtp" && s.kind === "audio")
              samples += s.totalSamplesReceived;
          });
        return samples;
      });
    });
  const start = pair[0].getByRole("button", {
    name: /groupVoice.start|Start group voice/i,
  });
  const join = pair[1].getByRole("button", {
    name: /groupVoice.join|Join group voice/i,
  });
  const end = pair[0].getByRole("button", {
    name: /groupVoice.end|End meeting/i,
  });
  // Reproduce the old eight-device decision using the one-call override.
  await start.click({ button: "right" });
  await pair[0]
    .getByRole("menuitem", {
      name: /groupVoice.distributed|Start a group call/i,
    })
    .click();
  await expect(pair[0].getByRole("status")).toHaveText(
    /groupVoice.waiting|Waiting for others/i,
  );
  expect(await page.evaluate(() => [...window.fanoutFixture.observed])).toEqual(
    ["group-voice-3"],
  );
  await expect(join).toBeHidden();
  await end.click();
  await page.evaluate(() => window.fanoutFixture.observed.clear());

  const started = Date.now();
  await start.click();
  await join.click();
  const samples = () =>
    Promise.all(
      pair.map((f) =>
        f.evaluate(() => Reflect.get(window, "samples")() as Promise<number>),
      ),
    );
  await expect
    .poll(async () => Math.min(...(await samples())), { timeout: 15000 })
    .toBeGreaterThan(0);
  const first = await samples();
  await test.info().attach("Mixed-client call", {
    contentType: "application/json",
    body: JSON.stringify({
      reachableDevices: 8,
      participants: 2,
      firstBidirectionalSamplesMs: Date.now() - started,
      first,
    }),
  });
  await expect
    .poll(async () => (await samples()).every((n, i) => n > first[i]))
    .toBe(true);
  expect(await page.evaluate(() => [...window.fanoutFixture.observed])).toEqual(
    ["group-voice-1"],
  );
  await end.click();
  await expect
    .poll(() =>
      Promise.all(pair.map((f) => f.evaluate(() => window.captureEnded()))),
    )
    .toEqual([true, true]);
});
