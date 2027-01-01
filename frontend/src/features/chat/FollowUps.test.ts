// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement as h } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chat } from "@/lib/api";
import { followUps, type FollowUp } from "@/lib/api/followUps";
import type { SearchContext } from "@/lib/api/chat";
import { useChat, type Conversation, type ChatMessage } from "@/store/chat";
import { useAuth } from "@/store/auth";
import { FollowUpList } from "./FollowUpList";
import { FollowUpProvider } from "./FollowUps";
import { MessageBubble } from "./MessageBubble";
import { useMessageFlag } from "./useFollowUps";

const concealed = vi.hoisted(() => new Set<string>());
vi.mock("@/store/messageConcealment", () => ({
  concealmentKey: (_owner: string, _key: string, id: string) => id,
  useConcealmentLookup: () => (id: string) => concealed.has(id),
  useConcealed: (_key: string, id: string) => ({
    key: id,
    hidden: concealed.has(id),
  }),
}));
const conversation: Conversation = { kind: "account", id: "bob", name: "Bob" };
const conversations = new Map([["account:bob", conversation]]);
const first: FollowUp = { kind: "account", target: "bob", message_id: "first" };
const second = { ...first, message_id: "second" };
const preview = {
  who: "bob",
  from_me: false,
  wall_clock: Date.now(),
  text: "Same words",
  recalled: false,
  attachment: false,
};
const context = (reference: FollowUp): SearchContext => ({
  status: "found",
  reference,
  newer_entries: 2,
  messages: [
    {
      ...preview,
      id: reference.message_id,
      reply_to: null,
      file: null,
      recalled_text: null,
      sticker: null,
    },
  ],
});
const message: ChatMessage = {
  id: "first",
  fromMe: false,
  who: "bob",
  wallClock: Date.now(),
  replyTo: null,
  text: "Same words",
};
function Flag({
  row = message,
  hidden = false,
}: {
  row?: ChatMessage;
  hidden?: boolean;
}) {
  const action = useMessageFlag(conversation, row, hidden);
  return action
    ? h(
        "button",
        { id: "flag", disabled: action.busy, onClick: action.toggle },
        String(action.flagged),
      )
    : null;
}
let host: HTMLDivElement, root: Root, items: FollowUp[];
const previous = useChat.getState(),
  auth = useAuth.getState();
const open = vi.fn();
const back = vi.fn();
const find = (selector: string) =>
  host.querySelector<HTMLButtonElement>(selector)!;
const click = async (selector: string) =>
  act(async () => find(selector).click());
