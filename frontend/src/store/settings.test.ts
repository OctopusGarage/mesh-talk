import { describe, it, expect, vi, beforeEach } from "vitest";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { useSettings } from "./settings";
import { DEFAULT_RINGTONE } from "@/lib/ringtones";
import { useAuth } from "./auth";
import { registerRuntimeSnapshot } from "./ownership";
import { DEFAULT_SCREENSHOT_SHORTCUTS } from "@/lib/screenshotShortcuts";

it("retires a stalled initial settings read before a healthy retry", async () => {
  vi.useFakeTimers();
  let finish!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  let settled = false;
  const pending = useSettings
    .getState()
    .load()
    .then(() => {
      settled = true;
    });
  try {
    await vi.advanceTimersByTimeAsync(10_000);
    expect(settled).toBe(true);
    await pending;
    invoke.mockResolvedValueOnce({ calls_enabled: true });
    await useSettings.getState().load();
    finish({ calls_enabled: false });
    await vi.advanceTimersByTimeAsync(0);
    expect(useSettings.getState().callsEnabled).toBe(true);
  } finally {
    finish?.({});
    vi.useRealTimers();
  }
});

it("loads the account codec choice, ignores a stale read and resets on replacement", async () => {
  invoke.mockResolvedValueOnce({
    calls_enabled: true,
    group_voice_opus: false,
  });
  await useSettings.getState().load();
  expect(useSettings.getState().local.groupVoiceOpus).toBe(false);
  invoke.mockResolvedValueOnce({ calls_enabled: true, group_voice_opus: true });
  const pending = useSettings.getState().load();
  useSettings.getState().installLocal({ group_voice_opus: false });
  await pending;
  expect(useSettings.getState().local.groupVoiceOpus).toBe(false);
  useSettings.getState().setOwner("bob");
  expect(useSettings.getState().local.groupVoiceOpus).toBe(true);
});
it("loads device-local screenshot bindings and clears them when the owner changes", async () => {
  const shortcuts = { capture: "Alt+KeyB", capture_hidden: null, global: true };
  invoke.mockResolvedValue({ screenshot_shortcuts: shortcuts });
  await useSettings.getState().load();
  expect(useSettings.getState().screenshotShortcuts).toEqual(shortcuts);
  useSettings.getState().setOwner("bob");
  expect(useSettings.getState().screenshotShortcuts).toEqual(
    DEFAULT_SCREENSHOT_SHORTCUTS,
  );
  expect(useSettings.getState().screenshotRegistration.global_active).toBe(
    false,
  );
});

it("ignores registration status from a replaced login generation", async () => {
  let finish!: (status: unknown) => void;
  invoke.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const pending = useSettings.getState().syncScreenshotShortcuts();
  useAuth.setState({ generation: 2 });
  finish({ global_active: true, generation: 17, error: null });
  await pending;
  expect(useSettings.getState().screenshotRegistration.global_active).toBe(
    false,
  );
});

beforeEach(() => {
  registerRuntimeSnapshot(() => ({ runEpoch: 0, identityEpoch: 0 }));
  invoke.mockReset();
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 0,
  });
  useSettings.getState().setOwner(null);
  useSettings.getState().setOwner("alice");
  useSettings.setState({ callsEnabled: false, ringtone: DEFAULT_RINGTONE });
});

it("restores local relay consent and protects a later withdrawal against stale reads", async () => {
  invoke.mockResolvedValueOnce({ calls_enabled: true, voice_relay: "auto" });
  await useSettings.getState().load();
  expect(useSettings.getState().voiceRelay).toBe("auto");
  let finish!: (v: unknown) => void;
  invoke.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const pending = useSettings.getState().load();
  useSettings.getState().setCallsEnabled(true, "off");
  finish({ calls_enabled: true, voice_relay: "always" });
  await pending;
  expect(useSettings.getState().voiceRelay).toBe("off");
  useSettings.getState().setCallsEnabled(true, "always");
  useSettings.getState().setOwner("bob");
  expect(useSettings.getState().voiceRelay).toBe("off");
});

