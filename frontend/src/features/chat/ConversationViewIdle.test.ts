// @vitest-environment jsdom
import "@/lib/i18n";
import {
  act,
  Fragment,
  createElement,
  type ReactNode,
  type ComponentProps,
} from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { chat } from "@/lib/api";
import { useDrafts } from "@/store/drafts";
import { useSettings } from "@/store/settings";
import { useAuth } from "@/store/auth";
import { useChat, type ChatMessage } from "@/store/chat";

beforeEach(() => {
  useSettings.setState({ preferenceState: "loaded", owner: "me" });
});

type BubbleProps = ComponentProps<
  typeof import("./MessageBubble").MessageBubble
>;

const observed = vi.hoisted(() => ({
  bubble: vi.fn<(props: BubbleProps) => void>(),
  composer: vi.fn(),
  forward: vi.fn(),
  profile: vi.fn(),
  reactions: vi.fn(),
  range: vi.fn(),
  keys: [] as string[],
  collection: {
    selected: [] as ChatMessage[],
    selecting: false,
    collect: vi.fn(),
    toggle: vi.fn(),
    start: vi.fn(),
    cancel: vi.fn(),
  },
  viewport: vi.fn(),
  latest: vi.fn(),
  renderRows: false,
  voiceOpen: false,
  jump: vi.fn((_id: string) => false),
}));
vi.mock("react-virtuoso", () => ({
  Virtuoso: (props: {
    data: ChatMessage[];
    itemContent: (index: number, message: ChatMessage) => ReactNode;
    computeItemKey: (index: number, message: ChatMessage) => string;
    rangeChanged?: (range: { startIndex: number; endIndex: number }) => void;
  }) => {
    observed.viewport();
    observed.keys = props.data.map((message, index) =>
      String(props.computeItemKey(index, message)),
    );
    return createElement(
      "div",
      {
        "data-testid": "message-viewport",
        onScroll: () => props.rangeChanged?.({ startIndex: 0, endIndex: 1 }),
      },
      observed.renderRows
        ? props.data.map((message, index) =>
            createElement(
              Fragment,
              { key: props.computeItemKey(index, message) },
              props.itemContent(index, message),
            ),
          )
        : props.data.map((message) => message.text).join("|"),
    );
  },
}));
vi.mock("./MessageBubble", () => ({
  MessageBubble: (props: BubbleProps) => {
    observed.bubble(props);
    return createElement("button", {
      "data-testid": "open-parent",
      onClick: () => props.onNavigateToParent?.("older"),
    });
  },
}));
vi.mock("./Composer", () => ({
  Composer: (props: { onSend: (text: string) => unknown }) => {
    observed.composer(props);
    return createElement("button", {
      onClick: () => props.onSend("hello"),
      "data-testid": "send-text",
    });
  },
}));
vi.mock("./ConversationHeaders", () => ({
  ChannelHeader: ({ name }: { name: string }) =>
    createElement("span", { "data-testid": "channel-name" }, name),
  DmHeader: () => null,
  PersonalHeader: () => null,
  ConversationBio: () => null,
}));
vi.mock("@/lib/motion", async (original) => ({
  ...(await original<typeof import("@/lib/motion")>()),
  useMotionOK: () => false,
}));
vi.mock("./favorites/useFavoriteMembership", () => ({
  useFavoriteMembership: () => new Set(),
}));
vi.mock("./favorites/useMessageCollection", () => ({
  useMessageCollection: () => observed.collection,
}));
vi.mock("./attachments/useAttachmentIntake", () => ({
  useAttachmentIntake: () => ({ voiceOpen: observed.voiceOpen }),
}));
vi.mock("./useConversationViewport", async (original) => ({
  ...(await original<typeof import("./useConversationViewport")>()),
  useConversationViewport: () => ({
    rangeChanged: observed.range,
    jumpToMessage: observed.jump,
    jumpToLatest: observed.latest,
  }),
}));

vi.mock("./forwarding/ForwardDialog", () => ({
  ForwardDialog: (props: unknown) => {
    observed.forward(props);
    return null;
  },
}));
vi.mock("./MemberProfileDialog", () => ({
  MemberProfileDialog: (props: unknown) => {
    observed.profile(props);
    return null;
  },
}));
vi.mock("./ReactionSummaryDialog", () => ({
  ReactionSummaryDialog: (props: unknown) => {
    observed.reactions(props);
    return createElement("div", { "data-testid": "reaction-review" });
  },
}));

import { ConversationView } from "./ConversationView";

afterEach(() => {
  vi.restoreAllMocks();
});

