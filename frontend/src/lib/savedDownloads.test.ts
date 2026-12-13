// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import {
  rememberSavedDownload,
  rememberSavedDownloadForOwner,
  savedDownloadPath,
  useSavedDownloadPath,
  useSavedDownloads,
} from "./savedDownloads";
import { useFileAvailability } from "@/store/fileAvailability";
import { useAuth } from "@/store/auth";

it("remembers the exact destination of a saved file", () => {
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
  });
  rememberSavedDownload("file-1", "/Downloads/report (1).pdf");
  expect(savedDownloadPath("file-1")).toBe("/Downloads/report (1).pdf");
  expect(savedDownloadPath("other-file")).toBeUndefined();
  expect(JSON.parse(store.get("mesh-talk-downloads:alice")!)["file-1"]).toBe(
    "/Downloads/report (1).pdf",
  );
  vi.unstubAllGlobals();
});

it("invalidates a cached ready status when its saved path is evicted", () => {
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  useFileAvailability
    .getState()
    .merge([{ file_conv: "evicted-file", done: 1, total: 1, ready: true }]);
  rememberSavedDownload("evicted-file", "/Downloads/old.pdf");
  for (let i = 0; i < 499; i++)
    rememberSavedDownload(`new-file-${i}`, `/Downloads/${i}.pdf`);
  expect(savedDownloadPath("evicted-file")).toBe("/Downloads/old.pdf");
  expect(useFileAvailability.getState().statuses["evicted-file"]?.ready).toBe(
    true,
  );

  rememberSavedDownload("new-file-499", "/Downloads/499.pdf");
  expect(savedDownloadPath("new-file-0")).toBe("/Downloads/0.pdf");
  expect(savedDownloadPath("evicted-file")).toBeUndefined();
  expect(
    useFileAvailability.getState().statuses["evicted-file"],
  ).toBeUndefined();
});

it("keeps saved locations private to the signed-in account", () => {
  const store = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
  });
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  rememberSavedDownload("same-file", "/Alice/private.pdf");
  useAuth.setState({
    user: { id: "bob", username: "bob", display_name: "Bob" },
  });
  expect(savedDownloadPath("same-file")).toBeUndefined();
  rememberSavedDownload("same-file", "/Bob/private.pdf");
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  expect(savedDownloadPath("same-file")).toBe("/Alice/private.pdf");
  vi.unstubAllGlobals();
});

it("archives unowned download locations instead of showing them to a new login", () => {
  const store = new Map<string, string>([
    ["mesh-talk-downloads", '{"file":"/old/private"}'],
  ]);
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
    removeItem: (key: string) => store.delete(key),
  });
  useAuth.setState({
    user: { id: "new", username: "new", display_name: "New" },
  });
  expect(savedDownloadPath("file")).toBeUndefined();
  expect(store.has("mesh-talk-downloads")).toBe(false);
  expect(store.get("mesh-talk-downloads:legacy-unassigned")).toBe(
    '{"file":"/old/private"}',
  );
  vi.unstubAllGlobals();
});

it("keeps an existing legacy archive when another unowned value appears", () => {
  useAuth.setState({ user: null });
  expect(savedDownloadPath("file")).toBeUndefined();
  const store = new Map<string, string>([
    ["mesh-talk-downloads", '{"file":"/later/private"}'],
    ["mesh-talk-downloads:legacy-unassigned", '{"file":"/earlier/private"}'],
  ]);
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
    removeItem: (key: string) => store.delete(key),
  });
  useAuth.setState({
    user: { id: "carol", username: "carol", display_name: "Carol" },
  });
  expect(savedDownloadPath("file")).toBeUndefined();
  expect(store.get("mesh-talk-downloads:legacy-unassigned")).toBe(
    '{"file":"/earlier/private"}',
  );
  expect(store.get("mesh-talk-downloads:legacy-unassigned:1")).toBe(
    '{"file":"/later/private"}',
  );
  vi.unstubAllGlobals();
});

it("does not load or write saved paths without an owner", () => {
  useAuth.setState({ user: null });
  expect(savedDownloadPath("file")).toBeUndefined();
  const setItem = vi.fn();
  vi.stubGlobal("localStorage", { setItem });
  rememberSavedDownload("file", "/private/file");
  expect(savedDownloadPath("file")).toBeUndefined();
  expect(setItem).not.toHaveBeenCalled();
  vi.unstubAllGlobals();
});

it("ignores malformed saved paths for an account", () => {
  useAuth.setState({ user: null });
  expect(savedDownloadPath("file")).toBeUndefined();
  const store = new Map([["mesh-talk-downloads:alice", "{invalid"]]);
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
  });
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  expect(savedDownloadPath("file")).toBeUndefined();
  vi.unstubAllGlobals();
});

