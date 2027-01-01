// @vitest-environment jsdom
import { act, createElement, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Virtuoso, type VirtuosoHandle } from "react-virtuoso";
import type { ChatMessage } from "@/store/chat";
import {
  rememberDecodedImage,
  decodedImageFor,
  forgetDecodedImage,
} from "./inlineMediaScrolling";
import { encodeStickerMediaName } from "@/lib/stickerMedia";
import {
  estimateMessageRowHeights,
  useConversationViewport,
} from "./useConversationViewport";
import * as nativeVisibility from "@/lib/nativeWindowVisibility";

const messages: ChatMessage[] = [
  {
    id: "first",
    fromMe: false,
    who: "Alice",
    text: "first",
    wallClock: 1,
    replyTo: null,
  },
  {
    id: "target",
    fromMe: false,
    who: "Alice",
    text: "target",
    wallClock: 2,
    replyTo: null,
  },
  {
    id: "last",
    fromMe: true,
    who: "Me",
    text: "last",
    wallClock: 3,
    replyTo: null,
  },
];

it("estimates a returning image from its displayed frame only within the same session", () => {
  let current = true;
  const file = {
    fileConv: "returning",
    media: true,
    name: "photo.jpg",
    mime: "image/jpeg",
    size: 1024,
  };
  rememberDecodedImage({
    fileConv: file.fileConv,
    url: "blob:expired",
    dimensions: [1600, 200],
    presentation: { frame: { width: 320, height: 40 } },
    current: () => current,
  });
  const estimate = (hidden = false, imageDimensions?: [number, number]) =>
    estimateMessageRowHeights(
      [{ ...messages[0], file: { ...file, imageDimensions } }],
      () => hidden,
    )?.[0];
  expect(estimate()).toBe(44 + 40);
  expect(estimate(true)).toBe(44 + 44);
  expect(estimate(false, [400, 800])).toBe(44 + 320);
  current = false;
  expect(estimate()).toBe(44 + 240);
});

it("reserves only visible media geometry in a mixed conversation", () => {
  const file: NonNullable<ChatMessage["file"]> = {
    name: "wide.png",
    mime: "image/png",
    size: 256,
    fileConv: "asset",
    media: true,
    imageDimensions: [1600, 200],
  };
  const image = { ...messages[0], file };
  const sticker = {
    ...file,
    name: encodeStickerMediaName("pack:wave", "👋", "png"),
  };
  const hidden = (row: ChatMessage) => row.id === "hidden";
  expect(estimateMessageRowHeights(messages, hidden)).toBeUndefined();
  expect(
    estimateMessageRowHeights(
      [image, messages[1]],
      hidden,
      "compact",
      "larger",
    ),
  ).toEqual([38 + 40, 32 + 44 + 6]);
  expect(
    estimateMessageRowHeights(
      [
        image,
        { ...image, id: "hidden" },
        { ...image, protection: "click", file: sticker },
        { ...image, file: sticker },
        { ...image, file: { ...file, name: "video.mp4" } },
        { ...image, file: { ...file, size: 32 * 1024 * 1024 } },
        { ...image, recalled: true },
        { ...image, file: { ...file, imageDimensions: undefined } },
        {
          ...image,
          fromMe: true,
          file: { ...file, imageDimensions: undefined },
        },
        { ...messages[2], who: image.who },
      ],
      hidden,
    ),
  ).toEqual([
    44 + 40,
    36 + 44,
    36 + 44,
    36 + 128,
    36 + 180,
    36 + 44,
    44 + 44,
    44 + 240,
    44 + 144,
    36 + 41,
  ]);
});

type Search = Parameters<typeof useConversationViewport>[4];
let viewport: ReturnType<typeof useConversationViewport>;
let root: Root;
let container: HTMLDivElement;
let nextFrame = 0;
let frames: Map<number, FrameRequestCallback>;

function Harness({
  conversation,
  search = null,
  rows = messages,
  onViewed,
  reportInitialBottom = false,
}: {
  conversation: string;
  search?: Search;
  rows?: ChatMessage[];
  onViewed?: (key: string, ids: string[]) => void;
  reportInitialBottom?: boolean;
}) {
  // The virtual list can publish a temporary bottom before the parent
  // restores its anchor in a layout effect, including on a visibility change.
  useLayoutEffect(() => {
    if (reportInitialBottom) viewport.atBottomStateChange(true);
  });
  viewport = useConversationViewport(
    conversation,
    rows,
    false,
    false,
    search,
    onViewed,
  );
  return createElement("div", {
    ref: viewport.scrollerRef,
    onPointerDown: viewport.stopRestoring,
    onTouchStart: viewport.stopRestoring,
    onKeyDown: viewport.stopRestoring,
    onWheel: viewport.stopRestoring,
    onClickCapture: viewport.onClickCapture,
    onLoadCapture: viewport.onLoadCapture,
  });
}

async function render(conversation: string, search: Search = null) {
  await act(async () => {
    root.render(createElement(Harness, { conversation, search }));
  });
}

async function nextAnimationFrame() {
  const ready = [...frames.values()];
  frames.clear();
  await act(async () => {
    for (const frame of ready) frame(0);
  });
}

beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  frames = new Map();
  nextFrame = 0;
  vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
    const id = ++nextFrame;
    frames.set(id, callback);
    return id;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("keeps the live scroll listener across rerenders and measures the replacement conversation", async () => {
  function List({ conversation }: { conversation: string }) {
    viewport = useConversationViewport(
      conversation,
      messages,
      false,
      false,
      null,
    );
    return createElement(Virtuoso, {
      key: conversation,
      totalCount: messages.length,
      scrollerRef: viewport.scrollerRef,
    });
  }
  const show = (conversation: string) =>
    act(async () => root.render(createElement(List, { conversation })));

  await show("account:alice");
  const first = container.firstElementChild as HTMLElement;
  const added = vi.spyOn(first, "addEventListener");
  const removed = vi.spyOn(first, "removeEventListener");
  const readTop = vi.fn(() => 0);
  Object.defineProperty(first, "scrollTop", { get: readTop });
  const listenerWork = () => ({
    attached: added.mock.calls.filter(([type]) => type === "scroll").length,
    detached: removed.mock.calls.filter(([type]) => type === "scroll").length,
    reads: readTop.mock.calls.length,
  });

  for (let i = 0; i < 5; i++) await show("account:alice");
  expect(listenerWork()).toEqual({ attached: 0, detached: 0, reads: 0 });

  await show("account:bob");
  expect(listenerWork().detached).toBe(1);
  const second = container.firstElementChild as HTMLElement;
  expect(second).not.toBe(first);
  Object.defineProperty(second, "scrollHeight", { value: 1000 });
  await act(async () => viewport.atBottomStateChange(true));
  expect(viewport.showJump).toBe(true);
});

