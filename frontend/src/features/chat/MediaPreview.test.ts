// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { saveAttachment } from "@/lib/attachmentSave";
import type { FileStatus } from "@/lib/types";

const state = vi.hoisted(() => ({
  motion: false,
  mac: true,
  current: true,
  session: 0,
  scrolling: false,
  onExit: undefined as undefined | (() => void),
  confirm: false,
  url: "blob:ordinary-image" as string | null,
  originalUrl: undefined as string | null | undefined,
  status: {
    file_conv: "ordinary-image",
    done: 4,
    total: 4,
    ready: true,
  } as FileStatus,
  sources: vi.fn(),
  capturePoster: vi.fn(),
  failPreview: false,
  cachedPoster: false,
  videoPoster: null as string | null,
  videoFailed: false,
  previewError: null as null | (() => void),
  originalError: null as null | ((error: unknown) => void),
  setError: vi.fn(),
  openChat: vi.fn(),
  openUrl: vi.fn().mockResolvedValue(undefined),
  writeText: vi.fn(async (_text: string) => {}),
  savedPath: undefined as string | undefined,
  reveal: vi.fn(),
  writeSelection: vi.fn((_type: string, _value: string) => {}),
}));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));
// These tests exercise selection/copy ownership; browser scenarios cover transitions.
vi.mock("framer-motion", () => {
  const element = (tag: string) => (props: Record<string, unknown>) =>
    createElement(
      tag,
      Object.fromEntries(
        Object.entries(props).filter(
          ([key]) =>
            !["initial", "animate", "exit", "layoutId", "transition"].includes(
              key,
            ),
        ),
      ),
    );
  return {
    AnimatePresence: ({
      children,
      onExitComplete,
    }: {
      children: ReactNode;
      onExitComplete?: () => void;
    }) => {
      if (onExitComplete) state.onExit = onExitComplete;
      return children;
    },
    motion: { div: element("div"), img: element("img") },
  };
});
vi.mock("@/lib/platform", () => ({ isMacOverlay: () => state.mac }));
vi.mock("@/lib/motion", () => ({
  ease: [0, 0, 1, 1],
  useMotionOK: () => state.motion,
}));
vi.mock("@/lib/attachmentSave", async (original) => ({
  ...(await original<typeof import("@/lib/attachmentSave")>()),
  saveAttachment: vi.fn(),
}));
vi.mock("@/lib/savedDownloads", () => ({
  useSavedDownloadPath: () => state.savedPath,
  savedDownloadPath: () => state.savedPath,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: state.openUrl,
  revealItemInDir: state.reveal,
}));
vi.mock("@/store/chat", () => {
  const chat = {
    setError: state.setError,
    open: state.openChat,
    peers: [],
    myAccountId: "a".repeat(32),
    accounts: [],
    favorites: {},
  };
  return {
    useChat: Object.assign(
      (select: (value: typeof chat) => unknown) => select(chat),
      { getState: () => chat },
    ),
    captureChatOwnership: () => {
      const session = state.session;
      return {
        owner: "owner",
        current: () => state.current && session === state.session,
      };
    },
  };
});
vi.mock("@/store/settings", () => ({
  useSettings: {
    getState: () => ({
      privacy: {
        confirm_sensitive_copy: state.confirm,
        clipboard_clear_seconds: 0,
      },
    }),
  },
}));
vi.mock("@/store/fileAvailability", () => ({
  useFileStatus: () => state.status,
  markUnavailableFileError: () => false,
}));
vi.mock("./mediaFile", async (original) => ({
  blobMime: () => "image/png",
  useFileObjectUrl: (
    _fileConv: string,
    enabled: boolean,
    _mime: string,
    options?: {
      preview?: boolean;
      onReadError?: (error: unknown) => void;
      retryKey?: number;
    },
  ) => {
    state.sources(enabled, options?.preview === true, options?.retryKey);
    if (options?.retryKey !== undefined)
      state.previewError = () =>
        options.onReadError?.(new Error("Preview failed"));
    else state.originalError = enabled ? (options?.onReadError ?? null) : null;
    if (enabled && !options?.preview && state.originalUrl !== undefined)
      return state.originalUrl;
    return enabled && !(options?.preview && state.failPreview)
      ? state.url
      : null;
  },
  captureVideoPoster: state.capturePoster,
  cachedVideoPoster: () =>
    state.cachedPoster
      ? { poster: "data:image/jpeg;base64,YQ==", width: 200, height: 100 }
      : undefined,
  useVideoPoster: () => ({
    poster: state.videoPoster,
    failed: state.videoFailed,
  }),
  withinInlineCap: (await original<typeof import("./mediaFile")>())
    .withinInlineCap,
}));
import { MediaPreview } from "./MediaPreview";
import { InlineMediaScrollingContext } from "./inlineMediaScrolling";

let host: HTMLDivElement;
let root: Root;
const ancestorMenu = vi.fn();
let imageSequence = 0;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue(undefined);
  ancestorMenu.mockClear();
  document.body.addEventListener("contextmenu", ancestorMenu);
  state.failPreview = false;
  state.originalUrl = undefined;
  state.cachedPoster = false;
  state.videoPoster = null;
  state.videoFailed = false;
  state.savedPath = undefined;
  state.reveal.mockReset().mockResolvedValue(undefined);
  state.onExit = undefined;
  state.motion = false;
  state.mac = true;
  state.current = true;
  state.scrolling = false;
  state.confirm = false;
  state.session++;
  state.url = `blob:ordinary-image-${++imageSequence}`;
  state.status = {
    file_conv: "ordinary-image",
    done: 4,
    total: 4,
    ready: true,
  };
  state.setError.mockReset();
  state.writeText.mockReset().mockResolvedValue(undefined);
  state.writeSelection.mockReset();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: state.writeText },
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  document.body.removeEventListener("contextmenu", ancestorMenu);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function renderImage(
  readOnly = false,
  localPreview?: { url: string; current: () => boolean; release: () => void },
  fileConv = "ordinary-image",
  temporaryReveal = false,
) {
  await act(async () =>
    root.render(
      createElement(
        InlineMediaScrollingContext.Provider,
        { value: state.scrolling },
        createElement(MediaPreview, {
          fileConv,
          name: "photo.png",
          size: 100,
          mime: "image/png",
          readOnly,
          temporaryReveal,
          localPreview,
        }),
      ),
    ),
  );
}
async function loadImage(image: HTMLImageElement, width = 800, height = 600) {
  Object.defineProperties(image, {
    naturalWidth: { configurable: true, value: width },
    naturalHeight: { configurable: true, value: height },
  });
  await act(async () => image.dispatchEvent(new Event("load")));
}
async function openImage(temporaryReveal = false) {
  await renderImage(false, undefined, "ordinary-image", temporaryReveal);
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        'button[aria-label="files.viewFullSize"]',
      )!
      .click(),
  );
  return host.querySelector<HTMLImageElement>(
    '[data-testid="file-image-lightbox"] img',
  )!;
}

it.each([
  ["https://example.com/path", "files.qrOpenLink"],
  ["https://EXAMPLE.com", "files.qrOpenLink"],
  ["a".repeat(32), "files.qrOpenChat"],
  ["b".repeat(32), null],
  ["javascript:alert(1)", null],
  [null, null],
])(
  "recognizes %s only on demand and gates navigation on action",
  async (payload, action) => {
    state.openUrl.mockClear();
    state.openChat.mockClear();
    let respond: ((event: MessageEvent<string | null>) => void) | undefined;
    const terminate = vi.fn();
    const startWorker = vi.fn();
    vi.stubGlobal(
      "Image",
      class {
        naturalWidth = 100;
        naturalHeight = 100;
        async decode() {}
      },
    );
    vi.stubGlobal(
      "Worker",
      class {
        onmessage?: (event: MessageEvent<string | null>) => void;
        terminate = terminate;
        constructor() {
          startWorker();
        }
        postMessage() {
          respond = this.onmessage;
        }
      },
    );
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
      fillRect: vi.fn(),
      drawImage: vi.fn(),
      getImageData: () => ({ data: new Uint8ClampedArray(40_000) }),
    } as unknown as CanvasRenderingContext2D);
    await openImage();
    expect(startWorker).not.toHaveBeenCalled();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          'button[aria-label="files.recognizeQr"]',
        )!
        .click(),
    );
    expect(startWorker).toHaveBeenCalledTimes(1);
    await act(async () =>
      respond?.(new MessageEvent("message", { data: payload })),
    );
    expect(terminate).toHaveBeenCalledTimes(1);
    const result = host.querySelector(
      'section[aria-label="files.recognizeQr"]',
    )!;
    expect(result.textContent).toContain(payload ?? "files.qrNotFound");
    expect(state.openUrl).not.toHaveBeenCalled();
    expect(state.openChat).not.toHaveBeenCalled();
    const actions = Array.from(result.querySelectorAll("button"));
    expect(actions.map((button) => button.textContent)).toEqual(
      action
        ? ["common.close", action, "common.copy"]
        : payload === null
          ? ["common.close", "common.retry"]
          : ["common.close", "common.copy"],
    );
    if (payload) {
      await act(async () => actions[actions.length - 1].click());
      expect(state.writeText).toHaveBeenCalledWith(payload);
      expect(state.openUrl).not.toHaveBeenCalled();
    }
    if (action) await act(async () => actions[1].click());
    if (action === "files.qrOpenLink")
      expect(state.openUrl).toHaveBeenCalledWith(new URL(payload!).href);
    if (action === "files.qrOpenChat")
      expect(state.openChat).toHaveBeenCalledWith(
        expect.objectContaining({ id: payload }),
      );
  },
);