it("does not install an old owner's delayed settings", async () => {
  let finish!: (value: {
    calls_enabled: boolean;
    ringtone: string;
    notifications: boolean;
  }) => void;
  invoke.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const pending = useSettings.getState().load();
  useAuth.setState({
    user: { id: "bob", username: "bob", display_name: "Bob" },
    generation: 1,
  });
  useSettings.getState().setOwner("bob");
  finish({ calls_enabled: true, ringtone: "marimba", notifications: true });
  await pending;
  expect(useSettings.getState().callsEnabled).toBe(false);
  expect(useSettings.getState().ringtone).toBe(DEFAULT_RINGTONE);
  expect(useSettings.getState().notificationsEnabled).toBeNull();
});

describe("useSettings.load", () => {
  it("maps calls_enabled and the (valid) ringtone from persisted settings", async () => {
    invoke.mockResolvedValue({
      calls_enabled: true,
      ringtone: "marimba",
      notifications: false,
    });
    await useSettings.getState().load();
    expect(useSettings.getState().notificationsEnabled).toBe(false);
    expect(useSettings.getState().callsEnabled).toBe(true);
    expect(useSettings.getState().ringtone).toBe("marimba");
  });

  it("coerces an unknown persisted ringtone to the default", async () => {
    invoke.mockResolvedValue({ calls_enabled: false, ringtone: "garbage" });
    await useSettings.getState().load();
    expect(useSettings.getState().ringtone).toBe(DEFAULT_RINGTONE);
  });

  it("keeps safe defaults when settings can't be read (node not up yet)", async () => {
    invoke.mockRejectedValue(new Error("not started"));
    await useSettings.getState().load();
    expect(useSettings.getState().callsEnabled).toBe(false);
    expect(useSettings.getState().ringtone).toBe(DEFAULT_RINGTONE);
  });
});

describe("useSettings setters", () => {
  it("setCallsEnabled / setRingtone update state reactively", () => {
    useSettings.getState().setCallsEnabled(true);
    useSettings.getState().setRingtone("digital");
    expect(useSettings.getState().callsEnabled).toBe(true);
    expect(useSettings.getState().ringtone).toBe("digital");
  });
});

it("loads every presentation privacy field and restores safe defaults on owner replacement", async () => {
  const privacy = {
    privacy_level: "custom" as const,
    notification_preview: false,
    auto_lock_seconds: 120,
    lock_when_hidden: true,
    confirm_sensitive_copy: true,
    clipboard_clear_seconds: 45,
  };
  invoke.mockResolvedValue({
    calls_enabled: false,
    ringtone: "digital",
    ...privacy,
  });
  await useSettings.getState().load();
  expect(useSettings.getState().privacy).toEqual(privacy);
  useSettings.getState().setOwner("bob");
  expect(useSettings.getState().privacy).toEqual({
    privacy_level: "balanced",
    notification_preview: true,
    auto_lock_seconds: 0,
    lock_when_hidden: false,
    confirm_sensitive_copy: false,
    clipboard_clear_seconds: 0,
  });
});

it("does not install delayed settings after the same local owner adopts another account", async () => {
  let runtime = { runEpoch: 1, identityEpoch: 1, accountId: "old-account" };
  registerRuntimeSnapshot(() => runtime);
  let finish!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const pending = useSettings.getState().load();
  runtime = { ...runtime, identityEpoch: 2, accountId: "adopted-account" };
  finish({ calls_enabled: true, ringtone: "marimba", notifications: true });
  await pending;
  expect(useSettings.getState().callsEnabled).toBe(false);
  expect(useSettings.getState().ringtone).toBe(DEFAULT_RINGTONE);
});

