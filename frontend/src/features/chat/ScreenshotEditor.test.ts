// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { ScreenshotEditor } from "./ScreenshotEditor";

const NativeURL = URL;
let root: Root;
let container: HTMLDivElement;
let image: { onload: (() => void) | null };
const send = vi.fn();
const cancel = vi.fn();
const writeClipboard = vi.fn();
const exportedPng = {
  arrayBuffer: async () => new Uint8Array([1, 2]).buffer,
} as Blob;
const context = new Proxy({}, { get: () => vi.fn(), set: () => true });
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  vi.stubGlobal(
    "Image",
    class {
      naturalWidth = 320;
      naturalHeight = 180;
      onload = null;
      onerror = null;
      constructor() {
        // Keep the explicitly controlled image loader used by this component test.
        // eslint-disable-next-line @typescript-eslint/no-this-alias
        image = this;
      }
      set src(_value: string) {
        /* Explicitly resolve loading below. */
      }
    },
  );
  vi.stubGlobal("URL", {
    createObjectURL: () => "blob:test",
    revokeObjectURL: vi.fn(),
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(
    context as CanvasRenderingContext2D,
  );
  vi.spyOn(
    HTMLCanvasElement.prototype,
    "getBoundingClientRect",
  ).mockReturnValue({
    x: 0,
    y: 0,
    left: 0,
    top: 0,
    right: 320,
    bottom: 180,
    width: 320,
    height: 180,
    toJSON: () => ({}),
  });
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation(
    (callback) => callback(exportedPng),
  );
  HTMLCanvasElement.prototype.setPointerCapture = vi.fn();
  HTMLCanvasElement.prototype.releasePointerCapture = vi.fn();
  writeClipboard.mockReset().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { write: writeClipboard },
  });
  vi.stubGlobal(
    "ClipboardItem",
    class {
      constructor(public data: Record<string, Promise<Blob>>) {}
    },
  );
  send.mockReset().mockResolvedValue(undefined);
  cancel.mockReset();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  await act(async () =>
    root.render(
      createElement(ScreenshotEditor, {
        bytes: new Uint8Array([1]),
        onSend: send,
        onCancel: cancel,
      }),
    ),
  );
  await act(async () => image.onload?.());
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
function canvas() {
  return container.querySelector("canvas")!;
}
async function pointer(type: string, x: number, y: number) {
  await act(async () =>
    canvas().dispatchEvent(
      new MouseEvent(type, {
        bubbles: true,
        clientX: x,
        clientY: y,
        button: 0,
      }),
    ),
  );
}
async function select() {
  await pointer("pointerdown", 20, 30);
  await pointer("pointermove", 120, 110);
  await pointer("pointerup", 120, 110);
}

