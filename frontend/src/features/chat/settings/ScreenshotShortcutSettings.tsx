import { useEffect, useState, type KeyboardEvent } from "react";
import { isMacOverlay } from "@/lib/platform";
import { speechLanguages } from "../attachments/voiceInput";
import { Camera, Mic, Languages, Globe, RotateCcw, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { useSettings } from "@/store/settings";
import {
  DEFAULT_SCREENSHOT_SHORTCUTS,
  draftBindingProblem,
  conflictsWithCapture,
  draftShortcut,
  DEFAULT_DRAFT_SHORTCUT,
  DEFAULT_SPEECH_SHORTCUT,
  speechShortcut,
  bindingFromKeyboard,
  formatShortcut,
  screenshotShortcutProblem,
  type ScreenshotShortcuts,
} from "@/lib/screenshotShortcuts";
import { SettingsRow } from "./primitives";
import type { SettingsController } from "./useSettingsController";
import { screenshotShortcutsApi } from "@/lib/api/screenshotShortcuts";
import { captureOwner } from "@/store/ownership";

type CaptureAction = "capture" | "capture_hidden" | "translate" | "speech";

/** Recording is a focused, cancellable edit; only host-acknowledged bindings are displayed. */
export function ScreenshotShortcutSettings({
  controller: c,
}: {
  controller: SettingsController;
}) {
  const { t, i18n } = useTranslation();
  const [recording, setRecording] = useState<CaptureAction | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [recordingReady, setRecordingReady] = useState(false);
  const registration = useSettings((s) => s.screenshotRegistration);
  const pending = useSettings((s) => s.screenshotRegistrationPending);
  const sync = useSettings((s) => s.syncScreenshotShortcuts);
  const value =
    c.settings?.screenshot_shortcuts ?? DEFAULT_SCREENSHOT_SHORTCUTS;

  useEffect(() => {
    if (!recording) return;
    let current = true;
    const lease = captureOwner();
    const owner = useSettings.getState().owner;
    const reconcileAbandonedPause = () => {
      const store = useSettings.getState();
      if (
        !current &&
        lease.current() &&
        store.owner === owner &&
        !store.screenshotRecording
      )
        void store.syncScreenshotShortcuts();
    };
    useSettings.setState({ screenshotRecording: true });
    // Release OS ownership first, so recording an existing global chord reaches the field.
    void (owner ? screenshotShortcutsApi.pause(owner) : Promise.resolve()).then(
      () => {
        if (current) setRecordingReady(true);
        else reconcileAbandonedPause();
      },
      () => {
        if (current) {
          setProblem("registrationFailed");
          setRecording(null);
        } else reconcileAbandonedPause();
      },
    );
    return () => {
      current = false;
      if (useSettings.getState().owner === owner)
        useSettings.setState({ screenshotRecording: false });
    };
  }, [recording]);

  const saved = c.settings?.draft_translation_shortcut;
  const translate = draftShortcut(saved, value);
  const voice = isMacOverlay()
    ? speechShortcut(c.settings?.speech_shortcut, value, translate)
    : null;
  const saveDraft = (key: string, speech = false) => {
    const problem =
      key &&
      (draftBindingProblem(key) ||
        ((conflictsWithCapture(key, value) ||
          key === (speech ? translate : voice)) &&
          "duplicate"));
    if (problem) {
      setProblem(problem);
      return;
    }
    setRecording(null);
    setProblem(null);
    void c.update(
      speech ? { speech_shortcut: key } : { draft_translation_shortcut: key },
      "shortcuts",
    );
  };
  const save = (candidate: ScreenshotShortcuts) => {
    const issue =
      screenshotShortcutProblem(candidate) ||
      (voice && conflictsWithCapture(voice, candidate) && "duplicate") ||
      (translate && conflictsWithCapture(translate, candidate) && "duplicate");
    if (issue) {
      setProblem(issue);
      return;
    }
    setProblem(null);
    setRecording(null);
    void c.update({ screenshot_shortcuts: candidate }, "shortcuts");
  };
  const record = (
    event: KeyboardEvent<HTMLButtonElement>,
    action: CaptureAction,
  ) => {
    if (recording !== action || event.key === "Tab") return;
    event.preventDefault();
    event.stopPropagation();
    if (event.key === "Escape") {
      setRecording(null);
      setProblem(null);
      return;
    }
    if (!recordingReady) return;
    if (
      event.nativeEvent.isComposing ||
      event.repeat ||
      /^(Control|Shift|Alt|Meta)/.test(event.code)
    )
      return;
    const binding = bindingFromKeyboard(event.nativeEvent);
    if (!binding) {
      setProblem("invalid");
      return;
    }
    if (action === "translate" || action === "speech")
      saveDraft(binding, action === "speech");
    else save({ ...value, [action]: binding });
  };

  return (
    <>
      {isMacOverlay() && (
        <SettingsRow
          id="setting-speech-language"
          icon={<Mic className="size-4" />}
          title={t("voiceCapture.input")}
          desc={t("voiceCapture.notice")}
          control={
            <select
              id="setting-speech-language"
              className="max-w-40 rounded-md border bg-background px-2 py-1 text-sm"
              disabled={c.saving || !c.settings}
              value={c.settings?.speech_language ?? ""}
              onChange={(e) =>
                void c.update({ speech_language: e.target.value }, "shortcuts")
              }
            >
              <option value="">{t("translation.off")}</option>
              <option value="system">{t("voiceCapture.system")}</option>
              {speechLanguages.map((code) => (
                <option key={code} value={code}>
                  {new Intl.DisplayNames([i18n.language], {
                    type: "language",
                  }).of(code)}
                </option>
              ))}
            </select>
          }
        />
      )}
      {(["capture", "capture_hidden", "translate", "speech"] as const).map(
        (action) => {
          const speech = action === "speech";
          if (speech && !isMacOverlay()) return null;
          const fallback = speech
            ? DEFAULT_SPEECH_SHORTCUT
            : DEFAULT_DRAFT_SHORTCUT;
          const draft = action === "translate";
          const key = speech ? voice : draft ? translate : value[action];
          const title = t(
            speech
              ? "voiceCapture.hold"
              : draft
                ? "translation.draftAction"
                : action === "capture"
                  ? "screenshot.now"
                  : "screenshot.hidden",
          );
          const id = speech
            ? "setting-speech-shortcut"
            : draft
              ? "setting-draft-translation"
              : action === "capture"
                ? "setting-screenshot-capture"
                : "setting-screenshot-hidden";
          const active = recording === action;
          return (
            <SettingsRow
              key={action}
              id={id}
              icon={
                speech ? (
                  <Mic className="size-4" />
                ) : draft ? (
                  <Languages className="size-4" />
                ) : (
                  <Camera className="h-4 w-4" />
                )
              }
              title={title}
              desc={t(
                active
                  ? "screenshot.shortcuts.recordingHint"
                  : speech
                    ? "voiceCapture.holdHint"
                    : draft
                      ? "translation.draftHint"
                      : "screenshot.shortcuts.bindingHint",
              )}
              control={
                <div className="flex max-w-full items-center gap-1">
                  <Button
                    id={id}
                    aria-describedby={`${id}-help`}
                    variant="outline"
                    size="sm"
                    disabled={c.saving || !c.settings}
                    data-shortcut-recording={active ? "" : undefined}
                    aria-pressed={active}
                    className="min-w-32 border-input text-[12px] tabular-nums"
                    aria-busy={active && !recordingReady}
                    onClick={() => {
                      setRecordingReady(false);
                      setRecording(active ? null : action);
                      setProblem(null);
                    }}
                    onKeyDown={(event) => record(event, action)}
                    onBlur={() => {
                      setRecording(null);
                      setProblem(null);
                    }}
                  >
                    {active
                      ? t(
                          recordingReady
                            ? "screenshot.shortcuts.recording"
                            : "screenshot.shortcuts.checking",
                        )
                      : formatShortcut(key) ||
                        t("screenshot.shortcuts.unassigned")}
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    className="h-8 w-8 shrink-0 text-muted-foreground"
                    data-testid={
                      speech
                        ? "clear-speech-shortcut"
                        : draft
                          ? "clear-draft-translation"
                          : `clear-screenshot-${action === "capture" ? "capture" : "hidden"}`
                    }
                    disabled={c.saving || !key || !c.settings}
                    title={t("screenshot.shortcuts.clear")}
                    aria-label={t("screenshot.shortcuts.clearAction", {
                      action: title,
                    })}
                    onClick={() =>
                      draft || speech
                        ? saveDraft("", speech)
                        : save({ ...value, [action]: null })
                    }
                  >
                    <X className="h-3.5 w-3.5" />
                  </Button>
                  {(draft || speech) && key !== fallback && (
                    <Button
                      variant="ghost"
                      size="icon"
                      className="size-8"
                      disabled={c.saving || !c.settings}
                      aria-label={t("screenshot.shortcuts.restore")}
                      onClick={() => saveDraft(fallback, speech)}
                    >
                      <RotateCcw className="size-3.5" />
                    </Button>
                  )}
                </div>
              }
            />
          );
        },
      )}
      {problem && (
        <p role="alert" className="py-2 text-[12px] text-destructive">
          {t(`screenshot.shortcuts.${problem}`)}
        </p>
      )}
      <SettingsRow
        id="setting-screenshot-global"
        icon={<Globe className="h-4 w-4" />}
        title={t("screenshot.shortcuts.globalTitle")}
        desc={t("screenshot.shortcuts.globalDescription")}
        control={
          <Switch
            id="setting-screenshot-global"
            checked={value.global}
            disabled={
              c.saving ||
              !c.settings ||
              (!value.capture && !value.capture_hidden)
            }
            onCheckedChange={(global) => save({ ...value, global })}
          />
        }
      />
      <div className="flex flex-wrap items-center justify-between gap-2 py-2">
        <p aria-live="polite" className="text-[12px] text-muted-foreground">
          {t(
            value.global
              ? pending
                ? "screenshot.shortcuts.checking"
                : registration.global_active
                  ? "screenshot.shortcuts.globalActive"
                  : "screenshot.shortcuts.globalInactive"
              : "screenshot.shortcuts.appOnly",
          )}
        </p>
        <Button
          variant="ghost"
          size="sm"
          className="gap-1.5 text-[12px]"
          data-testid="reset-screenshot-shortcuts"
          disabled={c.saving || !c.settings}
          onClick={() =>
            save({ ...DEFAULT_SCREENSHOT_SHORTCUTS, global: value.global })
          }
        >
          <RotateCcw className="h-3.5 w-3.5" />
          {t("screenshot.shortcuts.restore")}
        </Button>
      </div>
      {registration.error && value.global && (
        <div role="alert" className="space-y-1 pb-2 text-[12px]">
          <p className="text-destructive">
            {t("screenshot.shortcuts.registrationFailed")}
          </p>
          <p className="max-h-20 overflow-auto break-words text-muted-foreground">
            {registration.error}
          </p>
          <Button
            variant="outline"
            size="sm"
            disabled={pending}
            onClick={() => void sync()}
          >
            {t("common.retry")}
          </Button>
        </div>
      )}
    </>
  );
}