it("keeps the preparing state until the received image can actually display", async () => {
  state.url = null;
  await renderImage();
  expect(host.textContent).toContain("transfer.imagePreparing");
  state.url = `blob:pending-image-${imageSequence}`;
  await renderImage();
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  const trigger = image.closest("button")!;
  expect(host.textContent).toContain("transfer.imagePreparing");
  expect(trigger.disabled).toBe(true);
  expect(image.style.opacity).toBe("0");
  await loadImage(image);
  expect(trigger.disabled).toBe(false);
  expect(image.style.opacity).toBe("1");
  expect(host.textContent).not.toContain("transfer.imagePreparing");
});

it("keeps a thumbnail through original read and decode failures and recovery", async () => {
  state.originalUrl = null;
  await openImage();
  const preview = () =>
    host.querySelector('[data-testid="image-preview-backdrop"]');
  const dialog = host.querySelector('[data-testid="file-image-lightbox"]')!;
  expect(preview()).not.toBeNull();
  expect(dialog.querySelector("img")).toBeNull();
  await act(async () => state.originalError?.(new Error("offline")));
  expect(dialog.textContent).toContain("files.originalUnavailable");
  state.originalUrl = "blob:broken";
  await renderImage();
  await act(async () =>
    dialog.querySelector("img")!.dispatchEvent(new Event("error")),
  );
  expect(dialog.textContent).toContain("files.imageUnsupported");
  expect(preview()).not.toBeNull();
  state.originalUrl = "blob:replacement";
  await renderImage();
  const original = dialog.querySelector("img")!;
  expect(original.style.visibility).toBe("hidden");
  await loadImage(original);
  expect(original.style.visibility).toBe("visible");
  expect(preview()).toBeNull();
  expect(dialog.textContent).not.toContain("transfer.imagePreparing");
  expect(dialog.textContent).toContain("files.recognizingText");
});

it("shows preparation for a saved photo without waiting for network bytes", async () => {
  state.savedPath = "/Downloads/photo.png";
  state.status = { ...state.status, ready: false, done: 0, total: 0 };
  state.url = null;
  await renderImage();
  expect(host.querySelector('[role="status"]')?.textContent).toBe(
    "transfer.imagePreparing",
  );
  expect(host.querySelector('[role="progressbar"]')).toBeNull();
});

it.each([false, true])(
  "fits legacy decoded geometry and retains it on remount (readOnly=%s)",
  async (readOnly) => {
    await renderImage(readOnly);
    const frame = () => host.querySelector<HTMLElement>("[data-media-frame]")!;
    expect(frame().style.aspectRatio).toBe("");
    await loadImage(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
      1600,
      200,
    );
    expect(frame().style.width).toBe("320px");
    expect(frame().style.aspectRatio).toBe("320 / 40");
    await act(async () => root.render(null));
    await renderImage(readOnly);
    expect(frame().style.aspectRatio).toBe("320 / 40");
    expect(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!.style
        .opacity,
    ).toBe("1");
  },
);

it("accepts late dimensions before decode and corrects a stale hint after decode", async () => {
  const props = { fileConv: "ordinary-image", name: "photo.png", size: 100 };
  await act(async () => root.render(createElement(MediaPreview, props)));
  await act(async () =>
    root.render(
      createElement(MediaPreview, { ...props, imageDimensions: [400, 800] }),
    ),
  );
  const frame = () => host.querySelector<HTMLElement>("[data-media-frame]")!;
  expect(frame().style.aspectRatio).toBe("160 / 320");
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
    100,
    100,
  );
  expect(frame().style.aspectRatio).toBe("100 / 100");
});

it("preserves the reserved frame through thumbnail pixel rounding", async () => {
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "ordinary-image",
        name: "photo.png",
        size: 100,
        imageDimensions: [1600, 1001],
      }),
    ),
  );
  const frame = host.querySelector<HTMLElement>("[data-media-frame]")!;
  const initial = frame.style.aspectRatio;
  expect(initial).toBe("320 / 200.2");
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
    768,
    480,
  );
  expect(frame.style.aspectRatio).toBe(initial);
});

it("prepares a replacement URL and does not carry an old decode failure forward", async () => {
  await renderImage();
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  await act(async () => image.dispatchEvent(new Event("error")));
  expect(host.textContent).toContain("files.imageUnsupported");
  const failure = host.querySelector('[role="status"]');
  expect(failure?.textContent).toBe("files.imageUnsupported");
  expect(failure?.querySelector("button")).toBeNull();
  state.url = `blob:replacement-${imageSequence}`;
  await renderImage();
  expect(host.textContent).not.toContain("files.imageUnsupported");
  expect(host.textContent).toContain("transfer.imagePreparing");
  const replacement = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  await loadImage(replacement, 200, 800);
  expect(
    replacement.closest<HTMLElement>("[data-inline-image]")!.className,
  ).toContain("aspect-[4/3]");
});

it("ignores image load and failure events after the captured session retires", async () => {
  await renderImage();
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  state.current = false;
  await loadImage(image);
  await act(async () => image.dispatchEvent(new Event("error")));
  expect(image.style.opacity).toBe("0");
  expect(host.textContent).not.toContain("files.imageUnsupported");
});

it("keeps history images noninteractive through preparation and display", async () => {
  await renderImage(true);
  expect(host.querySelector("button")).toBeNull();
  expect(host.textContent).toContain("transfer.imagePreparing");
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  await loadImage(image);
  expect(host.textContent).not.toContain("transfer.imagePreparing");
  expect(image.style.opacity).toBe("1");
  expect(host.querySelector("button")).toBeNull();
});
async function openSelectableImage(temporaryReveal = false) {
  const { chat } = await import("@/lib/api");
  vi.spyOn(chat, "imageTextRegions").mockResolvedValue([
    { text: "图片里的文字", bounds: [0, 0, 0.5, 0.1] },
  ]);
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage: vi.fn(),
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((cb) =>
    cb(new Blob(["png"])),
  );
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
  const image = await openImage(temporaryReveal);
  vi.useFakeTimers();
  try {
    await loadImage(image);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(200);
    });
  } finally {
    vi.useRealTimers();
  }
  const span = host.querySelector("[data-image-text] span")!;
  expect(span).toBeTruthy();
  window.getSelection()!.selectAllChildren(span);
  return image;
}
async function copySelection(image: HTMLElement) {
  const event = new Event("copy", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: { setData: state.writeSelection },
  });
  await act(async () => {
    image.dispatchEvent(event);
  });
  return event;
}

it("keeps native text selection while replacing the browser image menu", async () => {
  const image = await openSelectableImage();
  expect(
    host.querySelector("[data-image-text]")?.classList.contains("selectable"),
  ).toBe(true);
  expect(
    host
      .querySelector('[data-testid="file-image"]')!
      .classList.contains("select-text"),
  ).toBe(false);
  const context = new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
  });
  image.dispatchEvent(context);
  expect(context.defaultPrevented).toBe(true);
  expect(ancestorMenu).not.toHaveBeenCalled();
});

it("keeps the partial OCR highlight and copy target while the menu owns focus", async () => {
  await openSelectableImage();
  const span = host.querySelector("[data-image-text] span")!;
  const selection = window.getSelection()!;
  selection.setBaseAndExtent(span.firstChild!, 1, span.firstChild!, 4);
  vi.spyOn(span.parentElement!, "getBoundingClientRect").mockReturnValue(
    new DOMRect(100, 50, 400, 200),
  );
  Object.defineProperty(selection.getRangeAt(0), "getClientRects", {
    value: () => [new DOMRect(140, 70, 120, 40)],
  });
  await act(async () => {
    span.dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    );
  });
  selection.collapse(span.firstChild!, 0);
  const mark = host.querySelector<HTMLElement>("[data-image-text] i")!;
  expect([
    mark.style.left,
    mark.style.top,
    mark.style.width,
    mark.style.height,
  ]).toEqual(["10%", "10%", "30%", "20%"]);
  const copy = [
    ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
  ].find((item) => item.textContent?.includes("files.copySelected"))!;
  await act(async () => copy.click());
  expect(state.writeText).toHaveBeenCalledWith("片里的");
  expect(mark.isConnected).toBe(false);
});