it("shows actual editor shortcuts and switches tools without stealing text input", async () => {
  await select();
  const rect = container.querySelector<HTMLButtonElement>(
    '[title="Rectangle · R"]',
  );
  expect(rect?.getAttribute("aria-keyshortcuts")).toBe("R");
  await act(async () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", { code: "KeyR", key: "r", bubbles: true }),
    ),
  );
  expect(rect?.getAttribute("aria-pressed")).toBe("true");
  await act(async () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", { code: "KeyT", key: "t", bubbles: true }),
    ),
  );
  const input = container.querySelector("input[type=text]")!;
  expect(document.activeElement).toBe(input);
  await act(async () =>
    input.dispatchEvent(
      new KeyboardEvent("keydown", { code: "KeyR", key: "r", bubbles: true }),
    ),
  );
  expect(
    container.querySelector('[title="Text · T"]')?.getAttribute("aria-pressed"),
  ).toBe("true");
  expect(container.querySelector('[title="Cancel · Esc"]')).not.toBeNull();
  expect(
    container
      .querySelector('[data-testid="screenshot-send"]')
      ?.getAttribute("aria-keyshortcuts"),
  ).toBe("Enter");
});
async function key(value: string) {
  await act(async () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: value,
        code: /^[a-z]$/i.test(value)
          ? "Key" + value.toUpperCase()
          : value === " "
            ? "Space"
            : value,
        bubbles: true,
      }),
    ),
  );
}
it("shows pixel dimensions and a floating toolbar after selecting, then confirms with Enter", async () => {
  await select();
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]')
      ?.textContent,
  ).toBe("100 × 80");
  expect(
    container.querySelector('[data-testid="screenshot-toolbar"]'),
  ).not.toBeNull();
  await key("Enter");
  expect(send).toHaveBeenCalledOnce();
});
it.each(["r", "o", "a", "p", "m"])(
  "draws with the %s shortcut without pointer input after selecting a crop",
  async (tool) => {
    await select();
    await key(tool);
    await key(" ");
    await key("ArrowRight");
    await key("ArrowDown");
    await key("Enter");
    expect(send).not.toHaveBeenCalled();
    await key("Escape");
    expect(
      container.querySelector('[data-testid="screenshot-editor"]'),
    ).not.toBeNull();
    await key(" ");
    await key("ArrowRight");
    expect(
      container.querySelector<HTMLButtonElement>(
        '[data-testid="screenshot-send"]',
      )?.disabled,
    ).toBe(true);
    await key("Tab");
    await key("ArrowDown");
    await key(" ");
    expect(
      container.querySelector<HTMLButtonElement>(
        '[aria-label="Undo annotation"]',
      )?.disabled,
    ).toBe(false);
    await key("Enter");
    expect(send).toHaveBeenCalledOnce();
  },
);

it("protects annotations when cancelling and restores the canvas", async () => {
  await select();
  await key("p");
  await key(" ");
  await key("ArrowRight");
  await key(" ");
  await key("Escape");
  expect(cancel).not.toHaveBeenCalled();
  expect(container.querySelector('[role="alertdialog"]')).not.toBeNull();
  await key("Escape");
  expect(document.activeElement).toBe(
    container.querySelector('[data-testid="screenshot-editor"]'),
  );
  await key("Escape");
  await act(async () =>
    container
      .querySelectorAll<HTMLButtonElement>("[data-discard-choice]")[1]
      .click(),
  );
  expect(cancel).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
});
it("does not switch tools while dragging a pen stroke", async () => {
  await select();
  await key("p");
  await pointer("pointerdown", 40, 40);
  await pointer("pointermove", 70, 60);
  await key("v");
  await pointer("pointerup", 80, 65);
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]')
      ?.textContent,
  ).toBe("100 × 80");
});
it("resizes a selection by its bottom-right handle", async () => {
  await select();
  await pointer("pointerdown", 120, 110);
  await pointer("pointermove", 150, 140);
  await pointer("pointerup", 150, 140);
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]')
      ?.textContent,
  ).toBe("130 × 110");
});
it("does not confirm before selection, on IME Enter, or when typing annotation text", async () => {
  await key("Enter");
  expect(send).not.toHaveBeenCalled();
  await select();
  await act(async () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", isComposing: true }),
    ),
  );
  expect(send).not.toHaveBeenCalled();
  const textButton = container.querySelector<HTMLButtonElement>(
    '[aria-label="Text"]',
  )!;
  await act(async () => textButton.click());
  const input = container.querySelector("input[type=text]")!;
  await act(async () =>
    input.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    ),
  );
  expect(send).not.toHaveBeenCalled();
});
it.each(["Escape", "contextmenu"])(
  "cancels only an unfinished pointer mark with %s",
  async (action) => {
    await select();
    await key("r");
    await pointer("pointerdown", 45, 55);
    await pointer("pointermove", 65, 75);
    if (action === "Escape") await key(action);
    else await pointer(action, 65, 75);
    await pointer("pointerup", 65, 75);
    expect(cancel).not.toHaveBeenCalled();
    expect(
      container.querySelector('[data-testid="screenshot-dimensions"]')
        ?.textContent,
    ).toContain("100 × 80");
    expect(
      container.querySelector<HTMLButtonElement>('[title^="Undo"]')?.disabled,
    ).toBe(true);
  },
);

