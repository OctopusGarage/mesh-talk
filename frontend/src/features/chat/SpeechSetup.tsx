import { invoke } from "@tauri-apps/api/core";
import { useEffect, useEffectEvent, useState } from "react";
import { useTranslation } from "react-i18next";
import { ExternalLink } from "lucide-react";
import { speechLanguages, speechLocale } from "./attachments/voiceInput";

import type { Readiness } from "./useSpeechReadiness";

export function SpeechOptions({ report }: Pick<Readiness, "report">) {
  const { t, i18n } = useTranslation();
  const names = new Intl.DisplayNames([i18n?.language || "en"], {
    type: "language",
  });
  const ready = (code: string) => report?.languages[code] === "ready";
  function label(code: string) {
    const state = report?.languages[code];
    const badge =
      state === "!setup"
        ? t("voiceCapture.needsSetup")
        : state && state !== "ready"
          ? t("voiceCapture.notReady")
          : "";
    return [names.of(code), badge].filter(Boolean).join(" · ");
  }
  return (
    <>
      <option value="system">
        {t("voiceCapture.system")} · {label(speechLocale("system"))}
      </option>
      {[...speechLanguages]
        .sort((a, b) => Number(ready(b)) - Number(ready(a)))
        .map((code) => (
          <option key={code} value={code}>
            {label(code)}
          </option>
        ))}
    </>
  );
}

export function SpeechSetup({
  readiness,
  language,
  issue = "",
  onReady,
  settings = false,
  live = false,
}: {
  readiness: Readiness;
  language: string;
  issue?: string;
  onReady?: () => void;
  settings?: boolean;
  live?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const { report, refresh, checkFailed } = readiness;
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [away, setAway] = useState(false);
  const [checked, setChecked] = useState(false);
  const state = report?.languages[speechLocale(language)];
  const mic =
    issue === "voiceCapture.permission" ||
    (settings &&
      (report?.permission === "microphone" || report?.permission === "both"));
  const denied =
    (!checked && issue === "voiceCapture.speechPermission") ||
    report?.permission === "speech" ||
    report?.permission === "both";
  const message = mic
    ? "voiceCapture.micPath"
    : denied
      ? "voiceCapture.speechPermission"
      : state === "!setup"
        ? "voiceCapture.setup"
        : state === "!unsupported"
          ? "voiceCapture.unsupported"
          : state === "!busy"
            ? "voiceCapture.busy"
            : (!checked && issue) || "";
  const target = mic
    ? "microphone"
    : denied
      ? "speech"
      : message === "voiceCapture.setup" ||
          message === "voiceCapture.unsupported"
        ? "keyboard"
        : null;
  const checkedReport = useEffectEvent(
    (next: NonNullable<Readiness["report"]>) => {
      setChecked(true);
      if (
        mic
          ? next.permission !== "microphone" && next.permission !== "both"
          : next.languages[speechLocale(language)] === "ready" &&
            next.permission !== "speech" &&
            next.permission !== "both"
      )
        onReady?.();
    },
  );
  useEffect(() => {
    if (!away) return;
    const back = () => {
      setAway(false);
      setAttempt((n) => n + 1);
    };
    window.addEventListener("focus", back, { once: true });
    return () => window.removeEventListener("focus", back);
  }, [away]);
  useEffect(() => {
    if (!attempt) return;
    let current = true;
    void refresh().then((next) => {
      if (current && next) checkedReport(next);
    });
    return () => {
      current = false;
    };
  }, [attempt, refresh]);
  if (!message && !checkFailed) return null;
  const name = new Intl.DisplayNames([i18n?.language || "en"], {
    type: "language",
  }).of(speechLocale(language));
  return (
    <div
      data-speech-setup=""
      className="mb-2 flex flex-wrap items-center gap-x-3 gap-y-1 text-sm"
    >
      {message && (
        <span
          role={issue ? "alert" : "status"}
          className="basis-full text-muted-foreground"
        >
          {!mic && !denied && (
            <strong className="font-medium text-foreground">{name} · </strong>
          )}
          {t(message)}
        </span>
      )}
      {mic && denied && (
        <span className="basis-full text-muted-foreground">
          {t("voiceCapture.speechPermission")}
        </span>
      )}
      {checkFailed && (
        <span role="status" className="basis-full text-muted-foreground">
          {t("voiceCapture.checkFailed")}
        </span>
      )}
      {!live &&
        target &&
        (mic && denied ? ["microphone", "speech"] : [target]).map((pane) => (
          <button
            key={pane}
            type="button"
            className="inline-flex items-center gap-1 font-medium text-primary hover:underline"
            onClick={() => {
              setFailed(false);
              setAway(true);
              void invoke("open_speech_settings", { target: pane }).catch(
                () => {
                  setFailed(true);
                  setAway(false);
                },
              );
            }}
          >
            {t(
              pane === "microphone"
                ? "voiceCapture.openMic"
                : pane === "speech"
                  ? "voiceCapture.openSpeech"
                  : "voiceCapture.openKeyboard",
            )}
            <ExternalLink aria-hidden className="size-3.5" />
          </button>
        ))}
      {!live && (checkFailed || target || message === "voiceCapture.busy") && (
        <button
          type="button"
          className="text-primary hover:underline"
          onClick={() => {
            setFailed(false);
            setAway(false);
            setAttempt((n) => n + 1);
          }}
        >
          {t("voiceCapture.recheck")}
        </button>
      )}
      {failed && <span role="alert">{t("voiceCapture.openFailed")}</span>}
    </div>
  );
}
