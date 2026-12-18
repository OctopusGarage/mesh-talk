import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import type { LayoutEdit } from "./ChatLayoutSettings";
import i18n, {
  prepareAccountLanguage,
  setLanguage,
  type Language,
} from "@/lib/i18n";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { settings as settingsApi } from "@/lib/api";
import { errorMessage, isVerificationCanceled } from "@/lib/error";
import { privacyFromSettings } from "@/lib/privacySettings";
import { asRingtoneId } from "@/lib/ringtones";
import type { AppSettings } from "@/lib/types";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { useSettings } from "@/store/settings";
import { createSettingsDialogSession } from "../settingsDialogSession";
import type { SettingsCategory } from "./model";
import { DEFAULT_SCREENSHOT_SHORTCUTS } from "@/lib/screenshotShortcuts";
import { captureRuntimeOwner } from "@/store/ownership";
import { readChatLayout } from "@/lib/chatLayout";
import { readWithDeadline } from "@/lib/readDeadline";

export function useLanguageChoice(identity: string | null, open: boolean) {
  const languageRequest = useRef(0);
  const [loadingLanguage, loadLanguage] = useState<Language>();
  const [failedLanguage, failLanguage] = useState<Language>();
  useLayoutEffect(
    () => () => {
      languageRequest.current++;
    },
    [identity, open],
  );
  useLayoutEffect(() => {
    loadLanguage(undefined);
    failLanguage(undefined);
  }, [identity, open]);
  async function chooseLanguage(next: Language) {
    const request = ++languageRequest.current;
    loadLanguage(next);
    failLanguage(undefined);
    try {
      const ready = await prepareAccountLanguage(next);
      if (request !== languageRequest.current) return;
      if (ready) setLanguage(next);
      else failLanguage(next);
    } catch {
      if (request === languageRequest.current) failLanguage(next);
    } finally {
      if (request === languageRequest.current) loadLanguage(undefined);
    }
  }
  return { loadingLanguage, failedLanguage, chooseLanguage };
}
interface SettingError {
  kind: "load" | "save" | "refresh";
  detail: string;
}
class LayoutSaveError extends Error {
  constructor(
    readonly field: string,
    readonly choice: string,
    detail: string,
  ) {
    super(detail);
  }
}
class SavedRefreshError extends Error {}
class AutostartRefreshError extends Error {}

