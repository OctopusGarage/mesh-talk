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
  const handlers = new Map<string, (event: Partial<PointerEvent>) => void>();
  const video = {
    videoWidth: 800,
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
  const fire = (name: string, event: Partial<PointerEvent> = {}) =>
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