it("cancels with Escape and never exports", async () => {
  await select();
  await key("Escape");
  expect(cancel).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  expect(writeClipboard).not.toHaveBeenCalled();
});
it("keeps the selection and retry action when export fails", async () => {
  send.mockRejectedValueOnce(new Error("disk full"));
  await select();
  await key("Enter");
  expect(container.querySelector("[role=alert]")?.textContent).toContain(
    "disk full",
  );
  expect(container.querySelector("[role=alert]")?.textContent).toContain(
    "Copied to the clipboard",
  );
  await key("Enter");
  expect(send).toHaveBeenCalledTimes(2);
});
it("prevents concurrent confirmations", async () => {
  send.mockImplementation(() => new Promise(() => {}));
  await select();
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  });
  expect(send).toHaveBeenCalledOnce();
});

it("lets Enter activate a focused Cancel button instead of confirming", async () => {
  await select();
  const button = container.querySelector<HTMLButtonElement>(
    '[aria-label="Cancel"]',
  )!;
  button.focus();
  const event = new KeyboardEvent("keydown", {
    key: "Enter",
    bubbles: true,
    cancelable: true,
  });
  await act(async () => button.dispatchEvent(event));
  expect(event.defaultPrevented).toBe(false);
  expect(send).not.toHaveBeenCalled();
  await act(async () => button.click());
  expect(cancel).toHaveBeenCalledOnce();
});

it("resumes annotated editing before an aborted clipboard write settles", async () => {
  let done!: () => void;
  writeClipboard.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        done = resolve;
      }),
  );
  await select();
  await key("p");
  await key(" ");
  await key("ArrowRight");
  await key(" ");
  await key("Enter");
  await key("Escape");
  await key("Escape");
  expect(
    container.querySelector<HTMLButtonElement>(
      '[data-testid="screenshot-send"]',
    )?.disabled,
  ).toBe(false);
  await act(async () => done());
  expect(send).not.toHaveBeenCalled();
  await key("Enter");
  expect(send).toHaveBeenCalledOnce();
});
it("cancels staging while the system clipboard is pending", async () => {
  let done!: () => void;
  writeClipboard.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        done = resolve;
      }),
  );
  await select();
  await key("Enter");
  await key("Escape");
  expect(cancel).toHaveBeenCalledOnce();
  await act(async () => done());
  expect(send).not.toHaveBeenCalled();
});
it("copies the exported PNG before staging the same bytes", async () => {
  let finishCopy!: () => void;
  writeClipboard.mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finishCopy = resolve;
      }),
  );
  await select();
  await key("Enter");
  expect(writeClipboard).toHaveBeenCalledOnce();
  const [item] = writeClipboard.mock.calls[0][0];
  expect(await item.data["image/png"]).toBe(exportedPng);
  expect(send).not.toHaveBeenCalled();
  await act(async () => finishCopy());
  expect(send).toHaveBeenCalledExactlyOnceWith(new Uint8Array([1, 2]));
});

it("keeps the editor available for retry when clipboard access fails", async () => {
  writeClipboard.mockRejectedValueOnce(
    new Error("Clipboard permission denied"),
  );
  await select();
  await key("Enter");
  expect(container.querySelector("[role=alert]")?.textContent).toContain(
    "Clipboard permission denied",
  );
  expect(send).not.toHaveBeenCalled();
  await key("Enter");
  expect(writeClipboard).toHaveBeenCalledTimes(2);
  expect(send).toHaveBeenCalledOnce();
});

