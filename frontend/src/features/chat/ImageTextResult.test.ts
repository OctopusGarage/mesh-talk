// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, beforeEach, afterEach } from "vitest";
import {
  selectedImageText,
  readingOrder,
  transcript,
  useImageText,
} from "./useImageText";
const state = vi.hoisted(() => ({
  recognize: vi.fn(),
  current: true,
  owner: "owner" as string | null,
}));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({
    owner: state.owner,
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
  state.owner = "owner";
  state.recognize.mockReset().mockResolvedValue([row]);
  root = createRoot(document.createElement("div"));
  Object.defineProperties(imageRef.current, {
    naturalWidth: { value: 8000, configurable: true },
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
    box("Header", 0, 0),
    box("4", 0, 0.1),
    box("5", 0, 0.2),
    box("Nexia", 0.2, 0.11),
    box("Nexia", 0.2, 0.2),
    box("报价", 0.4, 0.1),
    box("升级", 0.4, 0.2),
  ];
  expect(transcript(readingOrder(table))).toBe(
    "Header\n4\tNexia\t报价\n5\tNexia\t升级",
  );
  const prose = [
    box("a", 0, 0, 0.4),
    box("b", 0, 0.2, 0.4),
    box("c", 0.5, 0, 0.4),
    box("d", 0.5, 0.2, 0.4),
  ];
  expect(transcript(readingOrder(prose))).toBe("a\nb\nc\nd");
});

it("recovers from unavailable canvas, cancelled export and oversized PNG before invoking Vision", async () => {
  vi.mocked(HTMLCanvasElement.prototype.getContext).mockReturnValueOnce(null);
  vi.mocked(HTMLCanvasElement.prototype.toBlob)
    .mockImplementationOnce((cb) => cb(null))
    .mockImplementationOnce((cb) =>
      cb(new Blob([new Uint8Array(8 * 1024 * 1024 + 1)])),
    );
  for (const url of ["no-context", "empty", "oversized"]) {
    await show(url);
    await settle();
    expect(result.regions).toBeNull();
    expect(state.recognize).not.toHaveBeenCalled();
  }
  await show("good");
  await settle();
  expect(result.regions).toEqual([row]);
});
it("preserves partial words, table separators and line breaks only inside the OCR layer", () => {
  const layer = document.createElement("div");
  layer.innerHTML =
    "<span>North</span><span data-cell>42</span><span>South</span>";
  document.body.append(layer);
  const selection = window.getSelection()!;
  try {
    selection.setBaseAndExtent(
      layer.firstChild!.firstChild!,
      2,
      layer.lastChild!.firstChild!,
      3,
    );
    expect(selectedImageText()).toBe("");
    layer.dataset.imageText = "";
    expect(selectedImageText()).toBe("rth\t42\nSou");
    selection.collapseToEnd();
    expect(selectedImageText()).toBe("");
  } finally {
    selection.removeAllRanges();
    layer.remove();
  }
});

it("skips ownerless, undecoded and retired previews before submitting any pixels", async () => {
  state.owner = null;
  await show("ownerless");
  await settle();
  state.owner = "owner";
  Object.defineProperty(imageRef.current, "naturalWidth", { value: 0 });
  await show("undecoded");
  await settle();
  Object.defineProperty(imageRef.current, "naturalWidth", { value: 8000 });
  await show("retired");
  state.current = false;
  await settle();
  expect(state.recognize).not.toHaveBeenCalled();
});
it("drops a retired export and a late native error without poisoning the next scan", async () => {
  let complete!: (blob: Blob) => void;
  vi.mocked(HTMLCanvasElement.prototype.toBlob).mockImplementationOnce((cb) => {
    complete = cb;
  });
  await show("encoding");
  await settle();
  await show(null);
  await act(async () => complete(new Blob(["png"])));
  expect(state.recognize).not.toHaveBeenCalled();
  let reject!: (error: Error) => void;
  state.recognize.mockReturnValueOnce(
    new Promise((_, fail) => {
      reject = fail;
    }),
  );
  await show("processing");
  await settle();
  await show("replacement");
  await act(async () => reject(new Error("retired")));
  expect(result.regions).toBeUndefined();
  await settle();
  expect(result.regions).toEqual([row]);
});
