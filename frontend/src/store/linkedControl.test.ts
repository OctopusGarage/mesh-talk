import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { linkedInput } from "@/lib/api/calls";
import { LinkedControl, monitorSize } from "./linkedControl";

beforeEach(() => {
  vi.useFakeTimers();
  vi.spyOn(linkedInput, "deliver").mockResolvedValue();
  vi.spyOn(linkedInput, "end").mockResolvedValue();
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

function host() {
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
    { owner: "owner", peer: "peer", token: "private", track },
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
  finish();
  await vi.advanceTimersByTimeAsync(1);
  expect(first.send).not.toHaveBeenCalled();
  const second = host();
  await vi.advanceTimersByTimeAsync(4100);
  expect(second.failed).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});