it("serializes group toggles and preserves sibling groups", async () => {
  let saved: string[] = [];
  invoke.mockImplementation(async (command, args) => {
    if (command === "set_app_settings") saved = args.settings.muted_groups;
    return command === "get_app_settings"
      ? { muted_groups: [...saved] }
      : undefined;
  });
  await Promise.all([
    useSettings.getState().setGroupMuted("one", true),
    useSettings.getState().setGroupMuted("two", true),
  ]);
  expect(useSettings.getState().mutedGroups).toEqual(["one", "two"]);
});
it("does not publish rejected preferences and allows retry", async () => {
  invoke.mockRejectedValueOnce(new Error("disk full"));
  await expect(
    useSettings.getState().setGroupMuted("one", true),
  ).rejects.toThrow("disk full");
  expect(useSettings.getState().mutedGroups).toEqual([]);
  invoke.mockImplementation(async (command) =>
    command === "get_app_settings" ? {} : undefined,
  );
  await useSettings.getState().setGroupMuted("two", true);
  expect(useSettings.getState().mutedGroups).toEqual(["two"]);
});
it("rejects a queued group preference when its owner retires", async () => {
  const pending = useSettings.getState().setGroupMuted("one", true);
  useAuth.setState({ generation: 1 });
  await expect(pending).rejects.toThrow("Settings session changed");
  expect(invoke).not.toHaveBeenCalled();
});

it("preserves persisted groups before initial load and rejects its delayed snapshot", async () => {
  let finish!: (value: unknown) => void;
  let saved = ["old"];
  invoke.mockImplementation(async (command, args) => {
    if (command === "set_app_settings") saved = args.settings.muted_groups;
    return command === "get_app_settings"
      ? { muted_groups: [...saved] }
      : undefined;
  });
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const loading = useSettings.getState().load();
  await useSettings.getState().setGroupMuted("new", true);
  expect(saved).toEqual(["old", "new"]);
  finish({ muted_groups: ["old"] });
  await loading;
  expect(useSettings.getState().mutedGroups).toEqual(["old", "new"]);
});

it("restores chat layout for this profile and clears it on owner replacement", async () => {
  const layout = {
    chat_message_side: "left",
    chat_message_spacing: "compact",
    chat_text_size: "larger",
  };
  invoke.mockResolvedValue(layout);
  await useSettings.getState().load();
  expect(useSettings.getState().chatLayout).toEqual(layout);
  useSettings.getState().setOwner("bob");
  expect(useSettings.getState().chatLayout).toEqual({
    chat_message_side: "right",
    chat_message_spacing: "comfortable",
    chat_text_size: "standard",
  });
});

it("keeps an acknowledged layout when an earlier startup read completes late", async () => {
  let finish!: (value: object) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const loading = useSettings.getState().load();
  const selected = {
    chat_message_side: "left",
    chat_message_spacing: "compact",
    chat_text_size: "large",
  } as const;
  useSettings.getState().setChatLayout(selected);
  finish({});
  await loading;
  expect(useSettings.getState().chatLayout).toEqual(selected);
});

it("keeps expiry by conversation across reload, clear and account changes", async () => {
  let saved: Record<string, number> = {};
  invoke.mockImplementation(async (command, args) => {
    if (command === "set_app_settings") saved = args.patch.conversation_expiry;
    return command === "get_app_settings"
      ? { conversation_expiry: { ...saved } }
      : undefined;
  });
  const { setChatExpiry, setOwner, load } = useSettings.getState();
  await Promise.all([
    setChatExpiry("channel:a", 60000),
    setChatExpiry("account:a", 300000),
  ]);
  expect(saved).toEqual({ "channel:a": 60000, "account:a": 300000 });
  setOwner("bob");
  expect(useSettings.getState().expiryByChat).toEqual({});
  setOwner("alice");
  await load();
  expect(useSettings.getState().expiryByChat).toEqual(saved);
  invoke.mockRejectedValueOnce(new Error("disk full"));
  await expect(setChatExpiry("account:a", null)).rejects.toThrow("disk full");
  expect(useSettings.getState().expiryByChat["account:a"]).toBe(300000);
  await setChatExpiry("account:a", null);
  expect(saved).toEqual({ "channel:a": 60000 });
});