it("keeps valid saved destinations and drops malformed values from persisted data", () => {
  useAuth.setState({ user: null });
  savedDownloadPath("good");
  const store = new Map([
    [
      "mesh-talk-downloads:legacy-paths",
      JSON.stringify({
        good: "/Downloads/real.pdf",
        empty: "",
        invalid: { path: "/Downloads/not-a-string" },
      }),
    ],
  ]);
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
  });
  try {
    useAuth.setState({
      user: { id: "legacy-paths", username: "legacy", display_name: "Legacy" },
    });
    expect(savedDownloadPath("good")).toBe("/Downloads/real.pdf");
    expect(savedDownloadPath("empty")).toBeUndefined();
    expect(savedDownloadPath("invalid")).toBeUndefined();
  } finally {
    vi.unstubAllGlobals();
  }
});

it("records a completed old-owner export without exposing it to a replacement owner", () => {
  const priorPaths = Object.fromEntries(
    Array.from({ length: 500 }, (_, index) => [
      `file-${index}`,
      `/Original/${index}.pdf`,
    ]),
  );
  const store = new Map([
    ["mesh-talk-downloads:original", JSON.stringify(priorPaths)],
  ]);
  useFileAvailability
    .getState()
    .merge([{ file_conv: "file-0", done: 1, total: 1, ready: true }]);
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => store.get(key) ?? null,
    setItem: (key: string, value: string) => store.set(key, value),
  });
  useAuth.setState({
    user: {
      id: "replacement",
      username: "replacement",
      display_name: "Replacement",
    },
  });
  rememberSavedDownloadForOwner(
    "original",
    "completed",
    "/Downloads/completed.pdf",
  );
  expect(savedDownloadPath("completed")).toBeUndefined();
  expect(JSON.parse(store.get("mesh-talk-downloads:original")!).completed).toBe(
    "/Downloads/completed.pdf",
  );
  expect(
    JSON.parse(store.get("mesh-talk-downloads:original")!)["file-0"],
  ).toBeUndefined();
  expect(useFileAvailability.getState().statuses["file-0"]?.ready).toBe(true);
  vi.unstubAllGlobals();
});

it("updates a file observer only when its saved path changes", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const originalUser = useAuth.getState().user;
  const host = document.createElement("div");
  const root = createRoot(host);
  const renders = vi.fn();
  const Observer = () => {
    const path = useSavedDownloadPath("observed-file");
    renders(path);
    return createElement("span", null, path);
  };
  try {
    useAuth.setState({
      user: {
        id: "download-observer",
        username: "observer",
        display_name: "Observer",
      },
    });
    act(() => root.render(createElement(Observer)));
    expect(renders).toHaveBeenCalledTimes(1);
    act(() => rememberSavedDownload("other-file", "/Downloads/unrelated"));
    expect(renders).toHaveBeenCalledTimes(1);
    act(() => rememberSavedDownload("observed-file", "/Downloads/observed"));
    expect(host.textContent).toBe("/Downloads/observed");
    act(() => useAuth.setState({ user: null }));
    expect(host.textContent).toBe("");
  } finally {
    act(() => root.unmount());
    useAuth.setState({ user: originalUser });
    localStorage.removeItem("mesh-talk-downloads:download-observer");
    vi.unstubAllGlobals();
  }
});

it("observes the saved path collection only while its surface is open", () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const originalUser = useAuth.getState().user;
  const host = document.createElement("div");
  const root = createRoot(host);
  const renders = vi.fn();
  const Observer = ({ open }: { open: boolean }) => {
    const paths = useSavedDownloads(open);
    renders();
    return createElement("span", null, paths.download);
  };
  const show = (open: boolean) =>
    act(() => root.render(createElement(Observer, { open })));
  try {
    const user = {
      id: "collection-observer",
      username: "observer",
      display_name: "Observer",
    };
    useAuth.setState({ user });
    show(false);
    act(() => rememberSavedDownload("download", "/Downloads/demo"));
    expect(renders).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("");

    show(true);
    expect(host.textContent).toBe("/Downloads/demo");

    show(false);
    const closedRenders = renders.mock.calls.length;
    act(() => rememberSavedDownload("download", "/Downloads/new-demo"));
    expect(renders).toHaveBeenCalledTimes(closedRenders);
    show(true);
    expect(host.textContent).toBe("/Downloads/new-demo");

    show(false);
    act(() => useAuth.setState({ user: null }));
    act(() =>
      rememberSavedDownloadForOwner(user.id, "download", "/Downloads/late"),
    );
    act(() => useAuth.setState({ user }));
    show(true);
    expect(host.textContent).toBe("/Downloads/late");

    act(() => useAuth.setState({ user: null }));
    expect(host.textContent).toBe("");
  } finally {
    act(() => root.unmount());
    useAuth.setState({ user: originalUser });
    localStorage.removeItem("mesh-talk-downloads:collection-observer");
    vi.unstubAllGlobals();
  }
});

