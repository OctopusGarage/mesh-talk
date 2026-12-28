// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement as h, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { startConcealment } from "@/store/messageConcealment";
import { ForwardDialog, ReactionSummaryDialog } from "./chatViews";
import { MessageBubble } from "./MessageBubble";
const { invoke, copy } = vi.hoisted(() => ({ invoke: vi.fn(), copy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/sensitiveClipboard", () => ({ copySensitiveText: copy }));
vi.mock("./DeliveryFooter", () => ({ DeliveryFooter: () => null }));
vi.mock("@/components/ui/context-menu", () => ({
  ContextMenu: ({
    children,
    onOpenChange,
  }: {
    children: ReactNode;
    onOpenChange: (open: boolean) => void;
  }) => h("div", { onContextMenu: () => onOpenChange(true) }, children),
  ContextMenuTrigger: ({ children }: { children: ReactNode }) => children,
  ContextMenuContent: ({
    children,
    onCloseAutoFocus,
  }: {
    children: ReactNode;
    onCloseAutoFocus?: (event: Event) => void;
  }) =>
    h(
      "menu",
      {
        onClick: () =>
          onCloseAutoFocus?.(new Event("closeAutoFocus", { cancelable: true })),
      },
      children,
    ),
  ContextMenuSeparator: () => h("hr"),
  ContextMenuItem: ({
    children,
    onSelect,
    disabled,
    "data-testid": id,
  }: {
    children: ReactNode;
    onSelect: () => void;
    disabled?: boolean;
    "data-testid"?: string;
  }) =>
    h("button", { onClick: onSelect, disabled, "data-testid": id }, children),
}));

function menuProps() {
  const m = {
    id: "message",
    who: "owner",
    text: "Private test text",
    wallClock: Date.now(),
    fromMe: true,
    replyTo: null,
  };
  return {
    m,
    parent: null,
    showAuthor: false,
    isChannel: false,
    reactions: [],
    selfReactionId: "owner",
    myName: "Owner",
    onReply: vi.fn(),
    onReact: vi.fn(),
    onRetry: vi.fn(),
    onDelete: vi.fn(),
    onRecall: vi.fn(),
    onReEdit: vi.fn(),
    onMoreReactions: vi.fn(),
    onForward: vi.fn(),
    onSelectMessages: vi.fn(),
    onLanReview: vi.fn(),
    onCollect: vi.fn(),
  };
}

it("anchors reactions to the visible slice and retires only the current picker when scrolled away", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const observations: {
    point: HTMLElement;
    notify: (visible: boolean) => void;
    disconnect: ReturnType<typeof vi.fn>;
  }[] = [];
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private callback: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      disconnect = vi.fn();
      observe(point: HTMLElement) {
        observations.push({
          point,
          notify: (isIntersecting) => this.callback([{ isIntersecting }]),
          disconnect: this.disconnect,
        });
      }
    },
  );
  const log = document.createElement("div");
  log.setAttribute("role", "log");
  document.body.append(log);
  const root = createRoot(log);
  const props = menuProps();
  const picker = () =>
    document.querySelector('[data-testid="reaction-picker"]');
  const open = async () => {
    await act(async () => {
      log
        .querySelector<HTMLButtonElement>('[data-testid="msg-react"]')!
        .click();
      await vi.advanceTimersByTimeAsync(1);
    });
  };
  try {
    await act(async () => root.render(h(MessageBubble, props)));
    const actions = log.querySelector(
      '[data-testid="message-reply"]',
    )!.parentElement!;
    vi.spyOn(log, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 100, 600, 300),
    );
    const bounds = vi.spyOn(actions, "getBoundingClientRect");
    bounds.mockReturnValue(new DOMRect(0, 410, 32, 40));
    await open();
    expect(picker()).toBeNull();
    expect(observations).toHaveLength(0);

    bounds.mockReturnValue(new DOMRect(0, -500, 32, 1000));
    await open();
    const first = observations[0];
    expect(first.point.style.top).toBe("750px");
    await act(async () => first.notify(true));
    expect(picker()).not.toBeNull();
    await act(async () => first.notify(false));
    expect(picker()).toBeNull();
    expect(first.disconnect).toHaveBeenCalledOnce();

    bounds.mockReturnValue(new DOMRect(0, 360, 32, 100));
    await open();
    const second = observations[1];
    expect(second.point.style.top).toBe("20px");
    await act(async () => first.notify(false));
    expect(picker()).not.toBeNull();
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="reaction-option-🔥"]')!
        .click(),
    );
    expect(props.onReact).toHaveBeenCalledWith(props.m.id, "🔥");
    expect(second.disconnect).toHaveBeenCalledOnce();
    expect(picker()).toBeNull();
  } finally {
    await act(async () => root.unmount());
    log.remove();
    vi.restoreAllMocks();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("dispatches the ordered menu actions and conceals the original until a temporary reveal", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  useAuth.setState({
    user: { id: "owner" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
  });
  useChat.setState({
    active: { kind: "account", id: "peer" } as NonNullable<
      ReturnType<typeof useChat.getState>["active"]
    >,
  });
  invoke.mockResolvedValue([]);
  const stop = startConcealment("owner", vi.fn());
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  const props = menuProps();
  const { m } = props;
  const byText = (text: string) =>
    Array.from(el.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(text),
    )!;
  const click = async (button: HTMLElement) =>
    act(async () => {
      button.click();
    });
  try {
    await act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          m: { ...m, text: "expired secret", expiresAtMs: Date.now() - 1 },
        }),
      ),
    );
    expect(el.textContent).not.toContain("expired secret");
    expect(el.querySelector('[role="status"]')).not.toBeNull();
    expect(el.querySelector("button")).toBeNull();
    for (const isChannel of [false, true]) {
      const failed = {
        ...m,
        id: null,
        clientId: "local-upload",
        failed: true,
        metadataPending: true,
        failReason: "file-too-large" as const,
        file: {
          name: "install.iso",
          size: 0,
          mime: "application/octet-stream",
          fileConv: "",
          media: false,
        },
      };
      await act(async () =>
        root.render(h(MessageBubble, { ...props, m: failed, isChannel })),
      );
      const remove = el.querySelector<HTMLButtonElement>(
        '[data-testid="msg-delete"]',
      )!;
      expect(remove.disabled).toBe(false);
      expect(el.textContent).toContain("File exceeds the transfer size limit");
      expect(el.querySelector('button[aria-label="Retry"]')).toBeNull();
      await click(remove);
      expect(props.onDelete).toHaveBeenLastCalledWith(failed);
      await act(async () =>
        root.render(
          h(MessageBubble, {
            ...props,
            m: { ...failed, failReason: "unknown" },
            isChannel,
          }),
        ),
      );
      await click(el.querySelector('button[aria-label="Retry"]')!);
      expect(props.onRetry).toHaveBeenLastCalledWith(failed.clientId);
      await act(async () =>
        root.render(
          h(MessageBubble, {
            ...props,
            m: { ...failed, failed: false, pending: true },
            isChannel,
          }),
        ),
      );
      expect(
        el.querySelector<HTMLButtonElement>('[data-testid="msg-delete"]')!
          .disabled,
      ).toBe(true);
    }
    await act(async () => root.render(h(MessageBubble, props)));
    const forward = vi
      .spyOn(ForwardDialog, "warm")
      .mockResolvedValue(undefined);
    const summary = vi
      .spyOn(ReactionSummaryDialog, "warm")
      .mockResolvedValue(undefined);
    try {
      const showMenu = () =>
        act(async () => {
          el.querySelector("menu")!.dispatchEvent(
            new MouseEvent("contextmenu", { bubbles: true }),
          );
        });
      await showMenu();
      expect(forward).toHaveBeenCalledOnce();
      expect(summary).not.toHaveBeenCalled();
      await act(async () =>
        root.render(
          h(MessageBubble, {
            ...props,
            reactions: [{ target: "m", emoji: "👍", count: 1, from_me: false }],
          }),
        ),
      );
      await showMenu();
      expect(summary).toHaveBeenCalledOnce();
      await act(async () => root.render(h(MessageBubble, props)));
    } finally {
      forward.mockRestore();
      summary.mockRestore();
    }
    const menu = el.querySelector("menu")!;
    expect(
      Array.from(menu.querySelectorAll("button"))
        .slice(0, 3)
        .map((b) => b.dataset.testid),
    ).toEqual(["msg-copy", "msg-reply", "msg-forward"]);
    for (const [id, fn] of [
      ["reply", props.onReply],
      ["forward", props.onForward],
      ["select-messages", props.onSelectMessages],
      ["lan-review", props.onLanReview],
      ["collect", props.onCollect],
      ["delete", props.onDelete],
      ["recall", props.onRecall],
    ] as const) {
      await click(menu.querySelector(`[data-testid="msg-${id}"]`)!);
      expect(fn).toHaveBeenCalledWith(m);
    }
    await click(menu.querySelector('[data-testid="msg-react"]')!);
    await act(async () => vi.advanceTimersByTime(1));
    expect(
      document.querySelector('[data-testid="reaction-picker"]'),
    ).not.toBeNull();
    await click(menu.querySelector('[data-testid="msg-copy"]')!);
    expect(copy).toHaveBeenCalledWith(m.text, expect.any(String));
    await click(menu.querySelector('[data-testid="msg-more-reactions"]')!);
    await act(async () => vi.advanceTimersByTime(1));
    expect(props.onMoreReactions).toHaveBeenCalledOnce();
    invoke.mockRejectedValueOnce(new Error("disk full"));
    await click(byText("Hide on this device"));
    expect(useChat.getState().error).toBe("disk full");
    await click(byText("Hide on this device"));
    expect(el.textContent).not.toContain(m.text);
    expect(el.querySelector('[data-testid="message-reply"]')).toBeNull();
    const reveal = () => click(byText("Click to view"));
    const forwarded = {
      title: "Private history",
      messages: [
        {
          sender_id: "sender",
          sender_name: "Alice",
          text: "Private forwarded row",
          sticker: null,
          wall_clock: m.wallClock,
        },
      ],
    };
    await act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          m: { ...m, text: "", forwarded },
        }),
      ),
    );
    const card = () =>
      el.querySelector<HTMLButtonElement>(
        '[data-testid="forwarded-collection-open"]',
      );
    expect(card()).toBeNull();
    expect(byText("Click to view").closest(".hidden")).toBeNull();
    await reveal();
    await click(card()!);
    expect(document.body.textContent).toContain("Private forwarded row");
    await act(async () => window.dispatchEvent(new Event("blur")));
    expect(card()).toBeNull();
    expect(document.body.textContent).not.toContain("Private forwarded row");
    await act(async () => root.render(h(MessageBubble, props)));
    await reveal();
    expect(el.textContent).toContain(m.text);
    await act(async () => window.dispatchEvent(new Event("blur")));
    expect(el.textContent).not.toContain(m.text);
    await reveal();
    vi.setSystemTime(Date.now() + 60_000);
    await act(async () => vi.advanceTimersByTime(1000));
    expect(el.textContent).not.toContain(m.text);
    expect(el.textContent).not.toContain("Hides in");
    await reveal();
    await act(async () => vi.advanceTimersByTime(19_000));
    const wall = Date.now();
    vi.setSystemTime(wall - 60_000);
    await act(async () => vi.advanceTimersByTime(1000));
    expect(el.textContent).toContain("Hides in 10s");
    vi.setSystemTime(wall + 1000);
    await act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          m: { ...m, expiresAtMs: Date.now() + 60_000 },
        }),
      ),
    );
    expect(el.textContent).toContain(m.text);
    await act(async () => vi.advanceTimersByTime(10_000));
    expect(el.textContent).not.toContain(m.text);
    await act(async () => root.render(h(MessageBubble, props)));
    expect(el.textContent).not.toContain(m.text);
    await reveal();
    await act(async () =>
      document.dispatchEvent(new Event("visibilitychange")),
    );
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    await act(async () =>
      document.dispatchEvent(new Event("visibilitychange")),
    );
    expect(el.textContent).not.toContain(m.text);
    await reveal();
    await click(
      Array.from(el.querySelectorAll("button")).find(
        (b) => b.textContent === "Hide",
      )!,
    );
    expect(el.textContent).not.toContain(m.text);
    await act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          m: { ...m, expiresAtMs: Date.now() + 500 },
        }),
      ),
    );
    await reveal();
    expect(el.textContent).toContain(m.text);
    await act(async () => vi.advanceTimersByTime(500));
    expect(el.textContent).not.toContain(m.text);
    expect(byText("Click to view")).toBeUndefined();
    expect(byText("Remove local hiding")).toBeUndefined();
    expect(el.querySelector('[role="status"]')).not.toBeNull();
    await act(async () => root.render(h(MessageBubble, props)));
    await click(byText("Remove local hiding"));
    expect(el.textContent).toContain(m.text);
  } finally {
    await act(async () => root.unmount());
    stop();
    el.remove();
    vi.restoreAllMocks();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it.each([true, false])(
  "refreshes only the expanded receipt page and retries its exact cursor (channel %s)",
  checkReceiptPage,
);
async function checkReceiptPage(isChannel: boolean) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const auth = useAuth.getState();
  const chat = useChat.getState();
  const el = document.createElement("div");
  document.body.append(el);
  const root = createRoot(el);
  useAuth.setState({
    user: { id: "receipt-owner" } as NonNullable<typeof auth.user>,
  });
  useChat.setState({
    active: { kind: "channel", id: "receipt-group", name: "Receipts" },
    ready: true,
    peers: [
      {
        user_id: "device-named",
        name: "Reader",
        addr: "",
        post_office: false,
        account_id: null,
      },
      {
        user_id: "device-later",
        name: "device-later",
        addr: "",
        post_office: false,
        account_id: null,
      },
    ],
  });
  invoke.mockReset();
  const receiptCalls = () =>
    invoke.mock.calls.filter(
      ([command]) => command === "group_attachment_receipts",
    );
  let resolveFirst!: (page: unknown) => void;
  let resolveRefresh!: (page: unknown) => void;
  let rejectPage!: (error: Error) => void;
  let resolveRetired!: (page: unknown) => void;
  const first = new Promise((resolve) => {
    resolveFirst = resolve;
  });
  const refresh = new Promise((resolve) => {
    resolveRefresh = resolve;
  });
  const pageFailure = new Promise((_, reject) => {
    rejectPage = reject;
  });
  const retired = new Promise((resolve) => {
    resolveRetired = resolve;
  });
  const onReceipt = vi
    .fn()
    .mockReturnValueOnce(first)
    .mockRejectedValueOnce(new Error("background peer unavailable"))
    .mockResolvedValueOnce({
      entries: [{ device_id: "device-named", state: "accepted" }],
      next_cursor: "after-reader",
    })
    .mockResolvedValueOnce({
      entries: [
        {
          device_id: "device-without-name",
          state: "accepted",
          progress: { done: 0, total: 0 },
        },
        { device_id: "device-named", state: "pending" },
      ],
      next_cursor: "after-reader",
    })
    .mockReturnValueOnce(refresh)
    .mockReturnValueOnce(pageFailure)
    .mockResolvedValueOnce({
      entries: [
        { device_id: "device-later", state: "completed" },
        { device_id: "device-declined", state: "declined" },
      ],
      next_cursor: null,
    })
    .mockResolvedValueOnce({ entries: [], next_cursor: "later" })
    .mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectPage = reject;
        }),
    )
    .mockResolvedValueOnce({
      entries: [{ device_id: "device-named", state: "completed" }],
      next_cursor: null,
    })
    .mockReturnValueOnce(retired);
  invoke.mockImplementation((command) =>
    command === "group_attachment_receipts" ? onReceipt() : Promise.resolve([]),
  );
  const stop = startConcealment("receipt-owner", vi.fn());
  const advance = (ms: number) =>
    act(async () => {
      await vi.advanceTimersByTimeAsync(ms);
    });
  try {
    await act(async () =>
      root.render(
        h(MessageBubble, {
          m: {
            id: "signed-manifest",
            who: "owner",
            text: "",
            wallClock: Date.now(),
            fromMe: true,
            replyTo: null,
            file: {
              fileConv: "file-scope",
              name: "data.bin",
              size: 8,
              mime: "application/octet-stream",
              media: false,
            },
          },
          parent: null,
          showAuthor: false,
          isChannel,
          reactions: [],
          selfReactionId: "owner",
          myName: "Owner",
          onReply: vi.fn(),
          onReact: vi.fn(),
          onRetry: vi.fn(),
          onDelete: vi.fn(),
          onRecall: vi.fn(),
          onReEdit: vi.fn(),
        }),
      ),
    );
    const details = el.querySelector("details")!;
    expect(details, el.textContent ?? "").not.toBeNull();
    const toggle = (open: boolean) =>
      act(async () => {
        details.open = open;
        await vi.advanceTimersByTimeAsync(0);
      });
    const button = (label: string) =>
      Array.from(details.querySelectorAll("button")).find(
        (item) => item.textContent === label,
      )!;
    await advance(20_000);
    expect(receiptCalls()).toHaveLength(0);
    expect(details.textContent).toContain(
      isChannel ? "Member device receipts" : "Recipient devices",
    );
    await toggle(true);
    expect(details.querySelector('[role="status"]')).not.toBeNull();
    expect(receiptCalls()).toEqual([
      [
        "group_attachment_receipts",
        {
          owner: "receipt-owner",
          fileConv: "file-scope",
          manifest: "signed-manifest",
          cursor: null,
          ...(!isChannel ? { direct: true } : {}),
        },
      ],
    ]);
    await toggle(false);
    await toggle(true);
    expect(receiptCalls()).toHaveLength(1);
    await act(async () =>
      resolveFirst({
        entries: isChannel
          ? []
          : [{ device_id: "device-named", state: "pending" }],
        next_cursor: "after-reader",
      }),
    );
    expect(details.textContent).toContain(
      isChannel ? "No receipts received yet" : "Awaiting approval",
    );
    await advance(isChannel ? 10_000 : 3_000);
    expect(details.querySelector('[role="alert"]')?.textContent).toContain(
      "Could not load receipts",
    );
    expect(details.textContent).not.toContain(
      isChannel ? "No receipts received yet" : "Awaiting approval",
    );
    await advance(isChannel ? 10_000 : 3_000);
    expect(details.querySelector('[role="alert"]')).toBeNull();
    expect(details.textContent).toContain("Accepted");
    expect(details.textContent).toContain("Reader (");
    await advance(10_000);
    expect(details.textContent).toContain("Awaiting approval");
    expect(details.textContent).not.toContain("%");
    await advance(3_000);
    expect(button("Next page").disabled).toBe(true);
    await act(async () =>
      resolveRefresh({
        entries: [
          {
            device_id: "device-named",
            state: "accepted",
            progress: { done: 3, total: 8 },
          },
        ],
        next_cursor: "after-reader",
      }),
    );
    expect(details.textContent).toContain("38%");
    expect(details.textContent).toContain("Last checked");
    await act(async () => button("Next page").click());
    expect(button("Next page").disabled).toBe(true);
    await act(async () => rejectPage(new Error("page unavailable")));
    expect(details.querySelector('[role="alert"]')?.textContent).toContain(
      "Could not load receipts",
    );
    await act(async () => button("Retry").click());
    expect(details.textContent).toContain("Received");
    expect(details.textContent).toContain("Declined");
    expect(
      receiptCalls()
        .slice(-2)
        .map(([, args]) => args.cursor),
    ).toEqual(["after-reader", "after-reader"]);
    await toggle(false);
    await toggle(true);
    await act(async () => button("Next page").click());
    await toggle(false);
    await toggle(true);
    expect(details.querySelector('[role="status"]')).not.toBeNull();
    await act(async () => rejectPage(new Error("retired later page")));
    expect(
      receiptCalls()
        .slice(-2)
        .map(([, args]) => args.cursor),
    ).toEqual(["later", null]);
    expect(details.textContent).toContain("Received");
    expect(details.querySelector('[role="alert"]')).toBeNull();
    await toggle(false);
    const count = receiptCalls().length;
    await advance(30_000);
    expect(receiptCalls()).toHaveLength(count);

    await toggle(true);
    expect(receiptCalls()).toHaveLength(count + 1);
    expect(details.textContent).not.toContain("Declined");
    expect(details.textContent).not.toContain("Last checked");
    await act(async () => useChat.setState({ runEpoch: chat.runEpoch + 1 }));
    await act(async () =>
      resolveRetired({
        entries: [{ device_id: "stale-runtime", state: "completed" }],
        next_cursor: null,
      }),
    );
    const replacement = el.querySelector("details")!;
    expect(replacement).not.toBe(details);
    expect(replacement.textContent).not.toContain("stale-runtime");
    expect(replacement.open).toBe(false);
    await act(async () => {
      useChat.setState({ ready: false });
      replacement.open = true;
      await vi.advanceTimersByTimeAsync(0);
    });
    expect(receiptCalls()).toHaveLength(count + 1);
  } finally {
    await act(async () => root.unmount());
    stop();
    useAuth.setState(auth, true);
    useChat.setState(chat, true);
    invoke.mockReset();
    el.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
}

