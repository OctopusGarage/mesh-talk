// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AppSettings } from "@/lib/types";
const mocks = vi.hoisted(() => ({
  runtime: { ready: true, bootFailed: false },
  get: vi.fn(),
  update: vi.fn(),
  autostartEnabled: vi.fn(),
  setAutostart: vi.fn(),
  installLocal: vi.fn(),
  setChatLayout: vi.fn(),
  setPrivacy: vi.fn(),
  setCallsEnabled: vi.fn(),
  callsEnabled: true,
  setNotificationsEnabled: vi.fn(),
  setRingtone: vi.fn(),
  setScreenshotShortcuts: vi.fn(),
  syncScreenshotShortcuts: vi.fn(),
  owner: "alice",
  auth: { user: { id: "alice" } as { id: string } | null, generation: 0 },
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (state: typeof mocks.runtime) => unknown) =>
    select(mocks.runtime),
}));
vi.mock("@/lib/api", () => ({ settings: mocks }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: vi.fn() }));
vi.mock("@/store/auth", () => ({
  useAuth: Object.assign(
    (select: (state: typeof mocks.auth) => unknown) => select(mocks.auth),
    { getState: () => mocks.auth },
  ),
}));
vi.mock("@/store/settings", () => ({ useSettings: { getState: () => mocks } }));
import {
  useSettingsController,
  type SettingsController,
} from "./useSettingsController";
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (cause: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}
const initial: AppSettings = {
  minimize_to_tray: true,
  notifications: true,
  download_dir: "",
  stay_signed_in: false,
  startup_verification: true,
  last_user: null,
  retention_days: 0,
  calls_enabled: false,
  keep_awake_remote_access: true,
  remote_access_wake_enabled: false,
  remote_access_wake_lead_minutes: 5,
  remote_access_schedule: {
    enabled: false,
    workday_start_minutes: 540,
    workday_end_minutes: 1080,
    active_weekdays: [false, true, true, true, true, true, false],
  },
  post_office_enabled: false,
  post_office_send_enabled: true,
  post_office_receive_enabled: true,
  physical_lan_only: false,
  bridge_discovery_enabled: false,
  origin_sharing_enabled: false,
  bridge_hub_id: "",
  ringtone: "classic",
  privacy_level: "balanced",
  notification_preview: true,
  auto_lock_seconds: 0,
  lock_when_hidden: false,
  confirm_sensitive_copy: false,
  clipboard_clear_seconds: 0,
};
let root: Root;
let controller: SettingsController;
function Probe({ open }: { open: boolean }) {
  controller = useSettingsController(open);
  return null;
}
async function render(open = true) {
  await act(async () => root.render(createElement(Probe, { open })));
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  mocks.runtime = { ready: true, bootFailed: false };
  mocks.auth = { user: { id: "alice" }, generation: 0 };
  mocks.get.mockResolvedValue({ ...initial });
  mocks.autostartEnabled.mockResolvedValue(false);
  mocks.update.mockResolvedValue(undefined);
  mocks.setAutostart.mockResolvedValue(undefined);
  root = createRoot(document.createElement("div"));
});

it("publishes acknowledged shortcut bindings even if canonical settings readback fails", async () => {
  await render();
  const shortcuts = { capture: "Alt+KeyB", capture_hidden: null, global: true };
  mocks.get.mockRejectedValueOnce(new Error("readback unavailable"));
  await act(async () => {
    await controller.update({ screenshot_shortcuts: shortcuts }, "shortcuts");
  });
  expect(mocks.setScreenshotShortcuts).toHaveBeenCalledWith(shortcuts);
  expect(mocks.syncScreenshotShortcuts).toHaveBeenCalled();
  expect(controller.loadError?.kind).toBe("refresh");
});

