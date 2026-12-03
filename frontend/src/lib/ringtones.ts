/**
 * Call ringtones, synthesized with the Web Audio API — no bundled audio (works offline, no
 * codec or copyrighted-tune licensing). A small curated set of classics; the user picks one
 * in Settings. The chosen tone plays for INCOMING calls; the caller always hears the standard
 * ringback while the other end rings.
 */

export type RingtoneId = "classic" | "oldPhone" | "digital" | "marimba";
export const RINGTONE_IDS: RingtoneId[] = [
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
    ? startTone(RINGTONES[ringtone], 0.18, true)
    : startTone(RINGBACK, 0.13, true);
}

/** Play one cycle in Settings and allow the view to cancel it early. */
export function previewRingtone(ringtone: RingtoneId): () => void {
  return startTone(RINGTONES[ringtone], 0.18, false);
}