it("updates peer-check status without rerendering the message viewport, while new messages remain live", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const key = "account:me";
  const first: ChatMessage = {
    id: "first",
    fromMe: false,
    who: "Me",
    text: "Existing message",
    wallClock: Date.now(),
    replyTo: null,
  };
  useChat.setState({
    active: { kind: "account", id: "me", name: "Me" },
    myAccountId: "me",
    messages: { [key]: [first] },
    reception: { [key]: { phase: "idle", received: 0, checkedAt: 1000 } },
    ready: true,
    loading: false,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(
      host.querySelector('[data-testid="message-viewport"]')?.textContent,
    ).toBe(first.text);
    const renders = observed.viewport.mock.calls.length;
    const initialTitle = host
      .querySelector('[data-testid="peer-check-observation"]')
      ?.getAttribute("title");
    for (let index = 1; index <= 10; index++) {
      await act(async () =>
        useChat.setState({
          reception: {
            [key]: {
              phase: "idle",
              received: 0,
              checkedAt: 1000 + index * 60_000,
            },
          },
        }),
      );
    }
    expect(
      host
        .querySelector('[data-testid="peer-check-observation"]')
        ?.getAttribute("title"),
    ).not.toBe(initialTitle);
    expect(observed.viewport).toHaveBeenCalledTimes(renders);
    const currentTitle = host
      .querySelector('[data-testid="peer-check-observation"]')
      ?.getAttribute("title");
    await act(async () =>
      useChat.setState({
        reception: {
          ...useChat.getState().reception,
          "account:other": { phase: "waiting", received: 0 },
        },
      }),
    );
    expect(
      host
        .querySelector('[data-testid="peer-check-observation"]')
        ?.getAttribute("title"),
    ).toBe(currentTitle);
    expect(observed.viewport).toHaveBeenCalledTimes(renders);
    await act(async () =>
      useChat.setState({
        expiryNow: useChat.getState().expiryNow + 1000,
        searchTarget: {
          key: "account:unrelated",
          request: 1,
          wallClock: first.wallClock,
          text: first.text,
          fromMe: first.fromMe,
        },
        channels: [
          {
            channel_id: "unrelated",
            name: "Unrelated group",
            owner: "remote",
            member_count: 2,
          },
        ],
      }),
    );
    expect(observed.viewport).toHaveBeenCalledTimes(renders);
    await act(async () =>
      useChat.setState({
        messages: {
          [key]: [first, { ...first, id: "second", text: "New message" }],
        },
      }),
    );
    expect(
      host.querySelector('[data-testid="message-viewport"]')?.textContent,
    ).toContain("New message");
    expect(observed.viewport.mock.calls.length).toBeGreaterThan(renders);
    const expiresAt = useChat.getState().expiryNow + 1000;
    await act(async () =>
      useChat.setState({
        searchTarget: {
          key,
          request: 1,
          reference: { kind: "account", target: "me", message_id: "expiry" },
          context: [
            {
              ...first,
              id: "expiry",
              text: "Expiring",
              expiresAtMs: expiresAt,
            },
            { ...first, id: "delete", text: "Will be deleted" },
            { ...first, id: "keep", text: "Keeps its place" },
          ],
        },
      }),
    );
    const viewportText = () =>
      host.querySelector('[data-testid="message-viewport"]')?.textContent;
    expect(viewportText()).toBe("Expiring|Will be deleted|Keeps its place");
    await act(async () => useChat.setState({ expiryNow: expiresAt }));
    expect(viewportText()).toBe("Will be deleted|Keeps its place");
    await act(async () => useChat.setState({ deleted: { [key]: ["delete"] } }));
    expect(viewportText()).toBe("Keeps its place");
    await act(async () =>
      useChat.setState({
        messages: {
          [key]: [{ ...first, id: "keep", recalled: true, text: "Recalled" }],
        },
      }),
    );
    expect(viewportText()).toBe("Recalled");
    await act(async () => useChat.setState({ messages: { [key]: [] } }));
    expect(viewportText()).toBe("Recalled");
    await act(async () =>
      useChat.setState({
        active: { kind: "account", id: "other", name: "Other" },
        searchTarget: null,
        messages: {
          "account:other": [
            { ...first, id: "other", text: "Other conversation" },
          ],
        },
      }),
    );
    expect(
      host.querySelector('[data-testid="peer-check-observation"]'),
    ).toBeNull();
    expect(
      host.querySelector('[data-testid="message-viewport"]')?.textContent,
    ).toBe("Other conversation");
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps a newer unread jump from being replaced by an earlier deferred jump", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const beforeAuth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  const key = "account:me";
  const revealUnread = vi.fn().mockResolvedValue(true);
  observed.jump.mockReset().mockReturnValue(false);
  useChat.setState({
    active: { kind: "account", id: "me", name: "Me" },
    myAccountId: "me",
    messages: { [key]: [] },
    unreadIds: { [key]: ["old", "new"] },
    lateUnreadIds: { [key]: ["old"] },
    revealUnread,
    ready: true,
    loading: false,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    const click = (id: string) =>
      act(async () =>
        host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!.click(),
      );
    await click("earlier-messages");
    expect(revealUnread).toHaveBeenCalledWith(key, "old");

    observed.jump.mockImplementation((id) => id === "new");
    await click("new-messages");
    expect(observed.jump).toHaveBeenLastCalledWith("new");

    observed.jump.mockClear().mockReturnValue(true);
    await act(async () => {
      useChat.setState({
        messages: {
          [key]: [
            {
              id: "old",
              fromMe: false,
              who: "Me",
              text: "Earlier message",
              wallClock: Date.now(),
              replyTo: null,
            },
          ],
        },
      });
    });
    expect(observed.jump).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    observed.jump.mockReset().mockReturnValue(false);
    useChat.setState(before);
    useAuth.setState(beforeAuth);
    vi.unstubAllGlobals();
  }
});

it("discards an unread lookup result after a runtime restart in the same conversation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const beforeAuth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  const key = "account:me";
  let finish!: (found: boolean) => void;
  const revealUnread = vi.fn(
    () =>
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
  );
  useChat.setState({
    active: { kind: "account", id: "me", name: "Me" },
    myAccountId: "me",
    messages: { [key]: [] },
    unreadIds: { [key]: ["pending"] },
    lateUnreadIds: {},
    revealUnread,
    ready: true,
    loading: false,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    const jump = () =>
      act(async () =>
        host
          .querySelector<HTMLButtonElement>('[data-testid="new-messages"]')!
          .click(),
      );
    await jump();
    expect(revealUnread).toHaveBeenCalledWith(key, "pending");
    await act(async () => useChat.setState({ runEpoch: before.runEpoch + 1 }));
    await act(async () => finish(false));
    expect(host.querySelector('[data-testid="unread-unavailable"]')).toBeNull();

    await jump();
    await act(async () => finish(false));
    expect(
      host.querySelector('[data-testid="unread-unavailable"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
    useChat.setState(before);
    useAuth.setState(beforeAuth);
    vi.unstubAllGlobals();
  }
});

it("retires a held reply query when its view unmounts", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const beforeAuth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  const active = { kind: "account", id: "me", name: "Me" } as const;
  const reference = {
    kind: "account",
    target: "me",
    message_id: "older",
  } as const;
  const open = vi.fn().mockResolvedValue(undefined);
  const reply: ChatMessage = {
    id: "reply",
    fromMe: false,
    who: "me",
    text: "reply",
    wallClock: 2,
    replyTo: "older",
  };
  useChat.setState({
    active,
    myAccountId: "me",
    ready: true,
    loading: false,
    messages: { "account:me": [reply] },
    open,
  });
  observed.renderRows = true;
  observed.jump.mockReset().mockReturnValue(false);
  type Response = Awaited<ReturnType<typeof chat.searchContext>>;
  let finish!: (result: Response) => void;
  const read = vi.spyOn(chat, "searchContext").mockReturnValue(
    new Promise<Response>((resolve) => {
      finish = resolve;
    }),
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="open-parent"]')!
        .click(),
    );
    expect(read).toHaveBeenCalledWith("me", reference);
    await act(async () => root.render(null));
    await act(async () =>
      finish({
        status: "found",
        newer_entries: 1,
        reference,
        messages: [
          {
            id: "older",
            from_me: false,
            who: "me",
            text: "original",
            wall_clock: 1,
            reply_to: null,
            file: null,
            recalled: false,
            recalled_text: null,
            sticker: null,
          },
        ],
      }),
    );
    expect(open).not.toHaveBeenCalled();
  } finally {
    observed.renderRows = false;
    await act(async () => root.unmount());
    useChat.setState(before, true);
    useAuth.setState(beforeAuth, true);
    vi.unstubAllGlobals();
  }
});

it.each(["accepted", "rejected", "switched"] as const)(
  "handles a %s send from search history without scrolling another conversation",
  async (outcome) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const before = useChat.getState();
    const auth = useAuth.getState();
    const drafts = useDrafts.getState();
    const rootHost = document.createElement("div");
    const root = createRoot(rootHost);
    const frames: FrameRequestCallback[] = [];
    const key = "account:bob";
    const searchTarget = {
      key,
      request: 1,
      reference: {
        kind: "account" as const,
        target: "bob",
        message_id: "older",
      },
      context: [],
    };
    observed.latest.mockClear();
    const admitText = vi.fn(() => outcome !== "rejected");
    try {
      useAuth.setState({
        user: { id: "alice", username: "alice", display_name: "Alice" },
        generation: 5,
      });
      useDrafts.setState({
        owner: "alice",
        generation: 5,
        loaded: true,
        texts: { [key]: "linked replacement" },
        protections: {},
      });
      useChat.setState({
        active: { kind: "account", id: "bob", name: "Bob" },
        searchTarget,
        myAccountId: "alice",
        ready: true,
        admitText,
      });
      await act(async () => root.render(createElement(ConversationView)));
      vi.spyOn(window, "requestAnimationFrame").mockImplementation((callback) =>
        frames.push(callback),
      );
      const send = rootHost.querySelector<HTMLButtonElement>(
        '[data-testid="send-text"]',
      )!;
      await act(async () => send.click());
      expect(admitText).not.toHaveBeenCalled();
      expect(useChat.getState().searchTarget).toEqual(searchTarget);
      await act(async () =>
        useDrafts.setState({
          texts: { [key]: "hello" },
          protections: { [key]: "authenticate" },
        }),
      );
      await act(async () => send.click());
      expect(admitText).not.toHaveBeenCalled();
      await act(async () => useDrafts.setState({ protections: {} }));
      await act(async () => send.click());
      expect(admitText).toHaveBeenCalledOnce();
      expect(useChat.getState().searchTarget).toEqual(
        outcome === "rejected" ? searchTarget : null,
      );
      if (outcome === "switched")
        await act(async () =>
          useChat.setState({
            active: { kind: "account", id: "carol", name: "Carol" },
            activeRequest: before.activeRequest + 1,
          }),
        );
      await act(async () => {
        for (const callback of frames.splice(0)) callback(0);
      });
      expect(observed.latest).toHaveBeenCalledTimes(
        outcome === "accepted" ? 1 : 0,
      );
      if (outcome === "accepted") {
        await act(async () => send.click());
        expect(observed.latest).toHaveBeenCalledTimes(2);
      }
    } finally {
      await act(async () => root.unmount());
      useChat.setState(before);
      useAuth.setState(auth);
      useDrafts.setState(drafts);
      vi.unstubAllGlobals();
    }
  },
);

