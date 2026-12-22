// Mesh Talk's original mono sound set. Each row is onset (ms), pitch (Hz),
// duration (ms), level, initial pitch bend and transient brightness.
// Gains match the audition masters using their loudest 60 ms RMS window.
type Note = readonly [number, number, number, number, number, number];
const rate = 48000;

function cue(gain: number, notes: Note[], cadence?: number) {
  const length = Math.max(
    ...notes.map(([start, , duration]) => start + duration),
  );
  // Only a ringing call repeats. Retain one buffer for that context's lifetime.
  const buffers = new WeakMap<AudioContext, AudioBuffer>();
  return {
    periodMs: cadence ?? length,
    render(ctx: AudioContext, dest: AudioNode, at: number) {
      let buffer = buffers.get(ctx);
      if (!buffer) {
        buffer = ctx.createBuffer(1, length * 48, rate);
        const samples = buffer.getChannelData(0);
        for (const [start, hz, ms, level, bend, color] of notes) {
          for (let i = 0; i < ms * 48; i++) {
            const t = i / rate;
            const phase =
              2 *
              Math.PI *
              hz *
              (t + bend * 0.023 * (1 - Math.exp(-t / 0.023)));
            const envelope =
              (1 - Math.exp(-t / 0.0038)) ** 2 *
              Math.exp(-t / (ms * 0.000215)) *
              Math.min(1, (ms * 0.001 - t) / 0.018) ** 2;
            const attack =
              color *
              (0.28 * Math.sin(phase * 2.007 + 0.08) +
                0.125 * Math.sin(phase * 3.12)) *
              Math.exp(-t / 0.033);
            const body =
              Math.sin(phase) +
              0.09 * Math.sin(phase * 0.5) * Math.exp(-t / 0.05);
            samples[start * 48 + i] +=
              gain * level * envelope * (body + attack);
          }
        }
        buffers.set(ctx, buffer);
      }
      const source = ctx.createBufferSource();
      source.buffer = buffer;
      source.connect(dest);
      source.start(at);
    },
  };
}

export const meshSounds = {
  relay: cue(0.29272468, [
    [0, 554.37, 143, 0.68, -0.085, 0.58],
    [69, 830.61, 196, 1, 0.025, 0.5],
    [81, 1108.73, 120, 0.12, 0.01, 0.18],
  ]),
  felt: cue(0.30737119, [
    [0, 415.3, 175, 1, 0.09, 1.1],
    [58, 622.25, 158, 0.56, -0.035, 0.37],
    [64, 830.61, 112, 0.15, 0.01, 0.33],
  ]),
  prism: cue(0.27083797, [
    [0, 830.61, 182, 0.67, -0.042, 0.67],
    [77, 1108.73, 226, 1, 0.018, 0.4],
    [79, 1661.22, 106, 0.13, -0.01, 0.7],
  ]),
  send: cue(0.18779118, [
    [0, 554.37, 104, 0.95, 0.2, 0.5],
    [26, 415.3, 95, 0.54, 0.07, 0.6],
  ]),
  mention: cue(0.37844693, [
    [0, 830.61, 114, 0.59, 0.018, 0.48],
    [97, 830.61, 126, 0.58, -0.02, 0.5],
    [163, 1244.51, 194, 0.83, -0.024, 0.32],
  ]),
  linked: cue(0.23573294, [
    [0, 369.99, 250, 0.72, 0.035, 0.55],
    [75, 554.37, 255, 0.7, -0.032, 0.45],
    [157, 830.61, 303, 0.85, 0.01, 0.32],
    [166, 1108.73, 246, 0.27, 0.01, 0.2],
  ]),
  ready: cue(0.2012759, [
    [0, 830.61, 165, 0.57, -0.03, 0.48],
    [94, 554.37, 208, 1, 0.025, 0.65],
  ]),
  retry: cue(0.25984056, [
    [0, 493.88, 144, 0.72, 0.045, 0.84],
    [125, 369.99, 191, 0.91, 0.09, 0.72],
  ]),
  call: cue(
    0.28256555,
    [
      [0, 554.37, 322, 0.86, -0.032, 0.65],
      [132, 830.61, 307, 0.85, 0.015, 0.55],
      [273, 739.99, 346, 0.68, -0.01, 0.5],
      [630, 554.37, 343, 0.87, -0.034, 0.64],
      [762, 830.61, 368, 0.86, 0.017, 0.48],
      [901, 1108.73, 470, 0.6, 0.008, 0.3],
    ],
    3000,
  ),
};
