import { it, expect, vi } from "vitest";
import { linkedInput, desktops } from "./calls";
const { invoke, sensitive } = vi.hoisted(() => ({
  invoke: vi.fn(),
  sensitive: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke, Channel: class {} }));
vi.mock("./sensitiveInvoke", () => ({ invokeSensitive: sensitive }));
it("binds the invalidation channel, control approval and teardown to the captured generation", async () => {
  invoke.mockResolvedValueOnce(7).mockResolvedValue(undefined);
  const stop = vi.fn();
  const watch = await linkedInput.watch("owner", stop);
  expect(invoke).toHaveBeenCalledWith(
    "watch_linked_display",
    expect.objectContaining({
      owner: "owner",
      windowHours: 8,
      visitMinutes: 10,
    }),
  );
  invoke.mock.calls[0][1].invalidated.onmessage();
  expect(stop).toHaveBeenCalledOnce();
  await linkedInput.authorize("owner", "peer", watch.generation);
  expect(sensitive).toHaveBeenCalledWith("authorize_linked_input", {
    owner: "owner",
    peer: "peer",
    host: true,
    generation: 7,
  });
  const packet = {
    peer: "peer",
    token: "visit",
    session: "current",
    seq: 1,
    at: 4,
    input: { kind: "pulse" as const },
  };
  await linkedInput.deliver("owner", packet);
  expect(invoke).toHaveBeenLastCalledWith("linked_input", {
    owner: "owner",
    packet,
  });
  invoke.mockRejectedValueOnce(Error("closed"));
  await expect(linkedInput.end("visit", "current")).resolves.toBeUndefined();
  watch.release();
  expect(invoke).toHaveBeenLastCalledWith("unwatch_linked_display", {
    generation: 7,
  });
});
it("requires sensitive approval to remember a desktop and scopes frame reads to the returned token", async () => {
  await desktops.remember("owner", "peer", 30);
  expect(sensitive).toHaveBeenCalledWith("remember_desktop", {
    owner: "owner",
    peer: "peer",
    minutes: 30,
  });
  invoke.mockResolvedValueOnce({ token: "visit" });
  const { token } = await desktops.open("owner", "peer", 5, 1);
  expect(invoke).toHaveBeenLastCalledWith("open_desktop", {
    owner: "owner",
    peer: "peer",
    generation: 5,
    index: 1,
  });
  await desktops.frame(token);
  expect(invoke).toHaveBeenLastCalledWith("desktop_frame", { token });
  await desktops.saved("owner");
  expect(invoke).toHaveBeenLastCalledWith("saved_desktop", {
    owner: "owner",
    forget: false,
  });
});
