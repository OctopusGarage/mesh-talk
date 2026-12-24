// @vitest-environment jsdom
import { Blob } from "node:buffer";
import { webcrypto } from "node:crypto";
import { act, createElement, Fragment, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { usePacks } from "@/store/packs";
import { chat } from "@/lib/api/chat";
import { imageSticker, ordered, personal } from "@/lib/personalStickers";
import { PersonalStickerGrid } from "./PersonalStickerGrid";

vi.mock("@/components/ui/context-menu", () => ({
  ContextMenu: Fragment,
  ContextMenuContent: ({ children }: { children: ReactNode }) => children,
  ContextMenuTrigger: ({ children }: { children: ReactNode }) => children,
  ContextMenuItem: ({
    children,
    onSelect,
  }: {
    children: ReactNode;
    onSelect: () => void;
  }) => createElement("button", { onClick: onSelect }, children),
}));
vi.mock("./StickerThumb", () => ({ StickerThumb: () => null }));
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMacOverlay: () => true,
}));
vi.mock("@/lib/packImages", () => ({ verifyPackImages: async () => {} }));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({ current: () => true }),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const send = vi.fn();
const rows = () => ordered(personal()!.snapshot().catalog.rows);
const tiles = () =>
  Array.from(host.querySelectorAll<HTMLButtonElement>("[data-sticker-hash]"));
const button = (name: string) =>
  Array.from(host.querySelectorAll("button")).find((b) =>
    [b.textContent, b.getAttribute("aria-label")].includes(
      name.includes(".") ? name : "personalStickers." + name,
    ),
  )!;
const click = async (target: string | HTMLElement) =>
  act(async () => {
    (typeof target === "string" ? button(target) : target).click();
  });
async function render(count: number) {
  const lib = personal()!;
  for (let i = 1; i <= count; i++)
    await lib.add(await imageSticker(Uint8Array.of(i), "image/png"));
  await act(async () =>
    root.render(
      createElement(PersonalStickerGrid, {
        recent: false,
        disabled: false,
        onSend: send,
      }),
    ),
  );
  return lib;
}
async function change(input: HTMLInputElement, value: string) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("crypto", webcrypto);
  vi.stubGlobal("Blob", Blob);
  send.mockClear();
  usePacks.setState({ scope: { owner: "local", account: "me" }, packs: [] });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("keeps the original bytes across import, export, removal and restore", async () => {
  const lib = await render(0);
  async function upload(selector: string, file: Pick<Blob, "size">) {
    const input = host.querySelector<HTMLInputElement>(selector)!;
    Object.defineProperty(input, "files", {
      value: [file],
      configurable: true,
    });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
      await vi.waitFor(() =>
        expect(lib.snapshot().catalog.rows.some((r) => r.rank != null)).toBe(
          true,
        ),
      );
    });
  }
  await click("local");
  const png = new Blob([Uint8Array.of(2, 3)], { type: "image/png" });
  await upload("input[multiple]", png);
  const original = rows()[0];
  await upload("input[multiple]", { size: 1e9 });
  expect(host.textContent).toContain("personalStickers.failed");
  await click("edit");
  const retry = vi.spyOn(lib, "retry");
  await click("common.retry");
  expect(retry).toHaveBeenCalledOnce();
  const anchor = vi
    .spyOn(HTMLAnchorElement.prototype, "click")
    .mockImplementation(() => {});
  const createObjectURL = vi.fn((_file: Pick<Blob, "size">) => "blob:stickers");
  const revokeObjectURL = vi.fn();
  vi.stubGlobal("URL", { createObjectURL, revokeObjectURL });
  vi.useFakeTimers();
  await click("export");
  await act(async () => {
    await vi.waitFor(() => expect(anchor).toHaveBeenCalledOnce());
    vi.advanceTimersByTime(30000);
  });
  expect(revokeObjectURL).toHaveBeenCalledWith("blob:stickers");
  vi.useRealTimers();
  await click(tiles()[0]);
  await click("remove");
  expect(rows()).toHaveLength(0);
  await click("edit");
  await click("import");
  await upload('input[accept=".mtstickers"]', createObjectURL.mock.calls[0][0]);
  expect(rows()[0].hash).toBe(original.hash);
  expect((await lib.read(rows()[0])).url).toBe("data:image/png;base64,AgM=");
});
it("filters, sends, selects across pages and restores a batch without sending during edits", async () => {
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private notify: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      observe() {
        this.notify([{ isIntersecting: false }]);
        this.notify([{ isIntersecting: true }]);
      }
      disconnect() {}
    },
  );
  await render(21);
  const search = host.querySelector<HTMLInputElement>('input[type="search"]')!;
  await change(search, "no matches");
  expect(tiles()).toHaveLength(0);
  await change(search, "PNG");
  expect(tiles()).toHaveLength(20);
  await act(async () => {
    await personal()!.read(rows()[0]);
  });
  await click(tiles()[0]);
  expect(send).toHaveBeenCalledOnce();
  await click("edit");
  await click(tiles()[0]);
  await click(tiles()[0]);
  expect(button("remove").disabled).toBe(true);
  await click(tiles()[1]);
  await click("next");
  expect(tiles()).toHaveLength(1);
  await click(tiles()[0]);
  await click("prev");
  await click("remove");
  expect(rows()).toHaveLength(19);
  await click("undo");
  expect(rows()).toHaveLength(21);
  expect(send).toHaveBeenCalledOnce();
});
it("captures drag on the panel, changes page and consumes the click after drop", async () => {
  await render(21);
  const panel = host.firstElementChild as HTMLElement;
  panel.setPointerCapture = vi.fn();
  const hit = vi.fn();
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: hit,
  });
  try {
    const pointer = async (target: HTMLElement, type: string, x: number) =>
      act(async () => {
        target.dispatchEvent(
          Object.assign(
            new MouseEvent(type, { bubbles: true, buttons: 1, clientX: x }),
            { pointerId: 1, isPrimary: true },
          ),
        );
      });
    const hash = rows()[0].hash;
    await pointer(panel, "pointerdown", 0);
    await pointer(panel, "pointermove", 15);
    await pointer(tiles()[0], "pointerdown", 0);
    await pointer(panel, "pointerup", 0);
    await pointer(panel, "pointerup", 0);
    expect(hit).not.toHaveBeenCalled();
    await pointer(tiles()[0], "pointerdown", 0);
    hit.mockReturnValue(document.body);
    await pointer(panel, "pointermove", 10);
    await pointer(panel, "pointerup", 10);
    expect(rows()[0].hash).toBe(hash);
    hit.mockClear();
    await pointer(tiles()[0], "pointerdown", 0);
    await pointer(panel, "pointermove", 3);
    expect(hit).not.toHaveBeenCalled();
    hit.mockReturnValue(button("next"));
    await pointer(panel, "pointermove", 10);
    expect(tiles()).toHaveLength(1);
    await pointer(panel, "pointermove", 12);
    hit.mockReturnValue(tiles()[0]);
    await pointer(panel, "pointermove", 20);
    await pointer(panel, "pointerup", 20);
    expect(rows()[20].hash).toBe(hash);
    await act(async () => {
      tiles()[0].dispatchEvent(
        new MouseEvent("click", { detail: 1, bubbles: true }),
      );
    });
    expect(send).not.toHaveBeenCalled();
    const last = rows()[20].hash;
    await click("front");
    expect(rows()[0].hash).toBe(last);
  } finally {
    Reflect.deleteProperty(document, "elementFromPoint");
  }
});
it("bounds OCR, respects IME composition and retries a failed private tag save", async () => {
  const lib = await render(1);
  vi.stubGlobal(
    "Image",
    class {
      naturalWidth = 2560;
      naturalHeight = 1280;
      async decode() {}
    },
  );
  const drawImage = vi.fn();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage,
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockReturnValue(
    "data:image/png;base64,AQID",
  );
  const ocr = vi
    .spyOn(chat, "recognizeImageText")
    .mockResolvedValue("suggested");
  await click("tag");
  const input = () =>
    host.querySelector<HTMLInputElement>("#private-sticker-tag")!;
  await act(async () => {
    await vi.waitFor(() => expect(ocr).toHaveBeenCalledWith("local", "AQID"));
  });
  expect(drawImage).toHaveBeenCalledWith(expect.anything(), 0, 0, 1280, 640);
  expect(input().value).toBe("suggested");
  await change(input(), "private");
  const save = vi.spyOn(lib, "setTag").mockRejectedValueOnce(new Error("busy"));
  const key = async (key: string, isComposing = false) =>
    act(async () => {
      input().dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, isComposing }),
      );
    });
  await key("Tab");
  await key("Enter", true);
  expect(save).not.toHaveBeenCalled();
  await key("Enter");
  expect(host.textContent).toContain("personalStickers.failed");
  await click("common.save");
  expect(rows()[0].tag).toBe("private");
  await click("tag");
  await change(input(), "discard");
  await key("Escape");
  expect(rows()[0].tag).toBe("private");
  expect(ocr).toHaveBeenCalledOnce();
});