it("selects only recognized lines and dismisses the selection before the preview", async () => {
  const image = await openSelectableImage();
  window.getSelection()?.removeAllRanges();
  const key = (key: string) =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key,
        metaKey: key === "a",
        bubbles: true,
        cancelable: true,
      }),
    );
  await act(async () => key("a"));
  await copySelection(image);
  expect(host.textContent).toContain("files.copyAllText");
  expect(state.writeSelection).toHaveBeenCalledWith(
    "text/plain",
    "图片里的文字",
  );
  await act(async () => key("Escape"));
  expect(window.getSelection()?.toString()).toBe("");
  expect(image.isConnected).toBe(true);
  await act(async () => key("Escape"));
  expect(image.isConnected).toBe(false);
});

it("routes native image text copy through the existing clipboard policy", async () => {
  const image = await openSelectableImage();
  const event = await copySelection(image);
  expect(event.defaultPrevented).toBe(true);
  expect(state.writeSelection).toHaveBeenCalledWith(
    "text/plain",
    "图片里的文字",
  );
  expect(state.writeText).not.toHaveBeenCalled();
  state.confirm = true;
  vi.spyOn(window, "confirm").mockReturnValue(false);
  state.writeSelection.mockClear();
  await copySelection(image);
  expect(window.confirm).toHaveBeenCalledWith("settings.confirmCopyPrompt");
  expect(state.writeSelection).not.toHaveBeenCalled();
});

it("blocks stale session copies and reports current clipboard failures", async () => {
  const image = await openSelectableImage();
  state.current = false;
  expect((await copySelection(image)).defaultPrevented).toBe(true);
  expect(state.writeSelection).not.toHaveBeenCalled();
  state.current = true;
  state.writeSelection.mockImplementationOnce(() => {
    throw new Error("clipboard unavailable");
  });
  await copySelection(image);
  expect(state.setError).toHaveBeenCalledWith("common.copyFailed");
});

it("isolates image actions from message menus on other platforms", async () => {
  state.mac = false;
  const image = await openImage();
  expect(image.classList.contains("select-text")).toBe(false);
  image.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
  expect(ancestorMenu).not.toHaveBeenCalled();
});

it("does not dismiss when image selection ends on the backdrop; a backdrop click still closes", async () => {
  const image = await openImage();
  const dialog = image.closest('[role="dialog"]')!;
  await act(async () => {
    image.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    dialog.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(
    host.querySelector('[data-testid="file-image-lightbox"]'),
  ).not.toBeNull();
  await act(async () => {
    dialog.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    dialog.dispatchEvent(new MouseEvent("click", { bubbles: true }));
  });
  expect(host.querySelector('[data-testid="file-image-lightbox"]')).toBeNull();
});

it.each(["image", "video"])(
  "wraps Tab at both ends of an open %s preview",
  async (kind) => {
    if (kind === "image") await openImage();
    else {
      await act(async () =>
        root.render(
          createElement(MediaPreview, {
            fileConv: "video",
            name: "clip.mp4",
            size: 100,
          }),
        ),
      );
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            'button[aria-label="files.playVideo"]',
          )!
          .click(),
      );
    }
    const dialog = host.querySelector(`[data-testid="file-${kind}-lightbox"]`)!;
    const selector =
      kind === "image"
        ? "button:not(:disabled), [tabindex='0']"
        : "button:not(:disabled), video[controls], a[href], input:not(:disabled)";
    const buttons = Array.from(dialog.querySelectorAll<HTMLElement>(selector));
    const [first] = buttons;
    const last = buttons[buttons.length - 1];
    expect(buttons.length).toBeGreaterThan(1);
    expect(document.activeElement).toBe(first);
    const press = (target: HTMLElement, shiftKey: boolean) =>
      target.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Tab",
          bubbles: true,
          cancelable: true,
          shiftKey,
        }),
      );
    expect(press(first, true)).toBe(false);
    expect(document.activeElement).toBe(last);
    expect(press(last, false)).toBe(false);
    expect(document.activeElement).toBe(first);
    expect(press(first, false)).toBe(kind === "video");
  },
);

it("zooms, resets and restores focus when the preview closes", async () => {
  const image = await openImage();
  const trigger = host.querySelector<HTMLButtonElement>(
    'button[aria-label="files.viewFullSize"]',
  )!;
  const zoomIn = host.querySelector<HTMLButtonElement>(
    'button[aria-label="files.zoomIn"]',
  );
  expect(zoomIn).not.toBeNull();
  await act(async () => zoomIn!.click());
  expect(
    image.closest('[data-testid="image-transform"]')?.getAttribute("style"),
  ).toContain("scale(1.25)");
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        'button[aria-label="files.fitToWindow"]',
      )!
      .click(),
  );
  expect(
    image.closest('[data-testid="image-transform"]')?.getAttribute("style"),
  ).toContain("scale(1)");
  await act(async () =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  expect(host.querySelector('[data-testid="file-image-lightbox"]')).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

it("anchors wheel zoom, clamps dragging and resets on double click", async () => {
  let resize!: ResizeObserverCallback;
  const disconnect = vi.fn();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        resize = callback;
      }
      observe() {}
      disconnect = disconnect;
    },
  );
  const image = await openImage();
  const transform = image.closest<HTMLElement>(
    '[data-testid="image-transform"]',
  )!;
  const stage = transform.parentElement!;
  Object.defineProperties(stage, {
    clientWidth: { configurable: true, value: 400 },
    clientHeight: { value: 300 },
  });
  Object.defineProperties(image, {
    offsetWidth: { value: 400 },
    offsetHeight: { value: 300 },
  });
  vi.spyOn(stage, "getBoundingClientRect").mockReturnValue({
    left: 0,
    top: 0,
    width: 400,
    height: 300,
  } as DOMRect);
  const wheel = new WheelEvent("wheel", {
    deltaY: -100,
    clientX: 300,
    clientY: 150,
    cancelable: true,
    bubbles: true,
  });
  await act(async () => stage.dispatchEvent(wheel));
  expect(wheel.defaultPrevented).toBe(true);
  expect(transform.style.transform).toMatch(/translate\(-22\.140/);
  stage.setPointerCapture = vi.fn();
  stage.hasPointerCapture = vi.fn(() => true);
  stage.releasePointerCapture = vi.fn();
  const pointer = (type: string, x: number, altKey = false) => {
    const event = new Event(type, { bubbles: true, cancelable: true });
    Object.assign(event, {
      altKey,
      pointerId: 1,
      clientX: x,
      clientY: 150,
      button: 0,
      isPrimary: true,
    });
    return event;
  };
  await act(async () => stage.dispatchEvent(pointer("pointerdown", 300)));
  await act(async () => stage.dispatchEvent(pointer("pointermove", 10000)));
  expect(transform.style.transform).toMatch(/translate\(44\.280/);
  const readsAtEdge = state.sources.mock.calls.length;
  await act(async () => stage.dispatchEvent(pointer("pointermove", 10100)));
  expect(transform.style.transform).toMatch(/translate\(44\.280/);
  expect(state.sources).toHaveBeenCalledTimes(readsAtEdge);
  await act(async () => stage.dispatchEvent(pointer("pointercancel", 10100)));
  const stopped = transform.style.transform;
  await act(async () => stage.dispatchEvent(pointer("pointermove", 0)));
  expect(transform.style.transform).toBe(stopped);
  await act(async () => stage.dispatchEvent(pointer("pointerdown", 0, true)));
  expect(stage.setPointerCapture).toHaveBeenCalledTimes(1);
  await act(async () => stage.dispatchEvent(pointer("pointerdown", 0)));
  await act(async () => stage.dispatchEvent(pointer("pointerup", 0)));
  expect(stage.releasePointerCapture).toHaveBeenCalledWith(1);
  await act(async () => stage.dispatchEvent(pointer("pointermove", 20)));
  expect(transform.style.transform).toBe(stopped);

  await act(async () => stage.dispatchEvent(pointer("pointerdown", 0)));
  await act(async () => stage.dispatchEvent(pointer("lostpointercapture", 0)));
  await act(async () => stage.dispatchEvent(pointer("pointermove", 20)));
  expect(transform.style.transform).toBe(stopped);

  const zoomedClick = new MouseEvent("click", { bubbles: true });
  await act(async () => stage.dispatchEvent(zoomedClick));
  expect(
    host.querySelector('[data-testid="file-image-lightbox"]'),
  ).not.toBeNull();

  Object.defineProperty(stage, "clientWidth", { value: 600 });
  await act(async () => resize([], {} as ResizeObserver));
  expect(transform.style.transform).not.toBe(stopped);

  expect(
    host.querySelector('[data-testid="file-image-lightbox"]'),
  ).not.toBeNull();
  await act(async () =>
    image.dispatchEvent(new MouseEvent("dblclick", { bubbles: true })),
  );
  expect(transform.style.transform).toMatch(
    /^translate\(0px(?:, 0px)?\) scale\(1\)$/,
  );
  await act(async () => stage.dispatchEvent(pointer("pointerdown", 0)));
  await act(async () =>
    stage.dispatchEvent(new MouseEvent("click", { bubbles: true })),
  );
  expect(host.querySelector('[data-testid="file-image-lightbox"]')).toBeNull();
  expect(disconnect).toHaveBeenCalledOnce();
});

it("releases wheel scrolling on close and resets zoom when reopened", async () => {
  const image = await openImage();
  const transform = image.closest<HTMLElement>(
    '[data-testid="image-transform"]',
  )!;
  const stage = transform.parentElement!;
  const scroll = () =>
    new WheelEvent("wheel", { deltaY: -100, cancelable: true, bubbles: true });

  const openScroll = scroll();
  await act(async () => stage.dispatchEvent(openScroll));
  expect(openScroll.defaultPrevented).toBe(true);
  expect(transform.style.transform).not.toContain("scale(1)");

  await act(async () =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  expect(host.querySelector('[data-testid="file-image-lightbox"]')).toBeNull();
  const closedScroll = scroll();
  await act(async () => stage.dispatchEvent(closedScroll));
  expect(closedScroll.defaultPrevented).toBe(false);

  const reopened = await openImage();
  expect(
    reopened.closest<HTMLElement>('[data-testid="image-transform"]')!.style
      .transform,
  ).toContain("scale(1)");
});

it("uses a thumbnail inline and admits the original only after opening the lightbox", async () => {
  state.sources.mockClear();
  await renderImage();
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && preview),
  ).toBe(true);
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(false);
  await openImage();
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(true);
});