it.each([false, true])(
  "restores the reading position after switching away and back, visiting search: %s",
  async (search) => {
    await render("account:alice");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 1000, configurable: true },
      clientHeight: { value: 300, configurable: true },
    });
    scroller.scrollTop = 120;
    viewport.stopRestoring();
    await act(async () => {
      viewport.rangeChanged(1);
      viewport.atBottomStateChange(false);
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    expect(viewport.showJump).toBe(true);

    if (search) {
      await render("account:alice", {
        key: "account:alice",
        request: 15,
        reference: { kind: "account", target: "alice", message_id: "target" },
        context: messages,
      });
      await nextAnimationFrame();
      viewport.stopRestoring();
      scroller.scrollTop = 450;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
    }
    await render("account:bob");
    scroller.scrollTop = 0;
    await render("account:alice");
    expect(viewport.initialIndex).toBe(0);
    await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(120);
    expect(viewport.showJump).toBe(true);

    // A late virtual-list measurement must not replace the restored position.
    await act(async () => viewport.atBottomStateChange(true));
    expect(viewport.showJump).toBe(true);
    scroller.scrollTop = 700;
    await act(async () => {
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    expect(scroller.scrollTop).toBe(120);
    viewport.stopRestoring();
    scroller.scrollTop = 240;
    await act(async () => {
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    expect(scroller.scrollTop).toBe(240);
  },
);

it("shows the jump button from the measured scroll position despite a stale bottom callback", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  viewport.stopRestoring();
  scroller.scrollTop = 0;
  await act(async () => {
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
  });
  expect(viewport.showJump).toBe(true);

  await act(async () => viewport.atBottomStateChange(true));
  expect(viewport.showJump).toBe(true);

  scroller.scrollTop = 700;
  await act(async () => {
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
  });
  expect(viewport.showJump).toBe(false);
});

it("navigates to an exact search result and reports a later miss", async () => {
  await render("account:alice");
  const scrollToIndex = vi.fn();
  const scrollTo = vi.fn();
  viewport.virtuosoRef.current = {
    scrollToIndex,
    scrollTo,
  } as unknown as VirtuosoHandle;

  await render("account:alice", {
    key: "account:alice",
    request: 1,
    wallClock: 2,
    text: "target",
    fromMe: false,
  });
  await nextAnimationFrame();
  expect(scrollToIndex).toHaveBeenCalledWith({
    index: 1,
    align: "center",
    behavior: "auto",
  });
  expect(viewport.highlightedKey).toBe("target");
  expect(viewport.searchMiss).toBe(false);

  await render("account:alice", {
    key: "account:alice",
    request: 2,
    wallClock: 99,
    text: "missing",
    fromMe: false,
  });
  expect(viewport.searchMiss).toBe(true);
  expect(scrollToIndex).toHaveBeenCalledTimes(1);

  scrollTo.mockClear();
  viewport.jumpToLatest();
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalledTimes(2);
});

it.each([0, 1])(
  "keeps the visible message and offset when older rows are inserted at index %i",
  async (insertAt) => {
    await render("channel:group");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 1500, configurable: true },
      clientHeight: { value: 300, configurable: true },
    });
    scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
    const row = document.createElement("div");
    row.dataset.messageId = "target";
    scroller.append(row);
    let rowTop = -20;
    row.getBoundingClientRect = () =>
      ({ top: rowTop, bottom: rowTop + 100 }) as DOMRect;
    scroller.scrollTop = 120;
    viewport.stopRestoring();
    await act(async () =>
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>),
    );
    rowTop = 80; // Prepend/middle insertion changes geometry, not message identity.
    await act(async () =>
      root.render(
        createElement(Harness, {
          conversation: "channel:group",
          rows: [
            ...messages.slice(0, insertAt),
            { ...messages[0], id: "late" },
            ...messages.slice(insertAt),
          ],
        }),
      ),
    );
    await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(220);
  },
);

it("marks only actual intersecting rows viewed and does not read background content", async () => {
  const viewed = vi.fn();
  vi.spyOn(document, "hasFocus").mockReturnValue(false);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  await act(async () =>
    root.render(
      createElement(Harness, {
        conversation: "channel:group",
        onViewed: viewed,
      }),
    ),
  );
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.getBoundingClientRect = () => ({ top: 100, bottom: 400 }) as DOMRect;
  for (const [id, top, bottom] of [
    ["above", 0, 100],
    ["visible", 150, 250],
    ["below", 400, 500],
  ] as const) {
    const row = document.createElement("div");
    row.dataset.messageId = id;
    row.getBoundingClientRect = () => ({ top, bottom }) as DOMRect;
    scroller.append(row);
  }
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  const separatorOnly = document.createElement("div");
  separatorOnly.dataset.messageId = "separator-only";
  separatorOnly.getBoundingClientRect = () =>
    ({ top: 350, bottom: 550 }) as DOMRect;
  const article = document.createElement("div");
  article.setAttribute("role", "article");
  article.getBoundingClientRect = () => ({ top: 450, bottom: 550 }) as DOMRect;
  separatorOnly.append(article);
  scroller.append(separatorOnly);
  expect(viewed).not.toHaveBeenCalled();
  vi.mocked(document.hasFocus).mockReturnValue(true);
  window.dispatchEvent(new Event("focus"));
  await nextAnimationFrame();
  expect(viewed).toHaveBeenLastCalledWith("channel:group", ["visible"]);
  vi.restoreAllMocks();
});

