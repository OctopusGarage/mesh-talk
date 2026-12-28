// @vitest-environment jsdom
import { act, createElement, useContext } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { TrayDestination } from "@/lib/trayNavigation";
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
const probes = vi.hoisted(() => ({
  tasks: [] as Array<{
    decode: ReturnType<typeof deferred>;
    commit: ReturnType<typeof deferred>;
    pending: Promise<void>;
    settled: boolean;
    committing: boolean;
    wallpaper: string | null;
  }>,
  invoke: vi.fn(),
  trayHandled: vi.fn(async () => {}),
  locked: vi.fn<() => void>(),
  listenHandlers: [] as Array<
    (event: { payload: string | [string, number] }) => void
  >,
  listenResult: null as Promise<() => void> | null,
  listenUnlisten: vi.fn(),
}));
vi.mock("@/features/help/HelpDialog", () => ({
  HelpDialog: () => createElement("div", { "data-testid": "help-dialog" }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: probes.invoke,
  isTauri: () => false,
}));
vi.mock("@tauri-apps/api/event", () => ({
  emit: probes.trayHandled,
  listen: vi.fn(
    (
      event: string,
      handler: (event: { payload: string | [string, number] }) => void,
    ) => {
      if (event === "app-locked")
        probes.locked.mockImplementation(() => handler({ payload: "" }));
      if (event === "tray-navigate") probes.listenHandlers.push(handler);
      return probes.listenResult ?? Promise.resolve(probes.listenUnlisten);
    },
  ),
}));
// A replacement page with no chat internals must inherit the unlocked session.
vi.mock("@/features/chat/ChatApp", () => ({
  ChatApp() {
    const session = useContext(SessionContext);
    const tray = useContext(TrayDestination);
    return session
      ? createElement(
          "output",
          {
            "data-testid": "session-owner",
            "data-destination": tray?.target,
            onClick: tray?.acknowledge,
          },
          [session.owner, session.account, session.generation].join("/"),
        )
      : null;
  },
}));
vi.mock("@/features/chat/AboutDialog", () => ({
  AboutDialog: ({
    open,
    onOpenChange,
  }: {
    open?: boolean;
    onOpenChange?: (open: boolean) => void;
  }) =>
    open
      ? createElement(
          "button",
          {
            "data-testid": "about-dialog",
            onClick: () => onOpenChange?.(false),
          },
          "About",
        )
      : null,
}));
vi.mock("@/features/auth/LoginScreen", () => ({
  LoginScreen: ({ onHelp }: { onHelp: () => void }) =>
    createElement("button", { id: "login-help", onClick: onHelp }, "Help"),
}));
vi.mock("@/features/auth/SensitiveVerificationDialog", () => ({
  SensitiveVerificationDialog: () => null,
}));
vi.mock("@/components/WindowControls", () => ({ WindowControls: () => null }));
vi.mock("@/lib/linkedDevices/appearance", () => ({
  startLinkedAppearance: () => () => {},
}));
vi.mock("@/lib/initialPresentation", async (original) => {
  const actual = await original<typeof import("@/lib/initialPresentation")>();
  return {
    ...actual,
    prepareInitialPresentation: (
      ...args: Parameters<typeof actual.prepareInitialPresentation>
    ) => {
      const decode = deferred(),
        commit = deferred();
      const task = {
        wallpaper: args[0],
        decode,
        commit,
        pending: Promise.resolve(),
        settled: false,
        committing: false,
      };
      task.pending = actual
        .prepareInitialPresentation(args[0], args[1], {
          ...args[2],
          decode: () => decode.promise,
          commit: () => {
            task.committing = true;
            return commit.promise;
          },
        })
        .finally(() => {
          task.settled = true;
        });
      probes.tasks.push(task);
      return task.pending;
    },
  };
});
import App from "./App";
import { SessionContext } from "@/features/chat/translationSession";
import { useAppBrand } from "@/lib/appIconTheme";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePacks } from "@/store/packs";
import { useTheme } from "@/lib/theme";
import { useAvatars } from "@/store/avatars";
import { useSettings } from "@/store/settings";
import { useAppLock } from "@/store/appLock";
import { useCalls } from "@/store/calls";
let mounted = false;
let root: Root;
let host: HTMLDivElement;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  probes.tasks = [];
  probes.listenHandlers = [];
  probes.listenResult = null;
  probes.listenUnlisten.mockClear();
  probes.invoke.mockReset();
  probes.invoke.mockResolvedValue(null);
  useAppBrand.setState({ text: null, brandSrc: null, imageWait: null });
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 7,
    booting: false,
    loggingOut: false,
    tryAutoLogin: vi.fn(async () => {}),
  });
  useChat.setState({
    myAccountId: "account",
    unreadOwner: "alice",
    runEpoch: 3,
    identityEpoch: 4,
    start: () => () => {},
  });
  usePacks.setState({
    scope: { owner: "alice", account: "account", session: "7:3" },
    loaded: true,
    preparedThemeId: "fixture-theme",
    selectedTheme: {
      format: 1,
      id: "fixture-theme",
      version: "1.0.0",
      name: "Fixture",
      kind: "theme",
      base: "light",
      colors: {},
      wallpaper: "fixture:wallpaper",
    },
    packs: [
      {
        format: 1,
        id: "fixture-theme",
        version: "1.0.0",
        name: "Fixture",
        kind: "theme",
        base: "light",
        colors: {},
      },
      {
        format: 1,
        id: "replacement-theme",
        version: "1.0.0",
        name: "Replacement",
        kind: "theme",
        base: "dark",
        colors: {},
      },
    ],
  });
  useTheme.setState({
    theme: "fixture-theme",
    wallpaperEnabled: true,
    packWallpaperIds: {},
  });
  useAvatars.setState({ setOwner: () => {}, load: async () => true });
  useSettings.setState({
    setOwner: () => {},
    owner: "alice",
    preferenceState: "loaded",
    privacy: {
      ...useSettings.getState().privacy,
      auto_lock_seconds: 0,
      lock_when_hidden: false,
    },
  });
  useAppLock.setState({
    locked: false,
    refresh: async () => {},
    lock: vi.fn(async () => {}),
  });
  useCalls.setState({ phase: "idle" });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  mounted = true;
  await act(async () => root.render(createElement(App)));
  expect(probes.tasks).toHaveLength(1);
  expect(probes.tasks[0].wallpaper).toBe("fixture:wallpaper");
});
afterEach(async () => {
  if (mounted) await act(async () => root.unmount());
  mounted = false;
  await act(async () => {
    for (const task of probes.tasks) {
      task.decode.resolve();
      task.commit.resolve();
    }
    await Promise.all(probes.tasks.map((task) => task.pending));
  });
  host.remove();
  useAppBrand.setState({ text: null, brandSrc: null, imageWait: null });
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
const acknowledgements = () =>
  probes.invoke.mock.calls.filter(
    ([command]) => command === "initial_presentation_ready",
  );
it.each(["decode", "commit"] as const)(
  "App retires its actual presentation during %s before acknowledging",
  async (phase) => {
    const old = probes.tasks[0];
    if (phase === "commit") {
      await act(async () => old.decode.resolve());
      expect(old.committing).toBe(true);
    }
    await act(async () => useAuth.setState({ generation: 8 }));
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(acknowledgements()).toHaveLength(0);
    expect(old.settled).toBe(false);
    await act(async () => {
      old.decode.resolve();
      old.commit.resolve();
      await old.pending;
    });
    expect(old.settled).toBe(true);
    expect(acknowledgements()).toHaveLength(0);
    expect(useAuth.getState().generation).toBe(8);
  },
);
it("App replacement presentation can finish before the retired decode without adopting its acknowledgement", async () => {
  const old = probes.tasks[0];
  await act(async () => {
    usePacks.setState({
      preparedThemeId: "replacement-theme",
      selectedTheme: {
        format: 1,
        id: "replacement-theme",
        version: "1.0.0",
        name: "Replacement",
        kind: "theme",
        base: "dark",
        colors: {},
        wallpaper: "fixture:replacement",
      },
    });
    useTheme.setState({ theme: "replacement-theme" });
  });
  expect(probes.tasks).toHaveLength(2);
  const replacement = probes.tasks[1];
  expect(replacement.wallpaper).toBe("fixture:replacement");
  await act(async () => {
    replacement.decode.resolve();
    replacement.commit.resolve();
    await replacement.pending;
  });
  expect(acknowledgements()).toHaveLength(1);
  expect(old.settled).toBe(false);
  await act(async () => {
    old.decode.resolve();
    old.commit.resolve();
    await old.pending;
  });
  expect(acknowledgements()).toHaveLength(1);
  expect(useTheme.getState().theme).toBe("replacement-theme");
});
it("App acknowledges the current presentation only after both real task phases settle", async () => {
  const task = probes.tasks[0];
  await act(async () => task.decode.resolve());
  expect(task.committing).toBe(true);
  expect(acknowledgements()).toHaveLength(0);
  await act(async () => {
    task.commit.resolve();
    await task.pending;
  });
  expect(acknowledgements()).toHaveLength(1);
});

it("updates the window title, handles entry-screen About navigation, and reflects brand text when locked", async () => {
  await act(async () => {
    useAuth.setState({ user: null });
    useAppBrand.setState({ text: "Ball Talk" });
  });
  expect(document.title).toBe("Ball Talk");
  expect(probes.listenHandlers.length).toBeGreaterThan(0);
  const emitTray = (payload: string) =>
    act(async () => {
      for (const handler of probes.listenHandlers) handler({ payload });
    });
  await emitTray("other");
  expect(host.querySelector('[data-testid="about-dialog"]')).toBeNull();
  await emitTray("about");
  expect(host.querySelector('[data-testid="about-dialog"]')).not.toBeNull();
  await emitTray("help");
  expect(host.querySelector('[data-testid="help-dialog"]')).not.toBeNull();
  expect(host.querySelector('[data-testid="about-dialog"]')).toBeNull();

  await act(async () => {
    useAuth.setState({
      user: { id: "alice", username: "alice", display_name: "Alice" },
    });
    useAppLock.setState({ locked: true });
  });
  expect(
    host.querySelector('[data-testid="lock-screen"]')?.textContent,
  ).toContain("Ball Talk is locked");
  await emitTray("about");
  expect(host.querySelector('[data-testid="about-dialog"]')).not.toBeNull();

  await act(async () => useAppBrand.setState({ text: null }));
  expect(document.title).toBe("Mesh-Talk");
  await act(async () => root.unmount());
  mounted = false;
  await emitTray("about");
  expect(probes.listenUnlisten).toHaveBeenCalled();
});

it("App retires the actual effect on unmount before the held task completes", async () => {
  const old = probes.tasks[0];
  await act(async () => root.unmount());
  mounted = false;
  expect(old.settled).toBe(false);
  await act(async () => {
    old.decode.resolve();
    old.commit.resolve();
    await old.pending;
  });
  expect(old.settled).toBe(true);
  expect(acknowledgements()).toHaveLength(0);
});

const callsFor = (command: string) =>
  probes.invoke.mock.calls.filter(([name]) => name === command);

it("presentation-only account updates do not republish activity or call state", async () => {
  const activity = callsFor("note_activity").length;
  const callState = callsFor("set_call_active").length;
  expect(activity).toBeGreaterThan(0);
  await act(async () => {
    useAuth.setState((state) => ({
      user: { ...state.user!, display_name: "Alice renamed" },
    }));
  });
  expect(callsFor("note_activity")).toHaveLength(activity);
  expect(callsFor("set_call_active")).toHaveLength(callState);
});

it("account metadata refresh cannot postpone the actual inactivity deadline", async () => {
  await act(async () => {
    useSettings.setState((state) => ({
      privacy: { ...state.privacy, auto_lock_seconds: 5 },
    }));
  });
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  await act(async () => {
    useAuth.setState((state) => ({ user: { ...state.user! } }));
  });
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(useAppLock.getState().lock).toHaveBeenCalledOnce();
});

it("rechecks on visibility return without covering a manual-lock session", async () => {
  const hidden = vi.spyOn(document, "hidden", "get");
  const refresh = vi.fn().mockResolvedValue(undefined);
  try {
    await act(async () => useAppLock.setState({ refresh }));
    hidden.mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
    expect(refresh).not.toHaveBeenCalled();
    expect(document.body.hasAttribute("data-checking-lock")).toBe(false);
    hidden.mockReturnValue(false);
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      expect(document.body.hasAttribute("data-checking-lock")).toBe(false);
    });
    expect(refresh).toHaveBeenCalledOnce();
  } finally {
    hidden.mockRestore();
  }
});

