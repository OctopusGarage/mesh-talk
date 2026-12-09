// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement as h, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { startConcealment } from "@/store/messageConcealment";
import { MessageBubble } from "./MessageBubble";
const { invoke, copy } = vi.hoisted(() => ({ invoke: vi.fn(), copy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/sensitiveClipboard", () => ({ copySensitiveText: copy }));
vi.mock("./DeliveryFooter", () => ({ DeliveryFooter: () => null }));
vi.mock("@/components/ui/context-menu", () => ({
  ContextMenu: ({ children }: { children: ReactNode }) => children,
  ContextMenuTrigger: ({ children }: { children: ReactNode }) => children,
  ContextMenuContent: ({ children }: { children: ReactNode }) =>
    h("menu", {}, children),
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
  const m = {
    id: "message",
    who: "owner",
    text: "Private test text",
    wallClock: Date.now(),
    fromMe: true,
    replyTo: null,
  };
  const props = {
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
  const byText = (text: string) =>
    Array.from(el.querySelectorAll("button")).find((b) =>
      b.textContent?.includes(text),
    )!;
  const click = async (button: HTMLElement) =>
    act(async () => {
      button.click();
    });
  try {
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
    await reveal();
    expect(el.textContent).toContain(m.text);
    await act(async () => window.dispatchEvent(new Event("blur")));
    expect(el.textContent).not.toContain(m.text);
    await reveal();
    await act(async () => vi.advanceTimersByTime(30_000));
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