it.each(["hidden", "minimized"])(
  "pauses viewport work while %s and restores the saved position before reporting visible rows",
  async (reason) => {
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const visibility = vi.spyOn(document, "visibilityState", "get");
    const minimized = vi.spyOn(nativeVisibility, "isNativeWindowMinimized");
    const unsubscribe = vi.fn();
    let notifyNative!: () => void;
    vi.spyOn(
      nativeVisibility,
      "subscribeNativeWindowMinimized",
    ).mockImplementation((notify) => {
      notifyNative = notify;
      return unsubscribe;
    });
    const pause = (paused: boolean) =>
      act(async () => {
        if (reason === "hidden") {
          visibility.mockReturnValue(paused ? "hidden" : "visible");
          document.dispatchEvent(new Event("visibilitychange"));
        } else {
          minimized.mockReturnValue(paused);
          notifyNative?.();
        }
      });
    const observing = new Set<ResizeObserverCallback>();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        disconnect: () => void;
        constructor(callback: ResizeObserverCallback) {
          observing.add(callback);
          this.disconnect = () => observing.delete(callback);
        }
        observe() {}
      },
    );
    await render("account:alice");
    const scroller = container.firstElementChild as HTMLElement;
    let listHeight = 1000;
    let top = 120;
    const height = vi.fn(() => listHeight);
    const writeTop = vi.fn((value: number) => {
      top = Math.max(0, Math.min(value, listHeight - 100));
    });
    Object.defineProperties(scroller, {
      scrollHeight: { get: height },
      clientHeight: { value: 100 },
      scrollTop: { get: () => top, set: writeTop },
    });
    const bounds = vi.fn(() => ({ top: 0, bottom: 100 }) as DOMRect);
    scroller.getBoundingClientRect = bounds;
    const addRow = (id: string, y: number) => {
      const row = document.createElement("div");
      row.dataset.messageId = id;
      row.getBoundingClientRect = () =>
        ({
          top: y - scroller.scrollTop,
          bottom: y + 80 - scroller.scrollTop,
        }) as DOMRect;
      scroller.append(row);
      return row;
    };
    const target = addRow("target", 120);
    await act(async () => {
      viewport.stopRestoring();
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    const viewed = vi.fn();
    await act(async () =>
      root.render(
        createElement(Harness, {
          conversation: "account:alice",
          onViewed: viewed,
          reportInitialBottom: true,
        }),
      ),
    );
    const queued = [...frames.values()];
    const resizing = [...observing];
    expect(queued).toHaveLength(1);
    expect(resizing).toHaveLength(1);
    await pause(true);
    const readRows = vi.spyOn(scroller, "querySelectorAll");
    height.mockClear();
    bounds.mockClear();
    listHeight = 100;
    scroller.scrollTop = 0;
    writeTop.mockClear();
    await act(async () => {
      addRow("first", 0);
      for (const callback of resizing) callback([], {} as ResizeObserver);
      for (const frame of queued) frame(0);
      window.dispatchEvent(new Event("focus"));
      viewport.onScrollingChange(false);
      viewport.atBottomStateChange(true);
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    expect(height).not.toHaveBeenCalled();
    expect(readRows).not.toHaveBeenCalled();
    readRows.mockRestore();
    expect(bounds).not.toHaveBeenCalled();
    expect(observing.size).toBe(0);
    expect(frames.size).toBe(0);
    expect(scroller.scrollTop).toBe(0);
    expect(viewed).not.toHaveBeenCalled();

    await pause(false);
    expect(observing.size).toBe(1);
    await act(async () => {
      for (const callback of observing) callback([], {} as ResizeObserver);
    });
    await nextAnimationFrame();
    expect(writeTop).not.toHaveBeenCalled();
    expect(viewed).not.toHaveBeenCalled();
    await act(async () => {
      target.remove();
      viewport.onScrollingChange(false);
    });
    expect(viewed).not.toHaveBeenCalled();
    listHeight = 1000;
    await act(async () => scroller.append(target));
    await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(120);
    expect(viewed.mock.calls).toEqual([["account:alice", ["target"]]]);
    focus.mockReturnValue(false);
    bounds.mockClear();
    await act(async () => scroller.append(document.createElement("div")));
    await nextAnimationFrame();
    expect(bounds).toHaveBeenCalled();
    expect(viewed).toHaveBeenCalledTimes(1);

    // A new gesture must supersede an unreachable target, including the
    // retry already queued by a second resume.
    await pause(true);
    listHeight = 100;
    scroller.scrollTop = 0;
    await pause(false);
    await nextAnimationFrame();
    await act(async () => {
      viewport.stopRestoring();
      listHeight = 1000;
      scroller.scrollTop = 40;
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(40);
    await act(async () => scroller.setAttribute("aria-busy", "true"));
    expect(frames.size).toBe(0);
    await act(async () => root.render(null));
    expect(unsubscribe).toHaveBeenCalledTimes(1);
    expect(observing.size).toBe(0);
    expect(frames.size).toBe(0);
  },
);

it("reports an unavailable unread target rather than pretending navigation succeeded", async () => {
  await render("channel:group");
  expect(viewport.jumpToMessage("outside-loaded-history")).toBe(false);
  const scrollToIndex = vi.fn();
  viewport.virtuosoRef.current = {
    scrollToIndex,
    scrollTo: vi.fn(),
  } as unknown as VirtuosoHandle;
  await act(async () => expect(viewport.jumpToMessage("target")).toBe(true));
  expect(scrollToIndex).toHaveBeenCalledWith({
    index: 1,
    align: "center",
    behavior: "auto",
  });
});

it("preserves the saved offset when a status strip resizes the viewport before history reload", async () => {
  await render("channel:group");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1500, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  let viewportTop = 0;
  scroller.getBoundingClientRect = () =>
    ({ top: viewportTop, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  row.dataset.messageId = "target";
  row.getBoundingClientRect = () =>
    ({
      top: 100 - scroller.scrollTop,
      bottom: 200 - scroller.scrollTop,
    }) as DOMRect;
  scroller.append(row);
  scroller.scrollTop = 120;
  viewport.stopRestoring();
  viewport.stopRestoring();
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  // The browser keeps the row at the same screen position while a strip appears.
  // Its offset within the conversation must remain -20, rather than becoming -49.
  viewportTop = 29;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  expect(scroller.scrollTop).toBe(91);
  expect(row.getBoundingClientRect().top - viewportTop).toBe(-20);
});

it("keeps following the live edge when status height changes before an append", async () => {
  await render("channel:group");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.scrollTop = 700;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  Object.defineProperty(scroller, "clientHeight", {
    value: 271,
    configurable: true,
  });
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  expect(scroller.scrollTop).toBe(729);
  Object.defineProperty(scroller, "scrollHeight", {
    value: 1024,
    configurable: true,
  });
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  expect(scroller.scrollTop).toBe(753);
  expect(viewport.showJump).toBe(false);
});

it("keeps the initial list index fixed while the same conversation is mounted", async () => {
  await render("channel:group");
  expect(viewport.initialIndex).toBe(2);
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  viewport.stopRestoring();
  scroller.scrollTop = 120;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  await render("channel:group");
  expect(viewport.initialIndex).toBe(2);
});

it("honors the first user scroll even when it arrives after the interaction window", async () => {
  await render("channel:group");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  const now = vi.spyOn(performance, "now").mockReturnValue(1000);
  scroller.scrollTop = 700;
  viewport.stopRestoring();
  now.mockReturnValue(1300);
  scroller.scrollTop = 250;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  expect(scroller.scrollTop).toBe(250);
  expect(viewport.showJump).toBe(true);
  now.mockRestore();
});

it("does not consume scroll intent during an unrelated visibility measurement", async () => {
  await render("channel:group");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  row.dataset.messageId = "target";
  row.getBoundingClientRect = () =>
    ({
      top: 150 - scroller.scrollTop,
      bottom: 450 - scroller.scrollTop,
    }) as DOMRect;
  scroller.append(row);
  const now = vi.spyOn(performance, "now").mockReturnValue(1000);
  viewport.stopRestoring();
  scroller.scrollTop = 100;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  now.mockReturnValue(1100);
  viewport.stopRestoring();
  window.dispatchEvent(new Event("focus"));
  await nextAnimationFrame();
  now.mockReturnValue(1400);
  scroller.scrollTop = 250;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  expect(scroller.scrollTop).toBe(250);
  now.mockRestore();
});

it("preserves a saved position when the remounted list reports bottom before measuring rows", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  viewport.stopRestoring();
  scroller.scrollTop = 120;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  await render("account:bob");
  scroller.scrollTop = 0;
  Object.defineProperty(scroller, "scrollHeight", {
    value: 300,
    configurable: true,
  });
  await act(async () =>
    root.render(
      createElement(Harness, {
        conversation: "account:alice",
        reportInitialBottom: true,
      }),
    ),
  );
  Object.defineProperty(scroller, "scrollHeight", {
    value: 1000,
    configurable: true,
  });
  await nextAnimationFrame();
  expect(scroller.scrollTop).toBe(120);
  expect(viewport.showJump).toBe(true);
});

it("updates jump visibility when restored rows grow after the first measurement", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  viewport.stopRestoring();
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  await render("account:bob");
  Object.defineProperty(scroller, "scrollHeight", {
    value: 300,
    configurable: true,
  });
  await render("account:alice");
  await nextAnimationFrame();
  Object.defineProperty(scroller, "scrollHeight", {
    value: 1000,
    configurable: true,
  });
  await act(async () => viewport.atBottomStateChange(false));
  expect(scroller.scrollTop).toBe(0);
  expect(viewport.showJump).toBe(true);
});

it("reveals latest navigation when initial long-row measurement leaves viewport above bottom", async () => {
  await render("account:initial-hydration");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 2465, configurable: true },
    clientHeight: { value: 551, configurable: true },
  });
  scroller.scrollTop = 220;
  // Virtuoso has requested an initial position but has not yet applied its
  // correction after a variable-height row grows; no user scroll occurred.
  const scrollTo = vi.fn();
  Object.assign(viewport.virtuosoRef, { current: { scrollTo } });
  await act(async () => viewport.atBottomStateChange(false));
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalled();
  expect(
    scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop,
  ).toBeGreaterThan(48);
  expect(viewport.showJump).toBe(true);
});

it("reveals a measured content-growth gap without giving up live-edge following", async () => {
  await render("account:growing-row");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.scrollTop = 700;
  const scrollTo = vi.fn();
  Object.assign(viewport.virtuosoRef, { current: { scrollTo } });
  await nextAnimationFrame();
  expect(viewport.showJump).toBe(false);
  Object.defineProperty(scroller, "scrollHeight", {
    value: 2465,
    configurable: true,
  });
  await act(async () => viewport.atBottomStateChange(false));
  expect(viewport.showJump).toBe(true);
  // A measurement gap does not become a user reading anchor. A later real
  // virtualizer correction can still follow the live edge and hide the control.
  scrollTo.mockImplementation(() => {
    scroller.scrollTop = 2165;
  });
  window.dispatchEvent(new Event("focus"));
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalled();
  expect(scroller.scrollTop).toBe(2165);
  expect(viewport.showJump).toBe(false);
});

it("distinguishes identical search hits by canonical identity and never falls back", async () => {
  const rows = [messages[1], { ...messages[1], id: "duplicate" }];
  await act(async () =>
    root.render(
      createElement(Harness, { conversation: "account:alice", rows }),
    ),
  );
  const scrollToIndex = vi.fn();
  viewport.virtuosoRef.current = {
    scrollToIndex,
    scrollTo: vi.fn(),
  } as unknown as VirtuosoHandle;
  await act(async () =>
    root.render(
      createElement(Harness, {
        conversation: "account:alice",
        rows,
        search: {
          key: "account:alice",
          request: 10,
          reference: {
            kind: "account",
            target: "alice",
            message_id: "duplicate",
          },
          context: [],
        },
      }),
    ),
  );
  await nextAnimationFrame();
  expect(scrollToIndex).toHaveBeenCalledWith({
    index: 1,
    align: "center",
    behavior: "auto",
  });
  expect(viewport.highlightedKey).toBe("duplicate");
  await act(async () =>
    root.render(
      createElement(Harness, {
        conversation: "account:alice",
        rows,
        search: {
          key: "account:alice",
          request: 11,
          reference: {
            kind: "account",
            target: "alice",
            message_id: "missing",
          },
          context: [],
        },
      }),
    ),
  );
  expect(viewport.searchMiss).toBe(true);
  expect(scrollToIndex).toHaveBeenCalledTimes(1);
});

it("initializes the virtual list at the selected canonical search identity", async () => {
  await render("account:alice", {
    key: "account:alice",
    request: 1,
    reference: { kind: "account", target: "alice", message_id: "target" },
    context: messages,
  });
  expect(viewport.initialIndex).toBe(1);
  await render("account:alice", {
    key: "account:alice",
    request: 2,
    reference: { kind: "account", target: "alice", message_id: "first" },
    context: messages,
  });
  expect(viewport.initialIndex).toBe(0);
});

it.each([false, true])(
  "recovers a measured search row once unless the reader intervenes (input=%s)",
  async (input) => {
    await render("account:alice", {
      key: "account:alice",
      request: 1,
      reference: { kind: "account", target: "alice", message_id: "target" },
      context: messages,
    });
    const scrollToIndex = vi.fn();
    viewport.virtuosoRef.current = {
      scrollToIndex,
    } as unknown as VirtuosoHandle;
    await nextAnimationFrame();
    expect(scrollToIndex).toHaveBeenCalledTimes(1);
    viewport.rangeChanged(0, 1);
    if (input) await act(async () => viewport.stopRestoring());
    viewport.rangeChanged(0, 0);
    viewport.rangeChanged(0, 0);
    expect(scrollToIndex).toHaveBeenCalledTimes(input ? 1 : 2);
    expect(scrollToIndex).toHaveBeenLastCalledWith({
      index: 1,
      align: "center",
      behavior: "auto",
    });
  },
);

it("does not follow the live edge while exact search context is being measured", async () => {
  await render("account:alice", {
    key: "account:alice",
    request: 1,
    reference: { kind: "account", target: "alice", message_id: "first" },
    context: messages,
  });
  const scroller = container.firstElementChild as HTMLElement;
  const scrollTo = vi.fn();
  Object.assign(viewport.virtuosoRef, {
    current: { scrollTo, scrollToIndex: vi.fn() },
  });
  await nextAnimationFrame();
  // A newly mounted virtual list initially fits before measuring all its rows.
  Object.defineProperties(scroller, {
    scrollHeight: { value: 300, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  await act(async () => viewport.atBottomStateChange(true));
  Object.defineProperty(scroller, "scrollHeight", {
    value: 1000,
    configurable: true,
  });
  scrollTo.mockClear();
  window.dispatchEvent(new Event("focus"));
  await nextAnimationFrame();
  expect(scrollTo).not.toHaveBeenCalled();
});

it("does not restore a stale anchor on an insertion while a user scroll event is pending", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1500, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  let rowTop = 150;
  const row = document.createElement("div");
  row.dataset.messageId = "target";
  row.getBoundingClientRect = () =>
    ({
      top: rowTop - scroller.scrollTop,
      bottom: rowTop + 300 - scroller.scrollTop,
    }) as DOMRect;
  scroller.append(row);
  viewport.stopRestoring();
  scroller.scrollTop = 100;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  // Input has arrived, but the browser has not delivered its new scroll event.
  viewport.stopRestoring();
  await act(async () => viewport.onScrollingChange(false));
  rowTop += 80;
  await act(async () =>
    root.render(
      createElement(Harness, {
        conversation: "account:alice",
        rows: [...messages, { ...messages[2], id: "appended" }],
      }),
    ),
  );
  expect(scroller.scrollTop).toBe(100);
});

it("anchors the first visible row mounted after a user scroll", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1500 },
    clientHeight: { value: 300 },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  await nextAnimationFrame();
  await act(async () => {
    viewport.stopRestoring();
    scroller.scrollTop = 100;
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
  });

  // The virtualizer fills an empty window without another scroll event.
  const row = document.createElement("div");
  row.dataset.messageId = "target";
  let rowTop = 80;
  row.getBoundingClientRect = () =>
    ({
      top: rowTop - scroller.scrollTop,
      bottom: rowTop + 100 - scroller.scrollTop,
    }) as DOMRect;
  await act(async () => scroller.append(row));
  await nextAnimationFrame();
  expect(row.getBoundingClientRect().top).toBe(-20);

  rowTop += 60;
  await act(async () => viewport.onScrollingChange(false));
  expect(row.getBoundingClientRect().top).toBe(-20);
});

it("keeps the reading position when a wheel step and a row correction move in opposite directions", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 2000 },
    clientHeight: { value: 300 },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  let rowDocumentTop = 500;
  row.dataset.messageId = "reader";
  row.getBoundingClientRect = () =>
    ({
      top: rowDocumentTop - scroller.scrollTop,
      bottom: rowDocumentTop + 300 - scroller.scrollTop,
    }) as DOMRect;
  const list = document.createElement("div");
  list.dataset.testid = "virtuoso-item-list";
  list.append(row);
  scroller.append(list);
  const wheel = async (deltaY: number) =>
    act(async () => {
      scroller.dispatchEvent(
        new WheelEvent("wheel", { deltaY, bubbles: true }),
      );
      scroller.scrollTop += deltaY;
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });

  scroller.scrollTop = 560;
  await wheel(-60);
  expect(row.getBoundingClientRect().top).toBe(0);
  rowDocumentTop -= 80;
  await wheel(-60);
  expect(row.getBoundingClientRect().top).toBe(0);
  await wheel(-60);
  expect(row.getBoundingClientRect().top).toBe(60);
  // WebKit can paint a newly mounted predecessor before another scroll
  // event. Preserve the reader even if total list height stays unchanged.
  const predecessor = document.createElement("div");
  predecessor.dataset.knownSize = "276";
  await act(async () => {
    rowDocumentTop -= 19;
    list.prepend(predecessor);
  });
  expect(row.getBoundingClientRect().top).toBe(60);
  // A subsequent measurement can compensate without mounting another row.
  await act(async () => {
    scroller.scrollTop += 80;
    predecessor.dataset.knownSize = "356";
  });
  expect(row.getBoundingClientRect().top).toBe(60);
  await wheel(40);
  expect(row.getBoundingClientRect().top).toBe(20);
  await act(async () => {
    rowDocumentTop -= 5;
    list.firstElementChild!.remove();
  });
  expect(row.getBoundingClientRect().top).toBe(15);
});

