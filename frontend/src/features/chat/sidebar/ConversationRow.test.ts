// @vitest-environment jsdom
import { act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { chat } from "@/lib/api/chat";
import * as nativeWindow from "@/lib/nativeWindowVisibility";
import { startConcealment } from "@/store/messageConcealment";
import type { HistoryItem } from "@/lib/types";
import { usePresence } from "@/store/presence";
import i18n from "@/lib/i18n";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { useGroupVoice } from "@/store/groupVoice";
import { useDrafts } from "@/store/drafts";
import { useAuth } from "@/store/auth";
import { emptyReception, viewIdentities } from "@/store/reception";
import { ConversationRow } from "./ConversationRow";
import { encodeStickerMediaName } from "@/lib/stickerMedia";

vi.mock("@/components/GroupAvatar", () => ({ GroupAvatar: () => null }));
const { loadHidden } = vi.hoisted(() => ({ loadHidden: vi.fn() }));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: (command: string) =>
    command === "load_hidden_messages"
      ? loadHidden()
      : Promise.reject(new Error(command)),
}));
let stopConcealment: (() => void) | undefined;
let host: HTMLDivElement;
let root: Root;
const key = "channel:team";
beforeEach(async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  await i18n.changeLanguage("en");
  useSettings.setState({ mutedGroups: [] });
  useChat.setState({
    ...emptyReception({
      [key]: {
        mention: { seen: false, late: false, mentioned: true },
        ordinary: { seen: false, late: false },
      },
    }),
    active: null,
    unread: { [key]: 2 },
    messages: {},
    historyRequests: {},
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  stopConcealment?.();
  stopConcealment = undefined;
  vi.restoreAllMocks();
  useDrafts.getState().reset();
});
async function render(
  prioritizeSubtitle = true,
  actions?: Pick<
    ComponentProps<typeof ConversationRow>,
    "onRename" | "onTogglePin" | "onHide" | "onDelete"
  >,
) {
  await act(async () =>
    root.render(
      createElement(ConversationRow, {
        conv: { kind: "channel", id: "team", name: "Team" },
        subtitle: "Latest ordinary message",
        prioritizeSubtitle,
        channel: true,
        pinned: false,
        onTogglePin: () => {},
        onRename: () => {},
        ...actions,
        listPosition: 1,
        listSize: 1,
      }),
    ),
  );
}
it("shows a mention prefix beside the latest preview and keeps the unread badge", async () => {
  await render();
  const row = host.querySelector('[data-testid="conversation-row-team"]');
  expect(row?.textContent).toContain("[Mentioned you]");
  expect(row?.textContent).toContain("Latest ordinary message");
  expect(host.textContent).toContain("2");
  await act(async () =>
    useChat.setState((s) => viewIdentities(s, key, ["ordinary"])),
  );
  expect(row?.textContent).toContain("[Mentioned you]");
  await act(async () =>
    useChat.setState((s) => viewIdentities(s, key, ["mention"])),
  );
  expect(row?.textContent).not.toContain("[Mentioned you]");
});
it("keeps the prefix in Chinese with no cached messages", async () => {
  await i18n.changeLanguage("zh-Hans");
  await render();
  expect(host.textContent).toContain("[有人@我]");
});

it("shows the semantic sticker summary in both preview and title without exposing its transport name", async () => {
  const name = encodeStickerMediaName("pack:cats:calm", "🙂", "png", "静下心");
  useChat.setState({
    messages: {
      [key]: [
        {
          id: "sticker",
          fromMe: false,
          who: "bob",
          text: "",
          wallClock: 100,
          replyTo: null,
          file: {
            name,
            mime: "image/png",
            media: true,
            size: 42,
            fileConv: "file",
          },
        },
      ],
    },
  });
  await render(false);
  const row = host.querySelector('[data-testid="conversation-row-team"]')!;
  expect(row.textContent).toContain("[静下心]");
  expect(row.innerHTML).not.toContain(name);
});

it("conceals protected draft text and title while preserving the mention indicator", async () => {
  useAuth.setState({
    user: { id: "owner", username: "alice", display_name: "Alice" },
  });
  useDrafts.setState({
    owner: "owner",
    generation: useAuth.getState().generation,
    loaded: true,
    texts: { [key]: "never show this secret" },
    protections: { [key]: "authenticate" },
  });
  await render(false);
  const row = host.querySelector('[data-testid="conversation-row-team"]')!;
  expect(row.textContent).toContain("[Mentioned you]");
  expect(row.textContent).toContain("[Draft]");
  expect(row.textContent).toContain("Protected message");
  expect(row.innerHTML).not.toContain("never show this secret");
  await act(async () =>
    useChat.setState((s) => viewIdentities(s, key, ["mention"])),
  );
  expect(row.textContent).not.toContain("[Mentioned you]");
  expect(row.textContent).toContain("[Draft]");
});

it("opens the same action menu from the overflow button and the row context menu", async () => {
  await render();
  const trigger = host.querySelector<HTMLButtonElement>(
    '[data-testid="conversation-actions-team"]',
  )!;
  await act(async () => trigger.click());
  expect(document.querySelector('[role="menu"]')?.textContent).toContain(
    "Rename",
  );
  expect(
    document.querySelector('[data-testid="conversation-pin-team"]'),
  ).not.toBeNull();
  expect(trigger.getAttribute("aria-expanded")).toBe("true");
  await act(async () =>
    document
      .querySelector('[role="menu"]')!
      .dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      ),
  );
  await act(async () =>
    host.querySelector('[role="group"]')!.dispatchEvent(
      new MouseEvent("contextmenu", {
        bubbles: true,
        cancelable: true,
        clientX: 20,
        clientY: 20,
      }),
    ),
  );
  expect(
    document.querySelector('[data-testid="conversation-rename-team"]'),
  ).not.toBeNull();
  expect(
    document.querySelector('[data-testid="conversation-pin-team"]'),
  ).not.toBeNull();
});

