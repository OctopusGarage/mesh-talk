import { scheduleRefreshDeadline } from "@/lib/recoveryRefresh";
import { disabledFeatures, readFeatures } from "@/lib/types";
import {
  DEFAULT_CHAT_LAYOUT,
  readChatLayout,
  type ChatLayout,
  type NavigationMode,
  workspaceTools,
} from "@/lib/chatLayout";
import type { AppSettings, NetworkAssistance, VoiceRelay } from "@/lib/types";
import { create } from "zustand";
import { settings as settingsApi } from "@/lib/api";
import {
  DEFAULT_RINGTONE,
  asRingtoneId,
  type RingtoneId,
} from "@/lib/ringtones";
import {
  balancedPrivacy,
  privacyFromSettings,
  type PrivacySettings,
} from "@/lib/privacySettings";
import { captureRuntimeOwner } from "./ownership";
import {
  DEFAULT_SCREENSHOT_SHORTCUTS,
  type ScreenshotShortcuts,
} from "@/lib/screenshotShortcuts";
import {
  screenshotShortcutsApi,
  type ScreenshotRegistration,
} from "@/lib/api/screenshotShortcuts";
import { errorMessage } from "@/lib/error";
import { readWithDeadline } from "@/lib/readDeadline";

const emptyRegistration = (): ScreenshotRegistration => ({
  global_active: false,
  generation: null,
  registration_id: 0,
  error: null,
});
let registrationRequest = 0;
let layoutRevision = 0;
let personalRevision = 0;
let navigationRevision = 0;
let loadedRuntime: (() => boolean) | undefined;
let navigationErrorCurrent: (() => boolean) | undefined;
let pendingNavigation:
  { current: () => boolean; cancel: () => void } | undefined;
const navigationDefaults = {
  navigationMode: "auto" as NavigationMode,
  compactSplitNavigation: true,
  workspaceOrder: [...workspaceTools],
  conversationListCollapsed: false,
  navigationSaving: false,
  navigationDelayed: false,
  navigationChecking: false,
  navigationError: "",
};
function readNavigation(s: Partial<AppSettings>) {
  return {
    workspaceOrder: s.workspace_order ?? [...workspaceTools],
    conversationListCollapsed: s.conversation_list_collapsed ?? false,
    navigationMode: s.workspace_navigation ?? "auto",
    compactSplitNavigation: s.compact_split_navigation ?? true,
  };
}
let relayRevision = 0;
let muteRevision = 0;
let expiryRevision = 0;
let preferenceRevision = 0;
let expiryUpdate: Promise<void> = Promise.resolve();

function localPreferences(settings: Partial<AppSettings>) {
  return {
    features: readFeatures(settings.optional_features),
    groupVoiceOpus: settings.group_voice_opus ?? true,
    speechLanguage: settings.speech_language || "system",
    speechAuto: settings.speech_auto_transcribe ?? !!settings.speech_language,
    speechShortcut: settings.speech_shortcut,
    draftShortcut: settings.draft_translation_shortcut,
    windowMs:
      (settings.retention_seconds || (settings.retention_days ?? 0) * 86400) *
      1000,
    hiddenThrough: settings.hidden_through_ms ?? 0,
    sound: settings.message_sound ?? true,
    tone: settings.message_tone ?? "",
    profile: settings.sound_profile ?? "classic",
    sendSound: settings.send_sound ?? false,
    saveSound: settings.save_sound ?? false,
  };
}
let muteUpdate: Promise<void> = Promise.resolve();

/** App-setting flags the UI needs reactively (most settings are read in Rust, but a few —
 * like the calls toggle and the ringtone — drive UI affordances / playback and
 * must re-render on change). */
