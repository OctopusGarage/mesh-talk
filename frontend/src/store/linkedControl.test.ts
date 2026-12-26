import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { linkedInput } from "@/lib/api/calls";
import { LinkedControl, monitorSize, useVisitClipboard } from "./linkedControl";

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(linkedInput, "deliver").mockResolvedValue();
  vi.spyOn(linkedInput, "end").mockResolvedValue();
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function endpoint(role: "host" | "controller") {
  const send = vi.fn();
  const channel = {
    readyState: "open",
    bufferedAmount: 0,
    send,
    close: vi.fn(),
  } as unknown as RTCDataChannel;
  const settings = { width: 1920, height: 1080, displaySurface: "monitor" };
  const track = {
    readyState: "live",
    getSettings: () => settings,
  } as unknown as MediaStreamTrack;
  const ready = vi.fn(),
    failed = vi.fn();
  const control = new LinkedControl(
    channel,
    "visit",
    role === "host"
      ? { owner: "owner", peer: "peer", token: "private", track }
      : undefined,
    () => true,
    ready,
    failed,
  );
  function receive(
    seq: number,
    input: object = { kind: "pulse" },
    epoch = JSON.parse(send.mock.calls[0][0]).epoch,
  ) {
    channel.onmessage?.call(
      channel,
      new MessageEvent("message", {
        data: JSON.stringify({ seq, epoch, input }),
      }),
    );
  }
  return { control, failed, send, ready, receive, track, settings, channel };
}
const host = () => endpoint("host");

it.each(["onclose", "onerror"] as const)(
  "reports transport loss on %s and immediately ends native input once",
  async (event) => {
    const { channel, failed } = host();
    await vi.advanceTimersByTimeAsync(1);
    if (event === "onclose") channel.onclose?.(new Event("close"));
    else channel.onerror?.(new Event("error") as RTCErrorEvent);
    expect(linkedInput.end).toHaveBeenCalledExactlyOnceWith("private", "visit");
    expect(failed).toHaveBeenCalledExactlyOnceWith("connectionLost");
    expect(vi.getTimerCount()).toBe(0);
    expect(channel.onclose).toBeNull();
    expect(channel.onerror).toBeNull();
  },
);

