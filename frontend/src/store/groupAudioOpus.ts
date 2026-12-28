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
function takeSequence(pending: Set<number>, timestamp: number) {
  const sequence = Math.round(timestamp / duration);
  const slot = sequence * duration;
  if (Math.abs(timestamp - slot) <= 1 && pending.delete(slot)) return sequence;
}

// Each codec belongs to a single publication or subscription. Discard late
// callbacks on retirement, including completions from an earlier admission.
export function opusEncoder(
  send: (sequence: number, bytes: Uint8Array) => void,
  fallback: () => void,
) {
  const pending = new Set<number>();
  let closed = false;
  const encoder = new AudioEncoder({
    output(chunk) {
      if (closed) return;
      const sequence = takeSequence(pending, chunk.timestamp);
      if (
        sequence === undefined ||
        chunk.byteLength !== OPUS_BYTES ||
        (chunk.duration !== null && chunk.duration !== duration)
      )
        return fail();
      const data = new Uint8Array(OPUS_BYTES);
      chunk.copyTo(data);
      send(sequence, data);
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
    encode(sequence: number, pcm: Float32Array<ArrayBuffer>) {
      if (closed) return;
      if (pending.size >= 4 || pcm.length !== OPUS_SAMPLES) return fail();
      const timestamp = sequence * duration;
      let data: AudioData | undefined;
      try {
        data = new AudioData({
          format: "f32",
          sampleRate: OPUS_RATE,
          numberOfChannels: 1,
          numberOfFrames: OPUS_SAMPLES,
          timestamp,
          data: pcm,
        });
        pending.add(timestamp);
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
) {
  const waiting = new Map<number, Uint8Array>();
  const pending = new Set<number>();
  let closed = false;
  let next: number | undefined;
  const decoder = new AudioDecoder({
    output(data) {
      try {
        if (closed) return;
        const sequence = takeSequence(pending, data.timestamp);
        if (
          sequence === undefined ||
          data.numberOfChannels !== 1 ||
          data.numberOfFrames !== OPUS_SAMPLES ||
          data.sampleRate !== OPUS_RATE
        )
          return fail();
        const pcm = new Float32Array(OPUS_SAMPLES);
        data.copyTo(pcm, { planeIndex: 0, format: "f32-planar" });
        play(sequence, pcm);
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
      if (bytes.length !== OPUS_BYTES) return fail();
      next ??= sequence;
      waiting.set(sequence, bytes);
      // Authentication may complete out of order. Allow two frame periods
      // inside the playout margin. Never iterate across a sequence gap.
      while (waiting.size && !closed) {
        if (!waiting.has(next)) {
          if (Math.max(...waiting.keys()) - next <= 2) break;
          next = Math.min(...waiting.keys());
        }
        if (pending.size >= 4) return fail();
        const timestamp = next * duration;
        const packet = waiting.get(next)!;
        waiting.delete(next++);
        try {
          pending.add(timestamp);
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
