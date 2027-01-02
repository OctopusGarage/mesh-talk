// One isolated process per codec and trial. Never opens the microphone or a socket.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { compileFunction } from "node:vm";
import { decodeMuLaw, FRAME_SAMPLES, VOICE_RATE } from "../../frontend/src/store/groupVoice/audioCodecSamples.ts";

const frameMs = 20;
const samples = 960; // 48 kHz mono
// sealVoiceFrame (signature + tag), prepare_media (header + hops + sequence + tag), IPv4/UDP.
const overhead = 64 + 16 + 21 + 1 + 8 + 32 + 20 + 8;
export const scenarios = {
  clean: {},
  random: { loss: 0.05 },
  burst: { loss: 0.05, burst: 3 },
  reorder: { jitter: 45 },
  jitter: { jitter: 75 },
  uplink: { kbps: 100 },
};

function p95(values) {
  return values.sort((a, b) => a - b)[Math.ceil(values.length * 0.95) - 1] ?? null;
}

// A sender with a 40 ms queue, then a 30 ms path and a fixed 60 ms playout margin.
// Decode in sequence order at the deadline. Lost packets have consumed uplink capacity.
export function network(count, bytes, { loss = 0, burst = 1, jitter = 0, kbps = 1000 }, seed) {
  const random = () => (seed = (Math.imul(1664525, seed) + 1013904223) >>> 0) / 2 ** 32;
  const bits = (bytes + overhead) * 8;
  const transit = [], missing = [];
  let free = 0, latest = 0, lost = 0, dropped = 0, late = 0, reordered = 0;
  let erase = false, gap = 0, longestGapMs = 0;
  for (let i = 0; i < count; ++i) {
    if (i % burst === 0) erase = i + burst <= count && random() < loss;
    const variation = random() * jitter;
    const send = i * frameMs;
    const wait = Math.max(0, free - send);
    let received = false;
    if (wait > 40) dropped++;
    else {
      free = send + wait + bits / kbps;
      if (erase) lost++;
      else {
        const arrival = free + 30 + variation;
        if (arrival < latest) reordered++;
        latest = Math.max(latest, arrival);
        transit.push(arrival - send);
        if (arrival > send + 90) late++;
        else received = true;
      }
    }
    missing.push(!received);
    gap = received ? 0 : gap + frameMs;
    longestGapMs = Math.max(longestGapMs, gap);
  }
  return {
    missing, lost, dropped, late, reordered, longestGapMs,
    missingFrames: lost + dropped + late, transitP95Ms: p95(transit),
    payloadKbps: bytes * 8 / frameMs, ipv4Kbps: bits / frameMs,
    sentKbps: bits * (count - dropped) / (count * frameMs),
  };
}

const worklet = readFileSync(new URL("../../frontend/src/store/groupVoice/groupAudioCodecWorklet.js", import.meta.url), "utf8");
// Use the same JS realm for warmup and measured capture. Only the checked-in worklet runs.
let Capture;
compileFunction(worklet, ["sampleRate", "registerProcessor", "AudioWorkletProcessor"])(
  48000, (_, processor) => { Capture = processor; },
  class {
    port = { postMessage: frame => {
      this.frames.push(frame);
      this.port.onmessage({ data: "consumed" });
    }};
    frames = [];
  },
);
export function encodePcmu(input) {
  const capture = new Capture();
  for (let i = 0; i < input.length; i += 128)
    capture.process([[input.subarray(i, i + 128)]]);
  return capture.frames;
}

const pcmu = {
  version: "worklet", rate: VOICE_RATE, delay: 0, encode: encodePcmu,
  decoder() {
    const output = new Float32Array(FRAME_SAMPLES);
    return {
      decode(packet) {
        if (!packet) return output.fill(0);
        for (let i = 0; i < output.length; ++i) output[i] = decodeMuLaw[packet[i]];
        return output;
      },
      close() {},
    };
  },
};

