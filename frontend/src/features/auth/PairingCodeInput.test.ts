// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { pairingPixels } from "@/lib/linkedDevices/pairingCode";
import { PairingCodeInput } from "./PairingCodeInput";

function png() {
  // PNG signature and 2400 × 1200 IHDR. The bitmap decoder is the test boundary.
  const bytes = new Uint8Array([
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 9, 96,
    0, 0, 4, 176,
  ]);
  return Object.assign(new File([bytes], "pair.png", { type: "image/png" }), {
    arrayBuffer: async () => bytes.buffer,
  });
}
function raster(width = 2400, height = 1200) {
  const bitmap = { width, height, close: vi.fn() };
  const decode = vi.fn().mockResolvedValue(bitmap);
  vi.stubGlobal("createImageBitmap", decode);
  const frame = { width: 1200, height: 600, data: new Uint8ClampedArray(4) };
  const context = {
    fillStyle: "",
    fillRect: vi.fn(),
    drawImage: vi.fn(),
    getImageData: vi.fn(() => frame),
  };
  const getContext = vi
    .spyOn(HTMLCanvasElement.prototype, "getContext")
    .mockReturnValue(context as unknown as CanvasRenderingContext2D);
  return { bitmap, decode, context, frame, getContext };
}
let host: HTMLDivElement | undefined;
let root: Root | undefined;
afterEach(async () => {
  if (root) await act(async () => root?.unmount());
  host?.remove();
  host = undefined;
  root = undefined;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("fits a large QR to a white canvas, releases its raster and clears the canvas", async () => {
  const { context, frame, getContext, bitmap } = raster();
  expect(await pairingPixels(png(), new AbortController().signal)).toBe(frame);
  expect(context.fillStyle).toBe("#fff");
  expect(context.fillRect).toHaveBeenCalledWith(0, 0, 1200, 600);
  expect(context.drawImage).toHaveBeenCalledWith(bitmap, 0, 0, 1200, 600);
  expect(context.getImageData).toHaveBeenCalledWith(0, 0, 1200, 600);
  expect(bitmap.close).toHaveBeenCalledOnce();
  expect(getContext.mock.contexts[0]).toMatchObject({ width: 0, height: 0 });
});

it.each(["early", "decoding", "small", "large", "no canvas"] as const)(
  "does not expose pixels on %s rejection",
  async (reason) => {
    const { bitmap, decode, context, getContext } = raster(
      reason === "large" ? 4097 : 300,
      reason === "small" ? 99 : 300,
    );
    const abort = new AbortController();
    if (reason === "early") abort.abort();
    if (reason === "decoding")
      decode.mockImplementationOnce(async () => {
        abort.abort();
        return bitmap;
      });
    if (reason === "no canvas") getContext.mockReturnValueOnce(null);
    expect(await pairingPixels(png(), abort.signal)).toBeUndefined();
    expect(decode).toHaveBeenCalledTimes(reason === "early" ? 0 : 1);
    expect(bitmap.close).toHaveBeenCalledTimes(reason === "early" ? 0 : 1);
    expect(context.drawImage).not.toHaveBeenCalled();
  },
);

async function mount() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const change = vi.fn();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () =>
    root!.render(
      createElement(PairingCodeInput, {
        id: "code",
        value: "abcd",
        disabled: false,
        onChange: change,
      }),
    ),
  );
  const field = host.querySelector<HTMLInputElement>("#code")!;
  const paste = async (files: File[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { files } });
    await act(async () => {
      field.dispatchEvent(event);
    });
    return event.defaultPrevented;
  };
  return {
    field,
    paste,
    change,
    choose: host.querySelector("button")!,
    picker: host.querySelector<HTMLInputElement>('[type="file"]')!,
  };
}
it.each(["valid", "missing", "failure"])(
  "keeps a pasted %s QR separate from plain text and restores keyboard focus",
  async (result) => {
    const { decode } = raster();
    const terminate = vi.fn();
    const sent = vi.fn();
    vi.stubGlobal(
      "Worker",
      class {
        terminate = terminate;
        onmessage?: (message: { data: string | null }) => void;
        postMessage(frame: unknown) {
          sent(frame);
          this.onmessage?.({
            data: result === "valid" ? "ab12 ".repeat(8) : null,
          });
        }
      },
    );
    const { field, paste, change, choose, picker } = await mount();
    const open = vi.spyOn(picker, "click").mockImplementation(() => {});
    await act(async () => {
      field.focus();
      choose.focus();
      choose.click();
    });
    expect(open).toHaveBeenCalledOnce();
    expect(field.getAttribute("aria-invalid")).toBe("true");
    expect(await paste([])).toBe(false);
    expect(change).not.toHaveBeenCalled();
    if (result === "failure")
      decode.mockRejectedValueOnce(Error("private image failure"));
    expect(await paste([png()])).toBe(true);
    expect(change.mock.calls).toEqual([
      [""],
      [result === "valid" ? "ab12".repeat(8) : "abcd"],
    ]);
    expect(document.activeElement).toBe(field);
    expect(terminate).toHaveBeenCalledTimes(result === "failure" ? 0 : 1);
    expect(sent).toHaveBeenCalledTimes(terminate.mock.calls.length);
    expect(host?.textContent).not.toContain("private image failure");
  },
);

it("ignores hidden, duplicate and retired paste work without replacing the current code", async () => {
  const { bitmap, decode } = raster();
  let finish!: (image: typeof bitmap) => void;
  decode.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(true);
  const { paste, change } = await mount();
  await paste([png()]);
  expect(change).not.toHaveBeenCalled();
  hidden.mockReturnValue(false);
  await paste([png()]);
  await paste([png()]);
  expect(decode).toHaveBeenCalledOnce();
  await act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(change).toHaveBeenCalledExactlyOnceWith("");
  await act(async () => root?.unmount());
  root = undefined;
  await act(async () => finish(bitmap));
  expect(bitmap.close).toHaveBeenCalledOnce();
  expect(change).toHaveBeenCalledOnce();
});
