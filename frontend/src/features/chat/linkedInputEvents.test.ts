import { it, expect } from "vitest";
import { picturePoint } from "./linkedInputEvents";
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