it.each(["closes", "replaces the image"])(
  "cancels the share read when the preview %s",
  async (change) => {
    const canShare = vi.fn(() => true);
    vi.stubGlobal("navigator", { canShare, share: vi.fn() });
    const pending: ((response: Response) => void)[] = [];
    const fetchShare = vi.fn(
      (_url: string, _options?: RequestInit) =>
        new Promise<Response>((resolve) => pending.push(resolve)),
    );
    vi.stubGlobal("fetch", fetchShare);
    await renderImage();
    expect(fetchShare).not.toHaveBeenCalled();

    await openImage();
    expect(fetchShare).toHaveBeenCalledOnce();
    const signal = fetchShare.mock.calls[0][1]?.signal;
    expect(signal?.aborted).toBe(false);

    if (change === "closes") {
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            'button[aria-label="common.close"]',
          )!
          .click(),
      );
      expect(fetchShare).toHaveBeenCalledOnce();
    } else {
      state.url = "blob:replacement";
      await renderImage();
      expect(fetchShare).toHaveBeenCalledTimes(2);
      expect(fetchShare.mock.calls[1][1]?.signal?.aborted).toBe(false);
    }
    expect(signal?.aborted).toBe(true);

    const response = () =>
      new Response("image", { headers: { "Content-Type": "image/png" } });
    await act(async () => pending[0](response()));
    expect(canShare).not.toHaveBeenCalled();
    if (change === "replaces the image") {
      await act(async () => pending[1](response()));
      expect(canShare).toHaveBeenCalledOnce();
    }
  },
);

it("offers explicit full-size access after a thumbnail failure without an eager original read", async () => {
  state.sources.mockClear();
  await renderImage();
  await act(async () => {
    state.failPreview = true;
    state.previewError?.();
  });
  expect(
    host.querySelector('[data-testid="file-image-unsupported"]'),
  ).not.toBeNull();
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(false);
  const open = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "files.viewFullSize",
  );
  await act(async () => open!.click());
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(true);
  expect(
    host.querySelector('[data-testid="file-image-lightbox"]'),
  ).not.toBeNull();
  state.sources.mockClear();
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="common.close"]')!
      .click(),
  );
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(false);
  expect(
    host.querySelector('[data-testid="file-image-unsupported"]'),
  ).not.toBeNull();
});

it("releases a failed explicit original read so the user can retry", async () => {
  await renderImage();
  await act(async () => {
    state.failPreview = true;
    state.previewError?.();
  });
  const openOriginal = () =>
    Array.from(host.querySelectorAll("button"))
      .find((button) => button.textContent === "files.viewFullSize")!
      .click();
  state.url = null;
  await act(async () => openOriginal());
  await act(async () =>
    state.originalError?.(new Error("Original unavailable")),
  );
  expect(state.setError).toHaveBeenCalledWith("files.couldntOpen");
  expect(state.originalError).toBeNull();
  expect(document.activeElement?.textContent).toBe("files.viewFullSize");

  state.url = "blob:recovered-original";
  await act(async () => openOriginal());
  expect(
    host.querySelector('[data-testid="file-image-lightbox"]'),
  ).not.toBeNull();
});

it("displays a successful preview after a failed read and new readiness", async () => {
  await renderImage();
  await act(async () => {
    state.failPreview = true;
    state.previewError?.();
  });
  state.status = { ...state.status, ready: false };
  await renderImage();
  state.status = { ...state.status, ready: true };
  state.failPreview = false;
  await renderImage();
  expect(host.querySelector('[data-testid="file-image"]')).not.toBeNull();
  expect(
    host.querySelector('[data-testid="file-image-unsupported"]'),
  ).toBeNull();
});

it.each(["animation.gif", "animation.webp", "clip.webm"])(
  "preserves the original inline path for %s",
  async (name) => {
    state.sources.mockClear();
    await act(async () =>
      root.render(
        createElement(MediaPreview, {
          fileConv: "ordinary-image",
          name,
          size: 100,
        }),
      ),
    );
    expect(
      state.sources.mock.calls.some(([enabled, preview]) => enabled && preview),
    ).toBe(false);
    expect(
      state.sources.mock.calls.some(
        ([enabled, preview]) => enabled && !preview,
      ),
    ).toBe(true);
  },
);

it("retries a failed bounded preview on activation without admitting the original", async () => {
  await renderImage();
  await act(async () => {
    state.failPreview = true;
    state.previewError?.();
  });
  state.sources.mockClear();
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(
    state.sources.mock.calls.some(
      ([enabled, preview, retry]) => enabled && preview && retry === 1,
    ),
  ).toBe(true);
  expect(
    state.sources.mock.calls.some(([enabled, preview]) => enabled && !preview),
  ).toBe(false);
});

it("keeps video controls interactive and restores focus after Escape", async () => {
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "video",
        name: "clip.mp4",
        size: 100,
        mime: "video/mp4",
      }),
    ),
  );
  const trigger = host.querySelector<HTMLButtonElement>(
    'button[aria-label="files.playVideo"]',
  )!;
  await act(async () => trigger.click());
  const dialog = host.querySelector('[data-testid="file-video-lightbox"]')!;
  const player = dialog.querySelector("video")!;
  expect(player.classList.contains("pointer-events-auto")).toBe(true);
  const close = dialog.querySelector<HTMLButtonElement>(
    'button[aria-label="common.close"]',
  )!;
  expect(document.activeElement).toBe(close);
  await act(async () =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    ),
  );
  expect(host.querySelector('[data-testid="file-video-lightbox"]')).toBeNull();
  expect(document.activeElement).toBe(trigger);
});

it("keeps selected image geometry and pixels until the durable source decodes", async () => {
  const preview = {
    url: "blob:selected-photo",
    current: () => true,
    release: vi.fn(),
  };
  state.status = { ...state.status, ready: false };
  state.url = null;
  await renderImage(false, preview);
  const selected = host.querySelector<HTMLImageElement>(
    '[data-testid="outgoing-media-preview"]',
  )!;
  expect(selected.style.visibility).toBe("hidden");
  await loadImage(selected, 400, 800);
  expect(selected.style.visibility).toBe("visible");
  expect(
    selected.closest<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
  ).toBe("160 / 320");
  expect(host.querySelector("button")).toBeNull();
  state.status = { ...state.status, ready: true };
  state.url = "blob:durable-selected-photo";
  await renderImage(false, preview);
  const durable = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  expect(
    durable.closest<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
  ).toBe("160 / 320");
  expect(preview.release).not.toHaveBeenCalled();
  await loadImage(durable, 400, 800);
  expect(preview.release).toHaveBeenCalledTimes(1);
  expect(
    host.querySelector('[data-testid="outgoing-media-preview"]'),
  ).toBeNull();
});
it("does not show local selected images in read-only or retired history", async () => {
  const preview = {
    url: "blob:selected-private",
    current: () => true,
    release: vi.fn(),
  };
  state.url = null;
  await renderImage(true, preview);
  expect(
    host.querySelector('[data-testid="outgoing-media-preview"]'),
  ).toBeNull();
  await renderImage(false, { ...preview, current: () => false });
  expect(
    host.querySelector('[data-testid="outgoing-media-preview"]'),
  ).toBeNull();
});
it("rejects late durable photo callbacks after source replacement and owner retirement", async () => {
  const preview = {
    url: "blob:selected-late",
    current: () => true,
    release: vi.fn(),
  };
  await renderImage(false, preview);
  const old = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  state.url = "blob:new-photo-source";
  await renderImage(false, preview);
  await loadImage(old);
  expect(preview.release).not.toHaveBeenCalled();
  state.current = false;
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
  );
  expect(preview.release).not.toHaveBeenCalled();
});