/** All pages share one acknowledged snapshot and the existing ordered save seam. */
export function useSettingsController(open: boolean) {
  const owner = useAuth((s) => s.user?.id ?? null);
  const runtimePhase = useChat((s) => {
    if (!open) return "closed";
    if (s.ready) return "ready";
    return s.bootFailed ? "failed" : "starting";
  });
  const generation = useAuth((s) => s.generation);
  const run = useChat((s) => s.runEpoch);
  const identity = useChat((s) => s.identityEpoch);
  const ownerKey =
    owner === null ? null : JSON.stringify([owner, generation, run, identity]);
  const languageChoice = useLanguageChoice(ownerKey, open);
  const [values, setValues] = useState<AppSettings | null>(null);
  const [loadedOwner, setLoadedOwner] = useState<string | null>(null);
  const confirmedLayout = useState<LayoutEdit>();
  const latestLayout = useRef<LayoutEdit>(undefined);
  const clearLayout = confirmedLayout[1];
  const layoutEdits = useState<LayoutEdit[]>([]);
  const resetLayoutEdits = layoutEdits[1];
  useLayoutEffect(() => {
    latestLayout.current = undefined;
    clearLayout(undefined);
    resetLayoutEdits([]);
  }, [ownerKey, open, resetLayoutEdits, clearLayout]);
  const [savingCategory, setSavingCategory] = useState<SettingsCategory>();
  const [saving, setSaving] = useState(false);
  const [savedCategory, setSavedCategory] = useState<SettingsCategory | null>(
    null,
  );
  const [loadError, setLoadError] = useState<SettingError | null>(null);
  const [errors, setErrors] = useState<
    Partial<Record<SettingsCategory, SettingError>>
  >({});
  const [autostartError, setAutostartError] = useState<string>();
  const [autostart, setAutostart] = useState<{ on: boolean; loaded: boolean }>({
    on: false,
    loaded: false,
  });
  const session = useRef<ReturnType<typeof createSettingsDialogSession> | null>(
    null,
  );
  if (!session.current)
    session.current = createSettingsDialogSession(setSaving);
  useLayoutEffect(() => {
    session.current!.setOwner(ownerKey);
  }, [ownerKey]);

  const install = useCallback((settings: AppSettings) => {
    const next = {
      ...settings,
      post_office_send_enabled: settings.post_office_send_enabled ?? true,
      post_office_receive_enabled: settings.post_office_receive_enabled ?? true,
      physical_lan_only: settings.physical_lan_only ?? false,
      bridge_discovery_enabled: settings.bridge_discovery_enabled ?? false,
      origin_sharing_enabled: settings.origin_sharing_enabled ?? false,
      bridge_hub_id: settings.bridge_hub_id ?? "",
    };
    setValues(next);
    const store = useSettings.getState();
    store.installLocal(next);
    store.setChatLayout(readChatLayout(next));
    store.setScreenshotShortcuts(
      next.screenshot_shortcuts ?? { ...DEFAULT_SCREENSHOT_SHORTCUTS },
    );
    store.setPrivacy(privacyFromSettings(next));
    store.setCallsEnabled(
      next.calls_enabled,
      next.voice_relay ?? "off",
      next.assistance,
    );
    store.setNotificationsEnabled(next.notifications);
    store.setRingtone(asRingtoneId(next.ringtone));
  }, []);

  const reload = useCallback(() => {
    const lease = captureRuntimeOwner();
    const request = session.current!.beginLoad();
    setValues(null);
    setLoadedOwner(null);
    setLoadError(null);
    setErrors({});
    setSavedCategory(null);
    setAutostartError(undefined);
    setAutostart({ on: false, loaded: false });
    void session.current!.load(
      request,
      () => settingsApi.get(),
      (settings) => {
        if (!lease.current()) return;
        install(settings);
        setLoadedOwner(ownerKey);
      },
      (error) => setLoadError({ kind: "load", detail: errorMessage(error) }),
    );
    void session.current!.load(
      request,
      () => settingsApi.autostartEnabled(),
      (on) => {
        setAutostart({ on, loaded: true });
      },
      (error) => setAutostartError(errorMessage(error)),
    );
  }, [ownerKey, install]);

  useEffect(() => {
    if (open && runtimePhase !== "starting") reload();
    const current = session.current!;
    return () => current.invalidateView();
  }, [open, reload, runtimePhase]);

  const settings =
    open && runtimePhase !== "starting" && loadedOwner === ownerKey
      ? values
      : null;
  const clearError = (category: SettingsCategory) =>
    setErrors((previous) => ({ ...previous, [category]: undefined }));

  const save = async <T>(
    category: SettingsCategory,
    write: () => Promise<T>,
    apply: (value: T) => void,
  ) => {
    if (!settings) return false;
    clearError(category);
    setSavingCategory(category);
    setSavedCategory(null);
    let accepted = false;
    await session.current!.save(
      write,
      (value) => {
        apply(value);
        accepted = true;
        setSavedCategory(category);
      },
      (error) => {
        if (isVerificationCanceled(error)) return;
        if (error instanceof AutostartRefreshError) {
          setAutostartError(errorMessage(error));
          setAutostart((previous) => ({ ...previous, loaded: false }));
          return;
        }
        const failed: SettingError = {
          kind: error instanceof SavedRefreshError ? "refresh" : "save",
          get detail() {
            return error instanceof LayoutSaveError
              ? [
                  i18n.t(`settings.chatLayout.${error.field}`),
                  i18n.t(`settings.chatLayout.${error.choice}`),
                  error.message,
                ].join(" · ")
              : errorMessage(error);
          },
        };
        setErrors((previous) => ({ ...previous, [category]: failed }));
        if (failed.kind === "refresh") {
          setValues(null);
          setLoadError(failed);
        }
      },
    );
    return accepted;
  };

  const update = (patch: Partial<AppSettings>, category: SettingsCategory) => {
    const lease = captureRuntimeOwner();
    return save(
      category,
      async () => {
        try {
          await settingsApi.update(patch);
        } catch (error) {
          const store = useSettings.getState();
          // The OS may also reject rollback. Re-observe its effective registration
          // without publishing the rejected candidate as the saved preference.
          if (
            patch.screenshot_shortcuts &&
            lease.current() &&
            store.owner === lease.owner
          )
            void store.syncScreenshotShortcuts();
          const value =
            patch.chat_message_side ??
            patch.chat_message_spacing ??
            patch.chat_text_size;
          if (value) {
            const field = patch.chat_message_side
              ? "side"
              : patch.chat_message_spacing
                ? "spacing"
                : "size";
            throw new LayoutSaveError(field, value, errorMessage(error));
          }
          throw error;
        }
        // A successful host write already replaced the OS bindings. Publish that exact
        // acknowledged patch even if the unrelated full-document readback later fails.
        const store = useSettings.getState();
        if (
          patch.screenshot_shortcuts &&
          lease.current() &&
          store.owner === lease.owner
        ) {
          store.setScreenshotShortcuts(patch.screenshot_shortcuts);
          void store.syncScreenshotShortcuts();
        }
        if (
          (patch.chat_message_side ||
            patch.chat_message_spacing ||
            patch.chat_text_size) &&
          lease.current() &&
          store.owner === lease.owner
        ) {
          store.setChatLayout(
            readChatLayout({ ...store.chatLayout, ...patch }),
          );
        }
        if (
          (patch.assistance || patch.voice_relay) &&
          lease.current() &&
          store.owner === lease.owner
        ) {
          store.setCallsEnabled(
            store.callsEnabled,
            patch.voice_relay ?? store.voiceRelay,
            patch.assistance ?? store.assistance,
          );
        }
        // The dialog may close while a save is pending. Keep the active chat's
        // presentation policy in step with acknowledged writes in that case too.
        const localEdit =
          patch.optional_features !== undefined ||
          patch.speech_auto_transcribe !== undefined ||
          patch.speech_language !== undefined ||
          patch.speech_shortcut !== undefined ||
          patch.draft_translation_shortcut !== undefined ||
          patch.retention_days !== undefined ||
          patch.retention_seconds !== undefined ||
          patch.message_sound !== undefined ||
          patch.message_tone !== undefined;
        const publish = (value: AppSettings) => {
          if (localEdit && lease.current() && store.owner === lease.owner)
            store.installLocal(value);
        };
        if (settings) publish({ ...settings, ...patch });
        // The host owns the durable cutoff when extending a window.
        try {
          const current = await readWithDeadline(() => settingsApi.get());
          publish(current);
          return current;
        } catch (error) {
          throw new SavedRefreshError(errorMessage(error));
        }
      },
      install,
    );
  };

  const setAutostartEnabled = (on: boolean) => {
    if (!autostart.loaded) return Promise.resolve(false);
    return save(
      "general",
      async () => {
        await settingsApi.setAutostart(on);
        try {
          const effective = await readWithDeadline(() =>
            settingsApi.autostartEnabled(),
          );
          if (effective !== on)
            throw new Error(
              i18n.t("settings.launchAtLogin") +
                " · " +
                i18n.t(effective ? "translation.on" : "translation.off"),
            );
          return effective;
        } catch (error) {
          throw new AutostartRefreshError(errorMessage(error));
        }
      },
      (enabled) => setAutostart({ on: enabled, loaded: true }),
    );
  };

  const chooseDownloadDir = async () => {
    if (!settings) return;
    const request = session.current!.request();
    try {
      const directory = await openDialog({
        directory: true,
        defaultPath: settings.download_dir || undefined,
      });
      if (session.current!.isCurrent(request) && typeof directory === "string")
        await update({ download_dir: directory }, "files");
    } catch (error) {
      if (session.current!.isCurrent(request))
        setErrors((previous) => ({
          ...previous,
          files: { kind: "save", detail: errorMessage(error) },
        }));
    }
  };

  return {
    owner,
    languageChoice,
    layoutEdits,
    confirmedLayout,
    latestLayout,
    identity: ownerKey,
    settings,
    saving,
    savingCategory,
    savedCategory,
    loadError,
    errors,
    autostart,
    autostartError,
    reload,
    clearError,
    update,
    setAutostartEnabled,
    chooseDownloadDir,
    runSettingAction: save,
  };
}

export type SettingsController = ReturnType<typeof useSettingsController>;