it("keeps virtual row identity, group presentation and message actions wired through the scrolling provider", async () => {
  vi.spyOn(
    await import("@/store/messageConcealment"),
    "useConcealmentLookup",
  ).mockReturnValue(() => false);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const beforeDrafts = useDrafts.getState();
  const before = useChat.getState(),
    beforeAuth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useDrafts.setState({
    owner: "me",
    generation: useAuth.getState().generation,
    loaded: true,
  });
  const key = "channel:team";
  const first: ChatMessage = {
    id: "first",
    fromMe: false,
    who: "remote",
    text: "@Me hello",
    wallClock: Date.now(),
    replyTo: null,
  };
  const second = { ...first, id: "second", text: "follow-up" };
  const recall = vi.fn().mockResolvedValueOnce(false).mockResolvedValue(true);
  useChat.setState({
    active: { kind: "channel", id: "team", name: "Team" },
    myAccountId: "me",
    myId: "local",
    members: [{ user_id: "remote", name: "Remote" }],
    messages: { [key]: [first, second] },
    reactionRemainder: { [key]: ["first"] },
    channels: [
      { channel_id: "team", name: "Team", owner: "local", member_count: 2 },
    ],
    recallMessage: recall,
    ready: true,
    loading: false,
    searchTarget: null,
  });
  observed.renderRows = true;
  observed.bubble.mockClear();
  observed.collection.selecting = true;
  observed.collection.selected = [second, first];
  const write = vi
    .spyOn(await import("@/lib/sensitiveClipboard"), "copySensitiveText")
    .mockResolvedValue(true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const bubble = (id: string) =>
    [...observed.bubble.mock.calls]
      .reverse()
      .find(([props]) => props.m.id === id)![0];
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(observed.keys).toEqual(["first", "second"]);
    expect(bubble("first").selecting).toBe(true);
    const copy = host.querySelector<HTMLButtonElement>(
      '[data-testid="selection-copy"]',
    )!;
    await act(async () => copy.click());
    expect(write).toHaveBeenCalledWith(
      "@Me hello\nfollow-up",
      expect.any(String),
    );
    expect(host.textContent).toContain("copied");
    write.mockRejectedValueOnce(new Error("denied"));
    await act(async () => copy.click());
    expect(host.textContent).toContain("Check clipboard access");
    observed.collection.selected = [first];
    await act(async () => root.render(createElement(ConversationView)));
    expect(host.textContent).not.toContain("Check clipboard access");
    expect(bubble("second").readHistory?.(1)).toEqual([
      { text: first.text, outgoing: false, speaker: 1 },
    ]);
    expect(bubble("first")).toMatchObject({
      showAuthor: true,
      grouped: false,
      mentioned: true,
      collected: false,
      isChannel: true,
    });
    expect(bubble("second")).toMatchObject({
      showAuthor: false,
      grouped: true,
    });
    await act(async () =>
      host
        .querySelector('[data-testid="message-viewport"]')!
        .dispatchEvent(new Event("scroll")),
    );
    expect(observed.range).toHaveBeenCalledWith(0, 1);
    expect(
      host.querySelector<HTMLInputElement>(
        '[data-testid="favorite-select-first"]',
      )!.checked,
    ).toBe(true);
    await act(async () =>
      host
        .querySelector<HTMLInputElement>(
          '[data-testid="favorite-select-second"]',
        )!
        .click(),
    );
    expect(observed.collection.toggle).toHaveBeenCalledWith(second);
    await act(async () => bubble("first").onCollect?.(first));
    expect(observed.collection.collect).toHaveBeenCalledWith([first]);
    await act(async () => bubble("first").onForward?.(first));
    expect(observed.forward).toHaveBeenLastCalledWith(
      expect.objectContaining({
        source: expect.objectContaining({
          kind: "channel",
          target: "team",
          message_ids: ["first"],
        }),
      }),
    );
    await act(async () => bubble("first").onViewAuthor?.());
    expect(observed.profile).toHaveBeenLastCalledWith(
      expect.objectContaining({
        target: expect.objectContaining({ deviceId: "remote", name: "Remote" }),
      }),
    );
    await act(async () => bubble("first").onMoreReactions?.(null));
    expect(observed.reactions).toHaveBeenLastCalledWith(
      expect.objectContaining({ target: "first" }),
    );
    await act(async () => bubble("first").onRecall?.(first));
    expect(recall).not.toHaveBeenCalled();
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          '[data-testid="recall-message-confirm"]',
        )!
        .click(),
    );
    expect(recall).toHaveBeenCalledWith("first");
    expect(
      document.querySelector(
        '[data-testid="delete-message-dialog"] [role="alert"]',
      ),
    ).not.toBeNull();
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          '[data-testid="recall-message-confirm"]',
        )!
        .click(),
    );
    expect(recall).toHaveBeenCalledTimes(2);
    expect(
      host.querySelector('[data-testid="reaction-review"]'),
    ).not.toBeNull();
    await act(async () => useChat.setState({ messages: { [key]: [second] } }));
    expect(copy.disabled).toBe(true);
    expect(host.querySelector('[data-testid="reaction-review"]')).toBeNull();
    await act(async () =>
      useChat.setState({ messages: { [key]: [first, second] } }),
    );
    expect(host.querySelector('[data-testid="reaction-review"]')).toBeNull();
    observed.collection.selecting = false;
    await act(async () => bubble("first").onReEdit?.("Revised text"));
    expect(observed.composer).toHaveBeenLastCalledWith(
      expect.objectContaining({
        prefill: expect.objectContaining({ text: "Revised text", n: 1 }),
      }),
    );
    await act(async () => bubble("first").onDelete?.(first));
    expect(
      document.querySelector('[data-testid="delete-message-dialog"]'),
    ).not.toBeNull();
    observed.collection.selecting = true;
    observed.collection.selected = Array.from({ length: 100 }, (_, index) => ({
      ...first,
      id: index ? `selected-${index}` : "first",
    }));
    await act(async () =>
      useChat.setState({ messages: { [key]: [first, { ...second }] } }),
    );
    expect(
      host.querySelector<HTMLInputElement>(
        '[data-testid="favorite-select-first"]',
      )!.disabled,
    ).toBe(false);
    expect(
      host.querySelector<HTMLInputElement>(
        '[data-testid="favorite-select-second"]',
      )!.disabled,
    ).toBe(true);
    const pending = {
      ...first,
      fromMe: true,
      id: null,
      clientId: "local-file",
      pending: true,
      awaitingFileIdentity: true,
      text: "",
    };
    await act(async () =>
      useChat.setState({ messages: { [key]: [first, second, pending] } }),
    );
    expect(
      host
        .querySelector('[data-testid="file-confirmation"]')
        ?.getAttribute("role"),
    ).toBe("status");
    expect(
      observed.bubble.mock.calls.some(
        ([props]) => props.m.clientId === "local-file",
      ),
    ).toBe(false);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    observed.renderRows = false;
    observed.collection.selected = [];
    observed.collection.selecting = false;
    useDrafts.setState(beforeDrafts);
    useChat.setState(before);
    useAuth.setState(beforeAuth);
    vi.unstubAllGlobals();
  }
});

