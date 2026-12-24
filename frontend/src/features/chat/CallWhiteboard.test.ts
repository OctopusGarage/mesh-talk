// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CallWhiteboard } from "./CallWhiteboard";
import { CallWhiteboardEntry } from "./CallWhiteboardEntry";
import {
  useCallWhiteboard,
  WHITEBOARD_MAX_POINTS,
} from "@/store/callWhiteboard";
import {
  renderWhiteboardSnapshot,
  saveWhiteboardSnapshot,
  sendWhiteboardSnapshot,
} from "./attachments/whiteboardSnapshot";

const ownership = vi.hoisted(() => ({ current: true }));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: { peers: [] }) => unknown) => select({ peers: [] }),
  captureChatOwnership: () => ({ current: () => ownership.current }),
}));
vi.mock("./attachments/whiteboardSnapshot", () => ({
  renderWhiteboardSnapshot: vi.fn(),
  saveWhiteboardSnapshot: vi.fn(),
  sendWhiteboardSnapshot: vi.fn(),
}));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, opts?: { path?: string }) =>
      opts?.path ? `${key} ${opts.path}` : key,
  }),
}));

let host: HTMLDivElement;
let root: Root;
const commit = vi.fn(() => true);
const preview = vi.fn();
const png = new Blob(["snapshot"], { type: "image/png" });
const revoke = vi.fn();
const bounds = { left: 40, top: 20, width: 800, height: 450 } as DOMRect;
function surface() {
  const canvas = host.querySelector(
    '[data-testid="whiteboard-canvas"]',
  )!.parentElement!;
  canvas.getBoundingClientRect = () => bounds;
  canvas.setPointerCapture = vi.fn();
  return canvas;
}
function pointer(canvas: Element, type: string, x: number, y: number, id = 1) {
  const event = new MouseEvent(type, { bubbles: true, clientX: x, clientY: y });
  Object.defineProperty(event, "pointerId", { value: id });
  canvas.dispatchEvent(event);
}
async function click(key: string) {
  const button = Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === key || b.getAttribute("aria-label") === key,
  );
  expect(button).toBeTruthy();
  await act(async () => button!.click());
}
beforeEach(async () => {
  vi.clearAllMocks();
  ownership.current = true;
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = () => "blob:snapshot";
      static revokeObjectURL = revoke;
    },
  );
  useCallWhiteboard.setState({
    ...useCallWhiteboard.getInitialState(),
    phase: "active",
    boardId: "board1",
    peerAccountId: "peer-account",
    commit,
    preview,
  });
  vi.mocked(renderWhiteboardSnapshot).mockResolvedValue(png);
  vi.mocked(saveWhiteboardSnapshot).mockResolvedValue(
    "/Downloads/whiteboard.png",
  );
  vi.mocked(sendWhiteboardSnapshot).mockResolvedValue(true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () =>
    root.render(createElement(CallWhiteboard, { onCollapse: () => {} })),
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true);
  host.remove();
  vi.unstubAllGlobals();
});

it("retries the same failed stroke without replacing it on the next pointer press", async () => {
  const canvas = surface();
  commit.mockReturnValueOnce(false);
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 50);
    pointer(canvas, "pointerup", 200, 100);
  });
  await act(async () => {
    pointer(canvas, "pointerdown", 80, 80);
    pointer(canvas, "pointerup", 100, 120);
  });
  expect(commit).toHaveBeenCalledOnce();
  for (const key of ["whiteboard.end", "whiteboard.collapse"]) {
    expect(
      Array.from(host.querySelectorAll("button")).find(
        (button) => button.textContent === key,
      )?.disabled,
    ).toBe(true);
  }
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="retry-mark"]')!
      .click(),
  );
  expect(commit).toHaveBeenCalledTimes(2);
  expect(commit.mock.calls[0]).toEqual(commit.mock.calls[1]);
  expect(host.querySelector('[data-testid="retry-mark"]')).toBeNull();
});

it("keeps a failed stroke separate from the export after remote finalization", async () => {
  const canvas = surface();
  commit.mockReturnValueOnce(false);
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 50);
    pointer(canvas, "pointerup", 120, 110);
  });
  await act(async () => useCallWhiteboard.setState({ phase: "ending" }));
  await act(async () => useCallWhiteboard.setState({ phase: "ended" }));
  expect(host.textContent).toContain("whiteboard.localStroke");
  expect(
    host.querySelector('[data-testid="local-only-stroke"]'),
  ).not.toBeNull();
  expect(
    host.querySelector(
      '[data-testid="whiteboard-canvas"] [data-testid="local-only-stroke"]',
    ),
  ).toBeNull();
  expect(commit).toHaveBeenCalledOnce();
});