it("cancels only the matching pending group file and disables a repeated request", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const previous = useChat.getState();
  const props = menuProps();
  const m = {
    ...props.m,
    id: null,
    clientId: "local",
    text: "",
    pending: true,
    metadataPending: true,
    file: {
      name: "note.txt",
      media: false,
      size: 0,
      mime: "text/plain",
      fileConv: "",
    },
  };
  const ticket = {
    id: "upload",
    account_id: "me",
    group: "team",
    kind: "file",
    stage: "submitting",
    observation: 0,
  } as const;
  const cancelGroupOperation = vi.fn().mockResolvedValue({ kind: "stale" });
  const rootElement = document.createElement("div");
  const root = createRoot(rootElement);
  try {
    useChat.setState({
      cancelGroupOperation,
      intents: {
        local: {
          operationId: ticket.id,
          conversation: { kind: "channel", id: "team", name: "Team" },
          message: m,
          payload: { kind: "file", path: "note.txt", media: false },
        },
      },
      groupOperations: {},
    });
    await act(async () =>
      root.render(h(MessageBubble, { ...props, m, isChannel: true })),
    );
    const action = () =>
      Array.from(rootElement.querySelectorAll("button")).find(
        (b) => b.textContent === "Cancel",
      );
    expect(action()).toBeUndefined();
    await act(async () =>
      useChat.setState({ groupOperations: { upload: ticket } }),
    );
    await act(async () => action()!.click());
    expect(cancelGroupOperation).toHaveBeenCalledWith("upload");
    await act(async () =>
      useChat.setState({
        groupOperations: { upload: { ...ticket, cancelRequested: true } },
      }),
    );
    expect(action()).toBeUndefined();
    expect(
      Array.from(rootElement.querySelectorAll("button")).some(
        (b) => b.disabled && b.textContent?.includes("Cancel"),
      ),
    ).toBe(true);
  } finally {
    await act(async () => root.unmount());
    useChat.setState(previous, true);
    vi.unstubAllGlobals();
  }
});