it("uses the truthful preparing stage when an optional selected photo cannot decode", async () => {
  state.url = null;
  const preview = {
    url: "blob:selected-invalid-photo",
    current: () => true,
    release: vi.fn(),
  };
  await renderImage(false, preview);
  await act(async () =>
    host
      .querySelector('[data-testid="outgoing-media-preview"]')!
      .dispatchEvent(new Event("error")),
  );
  expect(
    host.querySelector('[data-testid="outgoing-media-preview"]'),
  ).toBeNull();
  expect(host.textContent).toContain("transfer.imagePreparing");
  expect(preview.release).not.toHaveBeenCalled();
});

it("prepares an unstaged local image without requesting file bytes", async () => {
  state.status = { ...state.status, ready: false };
  state.sources.mockClear();
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "",
        name: "photo.png",
        mime: "image/png",
        size: 4_000_000,
        preparing: true,
      }),
    ),
  );
  expect(host.textContent).toContain("transfer.imagePreparing");
  expect(state.sources.mock.calls.every(([enabled]) => enabled === false)).toBe(
    true,
  );
  expect(host.querySelector("button")).toBeNull();
});

it("retains exact selected artwork when the canonical preview read fails", async () => {
  const preview = {
    url: "blob:selected-read-failure",
    current: () => true,
    release: vi.fn(),
  };
  await renderImage(false, preview);
  await act(async () => {
    state.failPreview = true;
    state.previewError?.();
  });
  expect(
    host.querySelector('[data-testid="outgoing-media-preview"]'),
  ).not.toBeNull();
  const frame = host.querySelector(
    '[data-testid="outgoing-media-preview"]',
  )!.parentElement!;
  expect(frame.className).toContain("aspect-[4/3]");
  expect(frame.contains(host.querySelector("button"))).toBe(true);
  expect(host.textContent).toContain("files.unavailable");
  expect(host.textContent).toContain("common.retry");
  expect(preview.release).not.toHaveBeenCalled();
  state.failPreview = false;
  await act(async () =>
    host.querySelector<HTMLButtonElement>("button")!.click(),
  );
  expect(host.querySelector('[data-testid="file-image"]')).not.toBeNull();
  expect(host.textContent).not.toContain("files.unavailable");
});
it("uses a compact, quiet outgoing placeholder while the message footer owns sending", async () => {
  state.status = { ...state.status, ready: false };
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "",
        name: "photo.png",
        size: 4_000_000,
        preparing: true,
        outgoing: true,
      }),
    ),
  );
  expect(host.querySelector('[role="status"]')?.className).toContain("sr-only");
  expect(host.querySelector("[data-media-placeholder]")?.className).toContain(
    "w-48",
  );
  expect(host.querySelector('[role="progressbar"]')).toBeNull();
});

it("keeps admitted outgoing photos quiet until a preview becomes available", async () => {
  state.status = { ...state.status, ready: false, done: 0, total: 8 };
  const props = {
    fileConv: "ordinary-image",
    name: "photo.png",
    size: 100,
    outgoing: true,
  };
  await act(async () => root.render(createElement(MediaPreview, props)));
  expect(host.querySelector("[data-media-placeholder]")).not.toBeNull();
  expect(host.querySelector('[role="progressbar"]')).toBeNull();
  expect(host.querySelector('[role="status"]')?.className).toContain("sr-only");
  state.status = { ...state.status, ready: true, done: 8 };
  await act(async () => root.render(createElement(MediaPreview, props)));
  expect(host.querySelector("[data-media-placeholder]")).toBeNull();
  expect(host.querySelector('[data-testid="file-image"]')).not.toBeNull();
});

it("shows waiting, loading, and poster states for a received video", async () => {
  const props = { fileConv: "ordinary-image", name: "clip.mp4", size: 100 };
  const renderVideo = (readOnly = false) =>
    act(async () =>
      root.render(createElement(MediaPreview, { ...props, readOnly })),
    );
  state.status = { ...state.status, ready: false, done: 0, total: 4 };
  state.url = null;
  await renderVideo();
  expect(host.textContent).toContain("transfer.waiting");
  expect(host.querySelector('[role="progressbar"]')).not.toBeNull();

  state.status = { ...state.status, ready: true, done: 4 };
  await renderVideo();
  expect(host.textContent).toContain("common.loading");
  expect(host.querySelector('[role="progressbar"]')).toBeNull();

  state.url = "blob:video";
  state.videoPoster = "data:image/jpeg;base64,YQ==";
  await renderVideo(true);
  expect(
    host.querySelector('[data-testid="file-video"]')?.getAttribute("src"),
  ).toBe(state.videoPoster);
  expect(host.querySelector('button[aria-label="files.playVideo"]')).toBeNull();
});

it("reuses a video poster without reading the clip until play", async () => {
  state.cachedPoster = true;
  state.url = "blob:clip";
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "clip",
        name: "clip.mp4",
        size: 32 * 1024 * 1024,
      }),
    ),
  );
  expect(host.querySelector('[data-testid="file-video"]')).not.toBeNull();
  expect(state.sources.mock.calls.some(([enabled]) => enabled)).toBe(false);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="files.playVideo"]')!
      .click(),
  );
  expect(host.querySelector("video")?.getAttribute("src")).toBe("blob:clip");
});

it("keeps play available without a poster and retries a real playback failure", async () => {
  state.videoFailed = true;
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "ordinary-image",
        name: "clip.mp4",
        size: 100,
      }),
    ),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="files.playVideo"]')!
      .click(),
  );
  const player = host.querySelector("video")!;
  expect(player.src).toContain("blob:");
  expect(player.play).toHaveBeenCalled();
  await act(async () => player.dispatchEvent(new Event("playing")));
  expect(state.capturePoster).toHaveBeenCalledWith(player, "ordinary-image");
  player.tabIndex = 0;
  player.focus();
  await act(async () => player.dispatchEvent(new Event("error")));
  const fallback = host.querySelector(
    '[data-testid="file-video-unsupported"]',
  )!;
  expect(fallback.textContent).toContain("files.videoUnsupported");
  expect(document.activeElement).toBe(fallback.querySelector("button"));
  expect(fallback.textContent).toContain("files.openVideo");
  expect(
    host.querySelector('[data-testid="media-detail-save"]'),
  ).not.toBeNull();
  await act(async () => fallback.querySelector("button")!.click());
  expect(host.querySelector("video")).not.toBe(player);
  expect(host.querySelector("video")?.src).toContain("blob:");
});

it("does not label a locally preparing video as waiting for incoming bytes", async () => {
  state.status = { ...state.status, ready: false, done: 0, total: 0 };
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "",
        name: "clip.mp4",
        size: 100,
        preparing: true,
        outgoing: true,
      }),
    ),
  );
  expect(host.textContent).not.toContain("transfer.waiting");
});
it("keeps a neutral media stage after outgoing admission fails", async () => {
  state.status = { ...state.status, ready: false, done: 0, total: 0 };
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "",
        name: "photo.png",
        size: 100,
        failed: true,
      }),
    ),
  );
  expect(host.textContent).not.toContain("transfer.imageWaiting");
  expect(host.querySelector('[role="progressbar"]')).toBeNull();
});

it("reveals the saved full-size image and reports native errors", async () => {
  state.savedPath = "/Downloads/photo.jpg";
  await openImage();
  const reveal = host.querySelector<HTMLButtonElement>(
    '[data-testid="media-detail-save"]',
  )!;
  await act(async () => reveal.click());
  expect(state.reveal).toHaveBeenCalledExactlyOnceWith(state.savedPath);
  state.reveal.mockRejectedValueOnce(new Error("File manager unavailable"));
  await act(async () => reveal.click());
  expect(state.setError).toHaveBeenCalledWith("files.couldntOpen");
});

it("keeps the last displayed frame after the preview URL expires without trusting replacement pixels", async () => {
  await renderImage();
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
    200,
    800,
  );
  await act(async () => root.render(null));
  state.url = null;
  await renderImage();
  const ratio = () =>
    host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio;
  expect(ratio()).toBe("80 / 320");
  expect(host.textContent).toContain("transfer.imagePreparing");
  state.url = "blob:reissued";
  await renderImage();
  const replacement = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  expect(ratio()).toBe("80 / 320");
  expect(replacement.style.opacity).toBe("0");
  expect(replacement.closest("button")!.disabled).toBe(true);
  await loadImage(replacement, 200, 800);
  expect(ratio()).toBe("80 / 320");
  expect(replacement.style.opacity).toBe("1");
});

it("evicts old decoded geometry and rebuilds it from a later load", async () => {
  const firstUrl = state.url;
  for (let index = 0; index < 65; index++) {
    state.url =
      index === 0 ? firstUrl : `blob:geometry-budget-${imageSequence}-${index}`;
    await renderImage(
      false,
      undefined,
      index === 0 ? "ordinary-image" : `asset-${index}`,
    );
    await loadImage(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
      1600,
      200,
    );
  }
  await act(async () => root.render(null));
  state.url = firstUrl;
  await renderImage();
  const frame = host.querySelector<HTMLElement>("[data-media-frame]")!;
  expect(frame.style.aspectRatio).toBe("");
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  expect(image.style.opacity).toBe("0");
  await loadImage(image, 1600, 200);
  expect(frame.style.aspectRatio).toBe("320 / 40");
});

