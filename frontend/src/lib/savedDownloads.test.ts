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