it("does not reverse the latest wheel movement when scrolling stops after row correction", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 2000 },
    clientHeight: { value: 300 },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  let rowDocumentTop = 500;
  row.dataset.messageId = "reader";
  row.getBoundingClientRect = () =>
    ({
      top: rowDocumentTop - scroller.scrollTop,
      bottom: rowDocumentTop + 300 - scroller.scrollTop,
    }) as DOMRect;
  scroller.append(row);
  scroller.scrollTop = 560;

  await act(async () => {
    scroller.dispatchEvent(
      new WheelEvent("wheel", { deltaY: -60, bubbles: true }),
    );
    scroller.scrollTop -= 60;
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
  });
  expect(scroller.scrollTop).toBe(500);
  expect(row.getBoundingClientRect().top).toBe(0);

  // A late virtualizer correction after the gesture deadline must not undo
  // the most recent upward wheel step.
  rowDocumentTop += 20;
  await act(async () => viewport.onScrollingChange(false));

  expect(scroller.scrollTop).toBe(500);
  expect(row.getBoundingClientRect().top).toBe(20);
});

it("restores the reading anchor after layout changes outlive the last wheel gesture", async () => {
  let now = 1000;
  const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
  try {
    await render("account:alice");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 2000 },
      clientHeight: { value: 300 },
    });
    scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
    let rowDocumentTop = 500;
    const row = document.createElement("div");
    row.dataset.messageId = "reader";
    row.getBoundingClientRect = () =>
      ({
        top: rowDocumentTop - scroller.scrollTop,
        bottom: rowDocumentTop + 300 - scroller.scrollTop,
      }) as DOMRect;
    scroller.append(row);
    scroller.scrollTop = 560;

    await act(async () => {
      viewport.stopRestoring({
        type: "wheel",
        deltaY: -60,
      } as unknown as React.SyntheticEvent);
      scroller.scrollTop -= 60;
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    expect(row.getBoundingClientRect().top).toBe(0);

    await act(async () => viewport.onScrollingChange(false));
    now += 300;
    rowDocumentTop += 4;
    await act(async () => viewport.onScrollingChange(false));

    expect(scroller.scrollTop).toBe(504);
    expect(row.getBoundingClientRect().top).toBe(0);
  } finally {
    clock.mockRestore();
  }
});