it("keeps focus and selection through ordinary foreground checks", async () => {
  const pending = deferred();
  const refresh = vi.fn().mockReturnValueOnce(pending.promise);
  const input = document.body.appendChild(document.createElement("textarea"));
  try {
    await act(async () => useAppLock.setState({ refresh }));
    input.value = "draft";
    input.focus();
    input.setSelectionRange(1, 4);
    const mutations = new MutationObserver(() => {});
    mutations.observe(document.body, {
      attributes: true,
      attributeFilter: ["data-checking-lock", "inert"],
    });
    for (let i = 0; i < 50; i++) {
      window.dispatchEvent(new Event("focus"));
      expect(document.body.inert).toBeFalsy();
      expect(document.body.hasAttribute("data-checking-lock")).toBe(false);
    }
    expect(mutations.takeRecords()).toHaveLength(0);
    mutations.disconnect();
    expect(refresh).toHaveBeenCalledOnce();
    await act(async () => pending.resolve());
    expect(refresh).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(input);
    expect(input.value).toBe("draft");
    expect([input.selectionStart, input.selectionEnd]).toEqual([1, 4]);
  } finally {
    input.remove();
  }
});

it.each([
  { preferenceState: "loading" as const },
  { preferenceState: "failed" as const },
  { owner: "another-user" },
])("shields foreground checks without current settings %o", async (state) => {
  const pending = deferred();
  await act(async () => {
    useSettings.setState(state);
    useAppLock.setState({ refresh: () => pending.promise });
  });
  window.dispatchEvent(new Event("focus"));
  expect(document.body.inert).toBe(true);
  await act(async () => pending.resolve());
  expect(document.body.inert).toBe(false);
});

