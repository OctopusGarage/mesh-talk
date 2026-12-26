import { create } from "zustand";
import type { UpdateMode } from "@/lib/api/diagnostics";
import { updates } from "@/lib/api";
import { prepareUpdateRestart } from "./updateRestart";
import { errorMessage } from "@/lib/error";
import type {
  DownloadedUpdate,
  DownloadProgress,
  UpdateCheck,
  UpdateChannel,
} from "@/lib/types";

export type UpdatePhase =
  | "idle"
  | "checking"
  | "ready"
  | "downloading"
  | "downloaded"
  | "installing"
  | "restarting";

interface UpdateState {
  mode: UpdateMode | null;
  modePending: boolean;
  setMode: (mode: UpdateMode | null) => Promise<void>;
  phase: UpdatePhase;
  channel: UpdateChannel;
  currentVersion: string | null;
  channelPending: boolean;
  channelLoaded: boolean;
  loadChannel: () => Promise<boolean>;
  setChannel: (channel: UpdateChannel) => Promise<void>;
  release: UpdateCheck | null;
  download: DownloadedUpdate | null;
  progress: DownloadProgress | null;
  error: string | null;
  canceling: boolean;
  check: () => Promise<void>;
  startDownload: () => Promise<void>;
  install: () => Promise<void>;
  cancel: () => Promise<void>;
  setError: (error: string) => void;
}

const isBusy = (phase: UpdatePhase) =>
  ["checking", "downloading", "installing", "restarting"].includes(phase);

const channelStorageKey = "mesh-talk-update-channel";
function legacyChannel(): UpdateChannel | null {
  try {
    const value = localStorage.getItem(channelStorageKey);
    return value === "stable" || value === "nightly" ? value : null;
  } catch {
    return null;
  }
}

let loading: Promise<boolean> | null = null;
let activeDownload: { cancelled: boolean } | null = null;

/** Keep a running download observable when About is closed and reopened. */
export const useUpdates = create<UpdateState>((set, get) => ({
  mode: null,
  modePending: false,
  setMode: async (value) => {
    if (get().modePending) return;
    set({ modePending: true });
    try {
      const mode = await updates.mode(value);
      set({ mode: mode ?? null, ...(value ? { error: null } : {}) });
    } catch (cause) {
      if (value) set({ error: errorMessage(cause) });
    } finally {
      set({ modePending: false });
    }
  },
  channel: "stable",
  channelPending: false,
  channelLoaded: false,
  currentVersion: null,
  loadChannel: () => {
    if (get().channelLoaded) return Promise.resolve(true);
    if (loading) return loading;
    set({ channelPending: true });
    const legacy = legacyChannel();
    loading = updates
      .channelPreference(null, legacy)
      .then((channel) => {
        set({ channel, channelLoaded: true });
        if (legacy) {
          try {
            localStorage.removeItem(channelStorageKey);
          } catch {
            /* Retry cleanup on next launch. */
          }
        }
        return true;
      })
      .catch((cause) => {
        set({ error: errorMessage(cause) });
        return false;
      })
      .finally(() => {
        loading = null;
        set({ channelPending: false });
      });
    return loading;
  },
  setChannel: async (channel) => {
    if (get().channelPending || isBusy(get().phase)) return;
    if (!get().channelLoaded && !(await get().loadChannel())) return;
    if (
      get().channelPending ||
      isBusy(get().phase) ||
      get().channel === channel
    )
      return;
    set({ channelPending: true });
    try {
      await updates.channelPreference(channel, null);
      set({
        channel,
        phase: "idle",
        release: null,
        download: null,
        progress: null,
        error: null,
        canceling: false,
      });
    } catch (cause) {
      set({ error: errorMessage(cause) });
    } finally {
      set({ channelPending: false });
    }
  },
  phase: "idle",
  release: null,
  download: null,
  progress: null,
  error: null,
  canceling: false,
  check: async () => {
    if (
      get().channelPending ||
      isBusy(get().phase) ||
      get().download?.installable
    )
      return;
    set({ phase: "checking", error: null, release: null, download: null });
    try {
      if (!get().channelLoaded && !(await get().loadChannel())) {
        set({ phase: "idle" });
        return;
      }
      const release = await updates.check(get().channel);
      set({ release, currentVersion: release.current_version, phase: "ready" });
    } catch (cause) {
      set({ error: errorMessage(cause), phase: "idle" });
    }
  },
  startDownload: async () => {
    const release = get().release;
    if (
      get().channelPending ||
      !release?.is_newer ||
      !release.package_name ||
      get().phase !== "ready"
    )
      return;
    const attempt = { cancelled: false };
    activeDownload = attempt;
    set({
      phase: "downloading",
      canceling: false,
      error: null,
      progress: release.automatic_install
        ? { phase: "preparing", downloaded: 0, total: 0 }
        : { downloaded: 0, total: release.package_size ?? 0 },
    });
    try {
      const download = await (
        release.automatic_install ? updates.prepare : updates.download
      )(
        release.latest_version,
        (progress) => {
          if (activeDownload === attempt) set({ progress });
        },
        get().channel,
      );
      if (attempt.cancelled) {
        set({ phase: "ready", download: null, canceling: false, error: null });
        return;
      }
      set({ download, phase: "downloaded", canceling: false });
    } catch (cause) {
      set({
        error: attempt.cancelled ? null : errorMessage(cause),
        phase: "ready",
        canceling: false,
      });
    } finally {
      if (activeDownload === attempt) activeDownload = null;
    }
  },
  install: async () => {
    const { release, download, phase, channel } = get();
    if (
      get().channelPending ||
      phase !== "downloaded" ||
      !release ||
      !download?.installable
    )
      return;
    set({ phase: "installing", error: null });
    try {
      const assertReady = await prepareUpdateRestart();
      assertReady();
      await updates.install(
        release.latest_version,
        (next) => set({ phase: next }),
        channel,
      );
      set({ phase: "restarting" });
    } catch (cause) {
      set({ phase: "downloaded", error: errorMessage(cause) });
    }
  },
  cancel: async () => {
    if (get().phase !== "downloading" || get().canceling) return;
    const attempt = activeDownload;
    if (!attempt) return;
    attempt.cancelled = true;
    set({ canceling: true });
    try {
      await updates.cancel();
    } catch (cause) {
      if (attempt !== activeDownload) return;
      // The user's cancellation also withdraws permission to install, even if
      // the native cancellation request cannot be delivered.
      set({ error: errorMessage(cause), canceling: false });
    }
  },
  setError: (error) => set({ error }),
}));
