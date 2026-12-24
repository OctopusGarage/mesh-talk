// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";
import type { UpdateCheck } from "@/lib/types";

const api = vi.hoisted(() => ({
  check: vi.fn(),
  mode: vi.fn(),
  channelPreference: vi.fn(),
  download: vi.fn(),
  cancel: vi.fn(),
  prepare: vi.fn(),
  install: vi.fn(),
}));
vi.mock("@/lib/api", () => ({ updates: api }));
const restart = vi.hoisted(() => ({ prepare: vi.fn(async () => () => {}) }));
vi.mock("./updateRestart", () => ({ prepareUpdateRestart: restart.prepare }));
const key = "mesh-talk-update-channel";
const candidate = {
  channel: "nightly",
  current_version: "0.4.3",
  latest_version: "0.4.4-nightly.42.1",
  is_newer: true,
  release_url: "https://example.com/release",
  notes: "Preview",
  package_name: "mesh-talk_v0.4.4-nightly.42.1_linux_x86_64.zip",
  package_size: 42,
  edition: "default",
} satisfies UpdateCheck;

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  api.channelPreference.mockImplementation(
    async (channel, legacy) => channel ?? legacy ?? "stable",
  );
  localStorage.clear();
});

it("defaults to stable and restores only recognized device-local preferences", async () => {
  localStorage.setItem(key, "unknown");
  await (await import("./updates")).useUpdates.getState().loadChannel();
  expect((await import("./updates")).useUpdates.getState().channel).toBe(
    "stable",
  );
  vi.resetModules();
  localStorage.setItem(key, "nightly");
  await (await import("./updates")).useUpdates.getState().loadChannel();
  expect((await import("./updates")).useUpdates.getState().channel).toBe(
    "nightly",
  );
});

it("persists channel choice without checking and invalidates the previous candidate", async () => {
  const { useUpdates } = await import("./updates");
  useUpdates.setState({
    phase: "downloaded",
    release: candidate,
    download: { path: "/download", file_name: "package.zip" },
    progress: { downloaded: 42, total: 42 },
    error: "old error",
  });
  await useUpdates.getState().setChannel("nightly");
  expect(api.channelPreference).toHaveBeenLastCalledWith("nightly", null);
  expect(useUpdates.getState()).toMatchObject({
    channel: "nightly",
    phase: "idle",
    release: null,
    download: null,
    progress: null,
    error: null,
  });
  expect(api.check).not.toHaveBeenCalled();
});

it("forwards the selected channel and full candidate identity for a desktop download", async () => {
  const { useUpdates } = await import("./updates");
  api.check.mockResolvedValue(candidate);
  api.download.mockResolvedValue({
    path: "/download",
    file_name: candidate.package_name,
  });
  await useUpdates.getState().setChannel("nightly");
  await useUpdates.getState().check();
  expect(api.check).toHaveBeenCalledWith("nightly");
  await useUpdates.getState().startDownload();
  expect(api.download).toHaveBeenCalledWith(
    candidate.latest_version,
    expect.any(Function),
    "nightly",
  );
  expect(useUpdates.getState().phase).toBe("downloaded");
});

it("prevents switching channels while a check or download is running", async () => {
  const { useUpdates } = await import("./updates");
  let finish!: (release: UpdateCheck) => void;
  api.check.mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await useUpdates.getState().loadChannel();
  const checking = useUpdates.getState().check();
  await useUpdates.getState().setChannel("nightly");
  expect(useUpdates.getState().channel).toBe("stable");
  finish({ ...candidate, channel: "stable" });
  await checking;
  useUpdates.setState({ phase: "downloading" });
  await useUpdates.getState().setChannel("nightly");
  expect(useUpdates.getState().channel).toBe("stable");
});

it("still works when browser storage is unavailable", async () => {
  const spy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
    throw new Error("blocked");
  });
  const { useUpdates } = await import("./updates");
  expect(useUpdates.getState().channel).toBe("stable");
  await useUpdates.getState().loadChannel();
  spy.mockRestore();
  const write = vi
    .spyOn(Storage.prototype, "setItem")
    .mockImplementation(() => {
      throw new Error("blocked");
    });
  await useUpdates.getState().setChannel("nightly");
  expect(useUpdates.getState().channel).toBe("nightly");
  write.mockRestore();
});