it("keeps long strokes bounded with their release point in board coordinates", async () => {
  const canvas = surface();
  await act(async () => {
    pointer(canvas, "pointerdown", 40, 20);
    for (let x = 41; x < 800; x++) pointer(canvas, "pointermove", x, 250);
    pointer(canvas, "pointerup", 840, 470);
  });
  expect(commit).toHaveBeenCalledTimes(1);
  const drawing = vi.mocked(useCallWhiteboard.getState().commit).mock
    .calls[0][0];
  expect(drawing.points.length).toBeLessThanOrEqual(WHITEBOARD_MAX_POINTS);
  expect(drawing.points[0]).toEqual({ x: 0, y: 0 });
  expect(drawing.points[drawing.points.length - 1]).toEqual({
    x: 1600,
    y: 900,
  });
  expect(preview).toHaveBeenLastCalledWith(null);
});

it("cancels the captured pointer and ignores a second pointer", async () => {
  const canvas = surface();
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 50);
    pointer(canvas, "pointerup", 70, 70, 2);
    pointer(canvas, "pointercancel", 70, 70);
    pointer(canvas, "pointerup", 80, 80);
  });
  expect(commit).not.toHaveBeenCalled();
  expect(preview).toHaveBeenLastCalledWith(null);
});

it("cancels an unfinished keyboard stroke and commits a positioned arrow", async () => {
  const canvas = surface();
  const key = async (key: string, init: KeyboardEventInit = {}) => {
    await act(async () => {
      canvas.dispatchEvent(
        new KeyboardEvent("keydown", {
          key,
          bubbles: true,
          cancelable: true,
          ...init,
        }),
      );
    });
  };
  await act(async () => canvas.focus());
  await key("Escape");
  await key("Enter", { ctrlKey: true });
  await key("Enter", { repeat: true });
  expect(preview).not.toHaveBeenCalled();
  await key("Enter");
  await key("ArrowDown");
  await key("Escape");
  expect(commit).not.toHaveBeenCalled();
  expect(preview).toHaveBeenLastCalledWith(null);
  await key("Enter");
  await act(async () => canvas.blur());
  expect(preview).toHaveBeenLastCalledWith(null);
  expect(commit).not.toHaveBeenCalled();
  await click("whiteboard.arrow");
  await key(" ");
  await key("ArrowRight", { shiftKey: true });
  await key("Enter");
  expect(commit).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({
      kind: "arrow",
      points: [
        { x: 800, y: 466 },
        { x: 864, y: 466 },
      ],
    }),
  );
});

it("places arrows and text using the selected tool", async () => {
  await click("whiteboard.arrow");
  const canvas = surface();
  await act(async () => {
    pointer(canvas, "pointerdown", 60, 70);
    pointer(canvas, "pointerup", 80, 90);
  });
  expect(commit).toHaveBeenCalledWith(
    expect.objectContaining({
      kind: "arrow",
      points: [
        { x: 40, y: 100 },
        { x: 80, y: 140 },
      ],
    }),
  );
  await click("whiteboard.text");
  const input = host.querySelector<HTMLInputElement>(
    'input[aria-label="whiteboard.textInput"]',
  )!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "Design");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => {
    input.focus();
    input.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        isComposing: true,
        bubbles: true,
      }),
    );
  });
  expect(document.activeElement).toBe(input);
  await act(async () =>
    input.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    ),
  );
  expect(document.activeElement).toBe(canvas);
  await act(async () =>
    canvas.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    ),
  );
  expect(commit).toHaveBeenLastCalledWith(
    expect.objectContaining({
      kind: "text",
      text: "Design",
      points: [{ x: 800, y: 450 }],
    }),
  );
  expect(input.value).toBe("");
});

it("retires an active preview on finalization and requires a fresh export after edits", async () => {
  await click("whiteboard.export");
  await act(async () => useCallWhiteboard.setState({ phase: "ended" }));
  expect(host.querySelector("img")).toBeNull();
  expect(revoke).toHaveBeenCalledWith("blob:snapshot");
  await click("whiteboard.export");
  await click("whiteboard.save");
  await click("whiteboard.back");
  expect(host.textContent).toContain("whiteboard.close");
  await act(async () =>
    useCallWhiteboard.setState({
      objects: [...useCallWhiteboard.getState().objects],
    }),
  );
  expect(host.textContent).toContain("whiteboard.discard");
});
it("retains unplaced text and the selected tool across export preview", async () => {
  await click("whiteboard.text");
  const input = host.querySelector<HTMLInputElement>(
    'input[aria-label="whiteboard.textInput"]',
  )!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "Draft");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await click("whiteboard.export");
  await click("whiteboard.back");
  expect(
    host.querySelector<HTMLInputElement>(
      'input[aria-label="whiteboard.textInput"]',
    )?.value,
  ).toBe("Draft");
  expect(commit).not.toHaveBeenCalled();
});