interface SettingsStore extends Readonly<typeof navigationDefaults> {
  checkNavigation: () => Promise<void>;
  saveNavigation: (
    patch: Pick<
      AppSettings,
      | "workspace_navigation"
      | "compact_split_navigation"
      | "workspace_order"
      | "conversation_list_collapsed"
    >,
  ) => Promise<boolean>;
  dismissNavigationError: () => void;
  personalCollapsed: boolean;
  savePersonalCollapsed: (collapsed: boolean) => Promise<void>;
  chatLayout: ChatLayout;
  setChatLayout: (layout: ChatLayout) => void;
  screenshotShortcuts: ScreenshotShortcuts;
  screenshotShortcutsLoaded: boolean;
  screenshotRegistration: ScreenshotRegistration;
  screenshotRegistrationPending: boolean;
  screenshotRecording: boolean;
  setScreenshotShortcuts: (value: ScreenshotShortcuts) => void;
  syncScreenshotShortcuts: () => Promise<ScreenshotRegistration | null>;
  owner: string | null;
  setOwner: (owner: string | null) => void;
  /** Keep calls disabled until the current account settings load. */
  callsEnabled: boolean;
  voiceRelay: VoiceRelay;
  assistance?: NetworkAssistance;
  local: ReturnType<typeof localPreferences>;
  installLocal: (settings: Partial<AppSettings>) => void;
  preferenceState: "loading" | "loaded" | "failed";
  expiryByChat: Record<string, number>;
  setChatExpiry: (key: string, value: number | null) => Promise<void>;
  mutedGroups: string[];
  setGroupMuted: (id: string, muted: boolean) => Promise<void>;
  notificationsEnabled: boolean | null;
  setNotificationsEnabled: (on: boolean) => void;
  /** The chosen incoming-call ringtone. */
  ringtone: RingtoneId;
  privacy: PrivacySettings;
  /** Load the persisted flags (called once at app start). */
  load: () => Promise<void>;
  /** Reflect a just-saved toggle without a round-trip. */
  setCallsEnabled: (
    on: boolean,
    relay?: VoiceRelay,
    assistance?: NetworkAssistance,
  ) => void;
  /** Reflect a just-saved ringtone choice without a round-trip. */
  setRingtone: (id: RingtoneId) => void;
  setPrivacy: (value: SettingsStore["privacy"]) => void;
}

// Preserve the existing facade for settings consumers.
export { balancedPrivacy } from "@/lib/privacySettings";