it("drops queued, reading and acknowledged send timer edits after their owner changes", async () => {
  const { setChatExpiry, setOwner } = useSettings.getState();
  const queued = setChatExpiry("account:a", 1000);
  setOwner("bob");
  await expect(queued).rejects.toThrow("Settings session changed");
  expect(invoke).not.toHaveBeenCalled();
  setOwner("alice");
  let read!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        read = resolve;
      }),
  );
  const reading = setChatExpiry("account:a", 1000);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(1));
  setOwner("bob");
  read({});
  await expect(reading).rejects.toThrow("Settings session changed");
  expect(invoke).toHaveBeenCalledTimes(1);
  setOwner("alice");
  let ack!: () => void;
  invoke.mockResolvedValueOnce({}).mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        ack = resolve;
      }),
  );
  const writing = setChatExpiry("account:a", 1000);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(3));
  setOwner("bob");
  ack();
  await writing;
  expect(useSettings.getState().expiryByChat).toEqual({});
});

it("restores personal chat folding per profile and ignores a read older than a saved choice", async () => {
  const state = useSettings.getState();
  invoke.mockResolvedValueOnce({ personal_chat_collapsed: true });
  await state.load();
  expect(useSettings.getState().personalCollapsed).toBe(true);
  let finish!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const stale = state.load();
  invoke
    .mockResolvedValueOnce({ personal_chat_collapsed: true })
    .mockResolvedValueOnce(undefined);
  await state.savePersonalCollapsed(false);
  expect(invoke).toHaveBeenCalledWith(
    "set_app_settings",
    expect.objectContaining({
      owner: "alice",
      patch: { personal_chat_collapsed: false },
    }),
  );
  finish({ personal_chat_collapsed: true });
  await stale;
  expect(useSettings.getState().personalCollapsed).toBe(false);
  invoke
    .mockResolvedValueOnce({})
    .mockRejectedValueOnce(new Error("disk full"));
  await expect(state.savePersonalCollapsed(true)).rejects.toThrow();
  expect(useSettings.getState().personalCollapsed).toBe(false);
  invoke.mockResolvedValueOnce({}).mockResolvedValueOnce(undefined);
  await state.savePersonalCollapsed(true);
  expect(useSettings.getState().personalCollapsed).toBe(true);
  state.setOwner("bob");
  expect(useSettings.getState().personalCollapsed).toBe(false);
});

it("does not install a late personal sidebar save into another login", async () => {
  let finish!: () => void;
  invoke.mockResolvedValueOnce({}).mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  const saving = useSettings.getState().savePersonalCollapsed(true);
  await vi.waitFor(() => expect(finish).toBeDefined());
  useAuth.setState({ generation: 2 });
  finish();
  await saving;
  expect(useSettings.getState().personalCollapsed).toBe(false);
});

it("rejects a personal sidebar write for a different settings owner", async () => {
  const previous = useSettings.getState().owner;
  try {
    useSettings.setState({ owner: "other-profile" });
    await expect(
      useSettings.getState().savePersonalCollapsed(true),
    ).rejects.toThrow("Settings session changed");
    expect(invoke).not.toHaveBeenCalledWith(
      "set_app_settings",
      expect.anything(),
    );
  } finally {
    useSettings.setState({ owner: previous });
  }
});