it.each(["session", "file"])(
  "does not reuse decoded geometry across a changed %s owner",
  async (owner) => {
    await renderImage();
    await loadImage(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
      1600,
      200,
    );
    await act(async () => root.render(null));
    if (owner === "session") state.session++;
    await act(async () =>
      root.render(
        createElement(MediaPreview, {
          fileConv: owner === "file" ? "different-image" : "ordinary-image",
          name: "photo.png",
          size: 100,
        }),
      ),
    );
    expect(
      host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
    ).toBe("");
    expect(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!.style
        .opacity,
    ).toBe("0");
  },
);

it("ignores retired selected previews and adopts the replacement's dimensions", async () => {
  state.url = null;
  const preview = {
    url: "blob:selected-old-geometry",
    current: () => true,
    release: vi.fn(),
  };
  await renderImage(false, preview);
  const old = host.querySelector<HTMLImageElement>(
    '[data-testid="outgoing-media-preview"]',
  )!;
  await renderImage(false, { ...preview, url: "blob:selected-new-geometry" });
  await loadImage(old, 1600, 200);
  const frame = () => host.querySelector<HTMLElement>("[data-media-frame]")!;
  expect(frame().style.aspectRatio).toBe("");
  await loadImage(
    host.querySelector<HTMLImageElement>(
      '[data-testid="outgoing-media-preview"]',
    )!,
    200,
    800,
  );
  expect(frame().style.aspectRatio).toBe("80 / 320");
});

it("retains selected geometry on remount without retiring the local preview", async () => {
  state.url = null;
  const preview = {
    url: `blob:selected-remount-${imageSequence}`,
    current: () => true,
    release: vi.fn(),
  };
  await renderImage(false, preview);
  await loadImage(
    host.querySelector<HTMLImageElement>(
      '[data-testid="outgoing-media-preview"]',
    )!,
    200,
    800,
  );
  await act(async () => root.render(null));
  await renderImage(false, preview);
  expect(
    host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
  ).toBe("80 / 320");
  expect(preview.release).not.toHaveBeenCalled();
});

it("reveals a cold outgoing photo only at its final size after scrolling", async () => {
  state.scrolling = true;
  const render = () =>
    act(async () =>
      root.render(
        createElement(
          InlineMediaScrollingContext.Provider,
          { value: state.scrolling },
          createElement(MediaPreview, {
            fileConv: "outgoing-photo",
            name: "photo.png",
            size: 100,
            outgoing: true,
          }),
        ),
      ),
    );
  await render();
  const image = host.querySelector<HTMLImageElement>(
    '[data-testid="file-image"]',
  )!;
  const frame = host.querySelector<HTMLElement>("[data-media-frame]")!;
  expect(frame.classList.contains("w-48")).toBe(true);
  await loadImage(image, 800, 450);
  expect(frame.style.aspectRatio).toBe("");
  expect(image.style.opacity).toBe("0");
  expect(image.getAttribute("aria-hidden")).toBe("true");
  expect(image.closest("button")!.disabled).toBe(true);
  state.scrolling = false;
  await render();
  expect(frame.style.width).toBe("320px");
  expect(frame.style.aspectRatio).toBe("320 / 180");
  expect(image.style.opacity).toBe("1");
  expect(image.closest("button")!.disabled).toBe(false);
});

it("defers legacy geometry changes until the active scroll gesture settles", async () => {
  await renderImage();
  state.scrolling = true;
  await renderImage();
  const frame = () => host.querySelector<HTMLElement>("[data-media-frame]")!;
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
    1600,
    200,
  );
  expect(frame().style.aspectRatio).toBe("");
  state.scrolling = false;
  await renderImage();
  expect(frame().style.aspectRatio).toBe("320 / 40");
});

it("keeps already resolved legacy geometry through another scroll gesture", async () => {
  await renderImage();
  await loadImage(
    host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
    1600,
    200,
  );
  state.scrolling = true;
  await renderImage();
  expect(
    host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
  ).toBe("320 / 40");
});

it.each([false, true])(
  "preserves legacy presentation across a scrolling remount (settled=%s)",
  async (settled) => {
    await renderImage();
    state.scrolling = !settled;
    await renderImage();
    await loadImage(
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!,
      1600,
      200,
    );
    const frameRatio = () =>
      host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio;
    const before = frameRatio();
    state.scrolling = true;
    await act(async () => root.render(null));
    await renderImage();
    expect(frameRatio()).toBe(before);
    const image = () =>
      host.querySelector<HTMLImageElement>('[data-testid="file-image"]')!;
    expect(image().style.opacity).toBe(settled ? "1" : "0");
    state.scrolling = false;
    await renderImage();
    expect(frameRatio()).toBe("320 / 40");
    expect(image().style.opacity).toBe("1");
  },
);

it("applies supplied dimensions immediately during active scrolling", async () => {
  const render = (imageDimensions?: [number, number]) =>
    act(async () =>
      root.render(
        createElement(
          InlineMediaScrollingContext.Provider,
          { value: true },
          createElement(MediaPreview, {
            fileConv: "ordinary-image",
            name: "photo.png",
            size: 100,
            imageDimensions,
          }),
        ),
      ),
    );
  await render();
  await render([400, 800]);
  expect(
    host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
  ).toBe("160 / 320");
});

it.each(["zero-width", "zero-height", "retired-preview", "retired-session"])(
  "rejects selected image geometry for %s without releasing the preview",
  async (failure) => {
    state.url = null;
    let retained = true;
    const preview = {
      url: `blob:selected-invalid-${imageSequence}`,
      current: () => retained,
      release: vi.fn(),
    };
    await renderImage(false, preview);
    const image = host.querySelector<HTMLImageElement>(
      '[data-testid="outgoing-media-preview"]',
    )!;
    if (failure === "retired-preview") retained = false;
    if (failure === "retired-session") state.session++;
    await loadImage(
      image,
      failure === "zero-width" ? 0 : 200,
      failure === "zero-height" ? 0 : 800,
    );
    expect(
      host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
    ).toBe("");
    expect(preview.release).not.toHaveBeenCalled();
    await act(async () => root.render(null));
    retained = true;
    await renderImage(false, preview);
    expect(
      host.querySelector<HTMLElement>("[data-media-frame]")!.style.aspectRatio,
    ).toBe("");
  },
);

async function renderClip(size = 100) {
  await act(async () =>
    root.render(
      createElement(MediaPreview, {
        fileConv: "clip",
        name: "clip.mp4",
        mime: "video/mp4",
        size,
      }),
    ),
  );
}
async function playClip() {
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="files.playVideo"]')!
      .click(),
  );
}
it("offers explicit external playback for an unsupported codec but keeps gesture-blocked playback interactive", async () => {
  vi.mocked(HTMLMediaElement.prototype.play)
    .mockRejectedValueOnce(new DOMException("codec", "NotSupportedError"))
    .mockRejectedValueOnce(new DOMException("gesture", "NotAllowedError"));
  await renderClip();
  await playClip();
  const fallback = host.querySelector(
    '[data-testid="file-video-unsupported"]',
  )!;
  const [retry, external] = fallback.querySelectorAll("button");
  await act(async () => external.click());
  expect(saveAttachment).toHaveBeenCalledWith(
    expect.objectContaining({ fileConv: "clip", media: true }),
    expect.anything(),
    { mode: "as", openVideo: true },
  );
  await act(async () => retry.click());
  const player = host.querySelector("video")!;
  await act(async () => player.click());
  expect(host.querySelector("video")).toBe(player);
  expect(player.controls).toBe(true);
});
it("keeps the plain save path for a video over the inline cap", async () => {
  await renderClip(51 * 1024 * 1024);
  expect(host.textContent).toContain("files.largeVideo");
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="media-fallback-save"]')!
      .click(),
  );
  expect(saveAttachment).toHaveBeenLastCalledWith(
    expect.objectContaining({ fileConv: "clip" }),
    expect.anything(),
    { mode: "as" },
  );
});
it.each([false, true])(
  "retries a failed video read with a cached poster of %s",
  async (cached) => {
    state.cachedPoster = cached;
    state.url = null;
    await renderClip();
    if (cached) await playClip();
    await act(async () => state.previewError?.());
    expect(host.textContent).toContain("files.videoReadFailed");
    expect(host.textContent).not.toContain("files.videoUnsupported");
    const retry = Array.from(host.querySelectorAll("button")).find(
      (button) => button.textContent === "contactVisibility.retry",
    )!;
    expect(retry).toBeDefined();
    state.url = "blob:recovered";
    await act(async () => retry.click());
    if (!cached) await playClip();
    expect(host.querySelector("video")?.src).toBe("blob:recovered");
  },
);