it("publishes native saved paths only after durable acknowledgement and keeps a retired device private", async () => {
  const { installDownloadPaths, clearDownloadPaths } =
    await import("./savedDownloads");
  const { openDownloadProjection } = await import("./downloadProjection");
  const account = "native-saved";
  const original = useAuth.getState().user;
  const host = document.createElement("div");
  const root = createRoot(host);
  const paths = Object.fromEntries(
    Array.from({ length: 500 }, (_, i) => [`file-${i}`, `/original/${i}`]),
  );
  const oldPaths = `mesh-talk-downloads:${account}`;
  const oldQueue = `mesh-talk-pending-downloads:${account}`;
  localStorage.setItem(oldPaths, JSON.stringify(paths));
  localStorage.setItem(oldQueue, "[]");
  localStorage.setItem("mesh-talk-downloads:foreign", "foreign");
  let native: {
    paths: Record<string, string>;
    scope: string;
    queue: unknown[];
    resumable: string[];
  } | null = null;
  const invoke = vi.fn(
    async (
      _name: string,
      args: {
        change: {
          kind: string;
          legacy?: { paths: Record<string, string>; queue: unknown[] };
          paths: Record<string, string>;
        };
      },
    ) => {
      if (args.change.kind === "open") {
        if (!native && args.change.legacy)
          native = { ...args.change.legacy, scope: "device-a", resumable: [] };
        return native ?? { scope: "device-a", missing: true };
      }
      if (!native) throw new Error("missing projection");
      return native.paths;
    },
  );
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  function Observer() {
    return createElement("span", null, useSavedDownloadPath("new"));
  }
  try {
    useAuth.setState({
      user: { id: account, username: account, display_name: account },
    });
    const restored = await openDownloadProjection(account);
    expect(restored.paths).toEqual(paths);
    expect(localStorage.getItem(oldPaths)).toBeNull();
    expect(localStorage.getItem(oldQueue)).toBeNull();
    expect(localStorage.getItem("mesh-talk-downloads:foreign")).toBe("foreign");
    act(() => root.render(createElement(Observer)));
    act(() => installDownloadPaths(account, restored.scope, restored.paths));
    invoke.mockRejectedValueOnce(new Error("disk full"));
    await expect(rememberSavedDownload("new", "/new")).rejects.toThrow(
      "disk full",
    );
    expect(savedDownloadPath("file-0")).toBe("/original/0");
    expect(host.textContent).toBe("");
    // The export command stores the path before replying. A delayed renderer
    // refresh reads the host result and never re-publishes an older destination.
    const nativeState = await openDownloadProjection(account);
    delete nativeState.paths["file-0"];
    nativeState.paths.new = "/new";
    await act(async () => {
      await rememberSavedDownload("new", "/new");
    });
    expect(host.textContent).toBe("/new");
    expect(savedDownloadPath("file-0")).toBeUndefined();
    nativeState.paths.new = "/updated";
    await act(async () => {
      await rememberSavedDownload("new", "/older-reply");
    });
    let complete!: () => void;
    invoke.mockImplementationOnce(
      () =>
        new Promise<Record<string, string>>((resolve) => {
          complete = () => resolve({});
        }),
    );
    const retired = rememberSavedDownload("new", "/retired");
    await vi.waitFor(() => expect(complete).toBeDefined());
    const queued = rememberSavedDownload("pending", "/stale");
    act(() => clearDownloadPaths(account, restored.scope));
    complete();
    await retired;
    await expect(queued).rejects.toThrow("changed");
    await expect(
      rememberSavedDownloadForOwner(account, "pending", "/stale"),
    ).rejects.toThrow("unavailable");
    expect(host.textContent).toBe("");
    localStorage.setItem(oldPaths, "malformed leftover");
    const reopened = await openDownloadProjection(account);
    expect(reopened.paths.new).toBe("/updated");
    expect(localStorage.getItem(oldPaths)).toBeNull();
    expect(savedDownloadPath("new")).toBeUndefined();
  } finally {
    act(() => root.unmount());
    clearDownloadPaths(account, "device-a");
    useAuth.setState({ user: original });
    localStorage.removeItem("mesh-talk-downloads:foreign");
    vi.unstubAllGlobals();
  }
});