async function render(list = true, row = message, hidden = false) {
  await act(async () =>
    root.render(
      h(FollowUpProvider, {
        owner: "me",
        children: [
          h(Flag, { key: "flag", row, hidden }),
          list &&
            h(FollowUpList, {
              owner: "me",
              key: "list",
              conversations,
              back,
            }),
        ],
      }),
    ),
  );
}
beforeEach(() => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  host = document.createElement("div");
  root = createRoot(host);
  concealed.clear();
  items = [];
  open.mockReset();
  back.mockReset();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useChat.setState({ open, active: conversation, messages: {}, deleted: {} });
  vi.spyOn(followUps, "load").mockImplementation(async () => items);
  vi.spyOn(followUps, "set").mockImplementation(async (_owner, r, add) => {
    items = add
      ? [r, ...items]
      : items.filter((item) => item.message_id !== r.message_id);
    return items;
  });
  vi.spyOn(followUps, "previews").mockImplementation(async (_owner, page) =>
    page.map(() => preview),
  );
  vi.spyOn(chat, "searchContext").mockResolvedValue(context(first));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.restoreAllMocks();
  useAuth.setState(auth);
  useChat.setState(previous);
});
it("flags the actual bubble without taking input focus and lets the user reply in context", async () => {
  const onReply = vi.fn();
  const bubble = (followUp: boolean) =>
    act(async () =>
      root.render(
        h(FollowUpProvider, {
          owner: "me",
          children: h(MessageBubble, {
            m: message,
            parent: null,
            showAuthor: false,
            isChannel: false,
            readOnly: true,
            allowContextReply: followUp,
            reactions: [],
            selfReactionId: "me",
            myName: "Me",
            onReply,
            onReact: vi.fn(),
            onRetry: vi.fn(),
            onDelete: vi.fn(),
            onRecall: vi.fn(),
            onReEdit: vi.fn(),
          }),
        }),
      ),
    );
  await bubble(false);
  expect(find("[data-testid=message-reply]").disabled).toBe(true);
  const button = find("[data-testid=message-flag]");
  expect(button.getAttribute("aria-pressed")).toBe("false");
  expect(
    button.dispatchEvent(
      new MouseEvent("mousedown", { bubbles: true, cancelable: true }),
    ),
  ).toBe(false);
  await act(async () => button.click());
  expect(button.getAttribute("aria-pressed")).toBe("true");
  await bubble(true);
  await click("[data-testid=message-reply]");
  expect(onReply).toHaveBeenCalledWith(message);
  expect(items).toEqual([first]);
});
it("recovers a failed initial read without overwriting existing markers", async () => {
  items = [first];
  vi.mocked(followUps.load).mockRejectedValueOnce(new Error("offline"));
  await render();
  expect(find("#flag")).toBeNull();
  await click("[role=alert] button");
  expect(find("#flag").textContent).toBe("true");
  expect(followUps.set).not.toHaveBeenCalled();
});
it("reads no bodies before opening, and requires explicit completion even after navigation", async () => {
  await render(false);
  await click("#flag");
  expect(followUps.set).toHaveBeenCalledWith("me", first, true);
  expect(followUps.previews).not.toHaveBeenCalled();
  expect(find("#flag").textContent).toBe("true");
  await render();
  expect(host.textContent).toContain("Same words");
  await click("[data-testid=follow-up-open]");
  expect(open).toHaveBeenCalledWith(
    conversation,
    expect.objectContaining({ reference: first, followUp: true }),
  );
  expect(items).toEqual([first]);
  await click("[data-testid=follow-up-done]");
  expect(items).toEqual([]);
  expect(find("#flag").textContent).toBe("false");
  await click("[role=status] button");
  expect(items).toEqual([first]);
});
it("keeps the old state after a failed write and retries the same intent", async () => {
  vi.mocked(followUps.set).mockRejectedValueOnce(new Error("disk"));
  await render();
  await click("#flag");
  expect(find("#flag").textContent).toBe("false");
  await click("[role=alert] button");
  expect(items).toEqual([first]);
});
it("explains a full list without retrying a permanent rejection", async () => {
  items = Array.from({ length: 1024 }, (_, i) => ({
    ...first,
    message_id: String(i),
  }));
  vi.mocked(followUps.set).mockRejectedValueOnce(new Error("full"));
  await render(false);
  await click("#flag");
  expect(find("[role=alert]").textContent).toContain("Mark an item as done");
  expect(find("[role=alert] button")).toBeNull();
  expect(find("#flag").textContent).toBe("false");
});
it("never exposes a hidden, protected, pending or expired source", async () => {
  items = [first];
  concealed.add("first");
  await render(true, message, true);
  expect(followUps.previews).not.toHaveBeenCalled();
  expect(find("[data-testid=follow-up-open]").disabled).toBe(true);
  expect(find("#flag")).toBeNull();
  for (const changes of [
    { pending: true },
    { failed: true },
    { recalled: true },
    { id: null },
    { expiresAtMs: 1 },
    { protection: "click" as const },
  ]) {
    await render(false, { ...message, ...changes });
    expect(find("#flag")).toBeNull();
  }
});
it("retires an open preview on recall and never jumps by matching words", async () => {
  items = [first];
  await render();
  vi.mocked(chat.searchContext).mockResolvedValueOnce(context(second));
  await click("[data-testid=follow-up-open]");
  expect(open).not.toHaveBeenCalled();
  await act(async () =>
    useChat.setState({
      messages: { "account:bob": [{ ...message, recalled: true }] },
    }),
  );
  expect(host.textContent).not.toContain("Same words");
  expect(find("[data-testid=follow-up-open]").disabled).toBe(true);
  await click("[data-testid=follow-up-done]");
  expect(items).toEqual([]);
  expect(find("[role=status] button")).toBeNull();
});
it("keeps the newest exact jump when two lookups settle out of order", async () => {
  items = [first, second];
  let finish!: (r: SearchContext) => void;
  vi.mocked(chat.searchContext)
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce(context(second));
  await render();
  const buttons = host.querySelectorAll<HTMLButtonElement>(
    "[data-testid=follow-up-open]",
  );
  await act(async () => buttons[0].click());
  await act(async () => buttons[1].click());
  await act(async () => finish(context(first)));
  expect(open).toHaveBeenCalledTimes(1);
  expect(open).toHaveBeenCalledWith(
    conversation,
    expect.objectContaining({ reference: second }),
  );
});
it("keeps remaining rows steady during completion and retires them on deletion", async () => {
  items = [first, second];
  await render();
  let finish!: () => void;
  vi.mocked(followUps.previews).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve([preview]);
      }),
  );
  await click("[data-testid=follow-up-done]");
  expect(host.textContent).toContain("Same words");
  await act(async () =>
    useChat.setState({ deleted: { "account:bob": ["second"] } }),
  );
  await act(async () => finish());
  expect(host.textContent).not.toContain("Same words");
  expect(find("[data-testid=follow-up-open]").disabled).toBe(true);
  await click("[data-testid=follow-up-done]");
  expect(items).toEqual([]);
});
it("removes expired previews without polling or opening the conversation", async () => {
  vi.useFakeTimers();
  try {
    items = [first];
    vi.mocked(followUps.previews).mockResolvedValueOnce([
      { ...preview, expires_at_ms: Date.now() + 1000 },
    ]);
    await render();
    expect(host.textContent).toContain("Same words");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1100);
    });
    expect(host.textContent).not.toContain("Same words");
    expect(find("[data-testid=follow-up-open]").disabled).toBe(true);
    expect(followUps.previews).toHaveBeenCalledTimes(1);
  } finally {
    vi.useRealTimers();
  }
});
it("bounds previews and ignores a delayed lookup after changing accounts", async () => {
  items = [
    first,
    ...Array.from({ length: 24 }, (_, i) => ({
      ...first,
      message_id: String(i),
    })),
  ];
  await render();
  expect(vi.mocked(followUps.previews).mock.calls[0][1]).toHaveLength(20);
  await act(async () =>
    useChat.setState({ unread: { "account:elsewhere": 1 } }),
  );
  expect(followUps.previews).toHaveBeenCalledTimes(1);
  vi.mocked(chat.searchContext).mockImplementationOnce(async () => {
    useAuth.setState({ generation: auth.generation + 1 });
    return context(first);
  });
  await click("[data-testid=follow-up-open]");
  expect(open).not.toHaveBeenCalled();
});

