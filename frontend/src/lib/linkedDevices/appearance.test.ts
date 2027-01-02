import { useAppearanceWrites } from "../appearancePersistence";
import { RECOVERY_REFRESH_MS } from "../recoveryRefresh";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import i18n, { setLanguage } from "../i18n";

const scope = vi.hoisted(() => ({ account: "source-crypto-account" }));

const mocks = vi.hoisted(() => {
  const listeners = new Set<() => void>();
  const values: Record<string, string> = {
    theme: "dark",
    wallpaper_enabled: "on",
    pack_wallpaper_ids: "{}",
  };
  return {
    listeners,
    chatError: vi.fn(),
    values,
    packListeners: new Set<(state: { packs: unknown[] }) => void>(),
    packValues: [] as unknown[],
    refreshTheme: vi.fn(),
    saved: new Set<string>(),
    reconcileSettings: vi.fn(),
    preparePacks: vi.fn(),
    prepareTheme: vi.fn(),
    prepareAvatars: vi.fn(),
    getPolicy: vi.fn(),
    getPreferences: vi.fn(),
    setPreference: vi.fn(),
    seedPreference: vi.fn(),
    apply: vi.fn((key: string, value: string | null) => {
      if (value !== null) values[key] = value;
      for (const listener of listeners) listener();
    }),
  };
});
vi.mock("./customizationPacks", () => ({
  startLinkedCustomizationPacks: () => () => {},
  publishCustomizationPacksBeforeLink: mocks.preparePacks,
}));
vi.mock("./avatarOverrides", () => ({
  startLinkedAvatarOverrides: () => () => {},
  publishAvatarOverridesBeforeLink: mocks.prepareAvatars,
}));
vi.mock("@/store/packs", () => ({
  usePacks: {
    getState: () => ({
      packs: mocks.packValues,
      prepareTheme: mocks.prepareTheme,
    }),
    subscribe: (listener: (state: { packs: unknown[] }) => void) => {
      mocks.packListeners.add(listener);
      return () => mocks.packListeners.delete(listener);
    },
  },
}));
vi.mock("@/store/chat", () => ({
  useChat: {
    setState: mocks.chatError,
    getState: () => ({ myAccountId: scope.account }),
  },
}));
vi.mock("@/lib/api/chat", () => ({
  chat: {
    getDeviceSyncPolicy: mocks.getPolicy,
    getAccountPreferences: mocks.getPreferences,
    setAccountPreference: mocks.setPreference,
    seedAccountPreference: mocks.seedPreference,
  },
}));
vi.mock("@/lib/api/settings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api/settings")>()),
  reconcileAccountSettings: mocks.reconcileSettings,
}));
vi.mock("@/lib/theme", () => ({
  appearanceValues: () => ({ ...mocks.values }),
  legacyPackChoices: (packs: Set<string>) =>
    packs.has("selected.pack") ? { theme: "selected.pack" } : {},
  savedAppearanceValues: () =>
    Object.fromEntries(
      Object.entries(mocks.values).filter(([key]) => mocks.saved.has(key)),
    ),
  applyLinkedAppearance: mocks.apply,
  useTheme: {
    setState: vi.fn(),
    getState: () => ({
      theme: mocks.values.theme,
      refresh: mocks.refreshTheme,
    }),
    subscribe: (listener: () => void) => {
      mocks.listeners.add(listener);
      return () => mocks.listeners.delete(listener);
    },
  },
}));

import {
  publishAppearanceBeforeLink,
  startLinkedAppearance,
} from "./appearance";