it("keeps original locations separate from exported copies and rechecks the active device on use", async () => {
  const {
    installDownloadPaths,
    clearDownloadPaths,
    rememberOriginal,
    withOriginal,
    useOriginals,
    originalLocationLabel,
  } = await import("./savedDownloads");
  const owner = "sender";
  const previous = useAuth.getState().user;
  const invoke = vi.fn().mockResolvedValueOnce(["card"]);
  const host = document.createElement("div");
  const root = createRoot(host);
  const use = vi.fn(async (_path: string) => {});
  const unavailable = vi.fn();
  const lease = { current: () => true };
  const show = () => withOriginal("card", lease, use, unavailable);
  function Observer() {
    const ids = useOriginals(true);
    return createElement("span", null, ids.has("card") ? "original" : "absent");
  }
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  try {
    useAuth.setState({
      user: { id: owner, username: owner, display_name: owner },
    });
    installDownloadPaths(owner, "desktop", { card: "/export/snapshot" });
    act(() => root.render(createElement(Observer)));
    expect(host.textContent).toBe("absent");
    rememberOriginal("another", "card", "/bad");
    invoke
      .mockReset()
      .mockResolvedValueOnce(null)
      .mockResolvedValueOnce(["card"]);
    await act(async () => {
      rememberOriginal(owner, "card", "/cache/pasted");
    });
    expect(host.textContent).toBe("absent");
    invoke.mockClear();
    await act(async () => {
      rememberOriginal(owner, "card", "/work/report");
      rememberOriginal(owner, "card", "/wrong");
    });
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(invoke.mock.calls[0][1]).toEqual({
      owner,
      change: {
        kind: "original",
        scope: "desktop",
        id: "card",
        path: "/work/report",
      },
    });
    expect(host.textContent).toBe("original");
    expect(savedDownloadPath("card")).toBe("/export/snapshot");
    invoke.mockResolvedValueOnce("/work/report");
    await show();
    expect(use).toHaveBeenCalledWith("/work/report");
    invoke.mockRejectedValueOnce(new Error("offline"));
    await show();
    expect(unavailable).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("original");
    invoke.mockResolvedValueOnce(null);
    await act(show);
    expect(host.textContent).toBe("absent");
    expect(savedDownloadPath("card")).toBe("/export/snapshot");
    act(() => installDownloadPaths(owner, "desktop", {}, ["card"]));
    invoke.mockResolvedValueOnce("/work/report");
    const pending = show();
    act(() => installDownloadPaths(owner, "other-device", {}));
    await pending;
    expect(use).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("absent");
    await show();
    expect(unavailable).toHaveBeenCalledTimes(2);
    for (const [agent, label] of [
      ["Macintosh", "originalFinder"],
      ["Windows NT", "originalExplorer"],
      ["Linux", "originalFolder"],
    ]) {
      vi.stubGlobal("navigator", { userAgent: agent });
      expect(originalLocationLabel()).toBe("files." + label);
    }
  } finally {
    act(() => root.unmount());
    clearDownloadPaths(owner, "desktop");
    clearDownloadPaths(owner, "other-device");
    useAuth.setState({ user: previous });
    vi.unstubAllGlobals();
  }
});

it("refreshes just the committed receipt projection after a missing destination is retired", async () => {
  const {
    installDownloadPaths,
    checkSavedDestination,
    clearDownloadPaths,
    manualRecovery,
  } = await import("./savedDownloads");
  const previous = useAuth.getState().user;
  const invoke = vi
    .fn()
    .mockResolvedValueOnce("missing")
    .mockResolvedValueOnce("retired")
    .mockResolvedValueOnce({ other: "/kept" });
  vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
  try {
    useAuth.setState({
      user: { id: "bob", username: "bob", display_name: "Bob" },
    });
    installDownloadPaths("bob", "pc", { card: "/old", other: "/kept" });
    expect(await checkSavedDestination("card", "/wrong", true)).toBe("changed");
    expect(await checkSavedDestination("card", "/old", false)).toBe("missing");
    expect(savedDownloadPath("card")).toBe("/old");
    expect(await checkSavedDestination("card", "/old", true)).toBe("retired");
    expect(invoke.mock.calls[1][1]).toEqual({
      owner: "bob",
      change: {
        kind: "check_saved",
        scope: "pc",
        id: "card",
        expected: "/old",
        recover: true,
      },
    });
    expect(savedDownloadPath("card")).toBeUndefined();
    expect(savedDownloadPath("other")).toBe("/kept");
    expect(manualRecovery("card")).toBe(true);
    invoke.mockResolvedValueOnce({ card: "/new", other: "/kept" });
    await rememberSavedDownload("card", "/new");
    expect(manualRecovery("card")).toBe(false);
    invoke.mockResolvedValueOnce("retired");
    const late = checkSavedDestination("card", "/new", true);
    installDownloadPaths("bob", "another", { card: "/next" });
    expect(await late).toBe("changed");
    expect(savedDownloadPath("card")).toBe("/next");
    clearDownloadPaths("bob", "another");
  } finally {
    clearDownloadPaths("bob", "pc");
    useAuth.setState({ user: previous });
    vi.unstubAllGlobals();
  }
});