it("keeps reaction counts separate from toggles and anchors keyboard and pointer menus", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  const props = menuProps();
  vi.spyOn(
    await import("@/store/messageConcealment"),
    "useConcealed",
  ).mockReturnValue({ key: "visible", hidden: false });
  const render = (count: number) =>
    act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          reactions: [
            { target: props.m.id, emoji: "👍", count, from_me: false },
          ],
        }),
      ),
    );
  try {
    await render(1);
    await render(2);
    const menu = el.querySelector<HTMLElement>("[data-context-menu]")!;
    const opened = vi.fn();
    menu.addEventListener("contextmenu", opened);
    const key = new KeyboardEvent("keydown", {
      bubbles: true,
      cancelable: true,
      key: "F10",
      shiftKey: true,
    });
    await act(async () => {
      menu.dispatchEvent(key);
    });
    expect(key.defaultPrevented).toBe(true);
    const more = el.querySelector<HTMLButtonElement>(
      '[data-testid="message-more"]',
    )!;
    // WebKit does not focus a clicked button before Radix records its opener.
    const opener = vi.fn();
    menu.addEventListener("contextmenu", () => opener(document.activeElement), {
      once: true,
    });
    await act(async () => more.click());
    expect(opener).toHaveBeenCalledWith(more);
    expect(opened).toHaveBeenCalledTimes(2);
    const count = el.querySelector<HTMLButtonElement>(
      '[data-testid="reaction-count"]',
    )!;
    expect(count.textContent).toContain("2");
    await act(async () => count.click());
    expect(props.onMoreReactions).toHaveBeenCalledWith(count);
    expect(props.onReact).not.toHaveBeenCalled();
    await act(async () =>
      el
        .querySelector<HTMLButtonElement>('[data-testid="reaction-chip"]')!
        .click(),
    );
    expect(props.onReact).toHaveBeenCalledWith(props.m.id, "👍");
  } finally {
    await act(async () => root.unmount());
    el.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});

