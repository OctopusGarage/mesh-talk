import { afterEach, it, expect, vi } from "vitest";
import { captureInput, picturePoint } from "./linkedInputEvents";
it("uses normalized visible pixels and rejects letterboxing and missing geometry", () => {
  const video = {
    videoWidth: 1600,
    videoHeight: 900,
    getBoundingClientRect: () => ({
      left: -100,
      top: 50,
      width: 800,
      height: 800,
    }),
  } as HTMLVideoElement;
  expect(picturePoint(video, 300, 450)).toEqual({ x: 0.5, y: 0.5 });
  expect(picturePoint(video, 300, 60)).toBeNull();
  expect(picturePoint(video, -100, 225)).toEqual({ x: 0, y: 0 });
  expect(
    picturePoint({ ...video, videoWidth: 0 } as HTMLVideoElement, 300, 450),
  ).toBeNull();
});

afterEach(() => vi.unstubAllGlobals());

function controller() {
  vi.stubGlobal("window", new EventTarget());
  const handlers = new Map<
    string,
    (event: Partial<PointerEvent & KeyboardEvent & WheelEvent>) => void
  >();
  const video = {
    videoWidth: 800,
    clientHeight: 600,
    videoHeight: 600,
    getBoundingClientRect: () => ({ left: 0, top: 0, width: 800, height: 600 }),
    focus: vi.fn(),
    setPointerCapture: vi.fn(),
    hasPointerCapture: vi.fn(() => true),
    releasePointerCapture: vi.fn(),
    addEventListener: handlers.set.bind(handlers),
  };
  const send = vi.fn();
  const stop = vi.fn();
  const release = captureInput(
    video as unknown as HTMLVideoElement,
    send,
    stop,
  );
  const fire = (
    name: string,
    event: Partial<PointerEvent & KeyboardEvent & WheelEvent> = {},
  ) =>
    handlers.get(name)!({
      isTrusted: true,
      isPrimary: true,
      pointerId: 7,
      button: 0,
      buttons: 1,
      clientX: 400,
      clientY: 300,
      timeStamp: 10,
      preventDefault: vi.fn(),
      ...event,
    });
  return { video, fire, send, stop, release };
}

it("does not send a press when the viewer silently declines pointer capture", () => {
  const { video, fire, send, stop, release } = controller();
  video.hasPointerCapture.mockReturnValue(false);
  fire("pointerdown");
  expect(stop).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  release();
  expect(video.releasePointerCapture).not.toHaveBeenCalled();
});

it("ends the drag on primary release even within the move throttle", () => {
  const { fire, send, stop, release } = controller();
  fire("pointerdown");
  fire("pointermove");
  fire("pointermove", { buttons: 2, timeStamp: 11 });
  expect(stop).toHaveBeenCalledOnce();
  expect(send.mock.calls.map(([event]) => event.action)).toEqual([
    "down",
    "move",
  ]);
  release();
});

it("ignores other pointers and releases the owned capture once on downgrade", () => {
  const { video, fire, send, stop, release } = controller();
  fire("pointerdown");
  for (const event of [
    "pointermove",
    "lostpointercapture",
    "pointercancel",
    "pointerup",
  ])
    fire(event, { pointerId: 8 });
  expect(send).toHaveBeenCalledOnce();
  expect(stop).not.toHaveBeenCalled();
  release();
  release();
  expect(video.releasePointerCapture).toHaveBeenCalledExactlyOnceWith(7);
  window.dispatchEvent(new Event("blur"));
  expect(stop).not.toHaveBeenCalled();
});

it("cancels a captured drag on controller focus loss", () => {
  const { fire, stop, release } = controller();
  fire("pointerdown");
  window.dispatchEvent(new Event("blur"));
  expect(stop).toHaveBeenCalledOnce();
  release();
});

it("focuses only the picture and leaves secondary clicks out of the drag", () => {
  const { video, fire, send, stop, release } = controller();
  fire("pointerdown", { clientX: -1 });
  expect(video.focus).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  fire("pointerdown", { button: 2, buttons: 2 });
  expect(video.focus).toHaveBeenCalledWith({ preventScroll: true });
  expect(video.setPointerCapture).not.toHaveBeenCalled();
  expect(send).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ action: "secondary" }),
  );
  expect(stop).not.toHaveBeenCalled();
  release();
});

it("normalizes wheel units, clamps pages, and reserves zoom and active drags", () => {
  const { fire, send, release } = controller();
  for (const [deltaMode, deltaY, delta] of [
    [0, 5.6, 6],
    [1, -2, -32],
    [2, 2, 600],
    [0, -900, -600],
  ]) {
    fire("wheel", { deltaMode, deltaY });
    expect(send).toHaveBeenLastCalledWith({
      kind: "point",
      action: "wheel",
      x: 0.5,
      y: 0.5,
      delta,
    });
  }
  fire("wheel", { ctrlKey: true });
  fire("wheel", { isTrusted: false });
  expect(send).toHaveBeenCalledTimes(4);
  fire("pointerdown");
  fire("wheel", { deltaY: 1 });
  expect(send).toHaveBeenCalledTimes(5);
  release();
});
it("forwards only supported text, navigation and command keys", () => {
  const { fire, send, release } = controller();
  const stopPropagation = vi.fn();
  for (const event of [
    { key: "Escape" },
    { key: "Tab" },
    { key: "a", altKey: true },
    { key: "z", ctrlKey: true, shiftKey: true },
    { key: "w", metaKey: true },
    { key: "e", isComposing: true },
    { key: "x", isTrusted: false },
  ])
    fire("keydown", { ...event, stopPropagation });
  expect(stopPropagation).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  for (const [key, metaKey, ctrlKey] of [
    ["🌍", false, false],
    ["ArrowLeft", false, false],
    ["c", true, false],
    ["v", false, true],
  ] as const) {
    fire("keydown", { key, metaKey, ctrlKey, stopPropagation });
    expect(send).toHaveBeenLastCalledWith({
      kind: "key",
      key,
      command: metaKey || ctrlKey,
    });
  }
  expect(stopPropagation).toHaveBeenCalledTimes(4);
  release();
});
it.each(["lostpointercapture", "pointercancel", "pointerup"])(
  "ends a lost drag on %s without inventing a release coordinate",
  (kind) => {
    const { fire, send, stop, release } = controller();
    fire("pointerdown");
    fire(kind, { clientX: -1 });
    expect(stop).toHaveBeenCalledOnce();
    expect(send).toHaveBeenCalledOnce();
    release();
  },
);
it("stops on a capture exception and ignores stale and throttled moves", () => {
  const { video, fire, send, stop, release } = controller();
  video.setPointerCapture.mockImplementation(() => {
    throw new Error("pointer gone");
  });
  fire("pointerdown");
  expect(stop).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  release();
  const next = controller();
  next.fire("pointermove");
  next.fire("pointermove", { timeStamp: 15 });
  next.fire("pointermove", { isTrusted: false, timeStamp: 27 });
  next.fire("pointermove", { timeStamp: 27 });
  expect(next.send).toHaveBeenCalledTimes(2);
  next.release();
});
