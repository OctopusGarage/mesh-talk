import { mountGroupVoice } from "../call-dialog-harness";
import { useAuth } from "../../src/store/auth";
import { useSettings } from "../../src/store/settings";
import { useChat } from "../../src/store/chat";
import { devices, frequencies, group } from "./group-fanout-network";

export async function mount(index: number) {
  const self = devices[index],
    net = window.parent.fanoutFixture;
  useSettings.setState({ owner: self, callsEnabled: true });
  useAuth.setState({
    user: { id: self, display_name: self } as ReturnType<
      typeof useAuth.getState
    >["user"],
  });
  useChat.setState({ ready: true, myAccountId: self });
  // Give every microphone its own frequency and inspect the real decoded
  // output mix, downstream of decryption and Web Audio scheduling.
  let track: MediaStreamTrack | undefined;
  navigator.mediaDevices.getUserMedia = async () => {
    const c = new AudioContext();
    await c.resume();
    const tone = c.createOscillator(),
      gain = c.createGain(),
      mic = c.createMediaStreamDestination();
    tone.frequency.value = frequencies[index];
    gain.gain.value = 0.045;
    tone.connect(gain).connect(mic);
    tone.start();
    track = mic.stream.getAudioTracks()[0];
    window.addEventListener("pagehide", () => void c.close(), { once: true });
    return mic.stream;
  };
  window.captureEnded = () => track?.readyState === "ended";
  let analyser: AnalyserNode | undefined;
  const connect = AudioBufferSourceNode.prototype.connect;
  AudioBufferSourceNode.prototype.connect = function (
    this: AudioBufferSourceNode,
    ...args: unknown[]
  ) {
    if (!analyser) {
      analyser = this.context.createAnalyser();
      analyser.fftSize = 4096;
      analyser.smoothingTimeConstant = 0;
    }
    Reflect.apply(connect, this, [analyser]);
    return Reflect.apply(connect, this, args);
  } as typeof connect;
  window.playedTones = () => {
    const meter = analyser;
    if (!meter) return [];
    const bins = new Float32Array(meter.frequencyBinCount);
    meter.getFloatFrequencyData(bins);
    return frequencies.flatMap((frequency, i) => {
      const k = Math.round(
        (frequency * meter.fftSize) / meter.context.sampleRate,
      );
      return Math.max(...bins.slice(k - 1, k + 2)) > -56 ? [i] : [];
    });
  };
  const callbacks = new Map<number, (event: unknown) => void>();
  let serial = 0,
    mediaHandler = 0;
  Reflect.set(window, "__TAURI_INTERNALS__", {
    transformCallback(cb: (e: unknown) => void) {
      callbacks.set(++serial, cb);
      return serial;
    },
    async invoke(
      command: string,
      args: Parameters<typeof net.invoke>[2] & {
        target: string;
        payload: string;
        handler: number;
      },
    ) {
      if (command === "plugin:event|listen") {
        mediaHandler = args.handler;
        return mediaHandler;
      }
      if (command === "plugin:event|unlisten") return;
      if (command === "send_call_signal") {
        net.signal(self, args.target, args.payload);
        return;
      }
      return net.invoke(self, command, args);
    },
  });
  Reflect.set(window, "__TAURI_EVENT_PLUGIN_INTERNALS__", {
    unregisterListener: (_event: string, id: number) => callbacks.delete(id),
  });
  const harness = await mountGroupVoice(
    self,
    devices.filter((d) => d !== self),
    group,
  );
  net.endpoints.set(self, {
    signal: (from, data) => queueMicrotask(() => harness.signal(from, data)),
    media: (payload) =>
      queueMicrotask(() => callbacks.get(mediaHandler)?.({ payload })),
  });
}