it("restores the reading anchor when older rows shift its virtual index", async () => {
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 2000 },
    clientHeight: { value: 300 },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  const item = document.createElement("div");
  item.dataset.index = "1";
  const row = document.createElement("div");
  let rowDocumentTop = 500;
  row.dataset.messageId = "reader";
  row.getBoundingClientRect = () =>
    ({
      top: rowDocumentTop - scroller.scrollTop,
      bottom: rowDocumentTop + 300 - scroller.scrollTop,
    }) as DOMRect;
  item.append(row);
  scroller.append(item);
  scroller.scrollTop = 560;

  await act(async () => {
    scroller.dispatchEvent(
      new WheelEvent("wheel", { deltaY: -60, bubbles: true }),
    );
    scroller.scrollTop -= 60;
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
  });
  expect(row.getBoundingClientRect().top).toBe(0);

  rowDocumentTop += 79;
  item.dataset.index = "2";
  await act(async () => viewport.onScrollingChange(false));

  expect(scroller.scrollTop).toBe(579);
  expect(row.getBoundingClientRect().top).toBe(0);
});

it.each(["scroll stop", "history insertion"])(
  "retains the reader anchor through a delayed %s correction inside the gesture window",
  async (boundary) => {
    let now = 1000;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    try {
      await render("account:alice");
      const scroller = container.firstElementChild as HTMLElement;
      Object.defineProperties(scroller, {
        scrollHeight: { value: 1500, configurable: true },
        clientHeight: { value: 300, configurable: true },
      });
      scroller.getBoundingClientRect = () =>
        ({ top: 0, bottom: 300 }) as DOMRect;
      let rowTop = 150;
      const row = document.createElement("div");
      row.dataset.messageId = "target";
      row.getBoundingClientRect = () =>
        ({
          top: rowTop - scroller.scrollTop,
          bottom: rowTop + 300 - scroller.scrollTop,
        }) as DOMRect;
      scroller.append(row);
      viewport.stopRestoring();
      scroller.scrollTop = 100;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      now += 160;
      rowTop += 80;
      await act(async () => {
        if (boundary === "scroll stop") viewport.onScrollingChange(false);
        else
          root.render(
            createElement(Harness, {
              conversation: "account:alice",
              rows: [...messages, { ...messages[2], id: "appended" }],
            }),
          );
      });
      expect(scroller.scrollTop).toBe(180);
      // The virtualizer measures another row before the old 250ms window ends.
      rowTop += 80;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      expect(scroller.scrollTop).toBe(260);
      expect(row.getBoundingClientRect().top).toBe(50);
    } finally {
      clock.mockRestore();
    }
  },
);

it("keeps explicit jump-to-latest intent through delayed row measurements after recent input", async () => {
  await render("account:images");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.scrollTop = 300;
  viewport.stopRestoring();
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  const scrollTo = vi.fn();
  Object.assign(viewport.virtuosoRef, { current: { scrollTo } });
  viewport.jumpToLatest();
  await nextAnimationFrame();
  // The requested bottom position is still being measured, so an intermediate
  // atBottom=false arrives before the virtualizer's correction finishes.
  await act(async () => viewport.atBottomStateChange(false));
  scrollTo.mockClear();
  window.dispatchEvent(new Event("focus"));
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalled();
});