beforeEach(async () => {
  const stored = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => stored.get(key) ?? null,
    setItem: (key: string, value: string) => stored.set(key, value),
    removeItem: (key: string) => stored.delete(key),
  });
  await i18n.changeLanguage("en");
  scope.account = "source-crypto-account";
  useSettings.getState().setOwner(null);
  useSettings.getState().setOwner("owner");
  useAuth.setState({
    user: { id: "owner", username: "Owner", display_name: "Owner" },
    generation: 1,
  });
  vi.useFakeTimers();
  vi.stubGlobal("window", globalThis);
  mocks.listeners.clear();
  mocks.packListeners.clear();
  mocks.packValues = [];
  mocks.refreshTheme.mockReset();
  mocks.saved.clear();
  mocks.values.theme = "dark";
  mocks.values.wallpaper_enabled = "on";
  mocks.values.pack_wallpaper_ids = "{}";
  mocks.preparePacks.mockReset().mockResolvedValue(undefined);
  mocks.prepareTheme.mockReset().mockResolvedValue(true);
  mocks.prepareAvatars.mockReset().mockResolvedValue(undefined);
  mocks.reconcileSettings.mockReset().mockResolvedValue(null);
  mocks.getPolicy.mockReset().mockResolvedValue({ appearance: true });
  mocks.getPreferences.mockReset().mockResolvedValue([
    {
      category: "appearance",
      key: "theme",
      value: "light",
      revision: 10,
      device_id: "a".repeat(32),
    },
  ]);
  mocks.seedPreference.mockReset().mockResolvedValue({ revision: 11 });
  mocks.setPreference.mockReset().mockResolvedValue({ revision: 11 });
  mocks.apply.mockClear();
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("does not publish unsaved appearance defaults before pairing", async () => {
  mocks.getPreferences.mockResolvedValue([]);
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).not.toHaveBeenCalled();
});

it("publishes only explicitly saved local appearance before pairing", async () => {
  mocks.getPreferences.mockResolvedValue([]);
  mocks.values.theme = "oled";
  mocks.saved.add("theme");
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).toHaveBeenCalledExactlyOnceWith(
    "appearance",
    "theme",
    "oled",
    "owner",
    "source-crypto-account",
  );
});

it("preserves account values while publishing other saved appearance keys", async () => {
  mocks.saved.add("theme");
  mocks.saved.add("wallpaper_enabled");
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).toHaveBeenCalledExactlyOnceWith(
    "appearance",
    "wallpaper_enabled",
    "on",
    "owner",
    "source-crypto-account",
  );
});

it("adopts a linked theme without publishing a new device's default", async () => {
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(mocks.apply).toHaveBeenCalledWith("theme", "light"),
  );
  expect(mocks.values.theme).toBe("light");
  expect(mocks.setPreference).not.toHaveBeenCalled();
  stop();
  expect(mocks.listeners.size).toBe(0);
});

it("recovers native settings without requesting paused appearance records", async () => {
  mocks.getPolicy.mockResolvedValue({ appearance: false });
  mocks.reconcileSettings.mockResolvedValue({
    ringtone: "marimba",
    notifications: false,
  });
  const stop = startLinkedAppearance("owner");
  try {
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(mocks.reconcileSettings).toHaveBeenCalledTimes(2);
    expect(useSettings.getState().ringtone).toBe("marimba");
    expect(mocks.getPreferences).not.toHaveBeenCalled();
    expect(mocks.apply).not.toHaveBeenCalled();
    mocks.getPolicy.mockResolvedValue({ appearance: true });
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(mocks.getPreferences).toHaveBeenCalledOnce();
    expect(mocks.apply).toHaveBeenCalledWith("theme", "light");
  } finally {
    stop();
  }
});

it("holds edits when policy is unavailable and publishes the latest on recovery", async () => {
  const stop = startLinkedAppearance("owner");
  try {
    await vi.advanceTimersByTimeAsync(0);
    mocks.getPolicy.mockRejectedValueOnce(new Error("offline"));
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    mocks.values.theme = "oled";
    for (const listener of mocks.listeners) listener();
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.setPreference).not.toHaveBeenCalled();
    expect(mocks.getPreferences).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(mocks.setPreference).toHaveBeenCalledExactlyOnceWith(
      "appearance",
      "theme",
      "oled",
      "owner",
      scope.account,
    );
  } finally {
    stop();
  }
});

it("publishes a later local theme edit once", async () => {
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(mocks.apply).toHaveBeenCalledWith("theme", "light"),
  );
  mocks.values.theme = "oled";
  for (const listener of mocks.listeners) listener();
  await vi.waitFor(() =>
    expect(mocks.setPreference).toHaveBeenCalledWith(
      "appearance",
      "theme",
      "oled",
      "owner",
      "source-crypto-account",
    ),
  );
  expect(mocks.setPreference).toHaveBeenCalledTimes(1);
  stop();
});

