// Standard G.711 PCMU wire payload, matching the playback format.
const VOICE_RATE = 8000;
const FRAME_SAMPLES = 160;

function encodeMuLaw(sample) {
  const pcm = Math.round(Math.max(-1, Math.min(1, sample)) * 32768);
  const biased = Math.min(32635, Math.abs(pcm)) + 132;
  const exponent = Math.floor(Math.log2(biased)) - 7;
  const mantissa = (biased >> (exponent + 3)) & 15;
  return ~((pcm < 0 ? 128 : 0) | (exponent << 4) | mantissa) & 255;
}

class VoiceCapture extends AudioWorkletProcessor {
  constructor() {
    super();
    // The worklet is copied as a URL asset, outside Vite's Safari target transform.
    this.phase = 0;
    this.sum = 0;
    this.frame = new Uint8Array(FRAME_SAMPLES);
    this.position = 0;
    this.credits = 2;
    this.raw = false;
    this.pcm = null;
    this.closed = false;
    this.port.onmessage = ({ data }) => {
      if (data === "raw") this.raw = sampleRate === 48000;
      if (data === "pcmu") this.raw = false;
      if (data === "close") this.closed = true;
      if (data === "consumed") this.credits = Math.min(2, this.credits + 1);
    };
  }

  process(inputs) {
    if (this.closed) return false;
    const channel = inputs[0]?.[0];
    if (!channel) return true;
    // Integrate native-rate samples over each 1/8000 s window, carrying the
    // fractional boundary across render quanta (including 44.1 kHz devices).
    for (const sample of channel) {
      // Only switch at a frame boundary. Keep PCMU for a retiring generation.
      if (this.position === 0 && this.phase === 0)
        this.pcm = this.raw ? new Float32Array(960) : null;
      if (this.pcm)
        this.pcm[this.position * 6 + this.phase / VOICE_RATE] = sample;
      const weight = Math.min(VOICE_RATE, sampleRate - this.phase);
      this.sum += sample * weight;
      this.phase += weight;
      if (this.phase === sampleRate) {
        this.frame[this.position++] = encodeMuLaw(this.sum / sampleRate);
        this.phase = VOICE_RATE - weight;
        this.sum = sample * this.phase;
        if (this.position === FRAME_SAMPLES) {
          if (this.credits > 0) {
            this.credits--;
            if (this.pcm)
              this.port.postMessage({ frame: this.frame, pcm: this.pcm }, [
                this.frame.buffer,
                this.pcm.buffer,
              ]);
            else this.port.postMessage(this.frame, [this.frame.buffer]);
            this.frame = new Uint8Array(FRAME_SAMPLES);
          }
          this.position = 0;
        }
      }
    }
    return true;
  }
}

registerProcessor("group-voice-capture", VoiceCapture);