it("does not apply a resize correction before pending user scroll input is consumed", async () => {
  let resized!: ResizeObserverCallback;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        resized = callback;
      }
      observe() {}
      disconnect() {}
    },
  );
  await render("account:images");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1500, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  let top = 0;
  scroller.getBoundingClientRect = () => ({ top, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  row.dataset.messageId = "target";
  row.getBoundingClientRect = () =>
    ({
      top: 150 - scroller.scrollTop,
      bottom: 450 - scroller.scrollTop,
    }) as DOMRect;
  scroller.append(row);
  viewport.stopRestoring();
  scroller.scrollTop = 100;
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  viewport.stopRestoring();
  top = 29;
  await act(async () => resized([], {} as ResizeObserver));
  await nextAnimationFrame();
  expect(scroller.scrollTop).toBe(100);
});

it("restores the reader anchor after list-only resize settles beyond the gesture window", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  let now = 1000;
  const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
  const callbacks: ResizeObserverCallback[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        callbacks.push(callback);
      }
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  try {
    await render("account:images");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 1500, configurable: true },
      clientHeight: { value: 300, configurable: true },
    });
    scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
    const list = document.createElement("div");
    list.setAttribute("data-testid", "virtuoso-item-list");
    const predecessor = document.createElement("div");
    predecessor.dataset.knownSize = "276";
    list.append(predecessor);
    let rowDocumentTop = 280;
    const row = document.createElement("div");
    row.dataset.messageId = "target";
    row.getBoundingClientRect = () =>
      ({
        top: rowDocumentTop - scroller.scrollTop,
        bottom: rowDocumentTop + 300 - scroller.scrollTop,
      }) as DOMRect;
    row.append(document.createElement("article"));
    list.append(row);
    await act(async () => {
      scroller.append(list);
    });
    await nextAnimationFrame();
    viewport.stopRestoring();
    scroller.scrollTop = 100;
    await act(async () =>
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>),
    );
    expect(row.getBoundingClientRect().top).toBe(180);

    now += 320;
    rowDocumentTop += 2;
    await act(async () => {
      callbacks[0](
        [{ target: list } as unknown as ResizeObserverEntry],
        {} as ResizeObserver,
      );
    });
    await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(102);
    expect(row.getBoundingClientRect().top).toBe(180);

    // A legacy image above the reader grows by 80px. Resize restores the
    // anchor before Virtuoso publishes the new size and adds the same 80px.
    rowDocumentTop += 80;
    await act(async () => {
      callbacks[0](
        [{ target: list } as unknown as ResizeObserverEntry],
        {} as ResizeObserver,
      );
    });
    expect(scroller.scrollTop).toBe(182);
    const readBounds = vi.spyOn(row, "getBoundingClientRect");
    // Before the new height is published, the window can replace the
    // decoded predecessor with its old padding estimate and mount it again.
    await act(async () => {
      rowDocumentTop -= 80;
      predecessor.remove();
    });
    expect(scroller.scrollTop).toBe(102);
    expect(readBounds).toHaveBeenCalledTimes(1);
    await act(async () => {
      rowDocumentTop += 80;
      list.prepend(predecessor);
    });
    expect(scroller.scrollTop).toBe(182);
    expect(readBounds).toHaveBeenCalledTimes(2);
    readBounds.mockClear();
    await act(async () => row.firstElementChild!.append("caption"));
    expect(readBounds).not.toHaveBeenCalled();

    const requestedFrames = nextFrame;
    await act(async () => {
      scroller.scrollTop += 80;
      predecessor.dataset.knownSize = "355";
      predecessor.dataset.knownSize = "356";
    });
    // Check before another scroll event or animation frame can hide the jump.
    expect(readBounds).toHaveBeenCalledTimes(1);
    expect(nextFrame).toBe(requestedFrames);
    expect(row.getBoundingClientRect().top).toBe(180);
    expect(scroller.scrollTop).toBe(182);

    readBounds.mockClear();
    await act(async () => {
      viewport.stopRestoring();
      scroller.scrollTop -= 60;
      list.prepend(document.createElement("div"));
      predecessor.dataset.knownSize = "355";
    });
    expect(readBounds).not.toHaveBeenCalled();
    expect(scroller.scrollTop).toBe(122);
    readBounds.mockRestore();

    // Touch momentum can outlive the input deadline. The more recent
    // scroll event still owns movement when a new size arrives.
    now += 150;
    await act(async () => {
      vi.advanceTimersByTime(150);
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>);
    });
    now += 100;
    await act(async () => vi.advanceTimersByTime(100));
    await act(async () => {
      scroller.scrollTop -= 30;
      predecessor.dataset.knownSize = "354";
    });
    expect(scroller.scrollTop).toBe(92);
  } finally {
    clock.mockRestore();
    vi.useRealTimers();
  }
});

it.each(["insertion", "measurement"])(
  "retains a reading target when row %s arrives after the frame budget",
  async (change) => {
    await render("account:alice");
    const scroller = container.firstElementChild as HTMLElement;
    let height = 1000;
    Object.defineProperties(scroller, {
      scrollHeight: { get: () => height },
      clientHeight: { value: 300 },
    });
    scroller.scrollTop = 120;
    viewport.stopRestoring();
    await act(async () =>
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>),
    );
    await render("account:bob");
    height = 300;
    scroller.scrollTop = 0;
    await render("account:alice");
    for (let i = 0; i < 35; i++) await nextAnimationFrame();
    expect(frames.size).toBe(0);
    height = 1000;
    await act(async () => {
      if (change === "measurement") scroller.dataset.knownSize = "180";
      else scroller.appendChild(document.createElement("div"));
    });
    if (change === "measurement") expect(frames.size).toBe(0);
    else await nextAnimationFrame();
    expect(scroller.scrollTop).toBe(120);
  },
);

it("lets reader intent cancel a queued geometry restoration", async () => {
  const callbacks: ResizeObserverCallback[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        callbacks.push(callback);
      }
      observe() {}
      disconnect() {}
    },
  );
  await render("account:alice");
  const scroller = container.firstElementChild as HTMLElement;
  let height = 1000;
  Object.defineProperties(scroller, {
    scrollHeight: { get: () => height },
    clientHeight: { value: 300 },
  });
  scroller.scrollTop = 120;
  viewport.stopRestoring();
  await act(async () =>
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>),
  );
  await render("account:bob");
  height = 300;
  scroller.scrollTop = 0;
  const previousObservers = callbacks.length;
  await render("account:alice");
  for (let i = 0; i < 35; i++) await nextAnimationFrame();
  expect(frames.size).toBe(0);
  height = 1000;
  // Notify both viewport measurement and restoration observers as a browser does.
  await act(async () => {
    for (const callback of callbacks.slice(previousObservers))
      callback([], {} as ResizeObserver);
  });
  viewport.stopRestoring();
  scroller.scrollTop = 40;
  await nextAnimationFrame();
  expect(scroller.scrollTop).toBe(40);
});