it("retries a failed local edit on the next poll", async () => {
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(mocks.apply).toHaveBeenCalledWith("theme", "light"),
  );
  mocks.setPreference.mockRejectedValueOnce(new Error("offline"));
  mocks.values.theme = "oled";
  for (const listener of mocks.listeners) listener();
  await vi.waitFor(() => expect(mocks.setPreference).toHaveBeenCalledTimes(1));
  await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
  expect(mocks.setPreference).toHaveBeenCalledTimes(2);
  stop();
});

it("keeps the originating owner on every appearance read and write", async () => {
  useAuth.setState({
    user: { id: "owner-a", username: "Owner", display_name: "Owner" },
  });
  const stop = startLinkedAppearance("owner-a");
  await vi.waitFor(() => expect(mocks.apply).toHaveBeenCalled());
  expect(mocks.getPolicy).toHaveBeenCalledWith("owner-a");
  expect(mocks.getPreferences).toHaveBeenCalledWith("appearance", "owner-a");
  mocks.values.theme = "oled";
  for (const listener of mocks.listeners) listener();
  await vi.waitFor(() =>
    expect(mocks.setPreference).toHaveBeenCalledWith(
      "appearance",
      "theme",
      "oled",
      "owner-a",
      "source-crypto-account",
    ),
  );
  stop();
});

it("does not apply a pending appearance read after the cryptographic account changes", async () => {
  let finish!: (records: unknown[]) => void;
  mocks.getPreferences.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const stop = startLinkedAppearance("owner");
  try {
    await vi.advanceTimersByTimeAsync(0);
    scope.account = "replacement-account";
    finish([
      { key: "theme", value: "light", revision: 10, device_id: "a".repeat(32) },
    ]);
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.apply).not.toHaveBeenCalled();
    mocks.values.theme = "oled";
    for (const listener of mocks.listeners) listener();
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});

it("prepares native shared preferences before issuing a pairing code", async () => {
  await publishAppearanceBeforeLink("owner");
  expect(mocks.reconcileSettings).toHaveBeenCalledWith(
    "owner",
    "source-crypto-account",
    true,
  );
});

it("reconciles native settings through the same account-bound appearance poll", async () => {
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(mocks.reconcileSettings).toHaveBeenCalledWith(
      "owner",
      "source-crypto-account",
    ),
  );
  stop();
});

it("refreshes native notification and ringtone presentation without echoing preferences", async () => {
  mocks.reconcileSettings.mockResolvedValue({
    calls_enabled: true,
    notifications: false,
    ringtone: "marimba",
    privacy_level: "custom",
    notification_preview: false,
    auto_lock_seconds: 60,
    lock_when_hidden: true,
    confirm_sensitive_copy: true,
    clipboard_clear_seconds: 30,
  });
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(useSettings.getState().ringtone).toBe("marimba"),
  );
  expect(useSettings.getState().notificationsEnabled).toBe(false);
  expect(useSettings.getState().privacy.auto_lock_seconds).toBe(60);
  expect(mocks.setPreference).not.toHaveBeenCalled();
  stop();
});

it("ignores native projection after a same-owner session replacement", async () => {
  let resolve!: (value: unknown) => void;
  mocks.reconcileSettings.mockImplementationOnce(
    () =>
      new Promise((finish) => {
        resolve = finish;
      }),
  );
  const stop = startLinkedAppearance("owner");
  await vi.advanceTimersByTimeAsync(0);
  useAuth.setState({ generation: 2 });
  resolve({ ringtone: "marimba", notifications: false });
  await vi.advanceTimersByTimeAsync(0);
  expect(useSettings.getState().ringtone).toBe("classic");
  expect(mocks.apply).not.toHaveBeenCalled();
  stop();
});

it("does not attribute legacy assets after the account changes during native source preparation", async () => {
  let finish!: () => void;
  mocks.reconcileSettings.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  const pending = publishAppearanceBeforeLink("owner");
  scope.account = "replacement-account";
  finish();
  await expect(pending).rejects.toThrow(/Account changed/);
  expect(mocks.preparePacks).not.toHaveBeenCalled();
  expect(mocks.prepareAvatars).not.toHaveBeenCalled();
  expect(mocks.seedPreference).not.toHaveBeenCalled();
});