it("previews committed artwork, saves locally, and sends once on explicit confirmation", async () => {
  await act(async () => useCallWhiteboard.setState({ phase: "ended" }));
  await click("whiteboard.export");
  expect(host.querySelector("img")?.src).toBe("blob:snapshot");
  expect(sendWhiteboardSnapshot).not.toHaveBeenCalled();
  await click("whiteboard.save");
  expect(host.textContent).toContain("/Downloads/whiteboard.png");
  await click("whiteboard.send");
  await click("whiteboard.send");
  expect(sendWhiteboardSnapshot).toHaveBeenCalledExactlyOnceWith(
    png,
    "peer-account",
    expect.any(Function),
  );
  await click("whiteboard.back");
  expect(revoke).toHaveBeenCalledWith("blob:snapshot");
});

it.each(["save", "send"] as const)(
  "keeps the preview available when %s fails",
  async (action) => {
    await click("whiteboard.export");
    const operation =
      action === "save" ? saveWhiteboardSnapshot : sendWhiteboardSnapshot;
    vi.mocked(operation).mockRejectedValueOnce(new Error("refused"));
    await click(`whiteboard.${action}`);
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      `whiteboard.${action}Error`,
    );
    expect(host.querySelector("img")?.src).toBe("blob:snapshot");
    await click(`whiteboard.${action}`);
    expect(operation).toHaveBeenCalledTimes(2);
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);

it("suppresses a late preview after the board is replaced", async () => {
  let finish!: (value: Blob) => void;
  vi.mocked(renderWhiteboardSnapshot).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await click("whiteboard.export");
  await act(async () => {
    useCallWhiteboard.setState({ boardId: "replacement" });
    finish(png);
  });
  expect(host.querySelector("img")).toBeNull();
  expect(sendWhiteboardSnapshot).not.toHaveBeenCalled();
});

it("blocks a stale account and allows retry after an export failure", async () => {
  vi.mocked(renderWhiteboardSnapshot).mockRejectedValueOnce(
    new Error("decode"),
  );
  await click("whiteboard.export");
  expect(host.querySelector('[role="alert"]')?.textContent).toBe(
    "whiteboard.previewError",
  );
  await click("whiteboard.export");
  ownership.current = false;
  await click("whiteboard.send");
  expect(sendWhiteboardSnapshot).not.toHaveBeenCalled();
});

it("locates attributed marks on a disconnected retained sketch without editing it", async () => {
  await act(async () =>
    useCallWhiteboard.setState({
      phase: "ended",
      connectionLost: true,
      objects: [
        {
          id: "callee-1",
          order: 1,
          author: "callee",
          kind: "text",
          color: "#112233",
          width: 5,
          points: [{ x: 24, y: 32 }],
          text: "Retained",
        },
      ],
    }),
  );
  expect(host.textContent).toContain("whiteboard.lost");
  expect(host.querySelector('[data-testid="whiteboard-undo"]')).toBeNull();
  await click("whiteboard.marks (1)");
  const mark = host.querySelector<HTMLButtonElement>("ol button")!;
  expect(mark.textContent).toContain("Retained");
  const text = host.querySelector('[data-mark-id="callee-1"] text')!;
  Object.defineProperty(text, "getBBox", {
    value: () => ({ x: 24, y: 32, width: 110, height: 36 }),
  });
  await act(async () => mark.click());
  expect(mark.getAttribute("aria-pressed")).toBe("true");
  const outline = host.querySelector("svg[aria-hidden] rect")!;
  expect(outline.getAttribute("x")).toBe("18");
  expect(outline.getAttribute("width")).toBe("122");
  expect(
    host.querySelector('[data-testid="whiteboard-canvas"] [stroke-dasharray]'),
  ).toBeNull();
  await act(async () => mark.click());
  expect(mark.getAttribute("aria-pressed")).toBe("false");
  expect(host.querySelector("rect[stroke-dasharray]")).toBeNull();
});

it("holds a read-only finalizing board until the last operations arrive", async () => {
  await act(async () => useCallWhiteboard.setState({ phase: "ending" }));
  expect(host.textContent).toContain("whiteboard.ending");
  expect(host.querySelector("button")).toBeNull();
});

