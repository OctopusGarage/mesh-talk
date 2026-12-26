/**
 * Call ringtones, synthesized with the Web Audio API — no bundled audio (works offline, no
 * codec or copyrighted-tune licensing). A small curated set of classics; the user picks one
 * in Settings. The chosen tone plays for INCOMING calls; the caller always hears the standard
 * ringback while the other end rings.
 */

import { meshSounds } from "./meshSounds";

export type RingtoneId =
  "mesh" | "classic" | "oldPhone" | "digital" | "marimba";
export const RINGTONE_IDS: RingtoneId[] = [
  "mesh",
  "classic",
  "oldPhone",
  "digital",
  "marimba",
];
export const DEFAULT_RINGTONE: RingtoneId = "classic";

export function asRingtoneId(s: string | undefined): RingtoneId {
  return (RINGTONE_IDS as string[]).includes(s ?? "")
    ? (s as RingtoneId)
    : DEFAULT_RINGTONE;
}

interface Ring {
  /** Milliseconds between ring cycles. */
  periodMs: number;
  /** Schedule ONE cycle starting at ctx-time `t`, onto `dest`. */
  render: (ctx: AudioContext, dest: AudioNode, t: number) => void;
}

// --- tone primitives ---

interface Envelope {
  peak: number;
  attack: number;
  release?: number;
}

function scheduleEnvelope(
  gain: AudioParam,
  at: number,
  end: number,
  { peak, attack, release }: Envelope,
) {
  gain.setValueAtTime(0.0001, at);
  gain.exponentialRampToValueAtTime(peak, at + attack);
  if (release !== undefined) gain.setValueAtTime(peak, end - release);
  gain.exponentialRampToValueAtTime(0.0001, end);
}

const PHONE_BELL = {
  waveform: "sine",
  lowPass: 2000,
  peak: 1,
  attack: 0.02,
  release: 0.04,
} as const;
const DIGITAL_BLEEP = {
  waveform: "square",
  lowPass: 3500,
  peak: 0.6,
  attack: 0.005,
  release: 0.02,
} as const;
const MARIMBA_PLUCK = { peak: 1, attack: 0.012 } as const;

function filteredTone(
  ctx: AudioContext,
  dest: AudioNode,
  tone: Envelope & { waveform: OscillatorType; lowPass: number },
  frequencies: readonly number[],
  at: number,
  duration: number,
) {
  const filter = ctx.createBiquadFilter();
  filter.type = "lowpass";
  filter.frequency.value = tone.lowPass;
  const level = ctx.createGain();
  level.connect(filter);
  filter.connect(dest);

  const end = at + duration;
  scheduleEnvelope(level.gain, at, end, tone);
  for (const frequency of frequencies) {
    const oscillator = ctx.createOscillator();
    oscillator.type = tone.waveform;
    oscillator.frequency.value = frequency;
    oscillator.connect(level);
    oscillator.start(at);
    oscillator.stop(end + 0.02);
  }
}

/** A bell/marimba note: sine + quiet octave partial with a fast-attack / exponential-decay
 * pluck envelope (the decay is what makes it a chime, not a beep). */
function pluck(
  ctx: AudioContext,
  dest: AudioNode,
  freq: number,
  at: number,
  dur: number,
) {
  const osc = ctx.createOscillator();
  const partial = ctx.createOscillator();
  const env = ctx.createGain();
  const partialGain = ctx.createGain();
  osc.type = "sine";
  partial.type = "sine";
  osc.frequency.value = freq;
  partial.frequency.value = freq * 2;
  partialGain.gain.value = 0.22;
  osc.connect(env);
  partial.connect(partialGain);
  partialGain.connect(env);
  env.connect(dest);
  scheduleEnvelope(env.gain, at, at + dur, MARIMBA_PLUCK);
  osc.start(at);
  partial.start(at);
  osc.stop(at + dur + 0.05);
  partial.stop(at + dur + 0.05);
}

// --- the ringtones ---

const RINGTONES: Record<RingtoneId, Ring> = {
  mesh: meshSounds.call,
  // UK-style "ring–ring": two short bursts then a gap.
  classic: {
    periodMs: 3000,
    render: (ctx, d, t) => {
      filteredTone(ctx, d, PHONE_BELL, [400, 450], t, 0.4);
      filteredTone(ctx, d, PHONE_BELL, [400, 450], t + 0.6, 0.4);
    },
  },
  // North-American single long ring (440 + 480 Hz, the network ring tones).
  oldPhone: {
    periodMs: 3000,
    render: (ctx, d, t) => filteredTone(ctx, d, PHONE_BELL, [440, 480], t, 1.2),
  },
  // Retro feature-phone: four quick alternating bleeps.
  digital: {
    periodMs: 2200,
    render: (ctx, d, t) =>
      [988, 1319, 988, 1319].forEach((f, i) =>
        filteredTone(ctx, d, DIGITAL_BLEEP, [f], t + i * 0.12, 0.09),
      ),
  },
  // Warm marimba chime: a bright ascending arpeggio.
  marimba: {
    periodMs: 2400,
    render: (ctx, d, t) =>
      [659.25, 830.61, 987.77, 1318.51].forEach((f, i) =>
        pluck(ctx, d, f, t + i * 0.13, 0.5),
      ),
  },
};