it("refreshes late imported theme assets without publishing a new scalar preference", async () => {
  mocks.getPreferences.mockResolvedValue([
    { key: "theme", value: "custom.theme", revision: 10, device_id: "sibling" },
  ]);
  const stop = startLinkedAppearance("owner");
  await vi.waitFor(() =>
    expect(mocks.apply).toHaveBeenCalledWith("theme", "custom.theme"),
  );
  mocks.packValues = [{ id: "imported-theme" }];
  for (const listener of mocks.packListeners)
    listener({ packs: mocks.packValues });
  expect(mocks.refreshTheme).toHaveBeenCalledWith(true);
  expect(mocks.setPreference).not.toHaveBeenCalled();
  stop();
  expect(mocks.packListeners.size).toBe(0);
});

it("applies a valid remote language without echoing it as a local edit", async () => {
  mocks.getPreferences.mockResolvedValue([
    { key: "language", value: "es", revision: 10, device_id: "a".repeat(32) },
  ]);
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() => expect(i18n.language).toBe("es"));
    expect(mocks.setPreference).not.toHaveBeenCalled();
    expect(localStorage.getItem("mesh-talk-lang")).toBe("es");
    i18n.emit("languageChanged", "es");
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});
it("publishes an explicit local language change once and disposes its subscription", async () => {
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() => expect(mocks.apply).toHaveBeenCalled());
    setLanguage("ja");
    await vi.waitFor(() =>
      expect(mocks.setPreference).toHaveBeenCalledExactlyOnceWith(
        "appearance",
        "language",
        "ja",
        "owner",
        "source-crypto-account",
      ),
    );
  } finally {
    stop();
  }
  mocks.setPreference.mockClear();
  setLanguage("es");
  await vi.advanceTimersByTimeAsync(0);
  expect(mocks.setPreference).not.toHaveBeenCalled();
});
it("does not seed an implicit source locale as an account preference", async () => {
  await i18n.changeLanguage("ja");
  mocks.getPreferences.mockResolvedValue([]);
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).not.toHaveBeenCalled();
});

it("seeds only an explicitly stored source language and preserves canonical locale", async () => {
  mocks.getPreferences.mockResolvedValue([]);
  setLanguage("zh-Hant");
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).toHaveBeenCalledExactlyOnceWith(
    "appearance",
    "language",
    "zh-Hant",
    "owner",
    "source-crypto-account",
  );
  mocks.seedPreference.mockClear();
  mocks.getPreferences.mockResolvedValue([
    { key: "language", value: null, revision: 10, device_id: "a".repeat(32) },
  ]);
  await publishAppearanceBeforeLink("owner");
  expect(mocks.seedPreference).not.toHaveBeenCalled();
});
it("validates remote languages and resets a tombstone to canonical English", async () => {
  mocks.getPreferences.mockResolvedValue([
    { key: "language", value: "fr", revision: 10, device_id: "a".repeat(32) },
  ]);
  const stop = startLinkedAppearance("owner");
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(i18n.language).toBe("en");
    mocks.getPreferences.mockResolvedValue([
      { key: "language", value: "ja", revision: 11, device_id: "a".repeat(32) },
    ]);
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(i18n.language).toBe("ja");
    mocks.getPreferences.mockResolvedValue([
      { key: "language", value: null, revision: 12, device_id: "a".repeat(32) },
    ]);
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(i18n.language).toBe("en");
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});
it("rejects delayed locale imports and local events after the runtime account changes", async () => {
  let finish!: (records: unknown[]) => void;
  mocks.getPreferences.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const stop = startLinkedAppearance("owner");
  try {
    await vi.advanceTimersByTimeAsync(0);
    scope.account = "replacement-account";
    finish([
      { key: "language", value: "ja", revision: 10, device_id: "a".repeat(32) },
    ]);
    await vi.advanceTimersByTimeAsync(0);
    expect(i18n.language).toBe("en");
    setLanguage("es");
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});

it("revokes rendered private theme CSS when its account appearance lifecycle ends", () => {
  const stop = startLinkedAppearance("owner");
  mocks.refreshTheme.mockClear();
  stop();
  expect(mocks.refreshTheme).toHaveBeenCalledWith(true);
});

it.each(["wallpaper_enabled", "language", "theme"])(
  "preserves local %s edits during held remote theme hydration",
  async (key) => {
    let finish!: (ready: boolean) => void;
    mocks.prepareTheme.mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          finish = resolve;
        }),
    );
    mocks.getPreferences.mockResolvedValue([
      {
        category: "appearance",
        key: "theme",
        value: "remote.theme",
        revision: 10,
        device_id: "a".repeat(32),
      },
    ]);
    const stop = startLinkedAppearance("owner");
    try {
      await vi.waitFor(() =>
        expect(mocks.prepareTheme).toHaveBeenCalledWith("remote.theme"),
      );
      const value =
        key === "language" ? "ja" : key === "theme" ? "oled" : "off";
      if (key === "language") setLanguage("ja");
      else {
        mocks.values[key] = value;
        for (const listener of mocks.listeners) listener();
      }
      await vi.waitFor(() =>
        expect(mocks.setPreference).toHaveBeenCalledWith(
          "appearance",
          key,
          value,
          "owner",
          "source-crypto-account",
        ),
      );
      finish(true);
      for (let turn = 0; turn < 30; turn++) await Promise.resolve();
      if (key === "theme") {
        expect(mocks.values.theme).toBe("oled");
        expect(mocks.apply).not.toHaveBeenCalledWith("theme", "remote.theme");
      } else expect(mocks.apply).toHaveBeenCalledWith("theme", "remote.theme");
    } finally {
      finish(true);
      stop();
    }
  },
);

