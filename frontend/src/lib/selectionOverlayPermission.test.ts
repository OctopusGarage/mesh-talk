import { afterEach, expect, it, vi } from "vitest";
import {
  useSelectionOverlayPermission as store,
  watchSelectionOverlayPermission,
} from "./selectionOverlayPermission";
import { selectionOverlayPermission as api } from "./api/selectionOverlayPermission";
const hooks = vi.hoisted(() => ({ watch: vi.fn(), recover: vi.fn() }));
vi.mock("./events", () => ({ watchDevicePermissions: hooks.watch }));
vi.mock("./recoveryRefresh", () => ({ startRecoveryRefresh: hooks.recover }));
const denied = {
  status: "denied",
  platform: "macos",
  can_open_settings: true,
} as const;
const granted = { ...denied, status: "granted" } as const;
afterEach(() => {
  vi.restoreAllMocks();
  store.setState(store.getInitialState());
});
it("shares the preflight and permission prompt and never prompts again after a grant", async () => {
  const check = vi
    .spyOn(api, "check")
    .mockResolvedValueOnce(denied)
    .mockResolvedValue(granted);
  const ask = vi.spyOn(api, "request").mockResolvedValue(granted);
  const { refresh, request } = store.getState();
  const first = request();
  expect(request()).toBe(first);
  await Promise.all([first, refresh()]);
  expect(store.getState()).toMatchObject({
    checking: false,
    requesting: false,
    permission: granted,
  });
  expect(check).toHaveBeenCalledOnce();
  await request();
  expect(ask).toHaveBeenCalledOnce();
});
it.each([true, false])(
  "discards stale prompt completion (error %s)",
  async (failed) => {
    vi.spyOn(api, "check").mockResolvedValue(denied);
    let active = true;
    vi.spyOn(api, "request").mockImplementation(async () => {
      active = false;
      if (failed) throw Error("closed");
      return granted;
    });
    await store.getState().request(() => active);
    expect(store.getState().permission).toEqual(denied);
  },
);
it("reports unavailable bridges and retires both permission observers", async () => {
  const stop = vi.fn(),
    unsubscribe = vi.fn();
  hooks.watch.mockReturnValue(unsubscribe);
  hooks.recover.mockReturnValue(stop);
  const check = vi
    .spyOn(api, "check")
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(denied);
  const prompt = vi.spyOn(api, "request").mockRejectedValue(Error("closed"));
  const dispose = watchSelectionOverlayPermission();
  await store.getState().refresh();
  expect(store.getState().permission?.status).toBe("unknown");
  hooks.watch.mock.calls[0][0]();
  await store.getState().refresh();
  expect(check).toHaveBeenCalledTimes(2);
  await store.getState().request(() => false);
  expect(prompt).not.toHaveBeenCalled();
  await store.getState().request();
  expect(store.getState().permission?.status).toBe("unknown");
  dispose();
  expect(stop).toHaveBeenCalledOnce();
  expect(unsubscribe).toHaveBeenCalledOnce();
});