it("renders finished call records in their original conversation and hides the active checkpoint", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const previous = useChat.getState();
  const { useCalls } = await import("@/store/calls");
  const priorCall = useCalls.getState().callId;
  const day = new Date(2025, 5, 10, 12).getTime();
  const row = (
    call: NonNullable<ChatMessage["call"]>,
    wallClock: number,
  ): ChatMessage => ({
    call,
    wallClock,
    id: null,
    fromMe: call.outgoing,
    who: "peer",
    text: "",
    replyTo: null,
  });
  const received = row(
    {
      call_id: "video",
      outgoing: false,
      video: true,
      outcome: "completed",
      seconds: 222,
    },
    day,
  );
  const failed = row(
    {
      call_id: "voice",
      outgoing: true,
      video: false,
      outcome: "failed",
      seconds: null,
    },
    day + 1000,
  );
  const interrupted = row(
    {
      call_id: "live",
      outgoing: true,
      video: false,
      outcome: "interrupted",
      seconds: 0,
    },
    day + 86400000,
  );
  useCalls.setState({ callId: "live" });
  useChat.setState({
    active: { kind: "account", id: "peer", name: "Peer" },
    myAccountId: "me",
    ready: true,
    loading: false,
    searchTarget: null,
    messages: { "account:peer": [received, failed, interrupted] },
  });
  observed.renderRows = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(observed.keys).toEqual(["call-video", "call-voice"]);
    expect(host.textContent).toContain("Incoming · Video call · 03:42");
    expect(host.textContent).toContain("Outgoing · Voice call · Call failed");
    await act(async () => useCalls.setState({ callId: null }));
    expect(observed.keys).toEqual(["call-video", "call-voice", "call-live"]);
    expect(host.textContent).toContain(
      "Outgoing · Voice call · Interrupted · 00:00",
    );
  } finally {
    await act(async () => root.unmount());
    observed.renderRows = false;
    useCalls.setState({ callId: priorCall });
    useChat.setState(previous);
    vi.unstubAllGlobals();
  }
});

