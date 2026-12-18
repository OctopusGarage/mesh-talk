import { invoke } from "@tauri-apps/api/core";

export type SpeechScope = { owner: string; account: string };
export const speechLanguages = [
  "zh-CN",
  "en-US",
  "zh-HK",
  "zh-TW",
  "ja-JP",
  "ko-KR",
  "de-DE",
  "es-ES",
  "fr-FR",
  "pt-BR",
];
export function speechLocale(language: string) {
  if (language !== "system") return language;
  // Preserve regional identity (including variants outside the short menu).
  // Apple uses language-region identifiers for the Chinese script variants.
  const locale = new Intl.Locale(navigator.language);
  if (locale.language === "zh" && locale.region && locale.script) {
    const regional = new Intl.Locale("zh-" + locale.region);
    // Collapse only a redundant script. The native bridge rejects inexact matches.
    if (
      regional.maximize().script === locale.script &&
      locale.baseName === "zh-" + locale.script + "-" + locale.region
    )
      return regional.baseName;
  }
  return locale.baseName;
}

// Average each source interval into mono 16kHz. Preserve the fractional phase
// across callbacks, including on Macs using a 44.1kHz input device.
export function sampler(rate: number) {
  let phase = 0,
    sum = 0,
    count = 0;
  return (input: Float32Array) => {
    const pcm: number[] = [];
    for (const value of input) {
      sum += value;
      count++;
      phase += 16000;
      if (phase >= rate) {
        pcm.push(Math.round(Math.max(-1, Math.min(1, sum / count)) * 32767));
        phase -= rate;
        sum = 0;
        count = 0;
      }
    }
    return pcm;
  };
}

export async function prepareSpeech(
  scope: SpeechScope,
  language: string,
  signal: AbortSignal,
  partial: (value: string) => void,
) {
  const id = crypto.randomUUID();
  const call = (action: string, pcm: number[] = []) =>
    invoke<string>("voice_input", { ...scope, id, action, pcm });
  let context: AudioContext | undefined;
  let processor: ScriptProcessorNode | undefined;
  let closed = false,
    failed = false,
    backlog = 0;
  let tail = Promise.resolve();
  function disconnect() {
    if (processor) {
      processor.onaudioprocess = null;
      processor.disconnect();
      processor = undefined;
    }
    void context?.close().catch(() => {});
    context = undefined;
  }
  function cancel() {
    if (closed) return;
    closed = true;
    disconnect();
    signal.removeEventListener("abort", cancel);
    void call("cancel").catch(() => {});
  }
  const status = await call("start:" + speechLocale(language));
  if (status) throw Error(status);
  if (signal.aborted) {
    cancel();
    throw Error("!failed");
  }
  signal.addEventListener("abort", cancel, { once: true });
  async function append(pcm: number[]) {
    if (closed) return;
    const text = await call("append", pcm);
    if (text.startsWith("!")) throw Error(text);
    if (text && !closed) partial(text);
  }
  return {
    // A retry uses the bounded local take. Do not request a second microphone.
    async replay(file: File) {
      const decoder = new OfflineAudioContext(1, 1, 16000);
      const audio = await decoder.decodeAudioData(await file.arrayBuffer());
      if (audio.duration > 61 || closed) throw Error("!failed");
      const data = audio.getChannelData(0);
      const sample = sampler(audio.sampleRate);
      for (let index = 0; index < data.length; index += 4096) {
        if (closed) throw Error("!failed");
        await append(sample(data.subarray(index, index + 4096)));
      }
    },
    listen(stream: MediaStream) {
      try {
        context = new AudioContext();
        const sample = sampler(context.sampleRate);
        // Use the same WebKit microphone stream as MediaRecorder. The output
        // buffer stays silent. Keep at most four callbacks queued across IPC.
        processor = context.createScriptProcessor(4096, 1, 1);
        processor.onaudioprocess = (event) => {
          if (closed) return;
          if (backlog >= 4) {
            failed = true;
            cancel();
            return;
          }
          const pcm = sample(event.inputBuffer.getChannelData(0));
          backlog++;
          tail = tail
            .then(() => append(pcm))
            .catch(() => {
              failed = true;
              cancel();
            })
            .finally(() => {
              backlog--;
            });
        };
        context.createMediaStreamSource(stream).connect(processor);
        processor.connect(context.destination);
        void context.resume().catch(() => {
          failed = true;
          cancel();
        });
      } catch {
        failed = true;
        cancel();
      }
    },
    cancel,
    disconnect,
    async finish() {
      disconnect();
      await tail;
      if (failed || closed) throw Error("!failed");
      try {
        const value = await call("finish");
        if (closed || !value.trim() || value.startsWith("!"))
          throw Error("!failed");
        return value.trim();
      } finally {
        cancel();
      }
    },
  };
}