it("exposes the available invitation actions in each phase", async () => {
  const invite = vi.fn();
  const accept = vi.fn();
  const decline = vi.fn();
  const reopen = vi.fn();
  await act(async () => {
    useCallWhiteboard.setState({ invite, accept, decline, phase: "ready" });
    root.render(createElement(CallWhiteboardEntry, { name: "Bob", reopen }));
  });
  await click("whiteboard.invite");
  expect(invite).toHaveBeenCalledOnce();
  await act(async () => useCallWhiteboard.setState({ phase: "inviting" }));
  expect(host.querySelector('[role="status"]')?.textContent).toBe(
    "whiteboard.waiting",
  );
  await click("whiteboard.cancel");
  await act(async () => useCallWhiteboard.setState({ phase: "invited" }));
  await click("whiteboard.decline");
  await click("whiteboard.accept");
  expect(decline).toHaveBeenCalledTimes(2);
  expect(accept).toHaveBeenCalledOnce();
  await act(async () => useCallWhiteboard.setState({ phase: "active" }));
  await click("whiteboard.reopen");
  expect(reopen).toHaveBeenCalledOnce();
  await act(async () => useCallWhiteboard.setState({ phase: "unavailable" }));
  expect(host.textContent).toBe("");
});

it("keeps an ended snapshot available after a canceled save or unsuccessful send", async () => {
  await act(async () => useCallWhiteboard.setState({ phase: "ended" }));
  vi.mocked(saveWhiteboardSnapshot).mockResolvedValueOnce(null);
  vi.mocked(sendWhiteboardSnapshot).mockResolvedValueOnce(false);
  await click("whiteboard.export");
  await click("whiteboard.save");
  await click("whiteboard.send");
  expect(host.querySelector('[role="status"]')).toBeNull();
  expect(host.textContent).toContain("whiteboard.discard");
  await click("whiteboard.send");
  expect(host.textContent).toContain("whiteboard.sent");
});

it("discards pending export errors when the board closes", async () => {
  let fail!: (reason: Error) => void;
  vi.mocked(renderWhiteboardSnapshot).mockImplementationOnce(
    () =>
      new Promise((_resolve, reject) => {
        fail = reject;
      }),
  );
  await click("whiteboard.export");
  await act(async () => root.render(null));
  await act(async () => fail(new Error("closed")));
  expect(host.textContent).toBe("");
  expect(revoke).not.toHaveBeenCalled();
});

it("renders committed and remote marks separately and only undoes local marks", async () => {
  const start = { x: 10, y: 10 };
  const end = { x: 70, y: 50 };
  const ink = {
    kind: "pen" as const,
    width: 6,
    color: "#123abc",
    points: [start],
  };
  const undo = vi.fn();
  await act(async () => {
    useCallWhiteboard.setState({
      objects: [{ ...ink, author: "callee", id: "dot", order: 1 }],
      remotePreview: { ...ink, kind: "arrow", points: [start, end] },
      undo,
    });
  });
  const canvas = surface();
  expect(canvas.querySelector("circle")?.getAttribute("r")).toBe("3");
  expect(
    canvas.querySelector("svg[aria-hidden] path")?.getAttribute("d"),
  ).toContain("M 10 10 L 70 50");
  await click("whiteboard.marks (1)");
  await act(async () =>
    host.querySelector<HTMLButtonElement>("ol button")!.click(),
  );
  expect(host.querySelector("svg[aria-hidden] g circle")).toBeTruthy();
  await click("whiteboard.undo");
  expect(undo).not.toHaveBeenCalled();
  await act(async () =>
    useCallWhiteboard.setState({
      objects: [
        {
          ...ink,
          author: "caller",
          id: "line",
          order: 2,
          points: [start, end],
        },
      ],
    }),
  );
  expect(canvas.querySelector("polyline")?.getAttribute("points")).toBe(
    "10,10 70,50",
  );
  await click("whiteboard.undo");
  expect(undo).toHaveBeenCalledOnce();
});