it("owns live-edge pinning for row insertion and resize until reader input", async () => {
  const callbacks: ResizeObserverCallback[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(callback: ResizeObserverCallback) {
        callbacks.push(callback);
      }
      observe() {}
      disconnect() {}
    },
  );
  await render("account:images");
  const scroller = container.firstElementChild as HTMLElement;
  let height = 1000;
  Object.defineProperties(scroller, {
    scrollHeight: { get: () => height },
    clientHeight: { value: 300 },
  });
  scroller.scrollTop = 700;
  const scrollTo = vi.fn(() => {
    scroller.scrollTop = height - scroller.clientHeight;
  });
  Object.assign(viewport.virtuosoRef, { current: { scrollTo } });
  await act(async () => viewport.atBottomStateChange(true));
  await nextAnimationFrame();
  scrollTo.mockClear();

  height = 1200;
  // Use the actual mutation observer, as an inserted message does.
  await act(async () => scroller.append(document.createElement("div")));
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalledWith({
    top: Number.MAX_SAFE_INTEGER,
    behavior: "auto",
  });
  expect(scroller.scrollTop).toBe(900);
  scrollTo.mockClear();

  height = 1400;
  await act(async () => {
    for (const callback of callbacks) callback([], {} as ResizeObserver);
  });
  await nextAnimationFrame();
  expect(scrollTo).toHaveBeenCalled();
  expect(scroller.scrollTop).toBe(1100);
  scrollTo.mockClear();

  viewport.stopRestoring();
  height = 1600;
  await act(async () => {
    for (const callback of callbacks) callback([], {} as ResizeObserver);
    scroller.append(document.createElement("div"));
  });
  await nextAnimationFrame();
  expect(scrollTo).not.toHaveBeenCalled();
  expect(scroller.scrollTop).toBe(1100);
});

it.each([
  {
    name: "keyboard Enter activation",
    prepare: ["keydown"],
    key: "Enter",
    click: true,
    disclosure: true,
  },
  {
    name: "keyboard Space activation",
    prepare: ["keydown", "keyup"],
    key: " ",
    click: true,
    disclosure: true,
  },
  {
    name: "pointer activation",
    prepare: ["pointerdown"],
    click: true,
    disclosure: true,
  },
  {
    name: "touch activation",
    prepare: ["pointerdown", "touchstart"],
    click: true,
    disclosure: true,
  },
  {
    name: "canceled touch activation or swipe",
    prepare: ["pointerdown", "touchstart"],
    click: false,
    disclosure: true,
  },
  {
    name: "canceled pointer activation",
    prepare: ["pointerdown"],
    click: false,
    disclosure: true,
  },
  {
    name: "wheel over a disclosure",
    prepare: ["wheel"],
    click: false,
    disclosure: true,
  },
  {
    name: "ArrowDown over a disclosure",
    prepare: ["keydown"],
    key: "ArrowDown",
    click: false,
    disclosure: true,
  },
  {
    name: "ordinary button click",
    prepare: ["pointerdown"],
    click: true,
    disclosure: false,
  },
])(
  "preserves scroll ownership through $name",
  async ({ prepare, key, click, disclosure }) => {
    await render("account:alice");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 665, configurable: true },
      clientHeight: { value: 532, configurable: true },
    });
    scroller.getBoundingClientRect = () => ({ top: 0, bottom: 532 }) as DOMRect;
    const row = document.createElement("div");
    row.dataset.messageId = "first";
    row.getBoundingClientRect = () =>
      ({
        top: 20 - scroller.scrollTop,
        bottom: 180 - scroller.scrollTop,
      }) as DOMRect;
    const trigger = document.createElement("button");
    if (disclosure) trigger.setAttribute("aria-expanded", "false");
    // The icon is the actual event target; the owning control is its ancestor.
    const icon = document.createElement("span");
    trigger.append(icon);
    row.append(trigger);
    scroller.append(row);
    const now = vi.spyOn(performance, "now").mockReturnValue(1000);
    try {
      // Start with a retained historical reading anchor.
      viewport.stopRestoring();
      scroller.scrollTop = 1;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      await act(async () => {
        for (const type of prepare) {
          icon.dispatchEvent(
            type.startsWith("key")
              ? new KeyboardEvent(type, { key, bubbles: true })
              : new Event(type, { bubbles: true }),
          );
        }
        if (click)
          icon.dispatchEvent(new MouseEvent("click", { bubbles: true }));
      });
      // Expansion/gesture scroll arrives before the browser's later reveal.
      scroller.scrollTop = 1;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      now.mockReturnValue(1300);
      scroller.scrollTop = 133;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      expect(scroller.scrollTop).toBe(click && disclosure ? 133 : 1);
    } finally {
      now.mockRestore();
    }
  },
);

it.each(["decode", "scroll stop"])(
  "observes a late media list and preserves its %s anchor until new input",
  async (boundary) => {
    let resized!: ResizeObserverCallback;
    const observe = vi.fn(),
      unobserve = vi.fn(),
      disconnect = vi.fn();
    vi.stubGlobal(
      "ResizeObserver",
      class {
        constructor(callback: ResizeObserverCallback) {
          resized = callback;
        }
        observe = observe;
        unobserve = unobserve;
        disconnect = disconnect;
      },
    );
    let now = 1000;
    const clock = vi.spyOn(performance, "now").mockImplementation(() => now);
    try {
      await render("account:images");
      const scroller = container.firstElementChild as HTMLElement;
      Object.defineProperties(scroller, {
        scrollHeight: { value: 1500, configurable: true },
        clientHeight: { value: 300, configurable: true },
      });
      scroller.getBoundingClientRect = () =>
        ({ top: 0, bottom: 300 }) as DOMRect;
      const list = document.createElement("div");
      list.dataset.testid = "virtuoso-item-list";
      const row = document.createElement("div");
      row.dataset.messageId = "target";
      let rowTop = 150;
      row.getBoundingClientRect = () =>
        ({
          top: rowTop - scroller.scrollTop,
          bottom: rowTop + 300 - scroller.scrollTop,
        }) as DOMRect;
      const image = document.createElement("img");
      row.append(image);
      list.append(row);
      await act(async () => scroller.append(list));
      expect(observe).toHaveBeenCalledWith(list);
      viewport.stopRestoring();
      scroller.scrollTop = 100;
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      now += 300;
      // A late measurement must not become a new reader position.
      rowTop += 20;
      await act(async () => {
        if (boundary === "decode") image.dispatchEvent(new Event("load"));
        else viewport.onScrollingChange(false);
      });
      rowTop += 80;
      await act(async () => resized([], {} as ResizeObserver));
      expect(scroller.scrollTop).toBe(200);
      viewport.stopRestoring();
      await act(async () =>
        viewport.onScroll({
          currentTarget: scroller,
        } as React.UIEvent<HTMLElement>),
      );
      rowTop += 80;
      await act(async () =>
        resized(
          [
            {
              target: list,
              contentRect: list.getBoundingClientRect(),
              borderBoxSize: [],
              contentBoxSize: [],
              devicePixelContentBoxSize: [],
            },
          ],
          {} as ResizeObserver,
        ),
      );
      expect(scroller.scrollTop).toBe(200);
      await act(async () => list.remove());
      expect(unobserve).toHaveBeenCalledWith(list);
    } finally {
      clock.mockRestore();
    }
  },
);