it.each([
  { label: "Pin to top", requested: "onTogglePin" },
  { label: "Hide channel", requested: "onHide" },
  { label: "Delete chat", requested: "onDelete" },
] as const)(
  "selects $label once and closes the shared action menu",
  async ({ label, requested }) => {
    const actions = {
      onRename: vi.fn(),
      onTogglePin: vi.fn(),
      onHide: vi.fn(),
      onDelete: vi.fn(),
    };
    await render(true, actions);
    const trigger = host.querySelector<HTMLButtonElement>(
      '[data-testid="conversation-actions-team"]',
    )!;
    await act(async () => trigger.click());
    expect(trigger.getAttribute("aria-expanded")).toBe("true");
    const item = [
      ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
    ].find((entry) => entry.textContent?.trim() === label);
    expect(item, `${label} must be available in the real menu`).toBeDefined();
    await act(async () => item!.click());
    for (const [name, callback] of Object.entries(actions)) {
      expect(
        callback,
        `${label} must invoke only ${requested}`,
      ).toHaveBeenCalledTimes(name === requested ? 1 : 0);
    }
    expect(trigger.getAttribute("aria-expanded")).toBe("false");
    expect(document.querySelector('[role="menu"]')).toBeNull();
  },
);

it.each([false, true])(
  "keeps mute failures after row retirement only in the same session (switch=%s)",
  async (switched) => {
    const auth = useAuth.getState();
    const original = useSettings.getState().setGroupMuted;
    let reject!: () => void;
    try {
      useAuth.setState({
        user: { id: "me", username: "me", display_name: "Me" },
      });
      useChat.setState({ error: null });
      useSettings.setState({
        setGroupMuted: () =>
          new Promise<void>((_, fail) => {
            reject = () => fail(new Error("offline"));
          }),
      });
      await render();
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            '[data-testid="conversation-actions-team"]',
          )!
          .click(),
      );
      const item = [
        ...document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
      ].find(
        (entry) => entry.textContent?.trim() === "Mute group notifications",
      );
      await act(async () => item!.click());
      await act(async () => root.render(null));
      if (switched) useAuth.setState({ generation: auth.generation + 1 });
      await act(async () => reject());
      expect(useChat.getState().error).toBe(
        switched ? null : "Team — Could not save notification preference",
      );
    } finally {
      useAuth.setState(auth);
      useSettings.setState({ setGroupMuted: original });
      useChat.setState({ error: null });
    }
  },
);