it("applies a hydrated remote theme without publishing feedback edits", async () => {
  mocks.getPreferences.mockResolvedValue([
    {
      category: "appearance",
      key: "theme",
      value: "remote.theme",
      revision: 10,
      device_id: "a".repeat(32),
    },
  ]);
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() =>
      expect(mocks.apply).toHaveBeenCalledWith("theme", "remote.theme"),
    );
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});

it("does not query appearance preferences for qualified sync-status invalidations", async () => {
  const { notifySyncInvalidation } = await import("../syncInvalidation");
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() => expect(mocks.getPreferences).toHaveBeenCalled());
    await vi.advanceTimersByTimeAsync(0);
    mocks.getPreferences.mockClear();
    notifySyncInvalidation({
      owner: "owner",
      kind: "state",
      scope: "sync_status",
    } as never);
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.getPreferences).not.toHaveBeenCalled();
    for (const scope of ["documents", "future-unknown", undefined]) {
      mocks.getPreferences.mockClear();
      notifySyncInvalidation({ owner: "owner", kind: "state", scope } as never);
      await vi.advanceTimersByTimeAsync(0);
      expect(mocks.getPreferences).toHaveBeenCalledOnce();
    }
  } finally {
    stop();
  }
});

it("recovers an offline private edit after restart and publishes it when sync returns", async () => {
  vi.stubGlobal("isTauri", true);
  const snapshot: { values: Record<string, string>; pending: string[] } = {
    values: {},
    pending: [],
  };
  const native = vi.fn(async (_cmd: string, args: unknown) => {
    const request = args as {
      owner: string;
      account: string;
      operation: { kind: string; key: string; value: string };
    };
    expect(request.owner).toBe("owner");
    expect(request.account).toBe(scope.account);
    const op = request.operation;
    if (op.kind === "edit") {
      snapshot.values[op.key] = op.value;
      snapshot.pending = [op.key];
    } else if (op.kind === "acknowledge") {
      if (snapshot.values[op.key] === op.value) snapshot.pending = [];
    }
    return structuredClone(snapshot);
  });
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
  try {
    mocks.getPolicy.mockResolvedValue({ appearance: false });
    const stop = startLinkedAppearance("owner");
    await vi.waitFor(() => expect(mocks.reconcileSettings).toHaveBeenCalled());
    mocks.values.theme = "offline.private";
    for (const listener of mocks.listeners) listener();
    await vi.waitFor(() => expect(snapshot.pending).toEqual(["theme"]));
    expect(mocks.setPreference).not.toHaveBeenCalled();
    stop();
    mocks.values.theme = "dark";
    mocks.getPolicy.mockResolvedValue({ appearance: true });
    const restart = startLinkedAppearance("owner");
    await vi.waitFor(() => expect(snapshot.pending).toEqual([]));
    expect(mocks.values.theme).toBe("offline.private");
    expect(mocks.setPreference).toHaveBeenCalledExactlyOnceWith(
      "appearance",
      "theme",
      "offline.private",
      "owner",
      scope.account,
    );
    restart();
  } finally {
    native.mockReset();
  }
});