it("reconciles effective registration after a rejected shortcut replacement without publishing it", async () => {
  await render();
  const shortcuts = { capture: "Alt+KeyB", capture_hidden: null, global: true };
  mocks.update.mockRejectedValueOnce(new Error("shortcut occupied"));
  await act(async () => {
    await controller.update({ screenshot_shortcuts: shortcuts }, "shortcuts");
  });
  expect(mocks.setScreenshotShortcuts).not.toHaveBeenCalledWith(shortcuts);
  expect(mocks.syncScreenshotShortcuts).toHaveBeenCalledOnce();
  expect(controller.errors.shortcuts?.kind).toBe("save");
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
it("releases a saved settings readback timeout and can reload without replaying the write", async () => {
  vi.useFakeTimers();
  await render();
  const readback = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(readback.promise);
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.update({ notifications: false }, "notifications");
  });
  await act(async () => {
    await vi.advanceTimersByTimeAsync(10_000);
  });
  expect(controller.saving).toBe(false);
  expect(controller.loadError?.kind).toBe("refresh");
  await saving;
  await act(async () => controller.reload());
  expect(controller.settings).toEqual(initial);
  await act(async () => readback.resolve({ ...initial, notifications: false }));
  expect(controller.settings).toEqual(initial);
  expect(mocks.update).toHaveBeenCalledTimes(1);
});
it("keeps acknowledged settings until the write and canonical readback finish", async () => {
  await render();
  const write = deferred<void>();
  const readback = deferred<AppSettings>();
  mocks.update.mockReturnValueOnce(write.promise);
  mocks.get.mockReturnValueOnce(readback.promise);
  mocks.setPrivacy.mockClear();
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.update({ privacy_level: "strict" }, "privacy");
  });
  expect(controller.saving).toBe(true);
  expect(controller.settings).toEqual(initial);
  expect(mocks.get).toHaveBeenCalledTimes(1);
  expect(mocks.setPrivacy).not.toHaveBeenCalled();
  await act(async () => write.resolve());
  expect(controller.settings).toEqual(initial);
  expect(controller.savedCategory).toBeNull();
  const canonical: AppSettings = {
    ...initial,
    notifications: false,
    privacy_level: "strict",
    notification_preview: false,
    auto_lock_seconds: 60,
    lock_when_hidden: true,
    confirm_sensitive_copy: true,
    clipboard_clear_seconds: 30,
    calls_enabled: true,
    ringtone: "digital",
    retention_days: 7,
  };
  await act(async () => {
    readback.resolve(canonical);
    await saving;
  });
  expect(controller.settings).toEqual(canonical);
  expect(mocks.setNotificationsEnabled).toHaveBeenLastCalledWith(false);
  expect(controller.savedCategory).toBe("privacy");
  expect(controller.saving).toBe(false);
  expect(mocks.setPrivacy).toHaveBeenCalledWith({
    privacy_level: "strict",
    notification_preview: false,
    auto_lock_seconds: 60,
    lock_when_hidden: true,
    confirm_sensitive_copy: true,
    clipboard_clear_seconds: 30,
  });
  expect(mocks.setCallsEnabled).toHaveBeenCalledWith(true, "off", undefined);
  expect(mocks.setRingtone).toHaveBeenCalledWith("digital");
});

