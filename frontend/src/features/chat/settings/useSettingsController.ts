import { create } from "zustand";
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

// Settings can close or reopen in another surface during catalog preparation.
// The latest explicit request belongs to the runtime, not the dialog instance.
const languageChoiceState = create<{
  identity: string | null;
  request?: symbol;
  loadingLanguage?: Language;
  failedLanguage?: Language;
}>(() => ({ identity: null }));
export function useLanguageChoice(identity: string | null) {
  const choice = languageChoiceState((s) =>
    s.identity === identity ? s : undefined,
  );
  async function chooseLanguage(next: Language) {
    const lease = captureRuntimeOwner();
    const request = Symbol();
    const current = () =>
      languageChoiceState.getState().request === request &&
      (identity === null || lease.current());
    languageChoiceState.setState({
      identity,
      request,
      loadingLanguage: next,
      failedLanguage: undefined,
    });
    let ready = false;
    try {
      ready = await prepareAccountLanguage(next);
      if (current() && ready) setLanguage(next);
    } catch {
      ready = false;
    } finally {
      if (languageChoiceState.getState().request === request)
        languageChoiceState.setState({
          loadingLanguage: undefined,
          failedLanguage: current() && !ready ? next : undefined,
          request: undefined,
        });
    }
  }
  return {
    cancelLanguage: () => {
      if (
        choice?.request &&
        languageChoiceState.getState().request === choice.request
      )
        languageChoiceState.setState({
          request: undefined,
          loadingLanguage: undefined,
        });
    },
    loadingLanguage: choice?.loadingLanguage,
    failedLanguage: choice?.failedLanguage,
    chooseLanguage,
  };
}
interface SettingError {
  savedPreset?: AppSettings["privacy_level"];
  kind: "load" | "save" | "refresh";
  detail: string;
}
const DEFAULT_REMOTE_ACCESS_WEEKDAYS = [
  false,
  true,
  true,
  true,
  true,
  true,
  false,
] as [boolean, boolean, boolean, boolean, boolean, boolean, boolean];

function normalizeRemoteAccessWeekdays(value: unknown) {
  if (!Array.isArray(value))
    return [...DEFAULT_REMOTE_ACCESS_WEEKDAYS] as [
      boolean,
      boolean,
      boolean,
      boolean,
      boolean,
      boolean,
      boolean,
    ];
  return Array.from({ length: 7 }, (_, day) =>
    day < value.length
      ? Boolean(value[day])
      : DEFAULT_REMOTE_ACCESS_WEEKDAYS[day],
  ) as [boolean, boolean, boolean, boolean, boolean, boolean, boolean];
}