it("keeps an unreadable sticker removable and allows undo without sending", async () => {
  const lib = personal()!;
  vi.spyOn(lib, "read").mockRejectedValueOnce(new Error("missing"));
  await render(1);
  expect(tiles()[0].title).toBe("common.loadFailed");
  expect(tiles()[0].disabled).toBe(false);
  await act(async () => tiles()[0].click());
  expect(tiles()[0].title).not.toBe("common.loadFailed");
  expect(send).not.toHaveBeenCalled();
  await click("remove");
  expect(rows()).toHaveLength(0);
  await click("undo");
  expect(rows()).toHaveLength(1);
  expect(send).not.toHaveBeenCalled();
});

it("preserves the tag draft but blocks saving when the original disappears", async () => {
  const lib = await render(1);
  await click("tag");
  const input = host.querySelector<HTMLInputElement>("#private-sticker-tag")!;
  await change(input, "unsaved");
  await act(async () => {
    await lib.remove(new Set([rows()[0].hash]));
  });
  expect(host.contains(input)).toBe(true);
  expect(input.value).toBe("unsaved");
  expect(button("common.save").disabled).toBe(true);
  await click("common.cancel");
  expect(host.querySelector("input[type=search]")).toBe(document.activeElement);
});

it("retires private tag edits and restores focus when the active sticker library disappears", async () => {
  await render(1);
  const search = host.querySelector<HTMLInputElement>('input[type="search"]')!;
  for (const event of [
    new Event("pointerdown", { bubbles: true }),
    new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
    new CompositionEvent("compositionstart", { bubbles: true }),
  ])
    search.dispatchEvent(event);
  await click("tag");
  await change(
    host.querySelector<HTMLInputElement>("#private-sticker-tag")!,
    "private draft",
  );
  await act(async () => usePacks.setState({ scope: null }));
  const alert = host.querySelector('[role="alert"]');
  expect(alert?.textContent).toBe("personalStickers.libraryChanged");
  expect(document.activeElement).toBe(alert);
  await act(async () =>
    usePacks.setState({ scope: { owner: "another", account: "different" } }),
  );
  expect(host.querySelector("#private-sticker-tag")).toBeNull();
  expect(host.textContent).not.toContain("private draft");
  expect(send).not.toHaveBeenCalled();
});