it("keeps acknowledged privacy unchanged when identity verification is canceled", async () => {
  await render();
  mocks.update.mockRejectedValueOnce({
    kind: "authentication-canceled",
    message: "Verification canceled",
  });
  await act(async () => {
    expect(await controller.update({ stay_signed_in: true }, "privacy")).toBe(
      false,
    );
  });
  expect(controller.settings).toEqual(initial);
  expect(controller.errors.privacy).toBeUndefined();
  expect(controller.savedCategory).toBeNull();
  expect(controller.saving).toBe(false);
  expect(mocks.get).toHaveBeenCalledTimes(1);
});
it("marks settings unknown after successful write with failed readback and supports refresh", async () => {
  await render();
  mocks.get.mockRejectedValueOnce(new Error("readback unavailable"));
  await act(async () => {
    expect(
      await controller.update({ notifications: false }, "notifications"),
    ).toBe(false);
  });
  expect(controller.settings).toBeNull();
  expect(controller.loadError).toEqual({
    kind: "refresh",
    detail: "readback unavailable",
  });
  expect(controller.errors.notifications?.kind).toBe("refresh");
  expect(controller.savedCategory).toBeNull();
  mocks.get.mockResolvedValueOnce({ ...initial, notifications: false });
  await act(async () => controller.reload());
  expect(controller.loadError).toBeNull();
  expect(controller.settings?.notifications).toBe(false);
});
it("keeps acknowledged settings after rejected write", async () => {
  await render();
  mocks.update.mockRejectedValueOnce(new Error("write unavailable"));
  await act(async () => {
    await controller.update({ retention_days: 30 }, "history");
  });
  expect(controller.settings).toEqual(initial);
  expect(controller.errors.history).toEqual({
    kind: "save",
    detail: "write unavailable",
  });
  expect(mocks.get).toHaveBeenCalledTimes(1);
});
it("does not acknowledge origin sharing when the owner save fails", async () => {
  await render();
  mocks.update.mockRejectedValueOnce(
    new Error("origin preference was not saved"),
  );
  await act(async () => {
    expect(
      await controller.update({ origin_sharing_enabled: true }, "connection"),
    ).toBe(false);
  });
  expect(controller.settings?.origin_sharing_enabled).toBe(false);
  expect(controller.errors.connection?.kind).toBe("save");
});

it("does not apply a prior owner's enabled origin-sharing readback", async () => {
  await render();
  const readback = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(readback.promise);
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.update({ origin_sharing_enabled: true }, "connection");
  });
  mocks.auth = { user: { id: "bob" }, generation: 1 };
  await render();
  await act(async () => {
    readback.resolve({ ...initial, origin_sharing_enabled: true });
    await saving;
  });
  expect(controller.owner).toBe("bob");
  expect(controller.settings?.origin_sharing_enabled).toBe(false);
  expect(controller.savedCategory).toBeNull();
});
it("does not publish a late settings read after closing", async () => {
  const pending = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(pending.promise);
  await render();
  await render(false);
  mocks.setPrivacy.mockClear();
  await act(async () =>
    pending.resolve({ ...initial, privacy_level: "strict" }),
  );
  expect(controller.settings).toBeNull();
  expect(mocks.setPrivacy).not.toHaveBeenCalled();
});
it("rejects old settings across owner and generation ABA transitions", async () => {
  const pending = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(pending.promise);
  await render();
  mocks.auth = { user: { id: "bob" }, generation: 1 };
  await render();
  mocks.auth = { user: { id: "alice" }, generation: 2 };
  await render();
  mocks.setPrivacy.mockClear();
  await act(async () =>
    pending.resolve({ ...initial, download_dir: "/private-old-owner" }),
  );
  expect(controller.settings?.download_dir).toBe("");
  expect(mocks.setPrivacy).not.toHaveBeenCalled();
});
it("does not publish old-generation write readback", async () => {
  await render();
  const readback = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(readback.promise);
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.update({ download_dir: "/old-owner" }, "files");
  });
  mocks.auth.generation++;
  await render();
  mocks.setPrivacy.mockClear();
  await act(async () => {
    readback.resolve({ ...initial, download_dir: "/old-owner" });
    await saving;
  });
  expect(controller.settings?.download_dir).toBe("");
  expect(controller.savedCategory).toBeNull();
  expect(mocks.setPrivacy).toHaveBeenCalledTimes(1);
});
it("does not mutate retained autostart after closed view readback rejection", async () => {
  await render();
  const pending = deferred<boolean>();
  mocks.autostartEnabled.mockReturnValueOnce(pending.promise);
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.setAutostartEnabled(true);
  });
  expect(controller.autostart).toEqual({ on: false, loaded: true });
  await render(false);
  await act(async () => {
    pending.reject(new Error("old readback failed"));
    await saving;
  });
  expect(controller.autostart).toEqual({ on: false, loaded: true });
  expect(controller.errors.general).toBeUndefined();
});
it("keeps replacement-owner autostart authoritative after stale readback rejection", async () => {
  await render();
  const pending = deferred<boolean>();
  mocks.autostartEnabled.mockReturnValueOnce(pending.promise);
  let saving!: Promise<boolean>;
  await act(async () => {
    saving = controller.setAutostartEnabled(true);
  });
  mocks.auth = { user: { id: "bob" }, generation: 1 };
  mocks.autostartEnabled.mockResolvedValue(true);
  await render();
  await act(async () => {
    pending.reject(new Error("old readback failed"));
    await saving;
  });
  expect(controller.owner).toBe("bob");
  expect(controller.autostart).toEqual({ on: true, loaded: true });
  expect(controller.errors.general).toBeUndefined();
});