it("downloads a signed update, saves drafts and delegates install/relaunch once", async () => {
  const { useUpdates } = await import("./updates");
  api.check.mockResolvedValue({ ...candidate, automatic_install: true });
  api.prepare.mockResolvedValue({
    path: "/private/update",
    file_name: "app.tar.gz",
    installable: true,
  });
  api.install.mockImplementation(async (_version, progress) => {
    progress("restarting");
  });
  await useUpdates.getState().check();
  await useUpdates.getState().startDownload();
  expect(api.prepare).toHaveBeenCalledWith(
    candidate.latest_version,
    expect.any(Function),
    "stable",
  );
  expect(api.install).not.toHaveBeenCalled();
  await useUpdates.getState().install();
  expect(restart.prepare).toHaveBeenCalledOnce();
  expect(api.install).toHaveBeenCalledOnce();
  expect(useUpdates.getState().phase).toBe("restarting");
});

it("keeps a verified update ready when active work defers restart, and retries without downloading again", async () => {
  const { useUpdates } = await import("./updates");
  api.check.mockResolvedValue({ ...candidate, automatic_install: true });
  api.prepare.mockResolvedValue({
    path: "/private/update",
    file_name: "app.tar.gz",
    installable: true,
  });
  restart.prepare.mockRejectedValueOnce(
    new Error("Finish the current call before updating."),
  );
  await useUpdates.getState().check();
  await useUpdates.getState().startDownload();
  await useUpdates.getState().install();
  expect(useUpdates.getState()).toMatchObject({
    phase: "downloaded",
    error: "Finish the current call before updating.",
  });
  expect(api.install).not.toHaveBeenCalled();
  await useUpdates.getState().install();
  expect(api.prepare).toHaveBeenCalledOnce();
  expect(api.install).toHaveBeenCalledOnce();
});

it("preserves staged state after installation failure and prevents competing operations", async () => {
  const { useUpdates } = await import("./updates");
  useUpdates.setState({
    phase: "downloaded",
    release: candidate,
    download: {
      path: "/private/update",
      file_name: "app.tar.gz",
      installable: true,
    },
  });
  api.install.mockImplementation(async () => {
    await useUpdates.getState().setChannel("nightly");
    await useUpdates.getState().check();
    await useUpdates.getState().install();
    throw new Error("Authorization canceled");
  });
  await useUpdates.getState().install();
  expect(useUpdates.getState()).toMatchObject({
    phase: "downloaded",
    channel: "stable",
    error: "Authorization canceled",
  });
  expect(api.check).not.toHaveBeenCalled();
  expect(api.install).toHaveBeenCalledOnce();
});

it("never installs when cancellation races with a completed native preparation", async () => {
  const { useUpdates } = await import("./updates");
  api.check.mockResolvedValue({ ...candidate, automatic_install: true });
  let finish!: (value: {
    path: string;
    file_name: string;
    installable: boolean;
  }) => void;
  api.prepare.mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await useUpdates.getState().check();
  const preparing = useUpdates.getState().startDownload();
  await useUpdates.getState().cancel();
  finish({
    path: "/private/payload",
    file_name: "app.tar.gz",
    installable: true,
  });
  await preparing;
  expect(api.install).not.toHaveBeenCalled();
  expect(useUpdates.getState()).toMatchObject({
    phase: "ready",
    download: null,
    error: null,
  });
});

it("honors cancellation intent even when notifying the native downloader fails", async () => {
  const { useUpdates } = await import("./updates");
  api.check.mockResolvedValue({ ...candidate, automatic_install: true });
  let finish!: (value: {
    path: string;
    file_name: string;
    installable: boolean;
  }) => void;
  api.prepare.mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  api.cancel.mockRejectedValueOnce(
    new Error("Native cancellation unavailable"),
  );
  await useUpdates.getState().check();
  const preparing = useUpdates.getState().startDownload();
  await useUpdates.getState().cancel();
  finish({
    path: "/private/payload",
    file_name: "app.tar.gz",
    installable: true,
  });
  await preparing;
  expect(api.install).not.toHaveBeenCalled();
});

