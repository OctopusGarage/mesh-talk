// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, beforeEach, afterEach } from "vitest";
import { readingOrder, transcript, useImageText } from "./useImageText";
const state = vi.hoisted(() => ({ recognize: vi.fn(), current: true }));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({
    owner: "owner",
    current: () => state.current,
  }),
}));
vi.mock("@/lib/api", () => ({ chat: { imageTextRegions: state.recognize } }));
vi.mock("@/lib/sensitiveClipboard", () => ({ copySensitiveText: vi.fn() }));
const imageRef = { current: document.createElement("img") };
const row = { text: "项目托管报价升级", bounds: [0, 0, 0.5, 0.2] };
let root: ReturnType<typeof createRoot>;
let result: ReturnType<typeof useImageText>;
const canvases: HTMLCanvasElement[] = [];
function Preview({ source }: { source: string | null }) {
  result = useImageText(source, imageRef);
  return null;
}
async function show(source: string | null) {
  await act(async () => root.render(createElement(Preview, { source })));
}
async function settle() {
  await act(async () => vi.advanceTimersByTimeAsync(201));
}
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  state.current = true;
  state.recognize.mockReset().mockResolvedValue([row]);
  root = createRoot(document.createElement("div"));
  Object.defineProperties(imageRef.current, {
    naturalWidth: { value: 8000 },
    naturalHeight: { value: 4000 },
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage: vi.fn(),
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation(function (
    this: HTMLCanvasElement,
    cb,
  ) {
    canvases.push(this);
    expect(this.width * this.height).toBeLessThanOrEqual(4_000_000);
    expect(this.width).toBeLessThanOrEqual(2560);
    cb(new Blob(["png"]));
  });
  vi.stubGlobal(
    "FileReader",
    class {
      result = "data:image/png;base64,cG5n";
      onload = () => {};
      readAsDataURL() {
        this.onload();
      }
    },
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  canvases.length = 0;
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
it("skips transient opens, releases the canvas, and reuses analysis for highlight", async () => {
  await show("first");
  await show(null);
  await settle();
  expect(state.recognize).not.toHaveBeenCalled();
  await show("second");
  await settle();
  expect(state.recognize).toHaveBeenCalledWith("owner", "cG5n");
  expect(canvases[canvases.length - 1].width).toBe(0);
  expect(result.regions).toEqual([row]);
  await act(async () => result.toggle());
  expect(result.highlight).toBe(true);
  await show(null);
  expect(result.regions).toBeUndefined();
  expect(vi.getTimerCount()).toBe(0);
});
it("waits for actual work and skips superseded previews", async () => {
  let finish!: (rows: unknown[]) => void;
  state.recognize.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await show("a");
  await settle();
  await show("b");
  await settle();
  await show("c");
  await settle();
  expect(state.recognize).toHaveBeenCalledTimes(1);
  await act(async () => finish([{ text: "stale" }]));
  expect(state.recognize).toHaveBeenCalledTimes(2);
  expect(result.regions).toEqual([row]);
});
it("drops late results on close and ownership retirement", async () => {
  for (const retire of [false, true]) {
    let finish!: (rows: unknown[]) => void;
    state.recognize.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    await show("a");
    await settle();
    if (retire) state.current = false;
    else await show(null);
    await act(async () => finish([row]));
    expect(result.regions).toBeUndefined();
  }
});
it("allows explicit retries after failure or no text without idle polling", async () => {
  state.recognize
    .mockRejectedValueOnce(new Error("busy"))
    .mockResolvedValueOnce([]);
  await show("a");
  await settle();
  expect(result.regions).toBeNull();
  await act(async () => result.toggle());
  await settle();
  expect(result.regions).toEqual([]);
  await settle();
  expect(state.recognize).toHaveBeenCalledTimes(2);
  await act(async () => result.toggle());
  await settle();
  expect(result.regions).toEqual([row]);
});

it("groups aligned table cells without interleaving independent prose columns", () => {
  const box = (text: string, x: number, y: number, width = 0.1) => ({
    text,
    bounds: [x, y, width, 0.05] as [number, number, number, number],
  });
  const table = [
    box("4", 0, 0),
    box("5", 0, 0.2),
    box("Nexia", 0.2, 0.01),
    box("Nexia", 0.2, 0.2),
    box("报价", 0.4, 0),
    box("升级", 0.4, 0.2),
  ];
  expect(transcript(readingOrder(table))).toBe(
    "4\tNexia\t报价\n5\tNexia\t升级",
  );
  const prose = [
    box("a", 0, 0, 0.4),
    box("b", 0, 0.2, 0.4),
    box("c", 0.5, 0, 0.4),
    box("d", 0.5, 0.2, 0.4),
  ];
  expect(transcript(readingOrder(prose))).toBe("a\nb\nc\nd");
});
