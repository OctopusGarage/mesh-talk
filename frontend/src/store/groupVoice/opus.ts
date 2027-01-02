import type { OpusRate } from "./trackPacket";
// Raw Opus packets, one 20 ms mono frame per authenticated media datagram.
export const OPUS_RATE = 48000;
export const OPUS_SAMPLES = 960;
export const OPUS_BYTES = 60;
const duration = 20000;
const format = { codec: "opus", sampleRate: OPUS_RATE, numberOfChannels: 1 };
const config = {
  ...format,
  bitrate: 24000,
  bitrateMode: "constant",
  opus: {
    format: "opus",
    frameDuration: duration,
    application: "voip",
    signal: "voice",
    usedtx: false,
    useinbandfec: false,
  },
} as const;

export async function supportsGroupOpus() {
  try {
    if (
      typeof AudioData === "undefined" ||
      typeof EncodedAudioChunk === "undefined"
    )
      return false;
    const [encode, decode] = await Promise.all([
      AudioEncoder.isConfigSupported(config),
      AudioDecoder.isConfigSupported(format),
    ]);
    return !!(
      encode.supported &&
      encode.config?.bitrateMode === "constant" &&
      decode.supported
    );
  } catch {
    return false;
  }
}

// Chromium may round a 20 ms timestamp down by a microsecond when
// converting through the audio sample clock. Only accept a pending slot.
function takeSlot<T>(pending: Map<number, T>, timestamp: number) {
  const sequence = Math.round(timestamp / duration);
  const slot = sequence * duration;
  if (Math.abs(timestamp - slot) > 1) return;
  const entry = pending.get(slot);
  pending.delete(slot);
  return entry;
}

// In low-rate mode, carry parity for the two preceding 40-byte frames
// in every third packet. The marker distinguishes parity from 32 kbps CBR.
// All three frames belong to the same authenticated publication.
const lowBytes = 40;
const parityBytes = 2 * lowBytes + 1;
function xor(left: Uint8Array, right: Uint8Array) {
  return left.map((value, i) => value ^ right[i]);
}

function protectPair() {
  let first: Uint8Array | undefined, parity: Uint8Array | undefined;
  let next = -1;
  return (sequence: number, data: Uint8Array) => {
    if (sequence !== next || data.length !== lowBytes)
      first = parity = undefined;
    next = sequence + 1;
    if (data.length !== lowBytes) return data;
    if (sequence % 3 === 0) first = data;
    if (sequence % 3 === 1 && first) parity = xor(first, data);
    if (sequence % 3 !== 2 || !parity) return data;
    const combined = new Uint8Array(parityBytes);
    combined.set(data);
    combined.set(parity, lowBytes);
    combined[2 * lowBytes] = 1;
    first = parity = undefined;
    return combined;
  };
}

// Each codec belongs to a single publication or subscription. Discard late
// callbacks on retirement, including completions from an earlier admission.
export function opusEncoder(
  send: (sequence: number, bytes: Uint8Array) => void,
  fallback: () => void,
) {
  const pending = new Map<number, { sequence: number; bytes: number }>();
  const protect = protectPair();
  let rate: OpusRate = 24;
  let closed = false;
  const encoder = new AudioEncoder({
    output(chunk) {
      if (closed) return;
      const slot = takeSlot(pending, chunk.timestamp);
      if (
        !slot ||
        chunk.byteLength !== slot.bytes ||
        (chunk.duration !== null && chunk.duration !== duration)
      )
        return fail();
      const data = new Uint8Array(chunk.byteLength);
      chunk.copyTo(data);
      send(slot.sequence, protect(slot.sequence, data));
    },
    error: fail,
  });
  function close() {
    if (closed) return;
    closed = true;
    pending.clear();
    if (encoder.state !== "closed") encoder.close();
  }
  function fail() {
    if (closed) return;
    close();
    fallback();
  }
  try {
    encoder.configure(config);
  } catch (error) {
    close();
    throw error;
  }
  return {
    close,
    encode(
      sequence: number,
      pcm: Float32Array<ArrayBuffer>,
      requested: OpusRate = 24,
    ) {
      if (closed) return;
      if (pending.size >= 4 || pcm.length !== OPUS_SAMPLES) return fail();
      const timestamp = sequence * duration;
      let data: AudioData | undefined;
      try {
        if (requested !== rate) {
          encoder.configure({ ...config, bitrate: requested * 1000 });
          rate = requested;
        }
        data = new AudioData({
          format: "f32",
          sampleRate: OPUS_RATE,
          numberOfChannels: 1,
          numberOfFrames: OPUS_SAMPLES,
          timestamp,
          data: pcm,
        });
        pending.set(timestamp, { sequence, bytes: (rate * 1000) / 8 / 50 });
        encoder.encode(data);
      } catch {
        fail();
      } finally {
        data?.close();
      }
    },
  };
}