class LayoutSaveError extends Error {
  constructor(
    readonly field: string,
    readonly edit: symbol,
    readonly choice: string,
    detail: string,
  ) {
    super(detail);
  }
}
class SavedRefreshError extends Error {
  constructor(
    message: string,
    readonly savedPreset?: AppSettings["privacy_level"],
  ) {
    super(message);
  }
}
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
  const languageChoice = useLanguageChoice(ownerKey);
  const [values, setValues] = useState<AppSettings | null>(null);
  const [loadedOwner, setLoadedOwner] = useState<string | null>(null);
  const confirmedLayout = useState<Record<string, LayoutEdit>>({});
  const latestLayout = useRef<Record<string, LayoutEdit>>({});
  const clearLayout = confirmedLayout[1];
  const layoutEdits = useState<LayoutEdit[]>([]);
  const resetLayoutEdits = layoutEdits[1];
  useLayoutEffect(() => {
    latestLayout.current = {};
    clearLayout({});
    resetLayoutEdits([]);
  }, [ownerKey, open, resetLayoutEdits, clearLayout]);
  const [savingCategory, setSavingCategory] = useState<SettingsCategory>();
  const [saving, setSaving] = useState(false);
  const [savedCategory, setSavedCategory] = useState<SettingsCategory | null>(
    null,
  );
  const [loadError, setLoadError] = useState<SettingError | null>(null);
  const layoutRequests = useRef(new Map<string, symbol>());
  const [layoutErrors, setLayoutErrors] = useState<
    Record<string, SettingError | undefined>
  >({});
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
    const remoteAccessSchedule = settings.remote_access_schedule ?? {
      enabled: false,
      workday_start_minutes: 9 * 60,
      workday_end_minutes: 18 * 60,
      active_weekdays: DEFAULT_REMOTE_ACCESS_WEEKDAYS,
    };
    const next = {
      ...settings,
      keep_awake_remote_access: settings.keep_awake_remote_access ?? true,
      remote_access_wake_enabled: settings.remote_access_wake_enabled ?? false,
      remote_access_wake_lead_minutes: Math.max(
        0,
        Math.min(180, settings.remote_access_wake_lead_minutes ?? 5),
      ),
      remote_access_schedule: {
        enabled: remoteAccessSchedule.enabled ?? false,
        workday_start_minutes:
          remoteAccessSchedule.workday_start_minutes ?? 9 * 60,
        workday_end_minutes:
          remoteAccessSchedule.workday_end_minutes ?? 18 * 60,
        active_weekdays: normalizeRemoteAccessWeekdays(
          remoteAccessSchedule.active_weekdays,
        ),
      },
      post_office_send_enabled: settings.post_office_send_enabled ?? true,
      post_office_receive_enabled: settings.post_office_receive_enabled ?? true,
      physical_lan_only: settings.physical_lan_only ?? false,
      discover_peers: settings.discover_peers ?? true,
      announce_device: settings.announce_device ?? true,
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
    layoutRequests.current.clear();
    setLayoutErrors({});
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
          ...(error instanceof SavedRefreshError && error.savedPreset
            ? { savedPreset: error.savedPreset }
            : {}),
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
        if (error instanceof LayoutSaveError) {
          if (layoutRequests.current.get(error.field) === error.edit)
            setLayoutErrors((previous) => ({
              ...previous,
              [error.field]: failed,
            }));
          return;
        }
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
    const view = session.current!.request();
    const field = patch.chat_message_side
      ? "side"
      : patch.chat_message_spacing
        ? "spacing"
        : patch.chat_text_size
          ? "size"
          : undefined;
    const value =
      patch.chat_message_side ??
      patch.chat_message_spacing ??
      patch.chat_text_size;
    const edit = Symbol();
    if (field) {
      layoutRequests.current.set(field, edit);
      setLayoutErrors((previous) => ({ ...previous, [field]: undefined }));
    }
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
          if (field && value)
            throw new LayoutSaveError(field, edit, value, errorMessage(error));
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
          const layout = readChatLayout({ ...store.chatLayout, ...patch });
          store.setChatLayout(layout);
          if (session.current!.isCurrent(view)) {
            setValues((previous) =>
              previous ? { ...previous, ...layout } : previous,
            );
            // The writer already accepted this exact edit. A subsequent read
            // reconciles other fields without extending this save indicator.
            const accepted = Object.values(latestLayout.current).find(
              (item) => item.patch === patch,
            );
            if (accepted) {
              resetLayoutEdits((items) =>
                items.filter((item) => item !== accepted),
              );
              confirmedLayout[1]((saved) => ({
                ...saved,
                [accepted.field]: accepted,
              }));
            }
          }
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
          patch.sound_profile !== undefined ||
          patch.send_sound !== undefined ||
          patch.save_sound !== undefined ||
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
          throw new SavedRefreshError(errorMessage(error), patch.privacy_level);
        }
      },
      install,
    );
  };

  const setAutostartEnabled = (
    on: boolean,
    category: "general" | "permissions" = "general",
  ) => {
    if (!autostart.loaded) return Promise.resolve(false);
    return save(
      category,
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

  const pickerOpen = useRef(false);
  const [choosingFolder, setChoosingFolder] = useState(false);
  const chooseDownloadDir = async () => {
    if (!settings || pickerOpen.current || saving) return;
    pickerOpen.current = true;
    setChoosingFolder(true);
    const request = session.current!.request();
    try {
      setSavedCategory(null);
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
    } finally {
      pickerOpen.current = false;
      setChoosingFolder(false);
    }
  };

  return {
    owner,
    languageChoice,
    layoutErrors,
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
    choosingFolder,
    chooseDownloadDir,
    runSettingAction: save,
  };
}

export type SettingsController = ReturnType<typeof useSettingsController>;
