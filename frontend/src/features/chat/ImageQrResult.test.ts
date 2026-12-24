// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { ImageQrResult } from "./ImageQrResult";
const fixture = vi.hoisted(() => ({
  current: true,
  openUrl: vi.fn(),
  open: vi.fn(),
  peers: [],
  myAccountId: "a".repeat(32),
}));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: fixture.openUrl }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({ current: () => fixture.current }),
  useChat: Object.assign(
    (selector: (s: typeof fixture) => unknown) => selector(fixture),
    { getState: () => fixture },
  ),
}));
vi.mock("@/lib/rosterProjection", () => ({
  rosterProjection: () => ({ contactForAccount: () => false }),
}));
vi.mock("@/lib/displayIdentity", () => ({
  displayIdentity: () => ({ name: "My account" }),
}));
class ScanWorker {
  static latest: ScanWorker;
  onmessage?: (e: { data: string | null }) => void;
  onerror?: () => void;
  terminate = vi.fn();
  postMessage = vi.fn();
  constructor() {
    ScanWorker.latest = this;
  }
}
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  fixture.current = true;
  fixture.open.mockReset();
  fixture.openUrl.mockReset().mockResolvedValue(undefined);
  vi.stubGlobal("Worker", ScanWorker);
  vi.stubGlobal(
    "Image",
    class {
      naturalWidth = 3000;
      naturalHeight = 1500;
      src = "";
      decode = vi.fn().mockResolvedValue(undefined);
    },
  );
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    fillStyle: "",
    fillRect: vi.fn(),
    drawImage: vi.fn(),
    getImageData: () => ({ data: new Uint8ClampedArray(4) }),
  } as unknown as CanvasRenderingContext2D);
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
async function render(url: string | null = "blob:fixture") {
  await act(async () =>
    root.render(
      createElement(ImageQrResult, {
        url,
        onClose: vi.fn(),
        onOpenChat: vi.fn(),
      }),
    ),
  );
}
async function result(data: string | null) {
  await act(async () => ScanWorker.latest.onmessage!({ data }));
}
it("bounds image pixels and offers verified own-account navigation", async () => {
  await render();
  expect(ScanWorker.latest.postMessage.mock.calls[0][0]).toMatchObject({
    width: 1536,
    height: 768,
  });
  await result(fixture.myAccountId.toUpperCase());
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent === "files.qrOpenChat")!
      .click(),
  );
  expect(fixture.open).toHaveBeenCalledWith({
    kind: "account",
    id: fixture.myAccountId,
    name: "My account",
  });
  expect(ScanWorker.latest.terminate).toHaveBeenCalledOnce();
});
it.each([
  "https://user:password@example.com",
  "https://",
  "hello world",
  "https://example.com/with space",
])("keeps untrusted QR contents as plain text: %s", async (value) => {
  await render();
  await result(value);
  expect(host.textContent).toContain(value);
  expect(host.textContent).not.toContain("files.qrOpenLink");
});
it("opens validated links and surfaces an opener failure", async () => {
  fixture.openUrl.mockRejectedValueOnce(new Error("denied"));
  await render();
  await result("https://EXAMPLE.com");
  expect(host.querySelector("p.select-text")?.textContent).toBe(
    "https://EXAMPLE.com",
  );
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent === "files.qrOpenLink")!
      .click(),
  );
  expect(fixture.openUrl).toHaveBeenCalledWith("https://example.com/");
  expect(host.querySelector("[role=alert]")?.textContent).toBe(
    "files.qrOpenFailed",
  );
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent === "files.qrOpenLink")!
      .click(),
  );
  expect(host.querySelector("[role=alert]")).toBeNull();
});
it("reports no QR and worker failure without keeping a worker alive", async () => {
  await render();
  await result(null);
  expect(host.textContent).toContain("files.qrNotFound");
  expect(ScanWorker.latest.terminate).toHaveBeenCalledOnce();
  await act(async () => root.render(null));
  await render();
  await act(async () => ScanWorker.latest.onerror!());
  expect(host.textContent).toContain("files.qrUnreadable");
});
it("does not publish results after owner retirement", async () => {
  await render();
  fixture.current = false;
  await result("retired private text");
  expect(host.textContent).not.toContain("retired private text");
});
it("expires an unavailable image rather than leaving scanning pending", async () => {
  vi.useFakeTimers();
  await render(null);
  await act(async () => vi.advanceTimersByTime(15000));
  expect(host.textContent).toContain("files.qrUnreadable");
});
it("keeps a decoded result when the same image acquires its original", async () => {
  await render("blob:thumbnail");
  await result("visible code");
  const worker = ScanWorker.latest;
  const content = host.querySelector("[role=region]");
  await render("blob:original");
  expect(ScanWorker.latest).toBe(worker);
  expect(host.querySelector("[role=region]")).toBe(content);
  expect(content?.textContent).toContain("visible code");
});
it("reports unavailable canvas pixels", async () => {
  vi.mocked(HTMLCanvasElement.prototype.getContext).mockReturnValue(null);
  await render();
  expect(host.textContent).toContain("files.qrUnreadable");
});