it("starts copying during confirmation before asynchronous PNG encoding finishes", async () => {
  let finishEncoding!: BlobCallback;
  vi.mocked(HTMLCanvasElement.prototype.toBlob).mockImplementation(
    (callback) => {
      finishEncoding = callback;
    },
  );
  await select();
  await key("Enter");
  expect(writeClipboard).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
  await act(async () => finishEncoding(exportedPng));
  expect(send).toHaveBeenCalledOnce();
});

it("selects, resizes and confirms a crop from the keyboard", async () => {
  const press = (key: string, modifiers: KeyboardEventInit = {}) =>
    act(async () =>
      window.dispatchEvent(new KeyboardEvent("keydown", { key, ...modifiers })),
    );
  await press("a", { ctrlKey: true });
  await press("ArrowLeft", { shiftKey: true });
  await press("ArrowRight");
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]')
      ?.textContent,
  ).toContain("319 × 180");
  await press("Enter");
  expect(send).toHaveBeenCalledOnce();
});

it("keeps unplaced text through a context menu and blocks export until placement", async () => {
  await select();
  await act(async () =>
    container.querySelector<HTMLButtonElement>('[aria-label="Text"]')!.click(),
  );
  const input = container.querySelector<HTMLInputElement>("input[type=text]")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "Review");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await key("r");
  expect(input.isConnected).toBe(true);
  expect(
    container.querySelector<HTMLButtonElement>('[aria-label="Rectangle"]')
      ?.disabled,
  ).toBe(true);
  const menu = new MouseEvent("contextmenu", {
    bubbles: true,
    cancelable: true,
  });
  await act(async () => input.dispatchEvent(menu));
  expect(menu.defaultPrevented).toBe(false);
  expect(cancel).not.toHaveBeenCalled();
  await key("Enter");
  expect(writeClipboard).not.toHaveBeenCalled();
  expect(input.value).toBe("Review");
  await act(async () =>
    input.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    ),
  );
  expect(input.value).toBe("");
  expect(send).not.toHaveBeenCalled();
  await key("Enter");
  expect(send).toHaveBeenCalledOnce();
});

it.each([true, false])(
  "transfers a crop once and retires its PNG worker on success=%s",
  async (success) => {
    const bitmap = { close: vi.fn() };
    const terminate = vi.fn();
    const posted = vi.fn();
    vi.stubGlobal("URL", NativeURL);
    vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValue(bitmap));
    vi.stubGlobal("OffscreenCanvas", class {});
    Object.defineProperty(OffscreenCanvas.prototype, "convertToBlob", {
      value: vi.fn(),
    });
    vi.stubGlobal(
      "Worker",
      class {
        terminate = terminate;
        onmessage!: (e: { data: Blob | null }) => void;
        postMessage(value: unknown, transfer: unknown[]) {
          posted(value, transfer);
          this.onmessage({ data: success ? exportedPng : null });
        }
      },
    );
    await select();
    await key("Enter");
    expect(posted).toHaveBeenCalledExactlyOnceWith(bitmap, [bitmap]);
    expect(terminate).toHaveBeenCalledOnce();
    expect(bitmap.close).toHaveBeenCalledOnce();
    expect(send).toHaveBeenCalledTimes(success ? 1 : 0);
    if (!success)
      expect(container.querySelector("[role=alert]")).not.toBeNull();
  },
);
it("cycles discard choices without losing an annotated crop", async () => {
  await select();
  await key("r");
  await pointer("pointerdown", 35, 40);
  await pointer("pointermove", 90, 75);
  await pointer("pointerup", 90, 75);
  await key("Escape");
  const first = document.activeElement;
  await key("Tab");
  expect(document.activeElement).not.toBe(first);
  await key("Tab");
  expect(document.activeElement).toBe(first);
  await key("Escape");
  expect(cancel).not.toHaveBeenCalled();
  await key("Enter");
  expect(send).toHaveBeenCalledOnce();
});