it("coalesces changes during a preview read and retries only the current history", async () => {
  items = [first];
  let finish!: (rows: (typeof preview)[]) => void;
  const previews = vi.mocked(followUps.previews);
  previews
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockRejectedValueOnce(new Error("History unavailable"));
  await render();
  const revision = useChat.getState().historyRevision ?? 0;
  await act(async () => {
    useChat.setState({ historyRevision: revision + 1 });
    useChat.setState({ historyRevision: revision + 2 });
  });
  expect(previews).toHaveBeenCalledTimes(1);
  await act(async () => {
    finish([{ ...preview, text: "Obsolete preview" }]);
  });
  expect(previews).toHaveBeenCalledTimes(2);
  expect(host.textContent).not.toContain("Obsolete preview");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  await click('[role="alert"] button');
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(previews).toHaveBeenCalledTimes(3);
  expect(host.textContent).toContain(preview.text);
  expect(find("[data-testid=follow-up-open]").disabled).toBe(false);
  expect(open).not.toHaveBeenCalled();
});

it("pages through the flagged messages and goes back when the last page empties", async () => {
  items = Array.from({ length: 21 }, (_, i) => ({
    ...first,
    message_id: String(i),
  }));
  const last = items[20];
  await render();
  const page = () => vi.mocked(followUps.previews).mock.lastCall![1];
  const buttons = () =>
    host.querySelectorAll<HTMLButtonElement>(
      "[data-testid=follow-up-list] > div:first-child button[aria-label]",
    );
  expect(buttons()[0].disabled).toBe(true);
  expect(page()).toEqual(items.slice(0, 20));
  await act(async () => buttons()[1].click());
  expect(page()).toEqual([last]);
  expect(buttons()[1].disabled).toBe(true);
  await act(async () => buttons()[0].click());
  expect(page()).toEqual(items.slice(0, 20));
  await act(async () => buttons()[1].click());
  await click("[data-testid=follow-up-done]");
  expect(followUps.set).toHaveBeenCalledWith("me", last, false);
  expect(page()).toEqual(items);
  expect(buttons()).toHaveLength(0);
  const escape = new KeyboardEvent("keydown", {
    key: "Escape",
    bubbles: true,
    cancelable: true,
  });
  find("[data-testid=follow-up-open]").dispatchEvent(escape);
  expect(escape.defaultPrevented).toBe(true);
  expect(back).toHaveBeenCalledOnce();
  expect(open).not.toHaveBeenCalled();
});