it("cancels a pointer stroke on Escape before release", async () => {
  const canvas = surface();
  await act(async () => pointer(canvas, "pointerdown", 40, 20));
  await act(async () =>
    canvas.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  await act(async () => pointer(canvas, "pointerup", 80, 40));
  expect(commit).not.toHaveBeenCalled();
  expect(preview).toHaveBeenLastCalledWith(null);
});
it("coalesces preview moves and clears the captured draft when the canvas unmounts", async () => {
  let frame!: FrameRequestCallback;
  const schedule = vi.fn((callback: FrameRequestCallback) => {
    frame = callback;
    return 7;
  });
  const cancel = vi.fn();
  vi.stubGlobal("requestAnimationFrame", schedule);
  vi.stubGlobal("cancelAnimationFrame", cancel);
  const canvas = surface();
  await act(async () => {
    pointer(canvas, "pointerdown", 40, 20);
    pointer(canvas, "pointerdown", 48, 24, 2);
    pointer(canvas, "pointermove", 48, 24, 2);
    pointer(canvas, "pointermove", 40, 20);
    pointer(canvas, "pointermove", 41, 22);
    frame(16);
  });
  expect(schedule).toHaveBeenCalledOnce();
  expect(preview).toHaveBeenLastCalledWith(
    expect.objectContaining({
      points: [
        { x: 0, y: 0 },
        { x: 2, y: 4 },
      ],
    }),
  );
  await act(async () => {
    pointer(canvas, "pointermove", 45, 24);
    root.render(null);
  });
  expect(cancel).toHaveBeenCalledWith(7);
  expect(preview).toHaveBeenLastCalledWith(null);
  expect(commit).not.toHaveBeenCalled();
});

it("rejects unsized surfaces and leaves a failed text label available for retry", async () => {
  const canvas = surface();
  canvas.getBoundingClientRect = () => ({ ...bounds, width: 0 });
  await act(async () => pointer(canvas, "pointerdown", 40, 20));
  expect(preview).not.toHaveBeenCalled();
  canvas.getBoundingClientRect = () => bounds;
  await act(async () => pointer(canvas, "pointerdown", 45, 24));
  canvas.getBoundingClientRect = () => ({ ...bounds, height: 0 });
  await act(async () => {
    pointer(canvas, "pointermove", 99, 99);
    pointer(canvas, "lostpointercapture", 99, 99);
  });
  expect(commit).not.toHaveBeenCalled();
  canvas.getBoundingClientRect = () => bounds;
  await click("whiteboard.text");
  await act(async () => pointer(canvas, "pointerdown", 50, 22));
  expect(commit).not.toHaveBeenCalled();
  const input = host.querySelector<HTMLInputElement>(
    'input[aria-label="whiteboard.textInput"]',
  )!;
  const color = host.querySelector<HTMLInputElement>("input[type=color]")!;
  await act(async () => {
    for (const [element, value] of [
      [input, " retry "],
      [color, "#ffaa44"],
    ] as const) {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(element, value);
      element.dispatchEvent(new Event("input", { bubbles: true }));
    }
  });
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 22);
    pointer(canvas, "pointercancel", 50, 22);
  });
  expect(commit).not.toHaveBeenCalled();
  expect(input.value).toBe(" retry ");
  commit.mockReturnValueOnce(false);
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 22);
    pointer(canvas, "pointerup", 50, 22);
  });
  expect(input.value).toBe(" retry ");
  expect(host.querySelector('[role="alert"]')?.textContent).toBe(
    "whiteboard.commitError",
  );
  await act(async () => {
    pointer(canvas, "pointerdown", 50, 22);
    pointer(canvas, "pointerup", 50, 22);
  });
  expect(commit).toHaveBeenLastCalledWith(
    expect.objectContaining({ text: "retry", color: "#ffaa44" }),
  );
  expect(input.value).toBe("");
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it.each([
  {
    name: "wide hidden",
    measured: new DOMRect(),
    width: "1584",
    x: "8",
    y: "852",
  },
  {
    name: "visible",
    measured: new DOMRect(1600, 900, 110, 36),
    width: null,
    x: "1482",
    y: "856",
  },
])(
  "fits a $name retained label inside the exported picture",
  async ({ measured, width, x, y }) => {
    const measure = vi
      .spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({
        measureText: () => ({ width: 2200 }),
      } as unknown as CanvasRenderingContext2D);
    Object.defineProperty(SVGElement.prototype, "getBBox", {
      configurable: true,
      value: () => measured,
    });
    try {
      await act(async () =>
        useCallWhiteboard.setState({
          objects: [
            {
              id: "edge",
              order: 1,
              author: "callee",
              kind: "text",
              color: "#112233",
              width: 5,
              points: [{ x: 1600, y: 900 }],
              text: "A".repeat(128),
            },
          ],
        }),
      );
      const label = host.querySelector('[data-mark-id="edge"] text')!;
      expect(label.getAttribute("textLength")).toBe(width);
      expect(label.getAttribute("x")).toBe(x);
      expect(label.getAttribute("y")).toBe(y);
    } finally {
      Reflect.deleteProperty(SVGElement.prototype, "getBBox");
      measure.mockRestore();
    }
  },
);