it("lets a user place text, cancel a discard, undo the mark and exit without exporting", async () => {
  await select();
  await key("t");
  const input = container.querySelector<HTMLInputElement>("input[type=text]")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "Review");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await pointer("pointerdown", 70, 60);
  expect(input.value).toBe("");
  const dialog = container.querySelector<HTMLElement>(
    '[data-testid="screenshot-editor"]',
  )!;
  dialog.focus();
  await key("Escape");
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>("[data-discard-choice]")!
      .click(),
  );
  expect(document.activeElement === dialog).toBe(true);
  await act(async () => {
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "z", ctrlKey: true }),
    );
  });
  await pointer("contextmenu", 70, 60);
  expect(cancel).toHaveBeenCalledOnce();
  expect(send).not.toHaveBeenCalled();
});

it("keeps keyboard focus in the editor and restores the crop when pointer capture is cancelled", async () => {
  await select();
  const dialog = container.querySelector<HTMLElement>(
    '[data-testid="screenshot-editor"]',
  )!;
  const buttons = dialog.querySelectorAll<HTMLElement>(
    "button:not(:disabled),input:not(:disabled)",
  );
  dialog.focus();
  await key("Tab");
  expect(document.activeElement === buttons[0]).toBe(true);
  await act(async () => {
    window.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", shiftKey: true }),
    );
  });
  expect(document.activeElement === dialog).toBe(true);
  await pointer("pointerdown", 120, 110);
  await pointer("pointermove", 160, 140);
  await pointer("pointercancel", 160, 140);
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]')
      ?.textContent,
  ).toContain("100 × 80");
});

it("ignores repeated shortcuts and secondary pointer events during a crop", async () => {
  const press = async (key: string, options: KeyboardEventInit = {}) => {
    const e = new KeyboardEvent("keydown", {
      key,
      cancelable: true,
      ...options,
    });
    await act(async () => {
      window.dispatchEvent(e);
    });
    return e.defaultPrevented;
  };
  await act(async () => {
    canvas().dispatchEvent(
      new MouseEvent("pointerdown", { button: 2, bubbles: true }),
    );
  });
  await pointer("pointercancel", 20, 30);
  await pointer("pointerdown", 20, 30);
  await pointer("pointermove", 110, 90);
  expect(await press("Tab")).toBe(true);
  await pointer("pointercancel", 110, 90);
  expect(
    container.querySelector('[data-testid="screenshot-dimensions"]'),
  ).toBeNull();
  await select();
  await press("Escape", { repeat: true });
  await press("Enter", { repeat: true });
  expect(cancel).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  await press("ArrowDown", { shiftKey: true });
  expect(container.textContent).toContain("100 × 81");
  await press("ArrowUp", { shiftKey: true });
  expect(container.textContent).toContain("100 × 80");
  await press("z", { ctrlKey: true });
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[aria-label="Rectangle"]')!
      .click(),
  );
  await press("ArrowRight", { shiftKey: true });
  await press(" ");
  await press(" ", { repeat: true });
  await press("ArrowDown");
  await press(" ");
  await pointer("contextmenu", 75, 65);
  expect(cancel).not.toHaveBeenCalled();
  const dialog = container.querySelector<HTMLElement>('[role="dialog"]')!;
  dialog.focus();
  await press("Tab", { shiftKey: true });
  const last = Array.from(
    dialog.querySelectorAll("button:not(:disabled), input:not(:disabled)"),
  ).pop();
  expect(document.activeElement === last).toBe(true);
  await press("Tab");
  expect(document.activeElement === dialog).toBe(true);
});

it("clears an encoding failure on crop adjustment and accepts a fresh attempt", async () => {
  vi.mocked(HTMLCanvasElement.prototype.toBlob).mockImplementationOnce((cb) =>
    cb(null),
  );
  await select();
  await key("Enter");
  expect(container.querySelector('[role="alert"]')?.textContent).toContain(
    "PNG encoding failed",
  );
  await key("ArrowUp");
  expect(container.querySelector('[role="alert"]')).toBeNull();
  await key("Enter");
  expect(send).toHaveBeenCalledOnce();
});