it("covers the shell through overlapping focus checks without remounting chat", async () => {
  await act(async () =>
    useSettings.setState((s) => ({
      privacy: { ...s.privacy, auto_lock_seconds: 60 },
    })),
  );
  let release!: () => void;
  const refresh = vi.fn(
    () =>
      new Promise<void>((resolve) => {
        release = resolve;
      }),
  );
  await act(async () => useAppLock.setState({ refresh }));
  window.dispatchEvent(new Event("focus"));
  window.dispatchEvent(new Event("focus"));
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(document.body.inert).toBe(true);
  await act(async () => release());
  expect(refresh).toHaveBeenCalledTimes(2);
  expect(document.body.hasAttribute("data-checking-lock")).toBe(true);
  await act(async () => release());
  expect(document.body.inert).toBe(false);
  expect(document.body.hasAttribute("data-checking-lock")).toBe(false);
});
it("does not postpone inactivity locking for a completed call", async () => {
  await act(async () => {
    useCalls.setState({ phase: "ended" });
    useSettings.setState((s) => ({
      privacy: { ...s.privacy, auto_lock_seconds: 5 },
    }));
  });
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  expect(useAppLock.getState().lock).toHaveBeenCalledOnce();
});
it("a real input renews the inactivity deadline", async () => {
  await act(async () => {
    useSettings.setState((state) => ({
      privacy: { ...state.privacy, auto_lock_seconds: 5 },
    }));
  });
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  await act(async () => window.dispatchEvent(new Event("pointerdown")));
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(useAppLock.getState().lock).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  expect(useAppLock.getState().lock).toHaveBeenCalledOnce();
});