it("removes an unsent attachment by its client ID and a retained attachment by its message ID", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const previous = useChat.getState();
  const beforeAuth = useAuth.getState();
  const dismissFailedSend = vi.fn();
  let completeDelete!: () => void;
  const deleteMessage = vi.fn(
    () =>
      new Promise<void>((resolve) => {
        completeDelete = resolve;
      }),
  );
  const file = {
    id: "committed-attachment",
    who: "me",
    fromMe: true,
    text: "",
    wallClock: Date.now(),
    replyTo: null,
    file: {
      fileConv: "verified-file",
      size: 19,
      name: "record.bin",
      mime: "application/octet-stream",
      media: false,
    },
  };
  const failed = {
    ...file,
    id: null,
    clientId: "unsent-attachment",
    failed: true,
    file: { ...file.file, fileConv: "" },
  };
  const preparing = {
    ...failed,
    clientId: "preparing",
    failed: false,
    pending: true,
  };
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useChat.setState({
    active: { kind: "account", id: "peer", name: "Peer" },
    myAccountId: "me",
    ready: true,
    loading: false,
    searchTarget: null,
    messages: { "account:peer": [preparing, failed, file] },
    dismissFailedSend,
    deleteMessage,
  });
  observed.renderRows = true;
  observed.bubble.mockClear();
  const selectDelete = async (message: ChatMessage) => {
    const rendered = observed.bubble.mock.calls.find(
      ([props]) => props.m === message,
    )?.[0];
    expect(rendered).toBeDefined();
    await act(async () => rendered!.onDelete(message));
  };
  const confirmation = () =>
    document.querySelector<HTMLButtonElement>(
      '[data-testid="delete-message-confirm"]',
    );

  try {
    await act(async () => root.render(createElement(ConversationView)));
    await selectDelete(preparing);
    expect(confirmation()).toBeNull();
    await selectDelete(failed);
    expect(confirmation()).not.toBeNull();
    await act(async () => confirmation()!.click());
    expect(dismissFailedSend).toHaveBeenCalledExactlyOnceWith(
      "unsent-attachment",
    );
    expect(deleteMessage).not.toHaveBeenCalled();
    expect(confirmation()).toBeNull();

    await selectDelete(file);
    await act(async () => confirmation()!.click());
    expect(deleteMessage).toHaveBeenCalledExactlyOnceWith(
      "committed-attachment",
    );
    expect(confirmation()?.disabled).toBe(true);
    await act(async () => completeDelete());
    expect(confirmation()).toBeNull();
    expect(dismissFailedSend).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    observed.renderRows = false;
    useChat.setState(previous, true);
    useAuth.setState(beforeAuth, true);
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("drops the old account's recall warning when switching accounts in the same chat", async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const before = useChat.getState();
  const auth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useChat.setState({
    myAccountId: "first",
    active: { kind: "account", id: "other", name: "Other" },
    ready: true,
    loading: false,
  });
  const read = vi
    .spyOn(chat, "recallPolicy")
    .mockResolvedValueOnce({
      enabled: true,
      pending: false,
      incoming: false,
      loading: false,
      can_manage: true,
      revision: "v1",
    })
    .mockRejectedValueOnce(new Error("unavailable"));
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(host.textContent).toContain("Either person");
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="conversation-more"]')!
        .click(),
    );
    const headerAction = document.querySelector<HTMLButtonElement>(
      'button[aria-label="Unlimited recall"]',
    )!;
    await act(async () => headerAction.click());
    const dialog = () => document.querySelector<HTMLElement>('[role="dialog"]');
    expect(dialog()?.textContent).toContain("Either person");
    const close = Array.from(dialog()!.querySelectorAll("button")).find(
      (button) => button.textContent === "Close",
    )!;
    await act(async () => close.click());
    expect(dialog()).toBeNull();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="recall-mode-banner"]')!
        .click(),
    );
    expect(dialog()?.textContent).toContain("Either person");
    await act(async () => useChat.setState({ myAccountId: "second" }));
    expect(dialog()).toBeNull();
    expect(read).toHaveBeenLastCalledWith(
      expect.objectContaining({ expectedAccount: "second", convId: "other" }),
    );
    expect(host.textContent).not.toContain("Either person");
  } finally {
    await act(async () => root.unmount());
    useChat.setState(before, true);
    useAuth.setState(auth, true);
  }
});

