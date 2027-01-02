import captureUrl from "./groupAudioCodecWorklet.js?url&no-inline";
import { decodeMuLaw, FRAME_SAMPLES, VOICE_RATE } from "./audioCodecSamples";
import { supportsGroupOpus, OPUS_RATE, OPUS_SAMPLES } from "./opus";
import { DISTRIBUTED_CAPACITY } from "./trackPacket";

const FRAME_SECONDS = FRAME_SAMPLES / VOICE_RATE;
const PLAYOUT_DELAY = 0.06;
const MAX_LEAD = 0.14;

interface Speaker {
  sequence: number;
  start: number;
  end: number;
  arrival: number;
  jitter: number;
  queued: Map<number, AudioBufferSourceNode>;
}

export interface GroupAudio {
  opus: boolean;
  setRawCapture(enabled: boolean): void;
  play(
    source: string,
    sequence: number,
    frame: Uint8Array | Float32Array,
  ): void;
  remove(source: string): void;
  close(): void;
}

export async function openGroupAudio(
  microphone: MediaStream,
  onFrame: (data: Uint8Array, pcm?: Float32Array<ArrayBuffer>) => void,
  allowOpus = true,
): Promise<GroupAudio> {
  const canProbe =
    allowOpus &&
    typeof AudioEncoder !== "undefined" &&
    typeof AudioDecoder !== "undefined";
  const context = (() => {
    if (canProbe) {
      try {
        return new AudioContext({
          latencyHint: "interactive",
          sampleRate: OPUS_RATE,
        });
      } catch {
        /* Use the device rate and PCMU on older WebViews. */
      }
    }
    return new AudioContext({ latencyHint: "interactive" });
  })();
  let opus = false;
  const speakers = new Map<string, Speaker>();
  let input: MediaStreamAudioSourceNode | undefined;
  let capture: AudioWorkletNode | undefined;
  let closed = false;

  function remove(source: string) {
    const speaker = speakers.get(source);
    if (!speaker) return;
    speakers.delete(source);
    for (const node of speaker.queued.values()) {
      node.onended = null;
      node.stop();
      node.disconnect();
    }
    speaker.queued.clear();
  }

  function close() {
    if (closed) return;
    closed = true;
    for (const source of speakers.keys()) remove(source);
    input?.disconnect();
    if (capture) {
      capture.port.onmessage = null;
      capture.port.postMessage("close");
      capture.port.close();
      capture.disconnect();
    }
    void context.close().catch(() => {});
  }

  let startupDeadline: ReturnType<typeof setTimeout> | undefined;
  try {
    const support =
      canProbe && context.sampleRate === OPUS_RATE && supportsGroupOpus();
    await Promise.race([
      Promise.all([
        context.resume(),
        context.audioWorklet.addModule(captureUrl),
      ]),
      new Promise<never>((_, reject) => {
        startupDeadline = setTimeout(
          () => reject(new Error("Group audio startup timed out")),
          5000,
        );
      }),
    ]);
    // A blocked support query must never block a working PCMU call.
    if (support) {
      clearTimeout(startupDeadline);
      opus = await Promise.race([
        support,
        new Promise<false>((resolve) => {
          startupDeadline = setTimeout(() => resolve(false), 300);
        }),
      ]);
    }
    input = context.createMediaStreamSource(microphone);
    capture = new AudioWorkletNode(context, "group-voice-capture", {
      channelCount: 1,
      channelCountMode: "explicit",
      outputChannelCount: [1],
    });
    const port = capture.port;
    port.onmessage = ({
      data,
    }: MessageEvent<
      Uint8Array | { frame: Uint8Array; pcm: Float32Array<ArrayBuffer> }
    >) => {
      if (closed) return;
      port.postMessage("consumed");
      if ("pcm" in data) onFrame(data.frame, data.pcm);
      else onFrame(data);
    };
    input.connect(capture);
    // The processor leaves its output silent. A connection keeps the graph
    // rendering on WebKit without playing back the local microphone.
    capture.connect(context.destination);
  } catch (error) {
    close();
    throw error;
  } finally {
    clearTimeout(startupDeadline);
  }

  return {
    opus,
    setRawCapture(enabled) {
      if (!closed && opus) capture?.port.postMessage(enabled ? "raw" : "pcmu");
    },
    play(source, sequence, frame) {
      const raw = frame instanceof Float32Array;
      if (
        closed ||
        frame.length !== (raw ? OPUS_SAMPLES : FRAME_SAMPLES) ||
        sequence >>> 0 !== sequence
      )
        return;
      const now = context.currentTime;
      let speaker = speakers.get(source);
      if (!speaker) {
        if (speakers.size >= DISTRIBUTED_CAPACITY) return;
        speaker = {
          sequence,
          start: now + PLAYOUT_DELAY,
          end: now,
          arrival: now,
          jitter: 0,
          queued: new Map(),
        };
        speakers.set(source, speaker);
      }
      if (speaker.queued.has(sequence) || speaker.queued.size >= 9) return;
      // Signed modular distance preserves order through uint32 rollover.
      const distance = (sequence - speaker.sequence) | 0;
      let start =
        distance > 0
          ? speaker.end + (distance - 1) * FRAME_SECONDS
          : speaker.start + distance * FRAME_SECONDS;
      let speed = 1;
      if (raw && distance > 0) {
        // Smooth arrival variation per speaker. A silence keepalive or
        // long suspension starts a new talkspurt, not a large jitter sample.
        const elapsed = now - speaker.arrival;
        const variation = Math.abs(elapsed - distance * FRAME_SECONDS);
        speaker.jitter =
          elapsed > 0.2
            ? 0
            : speaker.jitter + (variation - speaker.jitter) / 16;
        const target = PLAYOUT_DELAY + Math.min(0.04, 3 * speaker.jitter);
        if (start < now || speaker.end < now) start = now + target;
        // Slew the queue without overlapping or dropping voiced frames.
        if (start - now < target - 0.008) speed = 0.99;
        if (start - now > target + 0.008) speed = 1.01;
      }
      if (distance <= 0 && start < now) return;
      if (!raw && distance > 0 && (start < now || speaker.end < now)) {
        start = now + PLAYOUT_DELAY;
      }
      if (start > now + MAX_LEAD) return;
      if (distance >= 0) {
        speaker.sequence = sequence;
        speaker.start = start;
        speaker.end = start + FRAME_SECONDS / speed;
        speaker.arrival = now;
      }
      const buffer = context.createBuffer(
        1,
        frame.length,
        raw ? OPUS_RATE : VOICE_RATE,
      );
      const samples = buffer.getChannelData(0);
      if (raw) samples.set(frame);
      else
        for (let i = 0; i < FRAME_SAMPLES; i++)
          samples[i] = decodeMuLaw[frame[i]];
      const node = context.createBufferSource();
      node.buffer = buffer;
      if (speed !== 1) node.playbackRate.value = speed;
      node.connect(context.destination);
      speaker.queued.set(sequence, node);
      node.onended = () => {
        speaker.queued.delete(sequence);
        node.disconnect();
      };
      node.start(start);
    },
    remove,
    close,
  };
}