it("a replacement session of the same owner establishes fresh activity", async () => {
  const activity = callsFor("note_activity").length;
  const callState = callsFor("set_call_active").length;
  await act(async () => {
    useAuth.setState((state) => ({ generation: state.generation + 1 }));
  });
  expect(callsFor("note_activity")).toHaveLength(activity + 1);
  expect(callsFor("set_call_active")).toHaveLength(callState + 1);
});

it("holds native presentation until the matching device profile restores its selection", async () => {
  vi.stubGlobal("isTauri", true);
  const scope = usePacks.getState().scope!;
  await act(async () => useTheme.setState({ restoredScope: { ...scope } }));
  const old = probes.tasks[0];
  await act(async () => {
    old.decode.resolve();
    old.commit.resolve();
    await old.pending;
  });
  expect(acknowledgements()).toHaveLength(0);
  expect(probes.tasks).toHaveLength(1);
  await act(async () => useTheme.setState({ restoredScope: scope }));
  const current = probes.tasks[1];
  expect(current.wallpaper).toBe("fixture:wallpaper");
  await act(async () => {
    current.decode.resolve();
    current.commit.resolve();
    await current.pending;
  });
  expect(acknowledgements()).toHaveLength(1);
});

it("keeps only the latest unhandled tray destination within the same unlocked session", async () => {
  const emit = (payload: string | [string, number]) =>
    act(async () => {
      for (const handler of probes.listenHandlers) handler({ payload });
    });
  const current = () =>
    host.querySelector<HTMLElement>('[data-testid="session-owner"]')!;
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  await act(async () => useAuth.setState({ generation: 8 }));
  probes.trayHandled.mockClear();
  await emit(["diagnostics", 10]);
  await emit(["settings", 11]);
  await emit("unknown");
  expect(current().dataset.destination).toBe("settings");
  expect(probes.trayHandled).not.toHaveBeenCalled();
  await act(async () => current().click());
  expect(probes.trayHandled).toHaveBeenCalledExactlyOnceWith("tray-handled", [
    "settings",
    11,
  ]);
  expect(current().dataset.destination).toBeUndefined();
  await emit("about");
  await act(async () =>
    useAuth.setState((s) => ({ generation: s.generation + 1 })),
  );
  expect(current().dataset.destination).toBeUndefined();
  await emit("help");
  await act(async () => useAppLock.setState({ locked: true }));
  await act(async () => useAppLock.setState({ locked: false }));
  expect(current().dataset.destination).toBeUndefined();
});

