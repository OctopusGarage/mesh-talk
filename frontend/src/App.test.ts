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
vi.mock("@/features/auth/LoginScreen", () => ({ LoginScreen: () => null }));
vi.mock("@/features/auth/SensitiveVerificationDialog", () => ({
  SensitiveVerificationDialog: () => null,
}));
vi.mock("@/components/WindowControls", () => ({ WindowControls: () => null }));
vi.mock("@/lib/linkedAppearance", () => ({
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
  useAppBrand.setState({ text: null, png: null, imageWait: null });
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
    privacy: { ...useSettings.getState().privacy, auto_lock_seconds: 0 },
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
  useAppBrand.setState({ text: null, png: null, imageWait: null });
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

it("covers the shell through overlapping focus checks without remounting chat", async () => {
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