it("waits for startup and loads an already open settings page without a manual retry", async () => {
  mocks.runtime.ready = false;
  await render();
  expect(mocks.get).not.toHaveBeenCalled();
  expect(controller.loadError).toBeNull();
  mocks.runtime.ready = true;
  await render();
  expect(mocks.get).toHaveBeenCalledTimes(1);
  expect(controller.settings?.privacy_level).toBe("balanced");
});
it("exposes a startup failure and recovers automatically on readiness", async () => {
  mocks.runtime = { ready: false, bootFailed: true };
  mocks.get.mockRejectedValueOnce(new Error("node not started"));
  await render();
  expect(controller.loadError?.detail).toBe("node not started");
  mocks.runtime = { ready: true, bootFailed: false };
  await render();
  expect(controller.settings?.privacy_level).toBe("balanced");
});

it("publishes the saved layout even if its canonical readback fails", async () => {
  await render();
  mocks.get.mockRejectedValueOnce(new Error("readback unavailable"));
  await act(async () => {
    await controller.update({ chat_message_side: "left" }, "appearance");
  });
  expect(mocks.setChatLayout).toHaveBeenLastCalledWith({
    chat_message_side: "left",
    chat_message_spacing: "comfortable",
    chat_text_size: "standard",
  });
  expect(controller.loadError?.kind).toBe("refresh");
});

it("publishes the acknowledged codec choice even if readback fails", async () => {
  await render();
  mocks.installLocal.mockClear();
  mocks.get.mockRejectedValueOnce(new Error("refresh failed"));
  await act(async () => {
    await controller.update({ group_voice_opus: false }, "notifications");
  });
  expect(mocks.installLocal).toHaveBeenCalledWith(
    expect.objectContaining({ group_voice_opus: false }),
  );
  expect(controller.loadError?.kind).toBe("refresh");
});
it("applies saved forwarding permissions immediately even when refresh fails", async () => {
  await render();
  const assistance = {
    enabled: false,
    messages: true,
    files: true,
    metered_files: false,
    receive_messages: true,
    receive_files: true,
    receive_calls: true,
  };
  mocks.get.mockRejectedValueOnce(new Error("refresh failed"));
  await act(async () => {
    await controller.update({ assistance, voice_relay: "auto" }, "assistance");
  });
  expect(mocks.setCallsEnabled).toHaveBeenCalledWith(
    expect.any(Boolean),
    "auto",
    assistance,
  );
  expect(controller.loadError?.kind).toBe("refresh");
});
it("retires settings reads on identity replacement even if the next read fails", async () => {
  const pending = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(pending.promise);
  await render();
  Object.assign(mocks.runtime, { identityEpoch: 2 });
  mocks.get.mockRejectedValueOnce(new Error("offline"));
  await render();
  await act(async () =>
    pending.resolve({ ...initial, download_dir: "/previous" }),
  );
  expect(controller.settings).toBeNull();
  expect(mocks.installLocal).not.toHaveBeenCalled();
});

it("discards superseded layout failures but preserves an unrelated field error", async () => {
  await render();
  mocks.update.mockRejectedValueOnce(new Error("spacing failed"));
  await act(async () => {
    await controller.update({ chat_message_spacing: "compact" }, "appearance");
  });
  expect(controller.layoutErrors.spacing?.detail).toContain("spacing failed");
  const first = deferred<void>();
  mocks.update.mockReturnValueOnce(first.promise);
  await act(async () => {
    const old = controller.update({ chat_message_side: "left" }, "appearance");
    const latest = controller.update(
      { chat_message_side: "right" },
      "appearance",
    );
    first.reject(new Error("obsolete"));
    await Promise.all([old, latest]);
  });
  expect(controller.layoutErrors.side).toBeUndefined();
  expect(controller.layoutErrors.spacing?.detail).toContain("spacing failed");
  expect(controller.errors.appearance).toBeUndefined();
});