it("keeps fractional media measurements from accumulating at a stationary reading anchor", async () => {
  await render("account:images");
  const scroller = container.firstElementChild as HTMLElement;
  let scrollTop = 100;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1500 },
    clientHeight: { value: 300 },
    // WebKit can truncate a fractional scroll request to a whole CSS pixel.
    scrollTop: {
      get: () => scrollTop,
      set: (top: number) => (scrollTop = Math.trunc(top)),
    },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
  const row = document.createElement("div");
  row.dataset.messageId = "reader";
  let rowTop = 69;
  row.getBoundingClientRect = () =>
    ({ top: rowTop - scrollTop, bottom: rowTop + 80 - scrollTop }) as DOMRect;
  const image = document.createElement("img");
  row.append(image);
  scroller.append(row);
  await act(async () => {
    viewport.stopRestoring();
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
    viewport.onScrollingChange(false);
  });
  const original = row.getBoundingClientRect().top;
  // A decoded predecessor grows just under 80px. Other loads and scroll
  // stops interleave with half-pixel changes as virtual rows are replaced.
  rowTop += 79 + 63 / 64;
  await act(async () => image.dispatchEvent(new Event("load")));
  expect(scrollTop).toBe(180);
  for (let step = 0; step < 4; step++) {
    rowTop += 0.5;
    await act(async () => {
      if (step % 2) viewport.onScrollingChange(false);
      else image.dispatchEvent(new Event("load"));
    });
    expect(
      Math.abs(row.getBoundingClientRect().top - original),
    ).toBeLessThanOrEqual(1);
  }
  expect(scrollTop).toBe(182);

  // A new gesture can move the same first visible message.
  await act(async () => {
    viewport.stopRestoring();
    scroller.scrollTop -= 20;
    viewport.onScroll({
      currentTarget: scroller,
    } as React.UIEvent<HTMLElement>);
    viewport.onScrollingChange(false);
    image.dispatchEvent(new Event("load"));
  });
  expect(scrollTop).toBe(162);
});

it("anchors decode to a newly mounted earlier visible row after scrolling stops", async () => {
  const clock = vi.spyOn(performance, "now").mockReturnValue(1000);
  try {
    await render("account:images");
    const scroller = container.firstElementChild as HTMLElement;
    Object.defineProperties(scroller, {
      scrollHeight: { value: 1500, configurable: true },
      clientHeight: { value: 300, configurable: true },
    });
    scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300 }) as DOMRect;
    let laterTop = 150;
    const later = document.createElement("div");
    later.dataset.messageId = "later";
    later.getBoundingClientRect = () =>
      ({
        top: laterTop - scroller.scrollTop,
        bottom: laterTop + 300 - scroller.scrollTop,
      }) as DOMRect;
    scroller.append(later);
    viewport.stopRestoring();
    scroller.scrollTop = 100;
    await act(async () =>
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>),
    );
    await act(async () => viewport.onScrollingChange(false));
    // Virtualization fills in the partially visible predecessor after its stop notification.
    const earlier = document.createElement("div");
    earlier.dataset.messageId = "earlier";
    earlier.getBoundingClientRect = () =>
      ({
        top: -scroller.scrollTop,
        bottom: laterTop - scroller.scrollTop,
      }) as DOMRect;
    const image = document.createElement("img");
    earlier.append(image);
    scroller.prepend(earlier);
    await act(async () => image.dispatchEvent(new Event("load")));
    // Decoding the predecessor grows it without moving its own top edge.
    laterTop += 80;
    await act(async () =>
      viewport.onScroll({
        currentTarget: scroller,
      } as React.UIEvent<HTMLElement>),
    );
    expect(scroller.scrollTop).toBe(100);
    expect(earlier.getBoundingClientRect().top).toBe(-100);
  } finally {
    clock.mockRestore();
  }
});

it("does not manufacture a reader anchor when scrolling or media loads at the live edge", async () => {
  await render("account:images");
  const scroller = container.firstElementChild as HTMLElement;
  Object.defineProperties(scroller, {
    scrollHeight: { value: 1000, configurable: true },
    clientHeight: { value: 300, configurable: true },
  });
  scroller.scrollTop = 700;
  await act(async () => viewport.onScrollingChange(true));
  expect(viewport.isScrolling).toBe(true);
  await act(async () => viewport.onScrollingChange(false));
  expect(viewport.isScrolling).toBe(false);
  await act(async () =>
    viewport.onLoadCapture({
      target: document.createElement("img"),
    } as unknown as React.SyntheticEvent),
  );
  await act(async () =>
    viewport.onLoadCapture({
      target: document.createElement("video"),
    } as unknown as React.SyntheticEvent),
  );
  expect(scroller.scrollTop).toBe(700);
  viewport.stopRestoring();
  await act(async () =>
    viewport.onLoadCapture({
      target: document.createElement("img"),
    } as unknown as React.SyntheticEvent),
  );
  expect(scroller.scrollTop).toBe(700);
});

it.each([false, true])(
  "defers image geometry through its quiet deadline and clears it on unmount (reading=%s)",
  async (reading) => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    try {
      await render("account:images");
      const scroller = container.firstElementChild as HTMLElement;
      let rowTop = 150;
      if (reading) {
        Object.defineProperties(scroller, {
          scrollHeight: { value: 1500, configurable: true },
          clientHeight: { value: 300, configurable: true },
        });
        scroller.getBoundingClientRect = () =>
          ({ top: 0, bottom: 300 }) as DOMRect;
        const row = document.createElement("div");
        row.dataset.messageId = "target";
        row.getBoundingClientRect = () =>
          ({
            top: rowTop - scroller.scrollTop,
            bottom: rowTop + 300 - scroller.scrollTop,
          }) as DOMRect;
        scroller.append(row);
      }
      await act(async () => viewport.stopRestoring());
      if (reading)
        await act(async () => {
          scroller.scrollTop = 100;
          viewport.onScroll({
            currentTarget: scroller,
          } as React.UIEvent<HTMLElement>);
        });
      expect(viewport.isScrolling).toBe(true);
      await act(async () => viewport.onScrollingChange(false));
      expect(viewport.isScrolling).toBe(true);
      await act(async () => vi.advanceTimersByTime(200));
      await act(async () => viewport.stopRestoring());
      if (reading)
        await act(async () => {
          scroller.scrollTop = 80;
          viewport.onScroll({
            currentTarget: scroller,
          } as React.UIEvent<HTMLElement>);
        });
      await act(async () => vi.advanceTimersByTime(200));
      rowTop += 80;
      expect(viewport.isScrolling).toBe(true);
      await act(async () => vi.advanceTimersByTime(50));
      expect(viewport.isScrolling).toBe(false);
      if (reading) expect(scroller.scrollTop).toBe(160);
      expect(vi.getTimerCount()).toBe(0);
      await act(async () => viewport.stopRestoring());
      await render("account:other");
      expect(viewport.isScrolling).toBe(false);
      expect(vi.getTimerCount()).toBe(0);
      await act(async () => viewport.stopRestoring());
      await act(async () => root.render(null));
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  },
);

it("evicts old image frames and preserves a replacement when an older URL expires", () => {
  const remember = (id: number, url = "blob:" + id) =>
    rememberDecodedImage({
      fileConv: "cache-" + id,
      url,
      dimensions: [30, 40],
      current: () => true,
    });
  for (let i = 0; i <= 64; i++) remember(i);
  expect(decodedImageFor("cache-0")).toBeUndefined();
  expect(decodedImageFor("cache-1")?.dimensions).toEqual([30, 40]);
  remember(1, "blob:new");
  forgetDecodedImage("cache-1", "blob:1");
  expect(decodedImageFor("cache-1")?.url).toBe("blob:new");
  forgetDecodedImage("cache-1", "blob:new");
  expect(decodedImageFor("cache-1")).toBeUndefined();
  for (let i = 2; i <= 64; i++) forgetDecodedImage("cache-" + i, "blob:" + i);
});