it("keeps prepared bytes retryable if drafts change before installer handoff", async () => {
  const { useUpdates } = await import("./updates");
  useUpdates.setState({
    phase: "downloaded",
    release: { ...candidate, automatic_install: true },
    download: { path: "/prepared", file_name: "payload", installable: true },
  });
  restart.prepare.mockResolvedValueOnce(() => {
    throw new Error("Draft changed");
  });
  await useUpdates.getState().install();
  expect(api.install).not.toHaveBeenCalled();
  expect(useUpdates.getState()).toMatchObject({
    phase: "downloaded",
    error: "Draft changed",
  });
});

it("preserves the authoritative channel after lost cleanup and failed saves", async () => {
  localStorage.setItem(key, "nightly");
  const { useUpdates } = await import("./updates");
  expect(api.channelPreference).not.toHaveBeenCalled();
  api.channelPreference.mockResolvedValueOnce("stable");
  await useUpdates.getState().loadChannel();
  expect(useUpdates.getState().channel).toBe("stable");
  expect(localStorage.getItem(key)).toBeNull();
  api.channelPreference.mockRejectedValueOnce(new Error("disk full"));
  await useUpdates.getState().setChannel("nightly");
  expect(useUpdates.getState()).toMatchObject({
    channel: "stable",
    error: "disk full",
  });
});

it("shares pending native channel reads and retries corrupted settings without checking the network", async () => {
  const { useUpdates } = await import("./updates");
  let fail!: (error: Error) => void;
  api.channelPreference.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  const first = useUpdates.getState().loadChannel();
  expect(useUpdates.getState().loadChannel()).toBe(first);
  await useUpdates.getState().startDownload();
  fail(new Error("invalid settings"));
  expect(await first).toBe(false);
  api.channelPreference.mockRejectedValueOnce(new Error("still invalid"));
  await useUpdates.getState().check();
  expect(api.check).not.toHaveBeenCalled();
  expect(useUpdates.getState()).toMatchObject({
    phase: "idle",
    channelLoaded: false,
    error: "still invalid",
  });
  api.channelPreference.mockRejectedValueOnce(new Error("invalid"));
  await useUpdates.getState().setChannel("nightly");
  expect(useUpdates.getState().channel).toBe("stable");
  await useUpdates.getState().setChannel("stable");
  expect(useUpdates.getState().channelLoaded).toBe(true);
});

it("only acknowledges durable update preferences and preserves the previous choice on failure", async () => {
  const { useUpdates } = await import("./updates");
  api.mode
    .mockResolvedValueOnce("manual")
    .mockRejectedValueOnce(new Error("disk full"))
    .mockResolvedValueOnce("check");
  await useUpdates.getState().setMode(null);
  await useUpdates.getState().setMode("download");
  expect(useUpdates.getState()).toMatchObject({
    mode: "manual",
    modePending: false,
    error: "disk full",
  });
  await useUpdates.getState().setMode("check");
  expect(useUpdates.getState()).toMatchObject({ mode: "check", error: null });
});

it("ignores delayed progress and cancellation failures from a retired download", async () => {
  const { useUpdates } = await import("./updates");
  const state = useUpdates.getState;
  api.check.mockResolvedValue(candidate);
  await state().check();
  let finish!: () => void, rejectCancel!: (cause: Error) => void;
  api.download.mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  api.cancel
    .mockReturnValueOnce(
      new Promise((_, reject) => {
        rejectCancel = reject;
      }),
    )
    .mockResolvedValueOnce(undefined);
  const first = state().startDownload();
  const oldProgress = api.download.mock.calls[0][1];
  const cancel = state().cancel();
  finish();
  await first;
  const second = state().startDownload();
  await state().cancel();
  oldProgress({ downloaded: 41, total: 42 });
  rejectCancel(new Error("first transfer ended"));
  await cancel;
  expect(state()).toMatchObject({
    phase: "downloading",
    canceling: true,
    error: null,
    progress: { downloaded: 0 },
  });
  finish();
  await second;
  expect(state()).toMatchObject({
    phase: "ready",
    download: null,
    canceling: false,
    error: null,
  });
});
