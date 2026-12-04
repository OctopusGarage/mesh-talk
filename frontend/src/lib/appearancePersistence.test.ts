// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
  invoke.mockReset();
});

it("imports explicit public choices and preserves an edit made before restore replies", async () => {
  vi.stubGlobal("isTauri", true);
  let finish!: (snapshot: unknown) => void;
  invoke
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({});
  const {
    restorePublicAppearance,
    rememberPublicChoice,
    publicAppearanceReady,
    savedPublicAppearance,
  } = await import("./appearancePersistence");
  const apply = vi.fn();
  const boot = restorePublicAppearance(
    {
      theme: "private.pack",
      language: "ja",
      pack_wallpaper_ids: '{"private.pack":"secret"}',
    },
    apply,
  );
  expect(invoke).toHaveBeenCalledWith("local_appearance", {
    owner: null,
    account: null,
    operation: { kind: "import", values: { language: "ja" } },
  });
  rememberPublicChoice("theme", "oled");
  finish({ values: { theme: "light", language: "ja" }, pending: [] });
  await boot;
  await publicAppearanceReady();
  expect(apply).toHaveBeenCalledExactlyOnceWith("language", "ja");
  expect(savedPublicAppearance()).toEqual({ theme: "oled", language: "ja" });
  rememberPublicChoice("theme", "another.private");
  await publicAppearanceReady();
  expect(invoke).toHaveBeenCalledTimes(2);
});

it("retries a failed startup read and reports a rejected native save", async () => {
  const state = vi.fn();
  vi.doMock("@/store/chat", () => ({ useChat: { setState: state } }));
  const {
    restorePublicAppearance,
    rememberPublicChoice,
    publicAppearanceReady,
  } = await import("./appearancePersistence");
  const apply = vi.fn();
  await restorePublicAppearance({}, apply);
  expect(invoke).not.toHaveBeenCalled();
  vi.stubGlobal("isTauri", true);
  invoke
    .mockRejectedValueOnce(new Error("corrupt"))
    .mockResolvedValueOnce({ values: {}, pending: [] });
  await expect(restorePublicAppearance({}, apply)).rejects.toThrow("corrupt");
  const retry = restorePublicAppearance({}, apply);
  expect(restorePublicAppearance({}, apply)).toBe(retry);
  await retry;
  invoke.mockRejectedValueOnce(new Error("disk full"));
  rememberPublicChoice("theme", "light");
  await publicAppearanceReady();
  await vi.waitFor(() =>
    expect(state).toHaveBeenCalledWith({ error: "disk full" }),
  );
  vi.doUnmock("@/store/chat");
});
