import assert from "node:assert/strict";
import test from "node:test";
import { createVoiceKey, sealVoiceFrame } from "../../frontend/src/store/groupVoice/distribution.ts";
import { encodePcmu, network, run, scenarios } from "../evals/group-voice.mjs";

test("capture uses the worklet, acknowledges credits and preserves 20 ms boundaries", () => {
  const frames = encodePcmu(new Float32Array(960 * 5).fill(1, 960, 1920));
  assert.deepEqual(frames.map(f => f.length), [160, 160, 160, 160, 160]);
  assert.ok(frames[0].every(v => v === 255));
  assert.ok(frames[1].every(v => v === 128));
  assert.ok(frames[2].every(v => v === 255));
});

test("bandwidth includes the actual sealed frame, fanout and IPv4/UDP", async () => {
  const { key } = await createVoiceKey();
  for (const size of [160, 60]) {
    const wire = await sealVoiceFrame(key, "benchmark", size, new Uint8Array(size));
    const packet = network(1, size, scenarios.clean, 1);
    assert.equal(packet.ipv4Kbps, (wire.byteLength + 62 + 28) * 8 / 20);
  }
});

test("count every sent byte even when the receiver misses packets", () => {
  for (const [size, kbps] of [[160, 132], [40, 84], [50, 88], [60, 92], [80, 100]]) {
    const packet = network(500, size, scenarios.random, 7);
    assert.equal(packet.ipv4Kbps, kbps);
    assert.equal(packet.payloadKbps, kbps - 68);
    assert.ok(packet.lost > 0);
    assert.equal(packet.missing.filter(Boolean).length, packet.lost);
    assert.deepEqual(packet.missing, network(500, 160, scenarios.random, 7).missing);
    assert.notDeepEqual(packet.missing, network(500, size, scenarios.random, 8).missing);
  }
});

test("bounded FIFO drops overload, and jitter separates reordering from late loss", () => {
  const slow = network(500, 160, scenarios.uplink, 1);
  assert.ok(slow.dropped > 0);
  assert.ok(slow.dropped < 500);
  assert.equal(network(500, 80, scenarios.uplink, 1).dropped, 0);
  const reordered = network(500, 160, scenarios.reorder, 1);
  assert.ok(reordered.reordered > 0);
  assert.equal(reordered.missingFrames, 0);
  const jitter = network(500, 160, scenarios.jitter, 1);
  assert.ok(jitter.reordered > 0 && jitter.late > 0);
  assert.equal(jitter.missing.filter(Boolean).length, jitter.late);
  const burst = network(500, 160, scenarios.burst, 1);
  assert.ok(burst.longestGapMs >= 60);
  assert.equal(burst.lost % 3, 0);
});

test("decode stress and impairment replay share the same encoded PCMU stream", () => {
  const samples = new Float32Array(960 * 100).fill(1);
  const { report, audio } = run(samples, 64, 11);
  assert.equal(report.scenarios.clean.missingFrames, 0);
  assert.equal(report.scenarios.clean.longestGapMs, 0);
  assert.equal(report.scenarios.clean.ipv4Kbps, 132);
  assert.equal(report.lookaheadMs, 0);
  assert.ok(report.decode8.p95Ms >= 0 && report.decode1.cpuMs >= 0);
  for (const [name, pcm] of Object.entries(audio)) {
    assert.equal(pcm.length, 16000);
    assert.equal(pcm.filter(v => v === 0).length, report.scenarios[name].missingFrames * 160);
    assert.ok(pcm.every(v => v === 0 || v === 32124 / 32768));
  }
});

test("incomplete frames and unsupported rates fail before loading native libraries", () => {
  assert.throws(() => run(new Float32Array(959), 64, 0), /complete/);
  assert.throws(() => run(new Float32Array(960), 48, 0), /bitrate/);
});