it("routes live transfers only to the accepted temporary peer and clears the route on departure", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState(),
    auth = useAuth.getState();
  useAuth.setState({
    user: { id: "owner", username: "me", display_name: "Me" },
  });
  const drafts = useDrafts.getState();
  useDrafts.setState({
    owner: "owner",
    generation: auth.generation,
    loaded: true,
  });
  const pair = {
    channel_id: "pair",
    name: "Topic",
    member_count: 2,
    owner: "device",
    account_access: {
      account_id: "me",
      role: "owner",
      execution: { kind: "local" },
    },
    temporary: {
      fixed_pair: false,
      created_at_ms: Date.now(),
      idle_ms: null,
      hard_deadline_ms: null,
      expires_at_ms: Date.now() + 60000,
    },
  } as const;
  useChat.setState({
    active: { kind: "channel", id: "pair", name: "Topic" },
    myAccountId: "me",
    channels: [pair],
    messages: { "channel:pair": [] },
    ready: true,
    loading: false,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  const title = () =>
    host.querySelector('[data-testid="channel-name"]')?.textContent;
  observed.composer.mockClear();
  try {
    await act(async () => root.render(createElement(ConversationView)));
    const recipient = () => observed.composer.mock.lastCall![0].directRecipient;
    expect(recipient()).toBeUndefined();
    await act(async () =>
      useChat.setState({ channels: [{ ...pair, temporary_peer: "bob" }] }),
    );
    expect(recipient()).toMatchObject({ owner: "owner", account: "bob" });
    expect(title()).toBe("Topic");
    const renamed = { ...pair, name: "New topic" };
    await act(async () =>
      useChat.setState({ channels: [{ ...renamed, temporary_peer: "bob" }] }),
    );
    expect(title()).toBe("New topic");
    await act(async () =>
      useChat.setState({ channels: [{ ...renamed, member_count: 3 }] }),
    );
    expect(recipient()).toBeUndefined();
    expect(title()).toBe("New topic");
    await act(async () =>
      useChat.setState({ channels: [{ ...renamed, temporary_peer: "carol" }] }),
    );
    expect(title()).toBe("New topic");
    expect(recipient()).toMatchObject({ owner: "owner", account: "carol" });
  } finally {
    await act(async () => root.unmount());
    useChat.setState(before);
    useAuth.setState(auth);
    useDrafts.setState(drafts);
    vi.unstubAllGlobals();
  }
});

it("keeps contact controls distinct and closes the temporary form on a DM switch", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const auth = useAuth.getState();
  const rootHost = document.createElement("div");
  document.body.append(rootHost);
  const root = createRoot(rootHost);
  const errors = vi.spyOn(console, "error");
  try {
    useAuth.setState({
      user: { id: "me", username: "me", display_name: "Me" },
    });
    useChat.setState({
      active: { kind: "account", id: "bob", name: "Bob" },
      myAccountId: "me",
      ready: true,
      loading: false,
    });
    await act(async () => root.render(createElement(ConversationView)));
    const launch = () =>
      document.querySelector<HTMLButtonElement>(
        'button[aria-label="Temporary chat"]',
      )!;
    await act(async () =>
      rootHost
        .querySelector<HTMLButtonElement>('[data-testid="conversation-more"]')!
        .click(),
    );
    await act(async () => launch().click());
    expect(
      document.querySelector('[data-testid="create-channel-dialog"]'),
    ).not.toBeNull();
    await act(async () =>
      useChat.setState({
        active: { kind: "account", id: "carol", name: "Carol" },
      }),
    );
    expect(
      document.querySelector('[data-testid="create-channel-dialog"]'),
    ).toBeNull();
    await act(async () =>
      rootHost
        .querySelector<HTMLButtonElement>('[data-testid="conversation-more"]')!
        .click(),
    );
    await act(async () => launch().click());
    const dialog = document.querySelector(
      '[data-testid="create-channel-dialog"]',
    )!;
    await act(async () => {
      [...dialog.querySelectorAll("button")]
        .find((b) => b.textContent === "Cancel")!
        .click();
    });
    expect(
      document.querySelector('[data-testid="create-channel-dialog"]'),
    ).toBeNull();
    expect(errors.mock.calls.flat().join(" ")).not.toContain("same key");
  } finally {
    await act(async () => root.unmount());
    rootHost.remove();
    useChat.setState(before, true);
    useAuth.setState(auth, true);
    errors.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("guards restored voice drafts and rechecks recall eligibility after confirmation opens", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const beforeDrafts = useDrafts.getState();
  const before = useChat.getState(),
    beforeAuth = useAuth.getState();
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useDrafts.setState({
    owner: "me",
    generation: useAuth.getState().generation,
    loaded: true,
    texts: {},
  });
  const key = "account:remote";
  const now = Date.now();
  const clock = vi.spyOn(Date, "now").mockReturnValue(now);
  const first: ChatMessage = {
    id: "first",
    text: "hello",
    wallClock: now,
    replyTo: null,
    fromMe: true,
    who: "local",
  };
  const second = {
    ...first,
    id: "second",
    text: "bye",
    expiresAtMs: now + 60000,
  };
  const setError = vi.fn(),
    recallMessage = vi.fn();
  useChat.setState({
    active: { kind: "account", id: "remote", name: "Remote" },
    myAccountId: "me",
    myId: "local",
    messages: { [key]: [first, second] },
    ready: true,
    loading: false,
    searchTarget: null,
    setError,
    recallMessage,
  });
  observed.renderRows = true;
  observed.voiceOpen = true;
  observed.bubble.mockClear();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const bubble = (id: string) =>
    [...observed.bubble.mock.calls]
      .reverse()
      .find(([props]) => props.m.id === id)![0];
  const composer = () => observed.composer.mock.lastCall![0];
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(bubble("second").readHistory?.(2)).toEqual([]);
    await act(async () => bubble("first").onReply?.(first));
    expect(composer().replyTo?.id).toBe("first");
    await act(async () => {
      composer().onCancelReply();
    });
    expect(composer().replyTo).toBeFalsy();
    const revision = composer().voicePanel.captureRevision("");
    expect(revision()).toBe(true);
    await act(async () => {
      composer().voicePanel.restoreDetached("saved");
    });
    expect(revision()).toBe(false);
    const prefill = composer().prefill;
    expect(prefill.text).toBe("saved");
    expect(prefill.applyIf()).toBe(true);
    await act(async () => {
      composer().voicePanel.restoreDetached("updated");
    });
    expect(prefill.applyIf()).toBe(false);
    for (const [message, delay] of [
      [second, 60001],
      [first, 120001],
    ] as const) {
      await act(async () => bubble(message.id!).onRecall?.(message));
      clock.mockReturnValue(now + delay);
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>(
            '[data-testid="recall-message-confirm"]',
          )!
          .click(),
      );
      expect(recallMessage).not.toHaveBeenCalled();
      expect(
        document.querySelector('[data-testid="delete-message-dialog"]'),
      ).toBeNull();
    }
    expect(setError).toHaveBeenCalledTimes(2);
    vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const row = host.querySelector<HTMLElement>('[data-message-id="first"]')!;
    await act(async () => row.focus());
    expect(document.activeElement === row).toBe(true);
    const action = row.appendChild(document.createElement("button"));
    action.focus();
    action.remove();
    expect(document.activeElement === document.body).toBe(true);
    await act(async () =>
      useChat.setState({ messages: { [key]: [{ ...first, recalled: true }] } }),
    );
    expect(document.activeElement === row).toBe(true);
    await act(async () => useChat.setState({ messages: { [key]: [] } }));
    expect(
      document.activeElement ===
        host.querySelector(".conversation-log-surface"),
    ).toBe(true);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    observed.renderRows = false;
    observed.voiceOpen = false;
    useDrafts.setState(beforeDrafts);
    useChat.setState(before);
    useAuth.setState(beforeAuth);
    vi.unstubAllGlobals();
  }
});