export function opusDecoder(
  play: (sequence: number, samples: Float32Array) => void,
  fallback: () => void,
  recovered?: () => void,
) {
  const waiting = new Map<number, Uint8Array>();
  let previous: Uint8Array | undefined;
  // Resolve an erasure only at the head of the reorder queue. A second
  // erasure or a missing parity packet uses the ordinary bounded gap path.
  function repair(n: number) {
    if (!recovered || n % 3 === 2) return;
    const parity = waiting.get(n + (n % 3 === 0 ? 2 : 1));
    const other = n % 3 === 0 ? waiting.get(n + 1) : previous;
    if (parity?.length !== parityBytes || other?.length !== lowBytes) return;
    waiting.set(n, xor(other, parity.subarray(lowBytes)));
    return true;
  }
  // Chromium produces a continuous sample clock even after a packet gap.
  // Give it contiguous timestamps and keep the original wire slots for
  // playout, loss accounting and late callback rejection.
  let tick: number | undefined;
  const pending = new Map<number, { sequence: number; repaired: boolean }>();
  let closed = false;
  let next: number | undefined;
  const decoder = new AudioDecoder({
    output(data) {
      try {
        if (closed) return;
        const slot = takeSlot(pending, data.timestamp);
        if (
          !slot ||
          data.numberOfChannels !== 1 ||
          data.numberOfFrames !== OPUS_SAMPLES ||
          data.sampleRate !== OPUS_RATE
        )
          return fail();
        const pcm = new Float32Array(OPUS_SAMPLES);
        data.copyTo(pcm, { planeIndex: 0, format: "f32-planar" });
        if (slot.repaired) recovered?.();
        play(slot.sequence, pcm);
      } catch {
        fail();
      } finally {
        data.close();
      }
    },
    error: fail,
  });
  function close() {
    if (closed) return;
    closed = true;
    waiting.clear();
    pending.clear();
    if (decoder.state !== "closed") decoder.close();
  }
  function fail() {
    if (closed) return;
    close();
    fallback();
  }
  try {
    decoder.configure(format);
  } catch (error) {
    close();
    throw error;
  }
  return {
    close,
    decode(sequence: number, bytes: Uint8Array) {
      if (closed || (next !== undefined && sequence < next)) return;
      if (
        bytes.length !== OPUS_BYTES &&
        !(
          recovered &&
          (bytes.length === lowBytes ||
            bytes.length === 80 ||
            (bytes.length === parityBytes &&
              sequence % 3 === 2 &&
              bytes[80] === 1))
        )
      )
        return fail();
      next ??= sequence;
      waiting.set(sequence, bytes);
      // Authentication may complete out of order. Allow two frame periods
      // inside the playout margin. Never iterate across a sequence gap.
      while (waiting.size && !closed) {
        const repaired = !waiting.has(next) && !!repair(next);
        if (!waiting.has(next)) {
          if (Math.max(...waiting.keys()) - next <= 2) break;
          next = Math.min(...waiting.keys());
          previous = undefined;
        }
        if (pending.size >= 4) return fail();
        tick ??= next;
        const timestamp = tick++ * duration;
        const original = next;
        const wire = waiting.get(next)!;
        const packet =
          wire.length === parityBytes ? wire.subarray(0, lowBytes) : wire;
        previous = packet;
        waiting.delete(next++);
        try {
          pending.set(timestamp, { sequence: original, repaired });
          decoder.decode(
            new EncodedAudioChunk({
              type: "key",
              timestamp,
              duration,
              data: packet,
            }),
          );
        } catch {
          fail();
        }
      }
    },
  };
}

// Keep the first 300 ms of quiet and one frame every 400 ms thereafter.
// Suppress before assigning a sequence so silence cannot look like loss.
export function silenceGate() {
  let quiet = 0;
  return (pcm: Float32Array, muted: boolean) => {
    if (!muted || pcm.some((sample) => Math.abs(sample) > 0.0003)) {
      quiet = 0;
      return false;
    }
    return ++quiet > 15 && (quiet - 15) % 20 !== 0;
  };
}

// One vote per granted listener. Discard late reports and let stale votes
// return to the trial baseline. Reductions are immediate, upgrades paced.
export function publicationRate() {
  const votes = new Map<
    string,
    { sequence: number; rate: OpusRate; at: number }
  >();
  let rate: OpusRate = 24;
  let changed = -Infinity;
  return {
    report(id: string, sequence: number, requested: OpusRate, now: number) {
      if ((votes.get(id)?.sequence ?? -1) >= sequence) return;
      votes.set(id, { sequence, rate: requested, at: now });
    },
    select(listeners: Iterable<string>, now: number) {
      let target: OpusRate = 32;
      for (const id of listeners) {
        const vote = votes.get(id);
        const limit = vote && now - vote.at < 16000 ? vote.rate : 24;
        if (limit < target) target = limit;
      }
      if (target < rate || (target > rate && now - changed >= 3000)) {
        rate = target;
        changed = now;
      }
      return rate;
    },
  };
}

export function listenerRate() {
  let clean = 0;
  let last: OpusRate | undefined;
  let sent = -Infinity;
  return (received: number, expected: number, now: number) => {
    if (expected <= 60) {
      clean = 0;
      return;
    }
    const fraction = received / expected;
    clean = fraction >= 0.99 ? clean + 1 : 0;
    const rate: OpusRate =
      fraction <= 0.96
        ? 16
        : clean >= 3
          ? 32
          : last === 16 && clean < 2
            ? 16
            : 24;
    if (last === rate && now - sent < 9000) return;
    last = rate;
    sent = now;
    return rate;
  };
}
