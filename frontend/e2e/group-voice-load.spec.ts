import { expect, test } from "@playwright/test";

// Single-host codec/crypto saturation probe. Keep it out of routine CI and
// never raise the product admission limit to exercise speculative room sizes.
test.use({ launchOptions: { args: ["--enable-precise-memory-info"] } });
test.skip(process.env.MESH_TALK_OPUS_LOAD !== "1", "Opt-in Opus load probe");

for (const members of [8, 16, 32]) {
  test(`Opus load with ${members} simultaneous speakers`, async ({
    browser,
    page,
  }) => {
    test.setTimeout(120000);
    await page.route("**/voice-load", (route) =>
      route.fulfill({ contentType: "text/html", body: "<!doctype html>" }),
    );
    await page.goto("/voice-load");
    const session = await browser.newBrowserCDPSession();
    const cpu = async () =>
      (await session.send("SystemInfo.getProcessInfo")).processInfo.reduce(
        (total, p) => total + p.cpuTime,
        0,
      );
    const before = await cpu();
    const result = await page.evaluate(async (count) => {
      const codecPath = "/src/store/groupAudioOpus.ts";
      const wirePath = "/src/store/groupVoiceDistribution.ts";
      const codec: typeof import("../src/store/groupAudioOpus") = await import(
        codecPath
      );
      const wire: typeof import("../src/store/groupVoiceDistribution") =
        await import(wirePath);
      const rounds = 60;
      const timings: number[] = [];
      let repairs = 0,
        bytes = 0;
      const heap = () =>
        (performance as Performance & { memory: { usedJSHeapSize: number } })
          .memory.usedJSHeapSize;
      let peak = heap();
      const speakers = await Promise.all(
        Array.from({ length: count }, async (_, id) => {
          const { key } = await wire.createVoiceKey();
          const scope = JSON.stringify(["load", id, "opus-adaptive"]);
          const input = Float32Array.from(
            { length: 960 },
            (_, i) =>
              0.05 * Math.sin((2 * Math.PI * (300 + 50 * id) * i) / 48000),
          );
          let sent: (value: Uint8Array) => void;
          let failed: (reason: Error) => void;
          let done: () => void;
          let remaining = 0;
          const fail = () => failed(Error("Opus codec fallback"));
          const encoder = codec.opusEncoder((_, data) => sent(data), fail);
          const listeners = Array.from({ length: count - 1 }, () => {
            let frames = 0;
            const decoder = codec.opusDecoder(
              (seq, pcm) => {
                if (seq !== frames++ || pcm.length !== 960) return fail();
                if (--remaining === 0) done();
              },
              fail,
              () => repairs++,
            );
            return { decoder, received: () => frames };
          });
          return {
            listeners,
            async step(n: number) {
              const packet = await new Promise<Uint8Array>(
                (resolve, reject) => {
                  sent = resolve;
                  failed = reject;
                  encoder.encode(n, input, 16);
                },
              );
              const sealed = await wire.sealVoiceFrame(key, scope, n, packet);
              bytes += sealed.length;
              // Lose the second protected frame every 15 packets on all links.
              if (n % 15 === 1) return;
              remaining = listeners.length * (n % 15 === 2 ? 2 : 1);
              const played = new Promise<void>((resolve, reject) => {
                done = resolve;
                failed = reject;
              });
              const opened = listeners.map(async ({ decoder }) => {
                const frame = await wire.openVoiceFrame(key, scope, n, sealed);
                decoder.decode(n, new Uint8Array(frame));
              });
              await Promise.all([played, ...opened]);
            },
            close() {
              encoder.close();
              for (const l of listeners) l.decoder.close();
            },
          };
        }),
      );
      try {
        for (let n = 0; n < rounds; n++) {
          const start = performance.now();
          await Promise.all(speakers.map((s) => s.step(n)));
          timings.push(performance.now() - start);
          peak = Math.max(peak, heap());
        }
        timings.sort((a, b) => a - b);
        return {
          directions: speakers
            .flatMap((s) => s.listeners)
            .filter((l) => l.received() === rounds).length,
          repairs,
          rounds,
          bytes,
          peakJsHeapMiB: peak / 1048576,
          p95BatchMs: timings[Math.ceil(rounds * 0.95) - 1],
          above20ms: timings.filter((t) => t > 20).length,
        };
      } finally {
        for (const s of speakers) s.close();
      }
    }, members);
    const browserCpuSeconds = (await cpu()) - before;
    await session.detach();
    await test
      .info()
      .attach("voice-load", {
        body: JSON.stringify({ members, browserCpuSeconds, ...result }),
        contentType: "application/json",
      });
    expect(result.directions).toBe(members * (members - 1));
    expect(result.repairs).toBe((result.directions * result.rounds) / 15);
    expect(result.bytes).toBe(
      ((members * result.rounds) / 3) * (120 + 120 + 161),
    );
  });
}