it("keeps viewer keyboard shortcuts outside the QR panel while allowing Tab", async () => {
  const key = vi.fn();
  document.body.append(host);
  document.addEventListener("keydown", key);
  await render();
  const panel = host.querySelector("section")!;
  await act(async () =>
    panel.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  expect(key).not.toHaveBeenCalled();
  await act(async () =>
    panel.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Tab", bubbles: true }),
    ),
  );
  expect(key).toHaveBeenCalledOnce();
  document.removeEventListener("keydown", key);
  host.remove();
});

it("does not start an image scan for a retired owner", async () => {
  fixture.current = false;
  await render();
  expect(host.textContent).toContain("files.qrScanning");
});
it("cancels decoded image work when ownership changes before pixels are read", async () => {
  let decoded!: () => void;
  vi.stubGlobal(
    "Image",
    class {
      src = "";
      decode = () =>
        new Promise<void>((resolve) => {
          decoded = resolve;
        });
    },
  );
  await render();
  fixture.current = false;
  await act(async () => decoded());
  expect(HTMLCanvasElement.prototype.getContext).not.toHaveBeenCalled();
});
it("revalidates account and owner when a displayed chat action is clicked", async () => {
  await render();
  await result(fixture.myAccountId);
  const button = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === "files.qrOpenChat",
  )!;
  fixture.current = false;
  await act(async () => button.click());
  expect(fixture.open).not.toHaveBeenCalled();
  fixture.current = true;
  const own = fixture.myAccountId;
  fixture.myAccountId = "f".repeat(32);
  try {
    await act(async () => button.click());
    expect(fixture.open).not.toHaveBeenCalled();
  } finally {
    fixture.myAccountId = own;
  }
});
it("does not open links or publish late opener errors for a retired owner", async () => {
  let reject!: (error: Error) => void;
  fixture.openUrl.mockReturnValue(
    new Promise<void>((_, fail) => {
      reject = fail;
    }),
  );
  await render();
  await result("https://example.com");
  const button = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === "files.qrOpenLink",
  )!;
  fixture.current = false;
  await act(async () => button.click());
  expect(fixture.openUrl).not.toHaveBeenCalled();
  fixture.current = true;
  await act(async () => button.click());
  fixture.current = false;
  await act(async () => reject(new Error("late")));
  expect(host.querySelector("[role=alert]")).toBeNull();
});

it("respects a preview veto when navigating to a scanned account", async () => {
  const onOpenChat = vi.fn(() => false);
  await act(async () =>
    root.render(
      createElement(ImageQrResult, {
        url: "blob:fixture",
        onClose: vi.fn(),
        onOpenChat,
      }),
    ),
  );
  await result(fixture.myAccountId);
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent === "files.qrOpenChat")!
      .click(),
  );
  expect(onOpenChat).toHaveBeenCalledOnce();
  expect(fixture.open).not.toHaveBeenCalled();
});
it("applies the clipboard policy to native QR selections and respects cancellation", async () => {
  const clipboard = await import("@/lib/sensitiveClipboard");
  const copy = vi
    .spyOn(clipboard, "copySensitiveText")
    .mockResolvedValueOnce(false)
    .mockImplementationOnce(async (value, _prompt, write) => {
      await write!(value);
      return true;
    });
  await render();
  document.body.append(host);
  await result("decoded text");
  const text = host.querySelector("p.select-text")!.firstChild!;
  window.getSelection()!.setBaseAndExtent(text, 0, text, 7);
  const setData = vi.fn();
  for (const count of [0, 1]) {
    const event = new Event("copy", { cancelable: true, bubbles: true });
    Object.defineProperty(event, "clipboardData", { value: { setData } });
    await act(async () => {
      document.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(setData).toHaveBeenCalledTimes(count);
  }
  expect(copy).toHaveBeenCalledWith(
    "decoded",
    "settings.confirmCopyPrompt",
    expect.any(Function),
  );
  expect(setData).toHaveBeenCalledWith("text/plain", "decoded");
});
it("retries a missing code and recovers from a denied clipboard write", async () => {
  const clipboard = await import("@/lib/sensitiveClipboard");
  const copy = vi
    .spyOn(clipboard, "copySensitiveText")
    .mockRejectedValueOnce(new Error("denied"))
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  const click = async (label: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === label)!
        .click(),
    );
  await render();
  const first = ScanWorker.latest;
  await result(null);
  await click("common.retry");
  expect(first.terminate).toHaveBeenCalled();
  expect(ScanWorker.latest).not.toBe(first);
  await result("raw contents");
  await click("common.copy");
  expect(host.textContent).toContain("common.copyFailed");
  await click("common.copy");
  expect(host.textContent).not.toContain("common.copied");
  await click("common.copy");
  expect(host.textContent).toContain("common.copied");
  expect(copy).toHaveBeenCalledWith(
    "raw contents",
    "settings.confirmCopyPrompt",
  );
  fixture.current = false;
  await click("common.copy");
  expect(copy).toHaveBeenCalledTimes(3);
});
it("immediately reports an unavailable original", async () => {
  await act(async () =>
    root.render(
      createElement(ImageQrResult, {
        url: null,
        unavailable: true,
        onClose: vi.fn(),
        onOpenChat: vi.fn(),
      }),
    ),
  );
  expect(host.textContent).toContain("files.qrUnreadable");
});
it.each(["success", "failure"])(
  "ignores late clipboard %s after leaving the account",
  async (outcome) => {
    const clipboard = await import("@/lib/sensitiveClipboard");
    let settle!: () => void;
    vi.spyOn(clipboard, "copySensitiveText").mockReturnValueOnce(
      new Promise((resolve, reject) => {
        settle = () =>
          outcome === "success" ? resolve(true) : reject(new Error("retired"));
      }),
    );
    await render();
    await result("notes");
    await act(async () =>
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === "common.copy")!
        .click(),
    );
    fixture.current = false;
    await act(async () => settle());
    expect(host.textContent).not.toContain("common.copied");
    expect(host.textContent).not.toContain("common.copyFailed");
  },
);