it("plays a selected local clip only for the outgoing owner before availability", async () => {
  state.status = { ...state.status, ready: false };
  state.url = null;
  const localPreview = {
    url: "blob:local-clip",
    current: vi.fn(() => true),
    release: vi.fn(),
  };
  const props = {
    fileConv: "",
    name: "clip.mp4",
    size: 1,
    outgoing: true,
    localPreview,
  };
  await act(async () => root.render(createElement(MediaPreview, props)));
  const clip = host.querySelector("video")!;
  expect(clip.getAttribute("src")).toBe(localPreview.url);
  expect(clip.controls).toBe(true);
  expect(clip.autoplay).toBe(false);
  await act(async () => clip.dispatchEvent(new Event("error")));
  expect(localPreview.release).toHaveBeenCalledOnce();
  await act(async () =>
    root.render(createElement(MediaPreview, { ...props, readOnly: true })),
  );
  expect(host.querySelector("video")).toBeNull();
});

it("lets a timed reveal copy recognized text without creating a disposable edit", async () => {
  await openSelectableImage(true);
  const review = [...host.querySelectorAll("button")].find((node) =>
    node.textContent?.startsWith("files.reviewText"),
  )!;
  await act(async () => review.click());
  const panel = host.querySelector<HTMLElement>("[data-preview-panel]")!;
  expect(panel.querySelector("textarea")!.readOnly).toBe(true);
  expect(panel.textContent).toContain("files.temporaryReviewHint");
  await act(async () => panel.querySelector("button")!.click());
  expect(state.writeText).toHaveBeenCalledWith("图片里的文字");
});
it("copies unchanged OCR text and keeps keyboard traversal inside review", async () => {
  await openSelectableImage();
  const review = [...host.querySelectorAll("button")].find((node) =>
    node.textContent?.startsWith("files.reviewText"),
  );
  await act(async () => review!.click());
  const panel = host.querySelector<HTMLElement>("[data-preview-panel]")!;
  const area = panel.querySelector("textarea")!;
  const copy = panel.querySelector("button")!;
  expect(copy.disabled).toBe(false);
  await act(async () => copy.click());
  expect(state.writeText).toHaveBeenCalledWith(area.value);
  vi.spyOn(panel, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 40, 300, 120),
  );
  vi.spyOn(area, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 15, 100, 80),
  );
  vi.spyOn(copy, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 160, 100, 30),
  );
  area.focus();
  await previewKey(area, "Tab");
  expect(document.activeElement).toBe(copy);
  expect(panel.scrollTop).toBe(30);
  await previewKey(copy, "Tab", { shiftKey: true });
  expect(document.activeElement).toBe(area);
  expect(panel.scrollTop).toBe(5);
  vi.mocked(copy.getBoundingClientRect).mockReturnValue(
    new DOMRect(0, 60, 100, 30),
  );
  await previewKey(area, "Tab");
  expect(panel.scrollTop).toBe(5);
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(area, "");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(copy.disabled).toBe(true);
});
it("copies only the reviewed range, retains corrections in the preview and restores focus on Escape", async () => {
  const image = await openSelectableImage();
  const review = () =>
    [...host.querySelectorAll("button")].find((b) =>
      b.textContent?.startsWith("files.reviewText"),
    )!;
  await act(async () => review().click());
  const area = host.querySelector("textarea")!;
  expect(document.activeElement).toBe(area);
  expect(window.getSelection()?.toString()).toBe("");
  Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    "value",
  )!.set!.call(area, "校对后的文字");
  await act(async () => {
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  area.setSelectionRange(0, 2);
  expect((await copySelection(area)).defaultPrevented).toBe(true);
  expect(state.writeSelection).toHaveBeenCalledWith("text/plain", "校对");
  await act(async () => {
    area.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  expect(document.activeElement).toBe(review());
  expect(image.isConnected).toBe(true);
  await act(async () => review().click());
  expect(host.querySelector("textarea")!.value).toBe("校对后的文字");
  const edited = host.querySelector("textarea")!;
  Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    "value",
  )!.set!.call(edited, "");
  await act(async () => {
    edited.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  const close = host.querySelector<HTMLButtonElement>(
    'button[aria-label="common.close"]',
  )!;
  await act(async () => close.click());
  expect(confirm).toHaveBeenCalledWith("files.discardReview");
  expect(image.isConnected).toBe(true);
  confirm.mockReturnValue(true);
  await act(async () => close.click());
  expect(image.isConnected).toBe(false);
});

async function previewKey(
  target: EventTarget,
  key: string,
  options: KeyboardEventInit = {},
  type = "keydown",
) {
  const event = new KeyboardEvent(type, {
    key,
    bubbles: true,
    cancelable: true,
    ...options,
  });
  await act(async () => {
    target.dispatchEvent(event);
  });
  return event.defaultPrevented;
}
async function editTranscript() {
  const area = host.querySelector("textarea")!;
  expect(area.value).toBe("图片里的文字");
  Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    "value",
  )!.set!.call(area, "Edited label");
  await act(async () => {
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  return area;
}
it("does not acknowledge a newer edit when a previous clipboard write finishes", async () => {
  const image = await openSelectableImage();
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  await previewKey(image, "E", { metaKey: true, shiftKey: true });
  const area = await editTranscript();
  let finish!: () => void;
  state.writeText.mockReturnValueOnce(
    new Promise<void>((resolve) => {
      finish = resolve;
    }),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>("[data-preview-panel] button")!
      .click(),
  );
  Object.getOwnPropertyDescriptor(
    HTMLTextAreaElement.prototype,
    "value",
  )!.set!.call(area, "New correction");
  await act(async () => {
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => finish());
  expect(host.textContent).not.toContain("common.copied");
  await previewKey(area, "Escape");
  await previewKey(image, "Escape");
  expect(confirm).toHaveBeenCalledOnce();
  expect(image.isConnected).toBe(true);
});
it("protects review edits until a successful full copy and keeps editing keys inside the panel", async () => {
  const image = await openSelectableImage();
  const focus = vi.spyOn(HTMLTextAreaElement.prototype, "focus");
  const confirm = vi.spyOn(window, "confirm").mockReturnValue(false);
  expect(await previewKey(image, "E", { metaKey: true, shiftKey: true })).toBe(
    true,
  );
  const area = await editTranscript();
  expect(document.activeElement).toBe(area);
  expect(focus).toHaveBeenCalledExactlyOnceWith({ preventScroll: true });
  for (const type of ["cut", "drop", "dragstart", "contextmenu"]) {
    expect(
      area.dispatchEvent(new Event(type, { bubbles: true, cancelable: true })),
    ).toBe(false);
  }
  expect(await previewKey(area, "+")).toBe(false);
  expect(await previewKey(area, " ", { code: "Space" })).toBe(false);
  area.setSelectionRange(1, 1);
  await copySelection(area);
  expect(state.writeSelection).not.toHaveBeenCalled();
  const copy = host.querySelector<HTMLButtonElement>(
    "[data-preview-panel] button",
  )!;
  state.writeText.mockRejectedValueOnce(new Error("clipboard unavailable"));
  await act(async () => copy.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "common.copyFailed",
  );
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
  );
  expect(host.querySelector('[role="alert"]')).toBeNull();
  await act(async () => copy.click());
  expect(state.writeText).toHaveBeenLastCalledWith("Edited label");
  await previewKey(area, "Escape");
  await previewKey(image, "Escape");
  expect(confirm).not.toHaveBeenCalled();
  expect(image.isConnected).toBe(false);
});
it.each([
  "files.copySelected",
  "files.copyAllText",
  "files.reviewText",
  "files.recognizeQr",
])("opens %s from the keyboard image menu", async (label) => {
  const image = await openSelectableImage();
  const more = host.querySelector<HTMLButtonElement>(
    '[aria-label="meshDrive.moreActions"]',
  )!;
  more.focus();
  window
    .getSelection()!
    .selectAllChildren(host.querySelector("[data-image-text] span")!);
  await previewKey(more, "F10", { shiftKey: true });
  const item = [
    ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
  ].find((b) => b.textContent?.startsWith(label));
  expect(item).toBeTruthy();
  await act(async () => item!.click());
  if (label === "files.reviewText") {
    const area = await editTranscript();
    await previewKey(area, "Escape");
    expect(document.activeElement).toBe(more);
    await act(async () => more.click());
    const copy = [
      ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ].find((b) => b.textContent === "files.copyReview")!;
    await act(async () => copy.click());
    expect(state.writeText).toHaveBeenCalledWith("Edited label");
  } else if (label === "files.recognizeQr") {
    expect(host.querySelector("section")).toBeTruthy();
    await previewKey(image, "Escape");
    expect(image.isConnected).toBe(true);
  } else {
    expect(state.writeText).toHaveBeenCalledWith("图片里的文字");
    expect(host.textContent).toContain(label);
  }
});
it("cycles preview focus and pans highlighted text only while Space is held", async () => {
  const image = await openSelectableImage();
  const highlight = host.querySelector<HTMLButtonElement>(
    '[title="files.highlightText"]',
  )!;
  await act(async () => highlight.click());
  expect(highlight.getAttribute("aria-pressed")).toBe("true");
  const controls = host.querySelectorAll<HTMLElement>(
    '[role="dialog"] button:not(:disabled):not([tabindex="-1"]),[role="dialog"] [tabindex="0"]:not(:disabled)',
  );
  (document.activeElement as HTMLElement).blur();
  await previewKey(document, "Tab", { shiftKey: true });
  expect(document.activeElement).toBe(controls[controls.length - 1]);
  await previewKey(document, "Tab");
  expect(document.activeElement).toBe(controls[0]);
  await previewKey(document, "Tab", { shiftKey: true });
  expect(document.activeElement).toBe(controls[controls.length - 1]);
  const transform = image.closest<HTMLElement>(
    '[data-testid="image-transform"]',
  )!;
  const stage = transform.parentElement!;
  Object.defineProperties(stage, {
    clientWidth: { value: 400 },
    clientHeight: { value: 300 },
  });
  Object.defineProperties(image, {
    offsetWidth: { value: 400 },
    offsetHeight: { value: 300 },
  });
  vi.spyOn(stage, "matches").mockReturnValue(true);
  stage.setPointerCapture = vi.fn();
  const span = host.querySelector("[data-image-text] span")!;
  const down = async () =>
    act(async () => {
      span.dispatchEvent(
        Object.assign(
          new MouseEvent("pointerdown", { bubbles: true, cancelable: true }),
          { isPrimary: true, pointerId: 3 },
        ),
      );
    });
  expect(await previewKey(stage, " ", { code: "Space" })).toBe(false);
  await previewKey(stage, "+");
  await previewKey(stage, "=");
  expect(await previewKey(stage, "ArrowLeft")).toBe(true);
  expect(transform.style.transform).toContain("translate(64px");
  await previewKey(stage, "ArrowRight");
  expect(transform.style.transform).toContain("translate(0px");
  await act(async () => {
    span.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  });
  expect(transform.style.transform).toContain("scale(1.5625)");
  await down();
  expect(stage.setPointerCapture).not.toHaveBeenCalled();
  expect(await previewKey(stage, " ", { code: "Space" })).toBe(true);
  await previewKey(stage, " ", { code: "Space" }, "keyup");
  await down();
  expect(stage.setPointerCapture).not.toHaveBeenCalled();
  await previewKey(stage, " ", { code: "Space" });
  await down();
  expect(stage.setPointerCapture).toHaveBeenCalledWith(3);
  await previewKey(stage, "-");
  await previewKey(stage, "0");
  expect(transform.style.transform).toContain("scale(1)");
});

it("reports a failed full-image copy and allows retry without copying recognized text", async () => {
  const clipboard = await import("@/lib/imageClipboard");
  vi.spyOn(clipboard, "canCopyImage").mockReturnValue(true);
  const copy = vi
    .spyOn(clipboard, "copyImage")
    .mockRejectedValueOnce(new Error("denied"))
    .mockResolvedValue(true);
  const image = await openSelectableImage();
  const choose = async () => {
    await previewKey(image, "ContextMenu");
    const item = [
      ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ].find((b) => b.textContent === "files.copyImage")!;
    await act(async () => item.click());
  };
  await choose();
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "common.copyFailed",
  );
  await act(async () =>
    host.querySelector<HTMLButtonElement>("[data-copy-error] button")!.click(),
  );
  expect(
    document.activeElement ===
      host.querySelector('button[aria-label="common.close"]'),
  ).toBe(true);
  await choose();
  expect(copy).toHaveBeenLastCalledWith(
    image,
    "settings.confirmCopyPrompt",
    expect.any(Function),
  );
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.textContent).toContain("files.copyImage");
  expect(state.writeText).not.toHaveBeenCalled();
});
it("allows OCR retry after an empty scan and rejects dragging or copying without a clipboard", async () => {
  const { chat } = await import("@/lib/api");
  const image = await openSelectableImage();
  const span = host.querySelector("[data-image-text] span")!;
  expect(
    span.dispatchEvent(
      new Event("dragstart", { bubbles: true, cancelable: true }),
    ),
  ).toBe(false);
  await act(async () => {
    image.dispatchEvent(new Event("copy", { bubbles: true, cancelable: true }));
  });
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "common.copyFailed",
  );
  window.getSelection()?.removeAllRanges();
  await previewKey(image, "Escape");
  vi.mocked(chat.imageTextRegions).mockResolvedValueOnce([]);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="file-image"]')!
      .click(),
  );
  const reopened = host.querySelector<HTMLImageElement>('[role="dialog"] img')!;
  vi.useFakeTimers();
  try {
    await loadImage(reopened);
    await act(async () => vi.advanceTimersByTimeAsync(200));
    expect(host.textContent).toContain("files.noTextFound");
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[title^="files.noTextFound"]')!
        .click(),
    );
    await act(async () => vi.advanceTimersByTimeAsync(200));
    expect(host.querySelector("[data-image-text] span")?.textContent).toBe(
      "图片里的文字",
    );
  } finally {
    vi.useRealTimers();
  }
});