it("shows only mention attention in muted groups and a neutral dot for ordinary unread", async () => {
  useSettings.setState({ mutedGroups: ["team"] });
  await render();
  expect(host.querySelector(".font-mono")?.textContent).toBe("1");
  await act(async () =>
    useChat.setState({
      ledger: { [key]: { ordinary: { seen: false, late: false } } },
    }),
  );
  expect(host.querySelector(".font-mono")).toBeNull();
  expect(host.querySelector('[aria-label="2 unread (muted)"]')).not.toBeNull();
  expect(useChat.getState().unread[key]).toBe(2);
});

it("marks the invited group until its invitation is withdrawn", async () => {
  await render();
  const invite = {
    group: "team",
    host: "peer",
    meeting: "call",
    expires: Date.now() + 60_000,
  };
  await act(async () => useGroupVoice.setState({ invites: { team: invite } }));
  expect(host.querySelector('[title="Join group voice"]')).not.toBeNull();
  await act(async () => useGroupVoice.setState({ invites: {} }));
  expect(host.querySelector('[title="Join group voice"]')).toBeNull();
});

function lastMessage(text: string): HistoryItem {
  return {
    id: "last",
    from_me: false,
    who: "bob",
    text,
    wall_clock: Date.now(),
    reply_to: null,
    file: null,
    recalled: false,
    recalled_text: null,
    sticker: null,
  };
}
async function renderContact(
  neverChatted = false,
  concealed = false,
  accounts = ["bob"],
) {
  useAuth.setState({
    user: { id: "owner", username: "alice", display_name: "Alice" },
  });
  loadHidden.mockResolvedValue(concealed ? [["account:bob", "last"]] : []);
  stopConcealment = startConcealment("owner", vi.fn());
  useChat.setState({ ready: true });
  usePresence.setState({
    map: { bob: { online: false, last_seen_secs: 600 } },
  });
  await renderContactRows(accounts, neverChatted);
  return host.querySelector('[data-testid="conversation-row-bob"]')!;
}
async function renderContactRows(accounts: string[], neverChatted = false) {
  await act(async () =>
    root.render(
      accounts.map((id, index) =>
        createElement(ConversationRow, {
          key: id,
          conv: { kind: "account", id, name: id === "bob" ? "Bob" : id },
          subtitle: "2 devices",
          neverChatted,
          pinned: false,
          onTogglePin: () => {},
          onRename: () => {},
          listPosition: index + 1,
          listSize: accounts.length,
        }),
      ),
    ),
  );
}
it("hydrates only the last message for an unopened offline contact without opening or marking it read", async () => {
  const read = vi
    .spyOn(chat, "ownerHistory")
    .mockResolvedValue([lastMessage("See you tomorrow")]);
  const row = await renderContact();
  expect(read).toHaveBeenCalledWith("owner", "bob", 1);
  expect(row.textContent).toContain("See you tomorrow");
  expect(row.textContent).not.toMatch(/Offline|Seen by/);
  expect(
    host
      .querySelector('[data-testid="contact-profile-bob"]')
      ?.getAttribute("title"),
  ).toMatch(/^Offline/);
  expect(useChat.getState().messages["account:bob"]).toBeUndefined();
  expect(useChat.getState().active).toBeNull();
  await act(async () =>
    usePresence.setState({ map: { bob: { online: true, last_seen_secs: 0 } } }),
  );
  expect(row.textContent).not.toContain("Online");
  expect(row.textContent).toContain("See you tomorrow");
  expect(read).toHaveBeenCalledTimes(1);
});
it("parks hidden contact previews and resumes only the latest mounted demand", async () => {
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  const read = vi
    .spyOn(chat, "ownerHistory")
    .mockResolvedValue([lastMessage("latest")]);
  const row = await renderContact(false, false, ["bob", "removed"]);
  await act(async () => {
    useChat.setState({ historyRequests: { "account:bob": 1 } });
    window.dispatchEvent(new Event("focus"));
  });
  await renderContactRows(["bob"]);
  expect(read).not.toHaveBeenCalled();
  await act(async () => {
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    window.dispatchEvent(new Event("focus"));
  });
  expect(read).toHaveBeenCalledTimes(1);
  expect(read).toHaveBeenCalledWith("owner", "bob", 1);
  expect(row.textContent).toContain("latest");
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(read).toHaveBeenCalledTimes(1);
});