async function openTranslation(host: HTMLElement) {
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="message-translation"]')!
      .click(),
  );
  return document.querySelector<HTMLElement>(
    '[data-testid="message-translation-actions"]',
  )!;
}

it("reads translated text only with a local voice and cancels stale speech before showing recovery", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const tr = await import("./useConversationTranslation");
  const synth = {
    speak: vi.fn(),
    cancel: vi.fn(),
    getVoices: () => [
      { localService: false, lang: "en-US" },
      { localService: true, lang: "en-GB" },
      { localService: true, lang: "en-US" },
    ],
  };
  vi.stubGlobal("speechSynthesis", synth);
  vi.stubGlobal(
    "SpeechSynthesisUtterance",
    class {
      constructor(public text: string) {}
    },
  );
  const el = document.body.appendChild(document.createElement("div"));
  const root = createRoot(el);
  const props = menuProps();
  vi.spyOn(
    await import("@/store/messageConcealment"),
    "useConcealed",
  ).mockReturnValue({ key: "visible", hidden: false });
  const request = vi.fn(),
    setupRelay = vi.fn(),
    changeTarget = vi.fn();
  const original = tr.useMessageTranslation;
  let result = { text: "hello", status: 0 };
  vi.spyOn(tr, "useMessageTranslation").mockImplementation((...args) => ({
    ...original(...args),
    available: true,
    manual: true,
    target: "en-US",
    request,
    changeTarget,
    setupRelay,
    result: { ...result, key: "draft", installation: undefined },
  }));
  const render = () => act(async () => root.render(h(MessageBubble, props)));
  const click = async (label: string, beforeClick?: () => void) => {
    const panel = await openTranslation(el);
    const button = Array.from(panel.querySelectorAll("button")).find(
      (b) => b.textContent === label,
    )!;
    beforeClick?.();
    await act(async () => button.click());
  };
  try {
    await render();
    expect(el.querySelector("menu")!.textContent).not.toMatch(
      /translation|read aloud/i,
    );
    await click("Read aloud");
    expect(synth.speak.mock.calls[0][0]).toMatchObject({
      text: "hello",
      lang: "en-US",
      voice: { localService: true },
    });
    const first = synth.speak.mock.calls[0][0];
    const voices = vi.spyOn(synth, "getVoices");
    await click("Read aloud", () =>
      voices.mockReturnValueOnce([{ localService: true, lang: "en-AU" }]),
    );
    expect(synth.speak.mock.calls[1][0].lang).toBe("en-AU");
    first.onend();
    synth.speak.mock.calls[1][0].onerror();
    await click("Read aloud", () =>
      voices.mockReturnValueOnce([{ localService: false, lang: "en-US" }]),
    );
    expect(synth.speak).toHaveBeenCalledTimes(2);
    await click("Copy translation");
    expect(copy).toHaveBeenCalledWith("hello", expect.any(String));
    await click("Hide translation");
    expect(request).toHaveBeenCalledWith(false);
    await click("Read aloud");
    synth.cancel.mockClear();
    result = { text: "", status: 2 };
    await render();
    expect(synth.cancel).toHaveBeenCalledOnce();
    const retry = el.querySelector<HTMLButtonElement>(
      "[data-language-recovery]",
    )!;
    await act(async () => retry.click());
    expect(request).toHaveBeenLastCalledWith(true);
    request.mockClear();
    await click("Download languages");
    expect(request).toHaveBeenCalledWith(true);
    await act(async () => {
      retry.focus();
      retry.click();
    });
    expect(request).toHaveBeenLastCalledWith(true);
    result = { text: "", status: 5 };
    await render();
    await act(async () =>
      el.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
    expect(setupRelay).toHaveBeenCalledOnce();
    result = { text: "", status: 4 };
    await render();
    await act(async () =>
      el
        .querySelector<HTMLButtonElement>(
          "[data-context-menu] button.underline",
        )!
        .click(),
    );
    expect(changeTarget).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    el.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});

it("notifies history only for a successful whole-message copy and rejects stale excerpts and late recalls", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const setError = vi.fn();
  useChat.setState({
    setError,
    ready: true,
    active: { kind: "account", id: "peer", name: "Peer" },
  });
  vi.spyOn(
    await import("@/store/messageConcealment"),
    "useConcealed",
  ).mockReturnValue({ key: "visible", hidden: false });
  const props = menuProps();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const notify = vi.fn();
  host.addEventListener("mesh-message-copied", notify);
  const click = async (id: string) =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="msg-' + id + '"]')!
        .click(),
    );
  try {
    copy.mockReset().mockResolvedValue(true);
    await act(async () => root.render(h(MessageBubble, props)));
    const owner = host.querySelector<HTMLElement>("[data-selection-source]")!;
    await click("copy");
    expect(notify).toHaveBeenCalledOnce();
    const menu = host.querySelector("menu")!;
    expect(
      menu.querySelector('[data-testid="msg-reply"] .lucide-corner-up-left'),
    ).not.toBeNull();
    expect(
      menu.querySelector('[data-testid="msg-forward"] .lucide-corner-up-right'),
    ).not.toBeNull();
    const range = document.createRange();
    range.setStart(owner.firstChild!, 0);
    range.setEnd(owner.firstChild!, 7);
    window.getSelection()!.removeAllRanges();
    // WebKit selects a word after secondary pointer down, before contextmenu.
    const rightDown = () =>
      owner.dispatchEvent(
        new MouseEvent("pointerdown", { button: 2, bubbles: true }),
      );
    const open = async () =>
      act(async () => {
        owner.dispatchEvent(
          new MouseEvent("contextmenu", { button: 2, bubbles: true }),
        );
      });
    rightDown();
    window.getSelection()!.addRange(range);
    await open();
    expect(menu.querySelectorAll('[data-testid^="msg-copy"]')).toHaveLength(1);
    await click("copy");
    expect(copy).toHaveBeenLastCalledWith(props.m.text, expect.any(String));
    expect(window.getSelection()!.isCollapsed).toBe(true);
    window.getSelection()!.addRange(range);
    rightDown();
    await open();
    expect(menu.querySelectorAll('[data-testid^="msg-copy"]')).toHaveLength(1);
    await click("copy");
    expect(copy).toHaveBeenLastCalledWith("Private", expect.any(String));
    await act(async () => {
      owner.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    });
    await click("copy");
    expect(copy).toHaveBeenLastCalledWith("Private", expect.any(String));
    expect(notify).toHaveBeenCalledTimes(2);
    owner.textContent = "updated";
    await click("copy");
    expect(copy).toHaveBeenCalledTimes(4);
    expect(setError).toHaveBeenCalledOnce();
    window.getSelection()!.removeAllRanges();
    await open();
    copy.mockRejectedValueOnce(new Error("denied"));
    await click("copy");
    expect(setError).toHaveBeenCalledTimes(2);
    vi.spyOn(Date, "now").mockReturnValue(props.m.wallClock + 120001);
    await click("recall");
    expect(props.onRecall).not.toHaveBeenCalled();
    expect(setError).toHaveBeenCalledTimes(3);
    await act(async () =>
      root.render(h(MessageBubble, { ...props, selecting: true })),
    );
    expect(menu.querySelector('[data-testid="msg-copy"]')).toBeNull();
    expect(
      menu.querySelector('[data-testid="msg-select-messages"]'),
    ).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useChat.setState(before, true);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});