it.each(["reverse", "moved", "finished", "clipped", "hidden", "cropped"])(
  "animates only a visible unchanged thumbnail on return (%s)",
  async (mode) => {
    state.motion = true;
    const cancel = vi.fn(),
      updatePlaybackRate = vi.fn();
    const animate = vi.fn(function (this: HTMLElement, _frames: Keyframe[]) {
      return {
        playState: "running",
        effect: { target: this },
        cancel,
        updatePlaybackRate,
        currentTime: 0,
        playbackRate: 1,
      };
    });
    const previous = Object.getOwnPropertyDescriptor(
      HTMLElement.prototype,
      "animate",
    );
    Object.defineProperty(HTMLElement.prototype, "animate", {
      configurable: true,
      value: animate,
    });
    try {
      let left = 40;
      vi.spyOn(
        HTMLElement.prototype,
        "getBoundingClientRect",
      ).mockImplementation(function (this: HTMLElement) {
        return this.matches('[data-testid="file-image"]')
          ? new DOMRect(left, 40, 80, 60)
          : new DOMRect(0, 0, 800, 600);
      });
      vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(
        800,
      );
      vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(
        600,
      );
      await renderImage();
      const image = host.querySelector<HTMLImageElement>(
        '[data-testid="file-image"]',
      )!;
      Object.defineProperty(image, "complete", { value: true });
      await loadImage(image);
      const trigger = host.querySelector<HTMLButtonElement>(
        'button[aria-label="files.viewFullSize"]',
      )!;
      await act(async () => trigger.click());
      expect(animate.mock.calls[0]?.[0]).toEqual([
        { transform: "translate(-320px, -230px) scale(0.1)" },
        { transform: "none" },
      ]);
      const opening = animate.mock.results[0].value;
      if (mode === "moved") left = 60;
      if (mode === "finished") opening.playState = "finished";
      if (mode === "clipped") left = innerWidth + 20;
      if (mode === "hidden") image.setAttribute("aria-hidden", "true");
      if (mode === "cropped") {
        trigger.style.overflowX = "hidden";
        Object.defineProperty(trigger, "getBoundingClientRect", {
          value: () => new DOMRect(0, 0, 20, 20),
        });
      }
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            'button[aria-label="common.close"]',
          )!
          .click(),
      );
      if (mode === "reverse") {
        expect(updatePlaybackRate).toHaveBeenCalledWith(-1.5);
        expect(animate).toHaveBeenCalledOnce();
        state.onExit!();
        expect(cancel).toHaveBeenCalledOnce();
        state.onExit!();
        expect(cancel).toHaveBeenCalledOnce();
      } else if (mode === "finished") {
        expect(animate).toHaveBeenCalledTimes(2);
        expect(animate.mock.results[1].value).toMatchObject({
          currentTime: 220,
          playbackRate: -1.5,
        });
      } else {
        expect(cancel).toHaveBeenCalled();
        expect(updatePlaybackRate).not.toHaveBeenCalled();
      }
    } finally {
      if (previous)
        Object.defineProperty(HTMLElement.prototype, "animate", previous);
      else Reflect.deleteProperty(HTMLElement.prototype, "animate");
    }
  },
);

it("scrolls clipped toolbar buttons into view as keyboard focus moves both ways", async () => {
  await openSelectableImage();
  const bar = host.querySelector<HTMLElement>("[data-preview-bar]")!;
  const buttons = bar.querySelectorAll<HTMLButtonElement>(
    'button:not(:disabled):not([tabindex="-1"])',
  );
  vi.spyOn(bar, "getBoundingClientRect").mockReturnValue(
    new DOMRect(80, 0, 200, 40),
  );
  vi.spyOn(buttons[0], "getBoundingClientRect").mockReturnValue(
    new DOMRect(60, 0, 30, 30),
  );
  vi.spyOn(buttons[1], "getBoundingClientRect").mockReturnValue(
    new DOMRect(290, 0, 30, 30),
  );
  buttons[0].focus();
  await previewKey(buttons[0], "Tab");
  expect(document.activeElement === buttons[1]).toBe(true);
  expect(bar.scrollLeft).toBe(40);
  await previewKey(buttons[1], "Tab", { shiftKey: true });
  expect(bar.scrollLeft).toBe(20);
});

it("reveals a previously saved oversize video without trying to download it again", async () => {
  state.savedPath = "/tmp/saved-video.mp4";
  await renderClip(51 * 1024 * 1024);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="media-fallback-save"]')!
      .click(),
  );
  expect(state.reveal).toHaveBeenCalledWith(state.savedPath);
});