it("keeps an edit made during private native hydration ahead of the stale snapshot", async () => {
  vi.stubGlobal("isTauri", true);
  let finish!: () => void;
  const native = vi.fn(async (_cmd: string, args: unknown) => {
    const op = (args as { operation: { kind: string } }).operation;
    if (op.kind === "read")
      await new Promise<void>((resolve) => {
        finish = resolve;
      });
    return { values: { theme: "old.private" }, pending: [] };
  });
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
  try {
    mocks.getPolicy.mockResolvedValue({ appearance: false });
    const stop = startLinkedAppearance("owner");
    await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
    mocks.values.theme = "oled";
    for (const listener of mocks.listeners) listener();
    finish();
    await vi.waitFor(() => expect(mocks.reconcileSettings).toHaveBeenCalled());
    expect(mocks.values.theme).toBe("oled");
    expect(mocks.prepareTheme).not.toHaveBeenCalledWith("old.private");
    stop();
  } finally {
    native.mockReset();
  }
});

it("seeds only the verified source library and local profile choices during native keep-source linking", async () => {
  vi.stubGlobal("isTauri", true);
  mocks.saved.add("wallpaper_enabled");
  mocks.packValues = [
    { id: "selected.pack", kind: "theme" },
    { id: "stickers", kind: "sticker" },
  ];
  mocks.getPreferences.mockResolvedValue([]);
  const native = vi.fn(async () => ({
    values: { theme: "selected.pack" },
    pending: [],
  }));
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
  await publishAppearanceBeforeLink("owner");
  expect(native).toHaveBeenCalledWith(
    "local_appearance",
    {
      owner: "owner",
      account: scope.account,
      operation: { kind: "import", values: { theme: "selected.pack" } },
    },
    undefined,
  );
  expect(mocks.seedPreference).toHaveBeenCalledWith(
    "appearance",
    "theme",
    "selected.pack",
    "owner",
    scope.account,
  );
});

it("retries a failed native edit and saves linked theme and language projections without echoing them", async () => {
  vi.stubGlobal("isTauri", true);
  let denied = true;
  const native = vi.fn(
    async (
      _cmd: string,
      args: { operation: { kind: string; key: string } },
    ) => {
      if (args.operation.kind === "edit" && denied) {
        denied = false;
        throw new Error("disk full");
      }
      return { values: { language: "ja" }, pending: [] };
    },
  );
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
  mocks.getPreferences.mockResolvedValue([
    { key: "theme", value: "light", revision: 1, device_id: "sibling" },
    { key: "language", value: null, revision: 1, device_id: "sibling" },
  ]);
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() =>
      expect(native).toHaveBeenCalledWith(
        "local_appearance",
        expect.objectContaining({
          operation: { kind: "project", key: "language", value: "en" },
        }),
        undefined,
      ),
    );
    expect(mocks.setPreference).not.toHaveBeenCalled();
    mocks.values.theme = "oled";
    for (const listener of mocks.listeners) listener();
    await vi.waitFor(() =>
      expect(mocks.chatError).toHaveBeenCalledWith({ error: "disk full" }),
    );
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    await vi.waitFor(() =>
      expect(native).toHaveBeenCalledWith(
        "local_appearance",
        expect.objectContaining({
          operation: { kind: "acknowledge", key: "theme", value: "oled" },
        }),
        undefined,
      ),
    );
  } finally {
    stop();
  }
});

it("revokes the previous private theme and ignores values superseded during native pack preparation", async () => {
  vi.stubGlobal("isTauri", true);
  mocks.values.theme = "retired.private";
  const native = vi.fn(async () => ({
    values: { theme: "new.private", language: "unsupported" },
    pending: [],
  }));
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
  mocks.getPolicy.mockResolvedValue({ appearance: false });
  mocks.prepareTheme.mockResolvedValue(false);
  const stop = startLinkedAppearance("owner");
  try {
    expect(mocks.values.theme).toBe("dark");
    await vi.waitFor(() => expect(mocks.reconcileSettings).toHaveBeenCalled());
    expect(mocks.prepareTheme).toHaveBeenCalledWith("new.private");
    expect(mocks.values.theme).toBe("dark");
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
});

it("rejects private snapshot read and asset replies that complete after sign-out", async () => {
  vi.stubGlobal("isTauri", true);
  for (const stage of ["installation", "profile", "theme"] as const) {
    let finish!: () => void;
    const native = vi.fn(async () => {
      if (stage === "profile")
        await new Promise<void>((resolve) => {
          finish = resolve;
        });
      return { values: { theme: "abandoned.private" }, pending: [] };
    });
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke: native });
    if (stage === "theme")
      mocks.prepareTheme.mockImplementationOnce(async () => {
        await new Promise<void>((resolve) => {
          finish = resolve;
        });
        return true;
      });
    const stop = startLinkedAppearance("owner");
    if (stage !== "installation")
      await vi.waitFor(() => expect(finish).toBeTypeOf("function"));
    stop();
    finish?.();
    await vi.advanceTimersByTimeAsync(0);
    expect(mocks.apply).not.toHaveBeenCalledWith("theme", "abandoned.private");
    expect(mocks.getPolicy).not.toHaveBeenCalled();
  }
});