export const useSettings = create<SettingsStore>((set, get) => ({
  ...navigationDefaults,
  dismissNavigationError: () => set({ navigationError: "" }),
  checkNavigation: async () => {
    const write = pendingNavigation;
    if (
      !write?.current() ||
      !get().navigationDelayed ||
      get().navigationChecking
    )
      return;
    set({ navigationChecking: true });
    try {
      const saved = await readWithDeadline(() => settingsApi.get());
      if (write.current())
        set({
          ...readNavigation(saved),
          navigationChecking: false,
          navigationError: "",
        });
    } catch (error) {
      if (write.current())
        set({
          navigationChecking: false,
          navigationError: errorMessage(error),
        });
    }
  },
  saveNavigation: async (patch) => {
    const lease = captureRuntimeOwner();
    const previous = get();
    if (
      !lease.owner ||
      lease.owner !== previous.owner ||
      !lease.current() ||
      previous.preferenceState !== "loaded" ||
      previous.navigationSaving
    )
      return false;
    const revision = ++navigationRevision;
    const current = () =>
      revision === navigationRevision &&
      get().owner === lease.owner &&
      lease.current();
    const acknowledged = {
      workspaceOrder: previous.workspaceOrder,
      conversationListCollapsed: previous.conversationListCollapsed,
      navigationMode: previous.navigationMode,
      compactSplitNavigation: previous.compactSplitNavigation,
      navigationSaving: false,
      navigationError: "",
    };
    navigationErrorCurrent = undefined;
    // A delayed native mutation still owns the writer. A readback must never release it.
    const cancel = scheduleRefreshDeadline(15000, () => {
      if (current()) set({ navigationDelayed: true });
    });
    pendingNavigation = { current, cancel };
    // Apply immediately, then roll back only this writer's proposal on failure.
    const proposed = {
      workspaceOrder: patch.workspace_order ?? previous.workspaceOrder,
      conversationListCollapsed:
        patch.conversation_list_collapsed ?? previous.conversationListCollapsed,
      navigationMode: patch.workspace_navigation ?? previous.navigationMode,
      compactSplitNavigation:
        patch.compact_split_navigation ?? previous.compactSplitNavigation,
    };
    set({ ...proposed, navigationSaving: true, navigationError: "" });
    try {
      await settingsApi.update(patch, current);
      if (!current()) return false;
      pendingNavigation = undefined;
      navigationRevision++;
      set({
        ...proposed,
        navigationSaving: false,
        navigationChecking: false,
        navigationDelayed: false,
        navigationError: "",
      });
      return true;
    } catch (error) {
      if (current()) {
        pendingNavigation = undefined;
        navigationRevision++;
        navigationErrorCurrent = lease.current;
        set({
          ...acknowledged,
          navigationDelayed: false,
          navigationChecking: false,
          navigationError: errorMessage(error),
        });
      }
      return false;
    } finally {
      cancel();
    }
  },
  personalCollapsed: false,
  savePersonalCollapsed: async (collapsed) => {
    const lease = captureRuntimeOwner();
    const current = () =>
      lease.owner !== null && lease.current() && get().owner === lease.owner;
    if (!current()) throw new Error("Settings session changed");
    await settingsApi.update({ personal_chat_collapsed: collapsed });
    if (current()) {
      personalRevision++;
      set({ personalCollapsed: collapsed });
    }
  },
  chatLayout: DEFAULT_CHAT_LAYOUT,
  setChatLayout: (layout) => {
    layoutRevision++;
    const previous = get().chatLayout;
    if (
      previous.chat_message_side !== layout.chat_message_side ||
      previous.chat_message_spacing !== layout.chat_message_spacing ||
      previous.chat_text_size !== layout.chat_text_size
    )
      set({ chatLayout: layout });
  },
  local: localPreferences({ optional_features: disabledFeatures }),
  installLocal: (settings) => {
    loadedRuntime = captureRuntimeOwner().current;
    preferenceRevision++;
    set({ local: localPreferences(settings) });
  },
  preferenceState: "loading",
  expiryByChat: {},
  setChatExpiry: (key, value) => {
    const lease = captureRuntimeOwner();
    const current = () =>
      lease.owner !== null && lease.current() && get().owner === lease.owner;
    const task = expiryUpdate.then(async () => {
      if (!current()) throw new Error("Settings session changed");
      const persisted = await readWithDeadline(() => settingsApi.get());
      if (!current()) throw new Error("Settings session changed");
      const next = { ...persisted.conversation_expiry };
      if (value === null) delete next[key];
      else next[key] = value;
      await settingsApi.update({ conversation_expiry: next });
      if (current()) {
        expiryRevision++;
        set({ expiryByChat: next });
      }
    });
    expiryUpdate = task.catch(() => {});
    return task;
  },
  mutedGroups: [],
  setGroupMuted: (id, muted) => {
    const lease = captureRuntimeOwner();
    const current = () =>
      lease.owner !== null && lease.current() && get().owner === lease.owner;
    const task = muteUpdate.then(async () => {
      if (!current()) throw new Error("Settings session changed");
      const persisted = await readWithDeadline(() => settingsApi.get());
      if (!current()) throw new Error("Settings session changed");
      const groups = (persisted.muted_groups ?? []).filter(
        (group) => group !== id,
      );
      if (muted) groups.push(id);
      await settingsApi.update({ muted_groups: groups });
      if (current()) {
        muteRevision++;
        set({ mutedGroups: groups });
      }
    });
    muteUpdate = task.catch(() => {});
    return task;
  },
  owner: null,
  setOwner: (owner) => {
    // ChatApp rebinds on login, run and identity changes, even for the same user.
    if (get().owner === owner) {
      // Fresh runtime must re-read local settings before exposing destinations.
      if (
        (!loadedRuntime || loadedRuntime()) &&
        (!pendingNavigation || pendingNavigation.current()) &&
        (!navigationErrorCurrent || navigationErrorCurrent())
      )
        return;
    }
    loadedRuntime = undefined;
    navigationErrorCurrent = undefined;
    pendingNavigation?.cancel();
    pendingNavigation = undefined;
    registrationRequest++;
    layoutRevision++;
    personalRevision++;
    navigationRevision++;
    muteRevision++;
    set({
      screenshotShortcuts: { ...DEFAULT_SCREENSHOT_SHORTCUTS },
      screenshotShortcutsLoaded: false,
      screenshotRegistration: emptyRegistration(),
      screenshotRegistrationPending: false,
      screenshotRecording: false,
      owner,
      ...navigationDefaults,
      personalCollapsed: false,
      chatLayout: DEFAULT_CHAT_LAYOUT,
      callsEnabled: false,
      voiceRelay: "off",
      assistance: undefined,
      mutedGroups: [],
      preferenceState: "loading",
      expiryByChat: {},
      local: localPreferences({ optional_features: disabledFeatures }),
      notificationsEnabled: null,
      ringtone: DEFAULT_RINGTONE,
      privacy: balancedPrivacy,
    });
  },
  callsEnabled: false,
  voiceRelay: "off",
  screenshotShortcuts: { ...DEFAULT_SCREENSHOT_SHORTCUTS },
  screenshotShortcutsLoaded: false,
  screenshotRegistration: emptyRegistration(),
  screenshotRegistrationPending: false,
  screenshotRecording: false,
  setScreenshotShortcuts: (value) => {
    if (JSON.stringify(get().screenshotShortcuts) === JSON.stringify(value)) {
      set({ screenshotShortcutsLoaded: true });
      return;
    }
    registrationRequest++;
    set({
      screenshotShortcuts: value,
      screenshotShortcutsLoaded: true,
      screenshotRegistration: emptyRegistration(),
      screenshotRegistrationPending: false,
    });
  },
  syncScreenshotShortcuts: async () => {
    const lease = captureRuntimeOwner();
    if (!lease.owner || !lease.current() || get().owner !== lease.owner)
      return null;
    const request = ++registrationRequest;
    set({ screenshotRegistrationPending: true });
    const current = () =>
      request === registrationRequest &&
      lease.current() &&
      get().owner === lease.owner;
    try {
      const status = await screenshotShortcutsApi.sync(lease.owner);
      if (current())
        set({
          screenshotRegistration: status,
          screenshotRegistrationPending: false,
        });
      return status;
    } catch (error) {
      if (current())
        set({
          screenshotRegistration: {
            ...emptyRegistration(),
            error: errorMessage(error),
          },
          screenshotRegistrationPending: false,
        });
      return null;
    }
  },
  notificationsEnabled: null,
  ringtone: DEFAULT_RINGTONE,
  privacy: balancedPrivacy,
  load: async () => {
    const lease = captureRuntimeOwner();
    if (!lease.owner || !lease.current() || get().owner !== lease.owner) return;
    const revision = muteRevision;
    const expiryAtStart = expiryRevision;
    const preferencesAtStart = preferenceRevision;
    const relayAtStart = relayRevision;
    const layoutAtStart = layoutRevision;
    const personalAtStart = personalRevision;
    const navigationAtStart = navigationRevision;
    try {
      const s = await readWithDeadline(() => settingsApi.get());
      if (!lease.current() || get().owner !== lease.owner) return;
      loadedRuntime = lease.current;
      if (layoutAtStart === layoutRevision)
        get().setChatLayout(readChatLayout(s));
      set({
        preferenceState: "loaded",
        ...(navigationAtStart === navigationRevision && !get().navigationSaving
          ? {
              ...readNavigation(s),
            }
          : {}),
        ...(personalAtStart === personalRevision
          ? { personalCollapsed: s.personal_chat_collapsed === true }
          : {}),
        screenshotShortcuts: s.screenshot_shortcuts ?? {
          ...DEFAULT_SCREENSHOT_SHORTCUTS,
        },
        screenshotShortcutsLoaded: true,
        callsEnabled: s.calls_enabled,
        ...(relayAtStart === relayRevision
          ? { voiceRelay: s.voice_relay ?? "off", assistance: s.assistance }
          : {}),
        ...(revision === muteRevision
          ? { mutedGroups: s.muted_groups ?? [] }
          : {}),
        ...(expiryAtStart === expiryRevision
          ? { expiryByChat: s.conversation_expiry ?? {} }
          : {}),
        ...(preferencesAtStart === preferenceRevision
          ? { local: localPreferences(s) }
          : {}),
        notificationsEnabled: s.notifications,
        ringtone: asRingtoneId(s.ringtone),
        privacy: privacyFromSettings(s),
      });
    } catch {
      // Never silently send permanent messages when saved expiry choices are unavailable.
      if (
        lease.current() &&
        get().owner === lease.owner &&
        get().preferenceState !== "loaded"
      )
        set({ preferenceState: "failed" });
    }
  },
  setNotificationsEnabled: (on) => set({ notificationsEnabled: on }),
  setCallsEnabled: (on, relay, assistance) => {
    if (relay !== undefined) relayRevision++;
    set({
      callsEnabled: on,
      ...(relay === undefined ? {} : { voiceRelay: relay, assistance }),
    });
  },
  setRingtone: (id) => set({ ringtone: id }),
  setPrivacy: (value) => set({ privacy: value }),
}));