it("retries failed preferences and drafts, then bounds reply targets and rejects expired or retired sends", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const settings = useSettings.getState(),
    drafts = useDrafts.getState(),
    chat = useChat.getState(),
    auth = useAuth.getState();
  const load = vi.fn(),
    start = vi.fn(),
    setError = vi.fn(),
    admitText = vi.fn(() => true);
  const now = Date.now();
  const clock = vi.spyOn(Date, "now").mockReturnValue(now);
  const message: ChatMessage = {
    id: "ref",
    text: "earlier",
    wallClock: now,
    expiresAtMs: now + 30000,
    fromMe: false,
    who: "remote",
    replyTo: null,
  };
  const active = (n: number) => ({
    kind: "account" as const,
    name: "Contact",
    id: "peer" + n,
  });
  const messages = Object.fromEntries(
    Array.from({ length: 33 }, (_, i) => ["account:peer" + i, [message]]),
  );
  useChat.setState({
    active: active(0),
    myAccountId: "me",
    ready: true,
    loading: false,
    searchTarget: null,
    messages,
    admitText,
    setError,
  });
  useSettings.setState({ preferenceState: "failed", load });
  useAuth.setState({ user: { id: "me", username: "me", display_name: "Me" } });
  useDrafts.setState({
    owner: "me",
    generation: auth.generation,
    loaded: false,
    error: "load",
    texts: { "account:peer0": "hello" },
    protections: {},
    start,
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  observed.renderRows = true;
  observed.voiceOpen = true;
  const composer = () => observed.composer.mock.lastCall![0];
  const retry = async () =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === "Retry")!
        .click(),
    );
  const reply = async () =>
    act(async () => observed.bubble.mock.lastCall![0].onReply?.(message));
  try {
    await act(async () => root.render(createElement(ConversationView)));
    await retry();
    expect(load).toHaveBeenCalledOnce();
    await act(async () => useSettings.setState({ preferenceState: "loaded" }));
    await retry();
    expect(start).toHaveBeenCalledWith("me", auth.generation, "me");
    await act(async () => useDrafts.setState({ error: null, loaded: true }));
    await reply();
    const old = composer();
    expect(old.replyTo?.id).toBe("ref");
    clock.mockReturnValue(now + 30001);
    expect(old.onSend("hello")).toBe(false);
    clock.mockReturnValue(now);
    for (let i = 1; i <= 32; i++) {
      await act(async () => useChat.setState({ active: active(i) }));
      await reply();
    }
    expect(setError).toHaveBeenCalledOnce();
    expect(composer().replyTo).toBeFalsy();
    expect(old.onSend("hello")).toBe(false);
    await act(async () => {
      old.voicePanel.restoreDetached("background");
    });
    expect(composer().prefill).toBeNull();
    expect(admitText).not.toHaveBeenCalled();
    await act(async () => useChat.setState({ active: active(0) }));
    expect(composer().replyTo?.id).toBe("ref");
    await act(async () => {
      composer().onCancelReply();
    });
    await act(async () => useChat.setState({ active: active(32) }));
    await reply();
    expect(composer().replyTo?.id).toBe("ref");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    observed.renderRows = false;
    observed.voiceOpen = false;
    useSettings.setState(settings, true);
    useDrafts.setState(drafts, true);
    useChat.setState(chat, true);
    useAuth.setState(auth, true);
    vi.unstubAllGlobals();
  }
});