it("releases the activation listener when the last hidden row leaves", async () => {
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  const stop = vi.fn();
  const subscribe = vi
    .spyOn(nativeWindow, "subscribeNativeWindowMinimized")
    .mockReturnValue(stop);
  const read = vi.spyOn(chat, "ownerHistory").mockResolvedValue([]);
  await renderContact(false, false, ["bob", "second"]);
  expect(subscribe).toHaveBeenCalledTimes(1);
  await renderContactRows(["second"]);
  expect(stop).not.toHaveBeenCalled();
  await renderContactRows([]);
  expect(stop).toHaveBeenCalledTimes(1);
  await act(async () => {
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(read).not.toHaveBeenCalled();
});

it("holds the two preview slots until settlement and parks the queue on minimize", async () => {
  const minimized = vi
    .spyOn(nativeWindow, "isNativeWindowMinimized")
    .mockReturnValue(false);
  const observers = new Set<() => void>();
  vi.spyOn(nativeWindow, "subscribeNativeWindowMinimized").mockImplementation(
    (notify) => {
      observers.add(notify);
      return () => {
        observers.delete(notify);
      };
    },
  );
  const done: Array<() => void> = [];
  const read = vi.spyOn(chat, "ownerHistory").mockImplementation(
    () =>
      new Promise((resolve) => {
        done.push(() => resolve([]));
      }),
  );
  await renderContact(false, false, ["bob", "second", "third", "fourth"]);
  try {
    expect(read).toHaveBeenCalledTimes(2);
    minimized.mockReturnValue(true);
    await act(async () => done[0]());
    expect(read).toHaveBeenCalledTimes(2);
    minimized.mockReturnValue(false);
    await act(async () => {
      for (const notify of observers) notify();
    });
    expect(read).toHaveBeenCalledTimes(3);
    expect(read).toHaveBeenLastCalledWith("owner", "third", 1);
    await act(async () => done[1]());
    expect(read).toHaveBeenCalledTimes(4);
    expect(read).toHaveBeenLastCalledWith("owner", "fourth", 1);
    expect(observers.size).toBe(0);
  } finally {
    await act(async () => {
      for (const finish of done) finish();
    });
  }
});

it("does not read history for a never-chatted contact", async () => {
  const read = vi.spyOn(chat, "ownerHistory");
  const row = await renderContact(true);
  expect(row.textContent).toBe("Bob");
  expect(read).not.toHaveBeenCalled();
});
it("rejects a late preview when a live message takes over", async () => {
  let finish!: (rows: HistoryItem[]) => void;
  vi.spyOn(chat, "ownerHistory").mockReturnValue(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const row = await renderContact();
  await act(async () =>
    useChat.setState({
      messages: {
        "account:bob": [
          {
            id: "live",
            fromMe: true,
            who: "alice",
            text: "Newest",
            wallClock: Date.now(),
            replyTo: null,
          },
        ],
      },
    }),
  );
  await act(async () => finish([lastMessage("Old excerpt")]));
  expect(row.textContent).toContain("Newest");
  expect(row.textContent).not.toContain("Old excerpt");
});
it("keeps protected preview text out of both the subtitle and the tooltip", async () => {
  vi.spyOn(chat, "ownerHistory").mockResolvedValue([
    { ...lastMessage("secret"), protection: "authenticate" },
  ]);
  const row = await renderContact();
  expect(row.textContent).toContain("Protected message");
  expect(row.innerHTML).not.toContain("secret");
});

it("respects local concealment in unopened contact previews", async () => {
  vi.spyOn(chat, "ownerHistory").mockResolvedValue([
    lastMessage("concealed text"),
  ]);
  const row = await renderContact(false, true);
  expect(row.textContent).toContain("Hidden message");
  expect(row.innerHTML).not.toContain("concealed text");
});
it("keeps a failed preview name-only and permits a later live message", async () => {
  vi.spyOn(chat, "ownerHistory").mockRejectedValue(new Error("unavailable"));
  const row = await renderContact();
  expect(row.textContent).toBe("Bob");
  await act(async () =>
    useChat.setState({
      messages: {
        "account:bob": [
          {
            id: "next",
            fromMe: false,
            who: "bob",
            text: "Back online",
            wallClock: Date.now(),
            replyTo: null,
          },
        ],
      },
    }),
  );
  expect(row.textContent).toContain("Back online");
});

it("reads on viewport entry and discards replies after the row leaves", async () => {
  let intersect!: (visible: boolean) => void;
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(notify: (entries: { isIntersecting: boolean }[]) => void) {
        intersect = (visible) => notify([{ isIntersecting: visible }]);
      }
      observe() {}
      disconnect() {}
    },
  );
  try {
    let finish!: (rows: HistoryItem[]) => void;
    const read = vi
      .spyOn(chat, "ownerHistory")
      .mockReturnValueOnce(
        new Promise((resolve) => {
          finish = resolve;
        }),
      )
      .mockResolvedValue([lastMessage("fresh")]);
    const row = await renderContact();
    expect(read).not.toHaveBeenCalled();
    await act(async () => intersect(true));
    expect(read).toHaveBeenCalledTimes(1);
    await act(async () => intersect(false));
    await act(async () => finish([lastMessage("stale")]));
    expect(row.textContent).toBe("Bob");
    await act(async () => intersect(true));
    expect(row.textContent).toContain("fresh");
    expect(row.textContent).not.toContain("stale");
  } finally {
    vi.unstubAllGlobals();
  }
});

it("retires an unopened message preview at its deadline without rereading history", async () => {
  vi.useFakeTimers();
  try {
    const read = vi
      .spyOn(chat, "ownerHistory")
      .mockResolvedValue([
        { ...lastMessage("Time limited"), expires_at_ms: Date.now() + 1000 },
      ]);
    const row = await renderContact();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(999);
    });
    expect(row.textContent).toContain("Time limited");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(row.textContent).toBe("Bob");
    expect(row.innerHTML).not.toContain("Time limited");
    expect(read).toHaveBeenCalledTimes(1);
  } finally {
    vi.useRealTimers();
  }
});

it.each([
  ["Chat images.mtchat", "application/octet-stream", "[Chat history]"],
  ["archive", "application/vnd.mesh-talk.chat+json", "[Chat history]"],
  ["voice-note-3s.ogg", "audio/ogg", "[Voice]"],
  ["music.ogg", "audio/ogg", "music.ogg"],
])("summarizes %s in the sidebar and tooltip", async (name, mime, label) => {
  vi.spyOn(chat, "ownerHistory").mockResolvedValue([
    {
      ...lastMessage(""),
      file: { name, mime, media: true, size: 42, file_conv: "file" },
    },
  ]);
  const row = await renderContact();
  expect(row.textContent).toContain(label);
  expect(row.querySelector(`[title*="${label}"]`)).not.toBeNull();
  if (name !== label) expect(row.innerHTML).not.toContain(name);
});

it("uses the chat history label for inline collections without exposing their title", async () => {
  vi.spyOn(chat, "ownerHistory").mockResolvedValue([
    {
      ...lastMessage(""),
      forwarded: { title: "Private discussion", messages: [] },
    },
  ]);
  const row = await renderContact();
  expect(row.textContent).toContain("[Chat history]");
  expect(row.innerHTML).not.toContain("Private discussion");
});