it("retries a failed tray receipt without requesting another destination", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  await act(async () => useAuth.setState({ generation: 9 }));
  probes.trayHandled.mockClear().mockRejectedValueOnce(new Error("offline"));
  await act(async () => {
    for (const handler of probes.listenHandlers)
      handler({ payload: ["about", 17] });
  });
  await act(async () =>
    host.querySelector<HTMLElement>('[data-testid="session-owner"]')!.click(),
  );
  const retry = host.querySelector<HTMLButtonElement>('[role="alert"] button');
  expect(retry).not.toBeNull();
  await act(async () => retry!.click());
  expect(probes.trayHandled).toHaveBeenCalledTimes(2);
  expect(probes.trayHandled).toHaveBeenLastCalledWith("tray-handled", [
    "about",
    17,
  ]);
  expect(host.querySelector('[role="alert"]')).toBeNull();
});
it("explains unavailable tray actions without opening account data before unlock", async () => {
  const emit = (payload: string) =>
    act(async () => {
      for (const handler of probes.listenHandlers) handler({ payload });
    });
  const notice = () => host.querySelector('[data-testid="tray-entry-notice"]');
  await act(async () => useAuth.setState({ user: null }));
  await emit("settings");
  expect(notice()?.textContent).toContain("Sign in");
  await emit("help");
  expect(notice()).toBeNull();
  await act(async () => {
    useAuth.setState({
      user: { id: "alice", username: "alice", display_name: "Alice" },
    });
    useAppLock.setState({ locked: true });
  });
  for (const target of ["settings", "diagnostics", "help"]) {
    await emit(target);
    expect(notice()?.textContent).toContain("Unlock Mesh Talk");
    await act(async () => notice()!.querySelector("button")!.click());
    expect(notice()).toBeNull();
    expect(
      document.activeElement?.closest('[data-testid="lock-screen"]'),
    ).not.toBeNull();
  }
});

it("owns translations above the page boundary only while unlocked", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  const owner = () =>
    host.querySelector('[data-testid="session-owner"]')?.textContent;
  await act(async () => useAuth.setState({ generation: 8 }));
  expect(owner()).toBe("alice/account/8");
  await act(async () => useAppLock.setState({ locked: true }));
  expect(owner()).toBeUndefined();
  await act(async () => useAppLock.setState({ locked: false }));
  expect(owner()).toBe("alice/account/8");
  await act(async () => useChat.setState({ myAccountId: "second" }));
  expect(owner()).toBe("alice/second/8");
});