it("reports local failures independently and retires retry after a newer write or logout", async () => {
  vi.stubGlobal("isTauri", true);
  const snapshot = { values: {}, pending: [] };
  let reject!: (error: Error) => void;
  let attempts = 0;
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke: vi.fn(async (_cmd: string, { operation, owner }) => {
      if (
        owner &&
        operation.kind === "edit" &&
        operation.key === "theme" &&
        ++attempts === 1
      )
        return new Promise((_, fail) => {
          reject = fail;
        });
      return snapshot;
    }),
  });
  mocks.getPolicy.mockResolvedValue({ appearance: false });
  const stop = startLinkedAppearance("owner");
  try {
    await vi.waitFor(() => expect(mocks.reconcileSettings).toHaveBeenCalled());
    mocks.values.theme = "oled";
    for (const notify of mocks.listeners) notify();
    await vi.waitFor(() => expect(reject).toBeDefined());
    expect(useAppearanceWrites.getState().theme).toMatchObject({
      state: "saving",
      value: "oled",
    });
    setLanguage("ja");
    reject(new Error("disk full"));
    await vi.waitFor(() =>
      expect(useAppearanceWrites.getState().language).toMatchObject({
        state: "saved",
        value: "ja",
      }),
    );
    const failure = useAppearanceWrites.getState().theme;
    if (failure?.state !== "failed") throw new Error("Missing theme error");
    failure.retry();
    failure.retry();
    await vi.waitFor(() =>
      expect(useAppearanceWrites.getState().theme?.state).toBe("saved"),
    );
    expect(attempts).toBe(2);
    expect(mocks.setPreference).not.toHaveBeenCalled();
  } finally {
    stop();
  }
  expect(useAppearanceWrites.getState().theme).toBeUndefined();
  expect(useAppearanceWrites.getState().language).toBeUndefined();
});

it.each(["preference read", "theme preparation"])(
  "drops remote appearance when policy changes during %s",
  async (stage) => {
    const { notifySyncInvalidation } = await import("../syncInvalidation");
    let resume!: () => void;
    const gate = new Promise<void>((resolve) => {
      resume = resolve;
    });
    const records = [
      {
        category: "appearance",
        key: "theme",
        value: "remote.theme",
        revision: 10,
        device_id: "a".repeat(32),
      },
    ];
    mocks.getPreferences.mockImplementationOnce(async () => {
      if (stage === "preference read") await gate;
      return records;
    });
    mocks.prepareTheme.mockImplementationOnce(async () => {
      await gate;
      return true;
    });
    const stop = startLinkedAppearance("owner");
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(mocks.getPreferences).toHaveBeenCalledOnce();
      if (stage === "theme preparation")
        expect(mocks.prepareTheme).toHaveBeenCalledOnce();
      mocks.getPolicy.mockResolvedValue({ appearance: false });
      notifySyncInvalidation({ owner: "owner", kind: "state" });
      resume();
      await vi.advanceTimersByTimeAsync(0);
      expect(mocks.apply).not.toHaveBeenCalled();
      expect(mocks.getPolicy).toHaveBeenCalledTimes(2);
      expect(mocks.getPreferences).toHaveBeenCalledOnce();
      mocks.getPolicy.mockResolvedValue({ appearance: true });
      notifySyncInvalidation({ owner: "owner", kind: "state" });
      await vi.advanceTimersByTimeAsync(0);
      expect(mocks.apply).toHaveBeenCalledWith("theme", "light");
    } finally {
      stop();
    }
  },
);