it("shows the acknowledged layout while canonical readback is pending", async () => {
  await render();
  const readback = deferred<AppSettings>();
  mocks.get.mockReturnValueOnce(readback.promise);
  let saved!: Promise<boolean>;
  await act(async () => {
    const edit = {
      field: "chat_message_side",
      patch: { chat_message_side: "left" },
    } as const;
    controller.latestLayout.current[edit.field] = edit;
    controller.layoutEdits[1]([edit]);
    saved = controller.update(edit.patch, "appearance");
  });
  expect(controller.layoutEdits[0]).toEqual([]);
  expect(controller.confirmedLayout[0].chat_message_side.patch).toEqual({
    chat_message_side: "left",
  });
  expect(controller.settings?.chat_message_side).toBe("left");
  await act(async () => {
    readback.resolve({ ...initial, chat_message_side: "left" });
    await saved;
  });
  expect(controller.settings?.chat_message_side).toBe("left");
});

it("serializes the native folder picker, handles cancellation and rejects stale selections", async () => {
  const { open } = await import("@tauri-apps/plugin-dialog");
  const pending = deferred<string>();
  vi.mocked(open)
    .mockReturnValueOnce(pending.promise)
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("permission denied"))
    .mockResolvedValueOnce("/new");
  await render();
  let first!: Promise<void>;
  await act(async () => {
    first = controller.chooseDownloadDir();
    await controller.chooseDownloadDir();
  });
  expect(controller.choosingFolder).toBe(true);
  expect(open).toHaveBeenCalledOnce();
  await render(false);
  await act(async () => {
    pending.resolve("/old");
    await first;
  });
  await render();
  await act(async () => controller.chooseDownloadDir());
  expect(mocks.update).not.toHaveBeenCalled();
  await act(async () => controller.chooseDownloadDir());
  expect(controller.errors.files?.detail).toContain("permission denied");
  expect(controller.choosingFolder).toBe(false);
  mocks.get.mockResolvedValueOnce({ ...initial, download_dir: "/new" });
  await act(async () => controller.chooseDownloadDir());
  expect(controller.settings?.download_dir).toBe("/new");
  expect(controller.errors.files).toBeUndefined();
});
it("reports a mismatched login item and confirms a successful re-read", async () => {
  await render();
  await act(async () => {
    expect(await controller.setAutostartEnabled(true)).toBe(false);
  });
  expect(controller.autostart.loaded).toBe(false);
  expect(controller.autostartError).toBeTruthy();
  await act(async () => controller.reload());
  mocks.autostartEnabled.mockResolvedValueOnce(true);
  await act(async () => {
    expect(await controller.setAutostartEnabled(true)).toBe(true);
  });
  expect(controller.autostart).toEqual({ on: true, loaded: true });
});
it("installs default weekdays for legacy and truncated schedules", async () => {
  mocks.get.mockResolvedValueOnce({
    ...initial,
    remote_access_schedule: undefined,
  });
  mocks.autostartEnabled.mockRejectedValueOnce(new Error("login read failed"));
  await render();
  expect(controller.autostartError).toContain("login read failed");
  expect(controller.settings?.remote_access_schedule).toEqual(
    initial.remote_access_schedule,
  );
  for (const days of [undefined, [true, false]]) {
    mocks.get.mockResolvedValueOnce({
      ...initial,
      remote_access_schedule: {
        ...initial.remote_access_schedule,
        active_weekdays: days,
      },
    });
    await act(async () => controller.reload());
    expect(
      controller.settings?.remote_access_schedule?.active_weekdays,
    ).toEqual(
      days
        ? [true, false, true, true, true, true, false]
        : initial.remote_access_schedule?.active_weekdays,
    );
  }
});