it("keeps the transcript mounted across route renewals and reacts to identity changes", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const before = useChat.getState();
  const alice = {
    user_id: "a",
    name: "Alice",
    account_id: "alice",
    addr: "lan:1",
    post_office: false,
  };
  const bob = { ...alice, user_id: "b", name: "Bob", account_id: "bob" };
  const root = createRoot(document.createElement("div"));
  useChat.setState({
    active: { kind: "account", id: "alice", name: "Alice" },
    myAccountId: "self",
    peers: [alice, bob],
    accounts: [],
    ready: true,
    loading: false,
    messages: {
      "account:alice": [
        {
          id: "message",
          fromMe: false,
          who: "a",
          text: "hello",
          wallClock: 1000,
          replyTo: null,
        },
      ],
    },
  });
  try {
    await act(async () => root.render(createElement(ConversationView)));
    expect(observed.keys).toContain("message");
    const initial = observed.viewport.mock.calls.length;
    for (let i = 1; i <= 12; i++) {
      const next = {
        ...alice,
        addr: "lan:" + i,
        directly_reachable: i % 2 === 0,
        relay_call_available: i % 2 !== 0,
      };
      await act(async () =>
        useChat.setState({ peers: i % 2 ? [bob, next] : [next, bob] }),
      );
    }
    expect(useChat.getState().peers[0]?.addr).toBe("lan:12");
    expect(observed.viewport.mock.calls.length - initial).toBe(0);
    await act(async () =>
      useChat.setState({ peers: [{ ...alice, name: "Alicia" }, bob] }),
    );
    expect(observed.viewport.mock.calls.length).toBeGreaterThan(initial);
  } finally {
    await act(async () => root.unmount());
    useChat.setState(before, true);
    vi.unstubAllGlobals();
  }
});