it("keeps navigation choices local, rejects stale loads and rolls back failed changes", async () => {
  const store = useSettings.getState();
  invoke.mockResolvedValueOnce({
    workspace_navigation: "labels",
    compact_split_navigation: false,
    workspace_order: ["favorites", "forum"],
    conversation_list_collapsed: true,
  });
  await store.load();
  expect(useSettings.getState()).toMatchObject({
    navigationMode: "labels",
    compactSplitNavigation: false,
    workspaceOrder: ["favorites", "forum"],
    conversationListCollapsed: true,
  });
  let resolve!: (value: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((r) => {
        resolve = r;
      }),
  );
  const reading = store.load();
  invoke.mockResolvedValueOnce({}).mockResolvedValueOnce(undefined);
  const save = store.saveNavigation({ workspace_navigation: "icons" });
  expect(useSettings.getState().navigationMode).toBe("icons");
  expect(
    await store.saveNavigation({
      workspace_navigation: "hidden",
      workspace_order: [],
      conversation_list_collapsed: false,
    }),
  ).toBe(false);
  expect(await save).toBe(true);
  expect(invoke).toHaveBeenCalledWith(
    "set_app_settings",
    expect.objectContaining({
      owner: "alice",
      patch: { workspace_navigation: "icons" },
    }),
  );
  resolve({ workspace_navigation: "auto" });
  await reading;
  expect(useSettings.getState().navigationMode).toBe("icons");
  invoke
    .mockResolvedValueOnce({})
    .mockRejectedValueOnce(new Error("disk full"));
  expect(
    await store.saveNavigation({
      workspace_navigation: "hidden",
      workspace_order: [],
      conversation_list_collapsed: false,
    }),
  ).toBe(false);
  expect(useSettings.getState()).toMatchObject({
    navigationMode: "icons",
    navigationSaving: false,
    navigationError: "disk full",
    workspaceOrder: ["favorites", "forum"],
    conversationListCollapsed: true,
  });
  useAuth.setState({ generation: 1 });
  store.setOwner("alice");
  expect(useSettings.getState().navigationError).toBe("");
  store.setOwner("bob");
  expect(useSettings.getState()).toMatchObject({
    navigationMode: "auto",
    compactSplitNavigation: true,
    conversationListCollapsed: false,
    workspaceOrder: ["forum", "moments", "drive", "favorites"],
    navigationError: "",
  });
});

it("drops late navigation writes when another profile takes over", async () => {
  useSettings.setState({ preferenceState: "loaded" });
  let finish!: () => void;
  invoke.mockResolvedValueOnce({}).mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  const saving = useSettings
    .getState()
    .saveNavigation({ workspace_navigation: "hidden" });
  await vi.waitFor(() => expect(finish).toBeDefined());
  useSettings.getState().setOwner("bob");
  finish();
  expect(await saving).toBe(false);
  expect(useSettings.getState()).toMatchObject({
    owner: "bob",
    navigationMode: "auto",
    navigationSaving: false,
    navigationError: "",
  });
});

it.each(["login", "identity"])(
  "retires optimistic navigation when the same owner's %s changes",
  async (kind) => {
    useSettings.setState({ preferenceState: "loaded" });
    const runtime = { runEpoch: 0, identityEpoch: 0 };
    registerRuntimeSnapshot(() => ({ ...runtime }));
    let finish!: () => void;
    invoke.mockResolvedValueOnce({}).mockImplementationOnce(
      () =>
        new Promise<void>((resolve, reject) => {
          finish = () =>
            kind === "login" ? resolve() : reject(new Error("retired write"));
        }),
    );
    const saving = useSettings
      .getState()
      .saveNavigation({ workspace_navigation: "hidden" });
    await vi.waitFor(() => expect(finish).toBeDefined());
    if (kind === "login") useAuth.setState({ generation: 1 });
    else runtime.identityEpoch++;
    useSettings.getState().setOwner("alice");
    expect(useSettings.getState()).toMatchObject({
      navigationSaving: false,
      navigationMode: "auto",
    });
    invoke.mockResolvedValueOnce({ workspace_navigation: "labels" });
    await useSettings.getState().load();
    finish();
    expect(await saving).toBe(false);
    expect(useSettings.getState()).toMatchObject({
      navigationMode: "labels",
      navigationError: "",
      navigationSaving: false,
    });
  },
);

it("blocks navigation writes during initial load and retires an edit before native dispatch", async () => {
  const store = useSettings.getState();
  expect(await store.saveNavigation({ workspace_navigation: "icons" })).toBe(
    false,
  );
  expect(invoke).not.toHaveBeenCalled();
  const runtime = { runEpoch: 1, identityEpoch: 1 };
  registerRuntimeSnapshot(() => ({ ...runtime }));
  invoke.mockResolvedValueOnce({
    workspace_order: ["drive"],
    conversation_list_collapsed: true,
  });
  await store.load();
  let finish!: (s: unknown) => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const pending = store.saveNavigation({ workspace_navigation: "icons" });
  await vi.waitFor(() => expect(finish).toBeDefined());
  runtime.runEpoch++;
  store.setOwner("alice");
  finish({});
  expect(await pending).toBe(false);
  expect(invoke).not.toHaveBeenCalledWith(
    "set_app_settings",
    expect.anything(),
  );
  expect(useSettings.getState()).toMatchObject({
    preferenceState: "loading",
    workspaceOrder: ["forum", "moments", "drive", "favorites"],
    conversationListCollapsed: false,
    local: { features: { drive: false, forum: false } },
    navigationSaving: false,
  });
});