it("requires an explicit unlock password and only clears the lock after the matching logout", async () => {
  const { unlock } = useAppLock.getState();
  const { logout } = useAuth.getState();
  const verify = vi.fn(),
    signOut = vi
      .fn()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(undefined)
      .mockImplementationOnce(async () => {
        useAuth.setState({ user: null, generation: 8, loggingOut: false });
      });
  try {
    await act(async () => {
      useAuth.setState({ logout: signOut });
      useAppLock.setState({
        locked: true,
        busy: false,
        error: null,
        unlock: verify,
      });
    });
    const input = host.querySelector<HTMLInputElement>(
      "[data-testid=lock-screen] input",
    )!;
    const submit = host.querySelector<HTMLButtonElement>(
      "button[type=submit]",
    )!;
    expect(submit.disabled).toBe(true);
    await act(async () => {
      input.form!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(verify).not.toHaveBeenCalled();
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "test");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => submit.click());
    expect(verify).toHaveBeenCalledWith("test");
    const leave = host.querySelector<HTMLButtonElement>(
      "[data-testid=lock-screen] form button[type=button]",
    )!;
    await act(async () => leave.click());
    expect(useAppLock.getState().locked).toBe(true);
    expect(host.querySelector("[role=alert]")).toBeTruthy();
    await act(async () => leave.click());
    expect(useAppLock.getState().locked).toBe(true);
    await act(async () => leave.click());
    expect(useAppLock.getState().locked).toBe(false);
  } finally {
    await act(async () => {
      useAppLock.setState({ unlock });
      useAuth.setState({ logout });
    });
  }
});
it("shows and dismisses native hide failures without reopening a retired listener", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  const { listen } = await import("@tauri-apps/api/event");
  await act(async () => root.render(null));
  await act(async () => root.render(createElement(App)));
  const handlers = vi
    .mocked(listen)
    .mock.calls.filter(([event]) => event === "main-window-hide-result");
  const send = handlers[handlers.length - 1][1];
  await act(async () =>
    send({ payload: false, event: "main-window-hide-result", id: 1 }),
  );
  const notice = host.querySelector<HTMLElement>("[role=alert]")!;
  expect(notice).toBeTruthy();
  const dialog = document.createElement("div");
  dialog.setAttribute("role", "dialog");
  dialog.dataset.state = "open";
  const trigger = dialog.appendChild(document.createElement("button"));
  trigger.getClientRects = () =>
    [new DOMRect(0, 0, 50, 20)] as unknown as DOMRectList;
  try {
    await act(async () => {
      document.body.append(dialog);
    });
    expect(dialog.querySelector("[role=alert]")).toBeTruthy();
    await act(async () =>
      dialog.querySelector<HTMLButtonElement>("[role=alert] button")!.click(),
    );
    expect(document.activeElement).toBe(trigger);
  } finally {
    dialog.remove();
  }
  expect(notice.isConnected).toBe(false);
  await act(async () => root.render(null));
  await act(async () =>
    send({ payload: false, event: "main-window-hide-result", id: 2 }),
  );
  expect(host.childElementCount).toBe(0);
});

it("refreshes on native lock events and opens Help from the signed-out screen", async () => {
  const refresh = vi.fn().mockResolvedValue(undefined);
  useAppLock.setState({ refresh });
  await act(async () => probes.locked());
  expect(refresh).toHaveBeenCalledWith(true);
  await act(async () => useAuth.setState({ user: null }));
  await act(async () =>
    host.querySelector<HTMLButtonElement>("#login-help")!.click(),
  );
  expect(host.querySelector('[data-testid="help-dialog"]')).not.toBeNull();
});

it("keeps hidden content covered until a visible refresh can safely restore focus", async () => {
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const refresh = vi.fn().mockResolvedValue(undefined);
  const button = document.body.appendChild(document.createElement("button"));
  try {
    await act(async () => useAppLock.setState({ refresh }));
    await act(async () =>
      useSettings.setState((s) => ({
        privacy: { ...s.privacy, lock_when_hidden: true },
      })),
    );
    button.focus();
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(document.body.inert).toBe(true);
    expect(refresh).not.toHaveBeenCalled();
    button.blur();
    hidden.mockReturnValue(false);
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(refresh).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(button);
    const pending = deferred();
    refresh.mockReturnValueOnce(pending.promise);
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await act(async () => useAppLock.setState({ locked: true }));
    await act(async () => pending.resolve());
    expect(document.body.inert).toBe(false);
    expect(host.querySelector("[data-testid=lock-screen]")).not.toBeNull();
  } finally {
    button.remove();
    hidden.mockRestore();
  }
});
it("defers the inactivity deadline during an active call and honors a disabled timer", async () => {
  const privacy = useSettings.getState().privacy;
  try {
    await act(async () =>
      useSettings.setState({
        privacy: { ...privacy, lock_when_hidden: true, auto_lock_seconds: 0 },
      }),
    );
    await act(async () => vi.advanceTimersByTimeAsync(5000));
    expect(useAppLock.getState().lock).not.toHaveBeenCalled();
    await act(async () => {
      useCalls.setState({ phase: "connected" });
      useSettings.setState({ privacy: { ...privacy, auto_lock_seconds: 5 } });
    });
    await act(async () => vi.advanceTimersByTimeAsync(5000));
    expect(useAppLock.getState().lock).not.toHaveBeenCalled();
    await act(async () => useCalls.setState({ phase: "ended" }));
    await act(async () => vi.advanceTimersByTimeAsync(5000));
    expect(useAppLock.getState().lock).toHaveBeenCalledOnce();
  } finally {
    await act(async () => useSettings.setState({ privacy }));
  }
});
