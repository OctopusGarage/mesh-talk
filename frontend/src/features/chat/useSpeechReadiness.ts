import { invoke } from "@tauri-apps/api/core";
import { useCallback, useEffect, useRef, useState } from "react";
import { speechLanguages, speechLocale } from "./attachments/voiceInput";

type Report = {
  permission: "" | "speech" | "microphone" | "both";
  languages: Record<string, string>;
};

export function useSpeechReadiness(enabled: boolean, language: string) {
  const [report, setReport] = useState<Report>();
  const [checkFailed, setCheckFailed] = useState(false);
  const generation = useRef<symbol | null>(null);
  const refresh = useCallback(async () => {
    const id = Symbol();
    generation.current = id;
    const locales = [...new Set([...speechLanguages, speechLocale("system")])];
    try {
      const next = await invoke<Report>("speech_readiness", { locales });
      if (id === generation.current && next?.languages) {
        setCheckFailed(false);
        setReport(next);
        return next;
      }
    } catch {
      // Probing must never prevent a real recording or recognition attempt.
      if (id === generation.current) setCheckFailed(true);
    }
  }, []);
  useEffect(() => {
    if (!enabled) return;
    void refresh();
    return () => {
      generation.current = null;
    };
  }, [enabled, language, refresh]);
  return { report, refresh, checkFailed };
}

export type Readiness = ReturnType<typeof useSpeechReadiness>;