it("releases navigation after a stalled preparatory read without a late write", async () => {
  vi.useFakeTimers();
  try {
    useSettings.setState({ preferenceState: "loaded" });
    let finish!: (value: unknown) => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const save = () =>
      useSettings.getState().saveNavigation({ workspace_navigation: "icons" });
    const pending = save();
    await vi.advanceTimersByTimeAsync(10000);
    expect(await pending).toBe(false);
    expect(useSettings.getState()).toMatchObject({
      navigationMode: "auto",
      navigationSaving: false,
      navigationError: "Native read timed out",
    });
    finish({});
    await vi.advanceTimersByTimeAsync(1);
    expect(invoke).toHaveBeenCalledTimes(1);
    invoke.mockResolvedValueOnce({}).mockResolvedValueOnce(undefined);
    expect(await save()).toBe(true);
  } finally {
    vi.useRealTimers();
  }
});

it("requires a fresh read after replacing a loaded runtime for the same user", async () => {
  const store = useSettings.getState();
  invoke.mockResolvedValueOnce({ workspace_navigation: "icons" });
  await store.load();
  useAuth.setState({ generation: 1 });
  store.setOwner("alice");
  invoke.mockRejectedValueOnce(new Error("offline"));
  await store.load();
  expect(useSettings.getState()).toMatchObject({
    preferenceState: "failed",
    navigationMode: "auto",
    local: { features: { forum: false, drive: false } },
  });
  expect(await store.saveNavigation({ workspace_navigation: "hidden" })).toBe(
    false,
  );
  expect(invoke).toHaveBeenCalledTimes(2);
  invoke.mockResolvedValueOnce({ workspace_navigation: "labels" });
  await store.load();
  expect(useSettings.getState()).toMatchObject({
    preferenceState: "loaded",
    navigationMode: "labels",
  });
});
it.each([true, false])(
  "keeps a delayed writer exclusive through readback and settlement (%s)",
  async (success) => {
    vi.useFakeTimers();
    try {
      useSettings.setState({ preferenceState: "loaded" });
      let finish!: () => void;
      invoke.mockResolvedValueOnce({}).mockImplementationOnce(
        () =>
          new Promise((resolve, reject) => {
            finish = () =>
              success ? resolve(undefined) : reject(new Error("disk full"));
          }),
      );
      const store = useSettings.getState();
      const pending = store.saveNavigation({ workspace_navigation: "icons" });
      await vi.advanceTimersByTimeAsync(15000);
      expect(useSettings.getState().navigationDelayed).toBe(true);
      invoke.mockResolvedValueOnce({ workspace_navigation: "auto" });
      await store.checkNavigation();
      expect(useSettings.getState()).toMatchObject({
        navigationMode: "auto",
        navigationSaving: true,
      });
      expect(
        await store.saveNavigation({ workspace_navigation: "hidden" }),
      ).toBe(false);
      expect(invoke).toHaveBeenCalledTimes(3);
      finish();
      expect(await pending).toBe(success);
      expect(useSettings.getState()).toMatchObject({
        navigationSaving: false,
        navigationDelayed: false,
        navigationMode: success ? "icons" : "auto",
      });
    } finally {
      vi.useRealTimers();
    }
  },
);
it("retires optional features installed from a dialog before startup completes", async () => {
  const store = useSettings.getState();
  store.installLocal({
    optional_features: { ...store.local.features, forum: true, drive: true },
  });
  expect(useSettings.getState().local.features.forum).toBe(true);
  useAuth.setState({ generation: 1 });
  store.setOwner("alice");
  invoke.mockRejectedValueOnce(new Error("offline"));
  await store.load();
  expect(useSettings.getState()).toMatchObject({
    preferenceState: "failed",
    local: { features: { forum: false, drive: false } },
  });
});