it("rejects window capture for control", () => {
  expect(() =>
    monitorSize({
      readyState: "live",
      getSettings: () => ({ displaySurface: "window", width: 100, height: 80 }),
    } as MediaStreamTrack),
  ).toThrow();
});
it("requires native admission before publishing a challenge and never transmits its token", async () => {
  const { control, send, ready, receive } = host();
  expect(send).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(send.mock.calls[0][0]).not.toContain("private");
  expect(ready).not.toHaveBeenCalled();
  receive(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(ready).toHaveBeenCalledOnce();
  control.close();
  expect(linkedInput.end).toHaveBeenCalledWith("private", "visit");
  expect(vi.getTimerCount()).toBe(0);
});
it.each(["replay", "stale", "display", "gap", "escalate", "overflow"])(
  "retires %s input before committing it",
  async (cause) => {
    const { failed, receive, settings } = host();
    await vi.advanceTimersByTimeAsync(1);
    receive(1);
    await vi.advanceTimersByTimeAsync(1);
    if (cause === "stale") await vi.advanceTimersByTimeAsync(2100);
    if (cause === "display") settings.width = 1080;
    if (cause === "overflow") for (let i = 2; i < 18; i++) receive(i);
    receive(
      cause === "replay"
        ? 1
        : cause === "gap"
          ? 3
          : cause === "overflow"
            ? 18
            : 2,
      {
        kind: cause === "escalate" ? "begin" : "key",
        key: "k",
        command: false,
      },
    );
    await vi.advanceTimersByTimeAsync(1);
    expect(failed).toHaveBeenCalledOnce();
    expect(linkedInput.deliver).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  },
);
it("cancels a late native admission and expires a silent channel", async () => {
  let finish!: () => void;
  vi.mocked(linkedInput.deliver).mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  const first = host();
  first.control.close();
  expect(linkedInput.end).toHaveBeenCalledExactlyOnceWith("private", "visit");
  finish();
  await vi.advanceTimersByTimeAsync(1);
  expect(linkedInput.end).toHaveBeenCalledTimes(2);
  expect(linkedInput.end).toHaveBeenLastCalledWith("private", "visit");
  expect(first.send).not.toHaveBeenCalled();
  const second = host();
  await vi.advanceTimersByTimeAsync(4100);
  expect(second.failed).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it("ignores a delayed native refusal after ending the exact pending visit", async () => {
  let reject!: (error: Error) => void;
  vi.mocked(linkedInput.deliver).mockImplementationOnce(
    () =>
      new Promise<void>((_, fail) => {
        reject = fail;
      }),
  );
  const { control, ready, failed, send } = host();
  control.close();
  expect(linkedInput.end).toHaveBeenCalledExactlyOnceWith("private", "visit");
  reject(new Error("Retired visit"));
  await vi.advanceTimersByTimeAsync(1);
  expect(linkedInput.end).toHaveBeenCalledOnce();
  expect(ready).not.toHaveBeenCalled();
  expect(failed).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});

it("rejects a fresh challenge reply after silence before the next tick", async () => {
  const { receive, failed, send } = host();
  await vi.advanceTimersByTimeAsync(3500);
  const latest = JSON.parse(
    send.mock.calls[send.mock.calls.length - 1][0],
  ).epoch;
  receive(1, { kind: "pulse" }, latest);
  await vi.advanceTimersByTimeAsync(0);
  expect(failed).toHaveBeenCalledOnce();
  expect(linkedInput.deliver).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["rollback", "elapsed", "ipc"])(
  "rejects queued input before native delivery after %s",
  async (cause) => {
    const { receive, failed } = host();
    await vi.advanceTimersByTimeAsync(1);
    receive(1);
    await vi.advanceTimersByTimeAsync(1);
    receive(2, { kind: "key", key: "k", command: false });
    if (cause === "rollback") vi.setSystemTime(Date.now() - 100);
    else
      vi.spyOn(performance, "now").mockReturnValue(
        performance.now() + (cause === "elapsed" ? 2000 : 801),
      );
    await vi.advanceTimersByTimeAsync(0);
    expect(failed).toHaveBeenCalledOnce();
    expect(linkedInput.deliver).toHaveBeenCalledTimes(2);
    expect(linkedInput.end).toHaveBeenCalledWith("private", "visit");
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each(["send", "receive"])(
  "does not resume controller input on %s before the overdue heartbeat",
  (action) => {
    const { control, receive, send, ready, failed } = endpoint("controller");
    receive(0, {}, crypto.randomUUID());
    expect(ready).toHaveBeenCalledOnce();
    expect(send).toHaveBeenCalledOnce();
    vi.setSystemTime(Date.now() + 3500);
    if (action === "send")
      control.send({ kind: "key", key: "k", command: false });
    else receive(0, {}, crypto.randomUUID());
    expect(failed).toHaveBeenCalledOnce();
    expect(send).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("does not extend an old challenge when wall time stalls", async () => {
  const { receive, failed } = host();
  await vi.advanceTimersByTimeAsync(1);
  vi.spyOn(performance, "now").mockReturnValue(2000);
  receive(1);
  expect(failed).toHaveBeenCalledOnce();
  expect(linkedInput.deliver).toHaveBeenCalledTimes(1);
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["host", "controller"] as const)(
  "negotiates bounded explicit text on the %s without native input",
  async (role) => {
    const { control, channel, send } = endpoint(role);
    await vi.advanceTimersByTimeAsync(1);
    const message = (body: object) =>
      channel.onmessage?.(
        new MessageEvent("message", { data: JSON.stringify(body) }),
      );
    const pulse = (seq: number) =>
      message({
        epoch:
          role === "host"
            ? JSON.parse(send.mock.calls[send.mock.calls.length - 1][0]).epoch
            : crypto.randomUUID(),
        seq,
        input: { kind: "pulse" },
        clipboard: true,
      });
    const state = useVisitClipboard.getState;
    message({ type: "clipboard", text: "early" });
    expect(state().offer).toBeUndefined();
    pulse(1);
    await vi.advanceTimersByTimeAsync(1);
    const share = state().send!;
    expect(share("a".repeat(1025))).toBe(false);
    expect(share("secret")).toBe(true);
    expect(JSON.parse(send.mock.calls[send.mock.calls.length - 1][0])).toEqual({
      type: "clipboard",
      text: "secret",
    });
    const count = vi.mocked(linkedInput.deliver).mock.calls.length;
    for (const text of ["", "\0", "a".repeat(1025), "first", "second"])
      message({ type: "clipboard", text });
    const first = state().offer!;
    expect(first.text).toBe("first");
    expect(first.valid()).toBe(true);
    expect(linkedInput.deliver).toHaveBeenCalledTimes(count);
    for (let i = 2; i <= 32; i++) {
      await vi.advanceTimersByTimeAsync(1000);
      pulse(i);
    }
    expect(first.valid()).toBe(false);
    expect(state().offer).toBeUndefined();
    message({ type: "clipboard", text: "new" });
    expect(state().offer?.valid()).toBe(true);
    control.close();
    expect(state().offer).toBeUndefined();
    expect(state().send).toBeUndefined();
    expect(share("late")).toBe(false);
  },
);
it("does not share text with an older controller", async () => {
  const { control, receive } = host();
  await vi.advanceTimersByTimeAsync(1);
  receive(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(useVisitClipboard.getState().send).toBeUndefined();
  control.close();
});

it.each([
  null,
  "{",
  "x".repeat(6401),
  JSON.stringify({ padding: "x".repeat(513) }),
  JSON.stringify({ epoch: 1 }),
  JSON.stringify({ epoch: "short" }),
])(
  "retires invalid control frames before native delivery (case %#)",
  async (data) => {
    const { channel, failed, ready } = endpoint("controller");
    const receive = channel.onmessage!;
    receive.call(channel, new MessageEvent("message", { data }));
    receive.call(channel, new MessageEvent("message", { data }));
    expect(failed).toHaveBeenCalledOnce();
    expect(ready).not.toHaveBeenCalled();
    expect(channel.close).toHaveBeenCalledOnce();
    expect(linkedInput.deliver).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  },
);
it.each(["closed", "buffered", "throw"])(
  "does not activate control when the challenge response is %s",
  async (mode) => {
    const { channel, send, failed, ready } = endpoint("controller");
    if (mode === "closed") Object.assign(channel, { readyState: "closed" });
    if (mode === "buffered") Object.assign(channel, { bufferedAmount: 8193 });
    if (mode === "throw")
      send.mockImplementation(() => {
        throw Error("closed");
      });
    channel.onmessage!.call(
      channel,
      new MessageEvent("message", {
        data: JSON.stringify({ epoch: crypto.randomUUID() }),
      }),
    );
    expect(failed).toHaveBeenCalledOnce();
    expect(ready).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  },
);
it("ends the visit on native delivery rejection and discards queued input", async () => {
  const { receive, failed, ready } = host();
  await vi.advanceTimersByTimeAsync(1);
  vi.mocked(linkedInput.deliver).mockRejectedValueOnce(
    Error("permission revoked"),
  );
  receive(1);
  receive(2);
  await vi.advanceTimersByTimeAsync(1);
  expect(linkedInput.deliver).toHaveBeenCalledTimes(2);
  expect(failed).toHaveBeenCalledOnce();
  expect(ready).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});