function opus(kbps) {
  const koffi = createRequire(import.meta.url)("koffi");
  const lib = koffi.load(process.env.OPUS_LIBRARY || "libopus.so.0");
  const create = lib.func("void *opus_encoder_create(int, int, int, int *)");
  const destroy = lib.func("void opus_encoder_destroy(void *)");
  const ctl = lib.func("int opus_encoder_ctl(void *, int, ...)");
  const encode = lib.func("int opus_encode_float(void *, const float *, int, unsigned char *, int)");
  const open = lib.func("void *opus_decoder_create(int, int, int *)");
  const decode = lib.func("int opus_decode_float(void *, const unsigned char *, int, float *, int, int)");
  const close = lib.func("void opus_decoder_destroy(void *)");
  const delay = new Int32Array(1);
  return {
    koffi: koffi.version,
    version: lib.func("const char *opus_get_version_string()")(),
    rate: 48000,
    get delay() { return delay[0]; },
    encode(input) {
      const encoder = create(48000, 1, 2048, null); // OPUS_APPLICATION_VOIP
      if (!encoder) throw Error("Cannot allocate Opus encoder");
      try {
        // opus_defines.h: SET_BITRATE, SET_VBR, SET_SIGNAL(VOICE), GET_LOOKAHEAD.
        if (ctl(encoder, 4002, "int", kbps * 1000) || ctl(encoder, 4006, "int", 0) ||
            ctl(encoder, 4024, "int", 3001) || ctl(encoder, 4027, "int *", delay))
          throw Error("Cannot configure Opus");
        const frames = [];
        for (let i = 0; i < input.length; i += samples) {
          const packet = new Uint8Array(kbps * frameMs / 8);
          const size = encode(encoder, input.subarray(i, i + samples), samples, packet, packet.length);
          if (size !== packet.length) throw Error("Unexpected Opus CBR frame: " + size);
          frames.push(packet);
        }
        return frames;
      } finally { destroy(encoder); }
    },
    decoder() {
      const state = open(48000, 1, null);
      if (!state) throw Error("Cannot allocate Opus decoder");
      const output = new Float32Array(samples);
      return {
        decode(packet) {
          // A null packet requests PLC. No in-band FEC.
          if (decode(state, packet, packet?.length ?? 0, output, samples, 0) !== samples)
            throw Error("Invalid Opus decode duration");
          return output;
        },
        close() { close(state); },
      };
    },
  };
}

function measure(fn) {
  const start = process.cpuUsage();
  const time = performance.now();
  fn();
  const wallMs = performance.now() - time;
  const cpu = process.cpuUsage(start);
  return { cpuMs: (cpu.user + cpu.system) / 1000, wallMs };
}

function stress(codec, frames, streams) {
  const decoders = [], times = [];
  try {
    for (let i = 0; i < streams; ++i) decoders.push(codec.decoder());
    const cost = measure(() => {
      for (const packet of frames) {
        const start = performance.now();
        for (const decoder of decoders) decoder.decode(packet);
        times.push(performance.now() - start);
      }
    });
    return { ...cost, p95Ms: p95(times), overBudget: times.filter(t => t > frameMs).length };
  } finally { for (const decoder of decoders) decoder.close(); }
}

export function run(input, kbps, seed) {
  if (!input.length || input.length % samples || ![16, 20, 24, 32, 64].includes(kbps))
    throw Error("Expected complete 20 ms frames and a supported bitrate");
  const codec = kbps === 64 ? pcmu : opus(kbps);
  const warm = codec.encode(input.subarray(0, 50 * samples));
  stress(codec, warm, 8);
  let frames;
  const encode = measure(() => { frames = codec.encode(input); });
  if (frames.length !== input.length / samples || frames.some(f => f.length !== kbps * frameMs / 8))
    throw Error("Frame count or size changed");
  const report = {
    version: codec.version, koffi: codec.koffi, node: process.version, rate: codec.rate, kbps, seed,
    frames: frames.length, lookaheadMs: codec.delay * 1000 / codec.rate,
    encode, decode1: stress(codec, frames, 1), decode8: stress(codec, frames, 8),
    peakRssKiB: process.resourceUsage().maxRSS, scenarios: {},
  };
  const audio = {};
  for (const [name, profile] of Object.entries(scenarios)) {
    const { missing, ...stats } = network(frames.length, frames[0].length, profile, seed);
    report.scenarios[name] = stats;
    const decoder = codec.decoder();
    const output = new Float32Array(codec.rate * frameMs / 1000 * frames.length);
    try {
      frames.forEach((packet, i) => {
        const pcm = decoder.decode(missing[i] ? null : packet);
        output.set(pcm, i * pcm.length);
      });
    } finally { decoder.close(); }
    audio[name] = output;
  }
  return { audio, report };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , dir, kbps, seed] = process.argv;
  const bytes = readFileSync(0);
  if (bytes.length % (samples * 4)) throw Error("Incomplete PCM input");
  const input = new Float32Array(bytes.buffer, bytes.byteOffset, bytes.length / 4);
  const { audio, report } = run(input, Number(kbps), Number(seed));
  for (const [name, data] of Object.entries(audio))
    writeFileSync(join(dir, name + ".pcm"), data);
  console.log(JSON.stringify(report));
}