/** What the caller hears while the callee's phone rings — the standard ringback, regardless
 * of the callee's chosen ringtone (which they never hear). */
const RINGBACK: Ring = {
  periodMs: 4000,
  render: (ctx, d, t) => filteredTone(ctx, d, PHONE_BELL, [440, 480], t, 1.2),
};

function master(ctx: AudioContext, volume: number): GainNode {
  const g = ctx.createGain();
  g.gain.value = volume;
  g.connect(ctx.destination);
  return g;
}

function startTone(ring: Ring, volume: number, repeat: boolean): () => void {
  const Ctx = window.AudioContext;
  if (!Ctx) return () => {};

  let ctx: AudioContext;
  try {
    ctx = new Ctx();
  } catch {
    return () => {};
  }

  let cancelSchedule = () => {};
  let stopped = false;
  const stop = () => {
    if (stopped) return;
    stopped = true;
    cancelSchedule();
    void ctx.close().catch(() => {});
  };

  try {
    const out = master(ctx, volume);
    const tick = () => ring.render(ctx, out, ctx.currentTime + 0.02);
    tick();
    if (repeat) {
      const timer = setInterval(tick, ring.periodMs);
      cancelSchedule = () => clearInterval(timer);
    } else {
      const timer = setTimeout(stop, ring.periodMs + 400);
      cancelSchedule = () => clearTimeout(timer);
    }
    void ctx.resume().catch(stop);
  } catch {
    stop();
  }
  return stop;
}

/** Loop while the call rings and return its idempotent stopper. */
export function playCallTone(
  phase: "incoming" | "outgoing",
  ringtone: RingtoneId,
): () => void {
  return phase === "incoming"
    ? startTone(RINGTONES[ringtone], ringtone === "mesh" ? 1 : 0.18, true)
    : startTone(RINGBACK, 0.13, true);
}

/** Play one cycle in Settings and allow the view to cancel it early. */
export function previewRingtone(ringtone: RingtoneId): () => void {
  return startTone(RINGTONES[ringtone], ringtone === "mesh" ? 1 : 0.18, false);
}

// A short one-shot alert. Reuse the call synthesizer's envelope and cleanup,
// but never start the repeating call scheduler.
const CHIME: Ring = {
  periodMs: 350,
  render(ctx, out, at) {
    filteredTone(ctx, out, PHONE_BELL, [660], at, 0.12);
    filteredTone(ctx, out, PHONE_BELL, [880], at + 0.1, 0.2);
  },
};

// Empty is the original chime in existing account settings.
export const MESSAGE_TONES = [
  "relay",
  "felt",
  "prism",
  "",
  "drop",
  "wood",
  "glass",
  "bloom",
  "pulse",
] as const;
type MessageTone = (typeof MESSAGE_TONES)[number];
export function isMessageTone(value: string): value is MessageTone {
  return MESSAGE_TONES.some((id) => id === value);
}

const MESSAGE_RINGS: Record<MessageTone, Ring> = {
  relay: meshSounds.relay,
  felt: meshSounds.felt,
  prism: meshSounds.prism,
  "": CHIME,
  drop: {
    periodMs: 300,
    render(ctx, out, at) {
      const note = ctx.createOscillator();
      const volume = ctx.createGain();
      note.frequency.setValueAtTime(540, at);
      note.frequency.exponentialRampToValueAtTime(1120, at + 0.065);
      scheduleEnvelope(volume.gain, at, at + 0.26, {
        peak: 0.85,
        attack: 0.008,
        release: 0.21,
      });
      note.connect(volume);
      volume.connect(out);
      note.start(at);
      note.stop(at + 0.28);
    },
  },
  wood: {
    periodMs: 360,
    render(ctx, out, at) {
      pluck(ctx, out, 587.33, at, 0.22);
      pluck(ctx, out, 392, at + 0.105, 0.25);
    },
  },
  glass: {
    periodMs: 720,
    render(ctx, out, at) {
      pluck(ctx, out, 1046.5, at, 0.72);
      filteredTone(
        ctx,
        out,
        { ...PHONE_BELL, peak: 0.22, attack: 0.006, release: undefined },
        [2630],
        at,
        0.32,
      );
    },
  },
  bloom: {
    periodMs: 760,
    render(ctx, out, at) {
      for (const [index, frequency] of [392, 493.88, 587.33].entries())
        pluck(ctx, out, frequency, at + index * 0.095, 0.56);
    },
  },
  pulse: {
    periodMs: 220,
    render(ctx, out, at) {
      const soft = { ...PHONE_BELL, peak: 0.75, attack: 0.012, release: 0.025 };
      for (const offset of [0, 0.115])
        filteredTone(ctx, out, soft, [740], at + offset, 0.085);
    },
  },
};

