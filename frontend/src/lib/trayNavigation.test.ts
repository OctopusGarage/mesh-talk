// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { acknowledgeWhenReady, useTrayNavigation } from "./trayNavigation";
const events = vi.hoisted(() => ({ listen: vi.fn(), emit: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => events);
it("retries subscription and receipts separately and denies retired tickets", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const stop = vi.fn();
  events.listen.mockRejectedValueOnce(Error("busy")).mockResolvedValue(stop);
  events.emit
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(undefined);
  let nav!: ReturnType<typeof useTrayNavigation>;
  function Shell({ scope }: { scope: string | null }) {
    nav = useTrayNavigation(scope);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(createElement(Shell, { scope: "first" })),
    );
    expect(nav.failed).toBe(true);
    await act(async () => nav.retry());
    const send = (payload: unknown) =>
      act(() => {
        events.listen.mock.calls[1][1]({ payload });
      });
    send(null);
    send("other");
    expect(nav.destination).toBeNull();
    send("settings");
    const old = nav.destination!;
    send(["help", 1]);
    act(() => old.acknowledge());
    expect(nav.destination?.target).toBe("help");
    await act(async () => nav.destination!.acknowledge());
    expect(nav.failed).toBe(true);
    await act(async () => nav.retry());
    expect(events.emit).toHaveBeenCalledTimes(2);
    expect(events.emit).toHaveBeenLastCalledWith("tray-handled", ["help", 1]);
    expect(nav.failed).toBe(false);
    send(["about", 2]);
    const retired = nav.destination!;
    await act(async () => root.render(createElement(Shell, { scope: null })));
    send("settings");
    retired.acknowledge();
    expect(stop).toHaveBeenCalledOnce();
    expect(nav.destination).toBeNull();
    expect(events.emit).toHaveBeenCalledTimes(2);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
it("acknowledges only a visible, interactive destination and disconnects on cancellation", async () => {
  const dialog = document.body.appendChild(document.createElement("dialog"));
  const request = { target: "help", acknowledge: vi.fn() };
  try {
    dialog.setAttribute("inert", "");
    acknowledgeWhenReady(request, "dialog")?.();
    acknowledgeWhenReady(request, "dialog");
    dialog.dataset.state = "closed";
    dialog.removeAttribute("inert");
    await Promise.resolve();
    expect(request.acknowledge).not.toHaveBeenCalled();
    dialog.dataset.state = "open";
    await Promise.resolve();
    expect(request.acknowledge).toHaveBeenCalledOnce();
    acknowledgeWhenReady(request, "dialog");
    expect(request.acknowledge).toHaveBeenCalledTimes(2);
  } finally {
    dialog.remove();
  }
});