it("rejects an expired concealed message before either a temporary reveal or a permanent unhide", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const now = Date.now();
  const clock = vi.spyOn(Date, "now").mockReturnValue(now);
  const before = useChat.getState();
  const setError = vi.fn();
  useChat.setState({ setError, expiryNow: now });
  const conceal = await import("@/store/messageConcealment");
  vi.spyOn(conceal, "useConcealed").mockReturnValue({
    key: "concealed",
    hidden: true,
  });
  const save = vi.spyOn(conceal, "setConcealed");
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const props = menuProps();
  try {
    await act(async () =>
      root.render(
        h(MessageBubble, {
          ...props,
          m: { ...props.m, expiresAtMs: now + 5000 },
        }),
      ),
    );
    clock.mockReturnValue(now + 6000);
    for (const label of ["Remove local hiding", "Click to view"]) {
      await act(async () =>
        Array.from(host.querySelectorAll("button"))
          .find((b) => b.textContent?.includes(label))!
          .click(),
      );
    }
    expect(save).not.toHaveBeenCalled();
    expect(setError).toHaveBeenCalledOnce();
    expect(host.textContent).not.toContain(props.m.text);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useChat.setState(before, true);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});

it("limits relay disclosure to a valid host, hides comparisons and anchors the incoming menu", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const tr = await import("./useConversationTranslation");
  const message = tr.useMessageTranslation;
  const compare = tr.useComparison;
  const request = vi.fn(),
    close = vi.fn(),
    withHistory = vi.fn();
  let endpoint = "https://relay.example.test/api/private";
  vi.spyOn(
    await import("@/store/messageConcealment"),
    "useConcealed",
  ).mockReturnValue({ key: "visible", hidden: false });
  vi.spyOn(tr, "useMessageTranslation").mockImplementation((...args) => ({
    ...message(...args),
    available: true,
    withHistory,
    request,
    relaySlot: "relay",
    source: {
      target: "en",
      direction: "both",
      relay: { endpoint, model: "chat", revision: "1" },
    },
  }));
  vi.spyOn(tr, "useComparison").mockImplementation((...args) => ({
    ...compare(...args),
    available: true,
    active: true,
    close,
  }));
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const props = menuProps();
  const render = async () =>
    act(async () =>
      root.render(
        h(MessageBubble, { ...props, m: { ...props.m, fromMe: false } }),
      ),
    );
  try {
    await render();
    const menu = host.querySelector<HTMLElement>("[data-context-menu]")!;
    const opened = vi.fn();
    menu.addEventListener("contextmenu", opened);
    const key = new KeyboardEvent("keydown", {
      bubbles: true,
      key: "Enter",
      cancelable: true,
    });
    menu.dispatchEvent(key);
    expect(key.defaultPrevented).toBe(false);
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="message-more"]')!
        .click(),
    );
    expect(opened).toHaveBeenCalledOnce();
    expect(host.querySelector("menu")!.textContent).not.toMatch(
      /translat|relay.example.test/i,
    );
    const action = async (label: string) => {
      const panel = await openTranslation(host);
      expect(panel.textContent).not.toContain("/api/private");
      const button = Array.from(panel.querySelectorAll("button")).find((b) =>
        b.textContent?.includes(label),
      )!;
      await act(async () => button.click());
    };
    await action("relay.example.test");
    expect(withHistory).toHaveBeenCalledOnce();
    await action("Hide translation");
    expect(close).toHaveBeenCalledOnce();
    expect(request).toHaveBeenCalledWith(false);
    for (endpoint of ["malformed", ""]) {
      await render();
      const panel = await openTranslation(host);
      expect(panel.textContent).not.toContain("malformed");
      expect(panel.textContent).not.toContain("relay.example.test");
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            '[data-testid="message-translation"]',
          )!
          .click(),
      );
    }
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
});
