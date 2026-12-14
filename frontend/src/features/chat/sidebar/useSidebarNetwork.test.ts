// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useSidebarNetwork } from "./useSidebarNetwork";

const { networkInfo, networkName } = vi.hoisted(() => ({
  networkInfo: vi.fn(),
  networkName: vi.fn(),
}));
vi.mock("@/lib/api", () => ({ chat: { networkName }, diag: { networkInfo } }));
vi.mock("@/lib/nativeWindowVisibility", () => ({
  isNativeWindowMinimized: () => false,
  subscribeNativeWindowMinimized: () => () => {},
}));

let root: ReturnType<typeof createRoot>;
let state: ReturnType<typeof useSidebarNetwork>;
function Probe({ ready }: { ready: boolean }) {
  state = useSidebarNetwork(ready);
  return null;
}
const render = async (ready = true) =>
  act(async () => root.render(createElement(Probe, { ready })));
const tick = async (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
const focus = async () =>
  act(async () => {
    window.dispatchEvent(new Event("focus"));
  });

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.useFakeTimers();
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  networkInfo.mockReset().mockResolvedValue({ interfaces: ["a", "b"] });
  networkName.mockReset().mockResolvedValue("Home");
  root = createRoot(document.createElement("div"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it("keeps a stable name through focus, reordering and one miss, then adopts a new name", async () => {
  await render(false);
  expect(networkInfo).not.toHaveBeenCalled();
  await render();
  expect(state.ssid).toBe("Home");
  networkInfo.mockResolvedValue({ interfaces: ["b", "a"] });
  await focus();
  await tick(240_000);
  expect(networkName).toHaveBeenCalledOnce();
  networkName.mockResolvedValueOnce(null).mockResolvedValue("Office");
  await tick(60_000);
  expect(networkName).toHaveBeenCalledTimes(2);
  expect(state.ssid).toBe("Home");
  await tick(60_000);
  expect(state.ssid).toBe("Office");
});

it("falls back after two failures without reporting the device offline", async () => {
  await render();
  networkName
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValue(null);
  await tick(300_000);
  expect(state.ssid).toBe("Home");
  await tick(60_000);
  expect(state).toEqual({ ssid: null, noNetwork: false });
  await tick(240_000);
  expect(networkName).toHaveBeenCalledTimes(3);
});

it("retires old results across disconnect and reconnect even with the same address", async () => {
  let finish!: (name: string) => void;
  networkName.mockImplementationOnce(
    () =>
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
  );
  await render();
  networkInfo.mockResolvedValueOnce({ interfaces: [] });
  await focus();
  expect(state).toEqual({ ssid: null, noNetwork: true });
  await focus();
  expect(networkName).toHaveBeenCalledOnce();
  await act(async () => finish("Old"));
  expect(state).toEqual({ ssid: "Home", noNetwork: false });
  expect(networkName).toHaveBeenCalledTimes(2);
  networkInfo.mockResolvedValue({ interfaces: ["c"] });
  networkName.mockResolvedValue(null);
  await focus();
  expect(state.ssid).toBeNull();
  expect(networkName).toHaveBeenCalledTimes(3);
  await render(false);
  await tick(300_000);
  expect(networkName).toHaveBeenCalledTimes(3);
});

it("rechecks same-address connectivity changes and parks while hidden", async () => {
  await render();
  networkName.mockResolvedValue("Office");
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  expect(state.ssid).toBe("Office");
  vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  await act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await tick(600_000);
  expect(networkName).toHaveBeenCalledTimes(2);
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  await focus();
  expect(networkName).toHaveBeenCalledTimes(3);
});

it("does not accept a late name after the read deadline or overlap native work", async () => {
  await render();
  let finish!: (name: string) => void;
  networkName.mockImplementationOnce(
    () =>
      new Promise<string>((resolve) => {
        finish = resolve;
      }),
  );
  await tick(380_000);
  expect(state.ssid).toBe("Home");
  expect(networkName).toHaveBeenCalledTimes(2);
  await act(async () => finish("Late"));
  expect(state.ssid).toBe("Home");
  networkName.mockResolvedValue("Current");
  await focus();
  expect(state.ssid).toBe("Current");
});
