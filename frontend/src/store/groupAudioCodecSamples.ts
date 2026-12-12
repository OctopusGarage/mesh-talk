// G.711 PCMU, one independently decodable 20 ms mono frame.
export const VOICE_RATE = 8000;
export const FRAME_SAMPLES = 160;

export const decodeMuLaw = Float32Array.from({ length: 256 }, (_, code) => {
  const bits = ~code;
  const magnitude = (((bits & 15) * 8 + 132) << ((bits >> 4) & 7)) - 132;
  return (bits & 128 ? -magnitude : magnitude) / 32768;
});