export async function importMessageTone(file: File): Promise<string> {
  if (!/\.(mp3|wav)$/i.test(file.name) || !file.size || file.size > 512 * 1024)
    throw new Error("Invalid alert file");
  const bytes = await file.arrayBuffer();
  const ctx = new AudioContext();
  try {
    const decoded = await ctx.decodeAudioData(bytes.slice(0));
    if (!decoded.duration || decoded.duration > 10)
      throw new Error("Invalid duration");
  } finally {
    await ctx.close();
  }
  const type = /\.wav$/i.test(file.name) ? "wav" : "mpeg";
  let binary = "";
  for (let i = 0; i < bytes.byteLength; i += 8192)
    binary += String.fromCharCode(...new Uint8Array(bytes.slice(i, i + 8192)));
  return "data:audio/" + type + ";base64," + btoa(binary);
}

export function createMessageAlert() {
  let last = -Infinity;
  let cancel: (() => void) | undefined;
  let cached: { tone: string; buffer: AudioBuffer } | undefined;
  const stop = () => {
    cancel?.();
    cancel = undefined;
    cached = undefined;
    last = -Infinity;
  };
  return {
    stop,
    play(tone: string, quiet = false) {
      const now = performance.now();
      if (now - last < 1200) return;
      last = now;
      cancel?.();
      const scale = quiet ? 0.5 : 1;
      const fallback = () => {
        cancel = startTone(CHIME, 0.16 * scale, false);
      };
      if (tone === "mention") {
        cancel = startTone(meshSounds.mention, scale, false);
        return;
      }
      if (isMessageTone(tone)) {
        const level =
          tone === "relay" || tone === "felt" || tone === "prism" ? 1 : 0.16;
        cancel = startTone(MESSAGE_RINGS[tone], level * scale, false);
        return;
      }
      if (!tone.startsWith("data:audio/") || !window.AudioContext)
        return fallback();
      let ctx: AudioContext;
      try {
        ctx = new AudioContext();
      } catch {
        return fallback();
      }
      let active = true;
      const close = () => {
        if (!active) return;
        active = false;
        clearTimeout(timeout);
        void ctx.close().catch(() => {});
      };
      const timeout = setTimeout(close, 3500);
      cancel = close;
      const play = async () => {
        await ctx.resume();
        if (!active) return;
        const buffer =
          cached?.tone === tone
            ? cached.buffer
            : await ctx.decodeAudioData(
                Uint8Array.from(atob(tone.split(",")[1]), (c) =>
                  c.charCodeAt(0),
                ).buffer,
              );
        if (!active) return;
        cached = { tone, buffer };
        const source = ctx.createBufferSource();
        source.buffer = buffer;
        source.connect(master(ctx, 0.55 * scale));
        source.onended = close;
        source.start(0, 0, 3);
      };
      void play().catch(() => {
        if (active) {
          close();
          fallback();
        }
      });
    },
  };
}

type ActionSound = "send" | "ready" | "retry" | "linked";
let currentAction:
  { play: (action: ActionSound) => void; stop: () => void } | undefined;

/** Bind foreground feedback to the current chat runtime, never to a queued retry. */
export function bindActionSounds(allowed: (action: ActionSound) => boolean) {
  let cancel: (() => void) | undefined;
  let last = -Infinity;
  const stop = () => {
    cancel?.();
    cancel = undefined;
  };
  let previous: ActionSound | undefined;
  const play = (action: ActionSound) => {
    if (!allowed(action)) return;
    const now = performance.now();
    // Allow a failure to interrupt success, but never sound a whole failed batch.
    if (now - last < 350 && (action !== "retry" || previous === "retry"))
      return;
    previous = action;
    last = now;
    stop();
    cancel = startTone(meshSounds[action], 1, false);
  };
  currentAction?.stop();
  currentAction = { play, stop };
  return {
    stop,
    release() {
      if (currentAction?.play === play) currentAction = undefined;
      stop();
    },
  };
}

export function playActionSound(action: ActionSound) {
  currentAction?.play(action);
}