it("focuses Close without scrolling and leaves subsequent focus alone", async () => {
  document.body.append(host);
  const focus = vi.spyOn(HTMLButtonElement.prototype, "focus");
  await render();
  expect(document.activeElement).toBe(host.querySelector("button"));
  expect(focus).toHaveBeenCalledWith({ preventScroll: true });
  focus.mockClear();
  await result("https://example.com");
  expect(focus).not.toHaveBeenCalled();
});

it.each(["files.qrOpenLink", "common.copy"])(
  "keeps %s focused and rejects repeat activation until failure",
  async (label) => {
    document.body.append(host);
    const clipboard = await import("@/lib/sensitiveClipboard");
    let reject!: (error: Error) => void;
    const pending = new Promise<never>((_, fail) => {
      reject = fail;
    });
    const action =
      label === "common.copy"
        ? vi.spyOn(clipboard, "copySensitiveText")
        : fixture.openUrl;
    action.mockReturnValueOnce(pending);
    await render();
    await result("https://example.com");
    const button = [...host.querySelectorAll("button")].find(
      (b) => b.textContent === label,
    )!;
    button.focus();
    await act(async () => button.click());
    expect(button.getAttribute("aria-busy")).toBe("true");
    expect(button.disabled).toBe(false);
    await act(async () => button.click());
    expect(action).toHaveBeenCalledOnce();
    await act(async () => reject(new Error("denied")));
    expect(document.activeElement).toBe(button);
    expect(button.getAttribute("aria-disabled")).toBe("false");
    expect(host.querySelector('[role="alert"]')).toBeTruthy();
  },
);

it("leaves unrelated copies alone and rejects cross-boundary, unavailable and retired QR transfers", async () => {
  const clipboard = await import("@/lib/sensitiveClipboard");
  const copy = vi
    .spyOn(clipboard, "copySensitiveText")
    .mockImplementation(async (value, _prompt, write) => {
      await write!(value);
      return true;
    });
  await render();
  document.body.append(host);
  await result("decoded");
  const node = host.querySelector("p.select-text")!;
  const text = node.firstChild!;
  const outside = host.appendChild(document.createTextNode("external"));
  const selection = window.getSelection()!;
  const send = () =>
    document.dispatchEvent(
      new Event("copy", { bubbles: true, cancelable: true }),
    );
  selection.removeAllRanges();
  expect(send()).toBe(true);
  selection.setBaseAndExtent(outside, 0, outside, 2);
  expect(send()).toBe(true);
  selection.setBaseAndExtent(text, 0, outside, 2);
  expect(send()).toBe(false);
  selection.collapse(text, 1);
  expect(send()).toBe(false);
  expect(copy).not.toHaveBeenCalled();
  expect(
    node.dispatchEvent(
      new Event("dragstart", { bubbles: true, cancelable: true }),
    ),
  ).toBe(false);
  selection.setBaseAndExtent(text, 0, text, 2);
  await act(async () => {
    expect(send()).toBe(false);
  });
  expect(host.textContent).toContain("common.copyFailed");
  fixture.current = false;
  expect(send()).toBe(false);
  expect(copy).toHaveBeenCalledOnce();
  selection.removeAllRanges();
});
