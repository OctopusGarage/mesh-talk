import captureUrl from "./groupAudioCodecWorklet.js?url&no-inline";
import {
  decodeMuLaw,
  FRAME_SAMPLES,
  VOICE_RATE,
} from "./groupAudioCodecSamples";
import { DISTRIBUTED_CAPACITY } from "./groupVoiceTrackPacket";

const FRAME_SECONDS = FRAME_SAMPLES / VOICE_RATE;
const PLAYOUT_DELAY = 0.06;
const MAX_LEAD = 0.14;

interface Speaker {
  sequence: number;
  start: number;
  queued: Map<number, AudioBufferSourceNode>;
}

export interface GroupAudio {
  play(source: string, sequence: number, frame: Uint8Array): void;
  remove(source: string): void;
  close(): void;
}

export async function openGroupAudio(
  microphone: MediaStream,
  onFrame: (data: Uint8Array) => void,
): Promise<GroupAudio> {
  const context = new AudioContext({ latencyHint: "interactive" });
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
    input = context.createMediaStreamSource(microphone);
    capture = new AudioWorkletNode(context, "group-voice-capture", {
      channelCount: 1,
      channelCountMode: "explicit",
      outputChannelCount: [1],
    });
    const port = capture.port;
    port.onmessage = ({ data }: MessageEvent<Uint8Array>) => {
      if (closed) return;
      port.postMessage("consumed");
      onFrame(data);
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
    play(source, sequence, frame) {
      if (
        closed ||
        frame.length !== FRAME_SAMPLES ||
        sequence >>> 0 !== sequence
      )
        return;
      const now = context.currentTime;
      let speaker = speakers.get(source);
      if (!speaker) {
        if (speakers.size >= DISTRIBUTED_CAPACITY) return;
        speaker = { sequence, start: now + PLAYOUT_DELAY, queued: new Map() };
        speakers.set(source, speaker);
      }
      if (speaker.queued.has(sequence) || speaker.queued.size >= 9) return;
      // Signed modular distance preserves order through uint32 rollover.
      const distance = (sequence - speaker.sequence) | 0;
      let start = speaker.start + distance * FRAME_SECONDS;
      if (distance <= 0 && start < now) return;
      if (
        distance > 0 &&
        (start < now || speaker.start + FRAME_SECONDS < now)
      ) {
        start = now + PLAYOUT_DELAY;
      }
      if (start > now + MAX_LEAD) return;
      if (distance >= 0) {
        speaker.sequence = sequence;
        speaker.start = start;
      }
      const buffer = context.createBuffer(1, FRAME_SAMPLES, VOICE_RATE);
      const samples = buffer.getChannelData(0);
      for (let i = 0; i < FRAME_SAMPLES; i++)
        samples[i] = decodeMuLaw[frame[i]];
      const node = context.createBufferSource();
      node.buffer = buffer;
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
