// @vitest-environment jsdom
import { act, createElement, Profiler, useSyncExternalStore } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import * as nativeVisibility from "@/lib/nativeWindowVisibility";
import { usePrivacy } from "@/store/privacy";
import { useSettings } from "@/store/settings";
import { useGroupVoice } from "@/store/groupVoice";
import {
  FollowUpContext,
  markerKey,
  type FollowUpSession,
} from "./useFollowUps";

const presenceState = vi.hoisted(() => ({
  map: {} as import("@/lib/types").PresenceMap,
}));

const { chatState, policyState, serialPoll } = vi.hoisted(() => ({
  serialPoll: vi.fn(),
  chatState: {
    compatibilityNotice: null as
      import("@/lib/clientCompatibility").ClientCompatibilityIssue | null,
    active: null as null | { kind: string; id: string; name: string },
    unread: { "account:alice": 2 },
    pendingUnknownUnread: {},
    ledger: {},
    deleted: {},
    historyRequests: {},
    messages: {
      "account:alice": [{ text: "See you on the LAN" }],
    } as Record<
      string,
      Array<{
        id?: string;
        text?: string;
        file?: { name: string; media?: boolean };
      }>
    >,
    open: () => {},
    accounts: [{ account_id: "alice", names: ["Alice"], device_count: 1 }],
    channels: [] as import("@/lib/types").ChannelInfo[],
    peers: [] as import("@/lib/types").PeerInfo[],
    favorites: {} as Record<
      string,
      { pinned: boolean; custom_alias: string | null; hidden?: boolean }
    >,
    togglePinned: () => {},
    setChannelHidden: vi.fn(async () => {}),
    unreadOwner: "owner",
    markConversationRead: vi.fn(),
    dismissPendingUnread: vi.fn(),
    refreshRoster: vi.fn(),
    ownershipCurrent: true,
    setCompatibilityNotice: vi.fn(),
    setAlias: vi.fn(async () => true),
    renameChannel: vi.fn(async (): Promise<unknown> => ({ kind: "committed" })),
    runEpoch: 1,
    identityEpoch: 1,
    groupOperations: {} as Record<
      string,
      import("@/store/accountGroupOperations").GroupOperationTicket
    >,
    cancelGroupOperation: vi.fn(async () => ({ kind: "pending" })),
    refreshGroupOperations: vi.fn(async () => {}),
    myId: "me",
    myAccountId: "my-account",
    ready: true,
    bootFailed: false,
    retryBoot: () => {},
  },
  policyState: {
    contacts: {} as Record<string, boolean>,
    loaded: true,
    error: null,
  },
}));

// Substitute only virtualization layout: keep the real section and row rendering.
vi.mock("react-virtuoso", () => ({
  Virtuoso: ({
    data,
    itemContent,
  }: {
    data: unknown[];
    itemContent: (index: number, item: unknown) => React.ReactNode;
  }) =>
    createElement(
      "div",
      { "data-testid": "virtual-section" },
      data.map((item, index) => itemContent(index, item)),
    ),
}));

const chatListeners = new Set<() => void>();
function subscribeChat(listener: () => void) {
  chatListeners.add(listener);
  return () => {
    chatListeners.delete(listener);
  };
}
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({ current: () => chatState.ownershipCurrent }),
  useChat: Object.assign(
    (selector: (state: typeof chatState) => unknown) =>
      useSyncExternalStore(
        subscribeChat,
        () => selector(chatState),
        () => selector(chatState),
      ),
    { getState: () => chatState },
  ),
  convKey: (conv: { kind: string; id: string }) => `${conv.kind}:${conv.id}`,
}));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: (selector: (state: typeof policyState) => unknown) =>
    selector(policyState),
}));
vi.mock("@/store/auth", () => {
  const authState = {
    user: { id: "owner", username: "Me" },
    generation: 0,
    logout: () => {},
  };
  return {
    useAuth: Object.assign(
      (selector: (state: typeof authState) => unknown) => selector(authState),
      { getState: () => authState, subscribe: () => () => {} },
    ),
  };
});
const presenceListeners = new Set<() => void>();
function subscribePresence(listener: () => void) {
  presenceListeners.add(listener);
  return () => {
    presenceListeners.delete(listener);
  };
}
vi.mock("@/store/presence", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/store/presence")>()),
  usePresence: (selector: (state: typeof presenceState) => unknown) =>
    useSyncExternalStore(
      subscribePresence,
      () => selector(presenceState),
      () => selector(presenceState),
    ),
  usePresenceFor: (id: string) =>
    presenceState.map[id] ?? { online: false, last_seen_secs: null },
  groupPresenceLabel: () => "3 members · 0 known online",
}));
vi.mock("@/lib/theme", () => ({
  useTheme: (selector: (state: unknown) => unknown) =>
    selector({ theme: "dark", toggle: () => {} }),
}));
vi.mock("./HiddenContactsDialog", () => ({
  ContactContextMenu: ({ children }: { children: React.ReactNode }) => children,
}));
vi.mock("./CreateChannelDialog", () => ({
  CreateChannelDialog: () => null,
  TemporaryLauncher: () => null,
}));
vi.mock("./SearchDialog", () => ({ SearchDialog: () => null }));
vi.mock("./FollowUpList", () => ({ FollowUpList: () => null }));
vi.mock("./FilesTray", () => ({ FilesTray: () => null }));
vi.mock("./LinkDeviceDialog", () => ({ LinkDeviceDialog: () => null }));
vi.mock("./DiagnosticsDialog", () => ({ DiagnosticsDialog: () => null }));
vi.mock("./OfflineConnectDialog", () => ({ OfflineConnectDialog: () => null }));
vi.mock("./SettingsDialog", () => ({ SettingsDialog: () => null }));
vi.mock("./ProfileDialog", () => ({ ProfileDialog: () => null }));
vi.mock("./AboutDialog", () => ({ AboutDialog: () => null }));
vi.mock("@/components/GroupAvatar", () => ({
  GroupAvatar: ({ title }: { title: string }) =>
    createElement("span", {}, title),
}));

vi.mock("./useSerialPoll", () => ({ useSerialPoll: serialPoll }));
vi.mock("./sidebar/SidebarUtilities", () => ({ SidebarUtilities: () => null }));
import { Sidebar } from "./Sidebar";

function expectConversation(
  html: string,
  id: string,
  name: string,
  preview: string | null,
) {
  const row = html.match(
    new RegExp(`data-testid="conversation-row-${id}"[^>]*>(.*?)</button>`, "s"),
  );
  expect(row).not.toBeNull();
  expect(row?.[1]).toContain(name);
  if (preview === null)
    expect(row?.[1]).not.toMatch(/Online|Offline|Seen by this client/);
  else expect(row?.[1]).toContain(preview);
}

beforeEach(async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  chatState.groupOperations = {};
  chatState.renameChannel.mockReset().mockResolvedValue({ kind: "committed" });
  chatState.accounts = [
    { account_id: "alice", names: ["Alice"], device_count: 1 },
  ];
  chatState.channels = [];
  chatState.peers = [];
  chatState.messages = {
    "account:alice": [{ text: "See you on the LAN" }],
  };
  chatState.active = null;
  chatState.myAccountId = "my-account";
  chatState.ready = true;
  chatState.favorites = {};
  presenceState.map = { alice: { online: true, last_seen_secs: 0 } };
  policyState.contacts = {};
  policyState.loaded = true;
  await i18n.changeLanguage("en");
});

it("shows only a flag for pending follow-ups and returns to chats when the last one clears", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = (items: FollowUpSession["items"], failed = false) =>
    act(async () =>
      root.render(
        createElement(
          FollowUpContext.Provider,
          {
            value: {
              items,
              failed,
              keys: new Set(items?.map(markerKey)),
              busy: false,
              retry: vi.fn(),
              change: vi.fn(),
            },
          },
          createElement(Sidebar),
        ),
      ),
    );
  const toggle = () =>
    host.querySelector<HTMLButtonElement>('[data-testid="follow-ups-toggle"]');
  const chats = () =>
    host.querySelector<HTMLElement>('[data-testid="conversation-nav"]')!;
  const marked: FollowUpSession["items"] = [
    { kind: "account", target: "alice", message_id: "first" },
  ];
  try {
    await render(null);
    expect(toggle()).toBeNull();
    await render([]);
    expect(toggle()).toBeNull();
    await render(marked);
    expect(toggle()!.textContent).toBe("");
    expect(toggle()!.querySelector("svg")).not.toBeNull();
    expect(toggle()!.getAttribute("aria-label")).toBe("Follow-ups");
    await act(async () => toggle()!.click());
    expect(chats().hidden).toBe(true);
    await render([]);
    expect(toggle()).toBeNull();
    expect(chats().hidden).toBe(false);
    await render(marked);
    expect(toggle()!.getAttribute("aria-pressed")).toBe("false");
    expect(chats().hidden).toBe(false);
    await render(null, true);
    await act(async () => toggle()!.click());
    await render(null);
    expect(chats().hidden).toBe(true);
    await render([]);
    expect(chats().hidden).toBe(false);
    expect(toggle()).toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("folds eligible offline contacts and tracks presence, unread and session changes", async () => {
  chatState.accounts = ["alice", "pinned", "bob", "unknown", "retry"].map(
    (id) => ({
      account_id: id,
      names: [id],
      device_count: 1,
      contact_expires_at_ms:
        id === "unknown" || id === "pinned" || id === "retry" ? 123456 : null,
    }),
  );
  chatState.favorites = { pinned: { pinned: true, custom_alias: null } };
  presenceState.map = {
    alice: { online: false, last_seen_secs: 601 },
    bob: { online: true, last_seen_secs: 0 },
    retry: { online: false, last_seen_secs: 2, reconnect_expires_in_secs: 5 },
  };
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = () =>
    act(async () => {
      root.render(createElement(Sidebar));
    });
  const order = () =>
    Array.from(host.querySelectorAll<HTMLElement>("[data-conv-option]"), (el) =>
      el.dataset.testid?.replace("conversation-row-", ""),
    );
  const toggle = () =>
    host.querySelector<HTMLButtonElement>(
      '[data-testid="offline-contacts-toggle"]',
    )!;
  try {
    await render();
    expect(order()).toEqual(["pinned", "my-account", "bob", "retry"]);
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    expect(toggle().textContent).toContain("2 offline contacts");
    const group = host.querySelector<HTMLElement>(
      `[id="${toggle().getAttribute("aria-controls")}"]`,
    )!;
    expect(group.hidden).toBe(true);
    expect(
      host
        .querySelector('[data-testid="conversation-row-retry"]')!
        .compareDocumentPosition(toggle()) & Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
    expect(
      toggle().querySelector('[aria-label="2 unread messages"]'),
    ).not.toBeNull();
    await act(async () => toggle().click());
    expect(order()).toEqual([
      "pinned",
      "my-account",
      "bob",
      "retry",
      "alice",
      "unknown",
    ]);
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    expect(group.hidden).toBe(false);
    expect(group.querySelectorAll("[data-conv-option]")).toHaveLength(2);
    expect(
      toggle().querySelector('[aria-label="2 unread messages"]'),
    ).toBeNull();
    await act(async () => toggle().click());
    expect(group.hidden).toBe(true);
    expect(group.querySelector("[data-conv-option]")).toBeNull();
    expect(order()).toEqual(["pinned", "my-account", "bob", "retry"]);
    await act(async () => toggle().click());
    presenceState.map = {
      ...presenceState.map,
      alice: { online: true, last_seen_secs: 0 },
    };
    await render();
    expect(order()).toEqual([
      "pinned",
      "my-account",
      "alice",
      "bob",
      "retry",
      "unknown",
    ]);
    chatState.identityEpoch++;
    await render();
    expect(order()).not.toContain("unknown");
    expect(toggle().textContent).toBe("1 offline contact");
    policyState.contacts = { unknown: true };
    await render();
    expect(toggle()).toBeNull();
  } finally {
    chatState.identityEpoch = 1;
    await act(async () => root.unmount());
  }
});

it("keeps the contact list at its own scroll boundary", () => {
  const html = renderToStaticMarkup(createElement(Sidebar));
  const nav = html.match(/<nav[^>]*data-testid="conversation-nav"[^>]*>/u)?.[0];

  expect(nav).toContain("overscroll-none");
});

it("keeps previous-account history accessible outside the active group list", () => {
  chatState.channels = [
    {
      channel_id: "old",
      name: "Prior group",
      owner: "owner",
      member_count: 2,
      left: true,
      previous_account: "previous",
    },
    {
      channel_id: "current",
      name: "Current group",
      owner: "me",
      member_count: 2,
    },
  ];
  chatState.favorites.old = { pinned: true, custom_alias: null };
  const html = renderToStaticMarkup(createElement(Sidebar));
  expect(html).not.toContain('data-testid="conversation-row-old"');
  expect(html).toContain('data-testid="conversation-row-current"');
  const history = html.match(
    /<details([^>]*data-testid="previous-account-groups"[^>]*)>([\s\S]*?)<\/details>/u,
  );
  expect(history).not.toBeNull();
  expect(history?.[1]).not.toMatch(/\bopen(?:=|\s|$)/u);
  expect(history?.[2]).toContain("<button");
  expect(history?.[2]).toContain("Prior group");
});

it("waits for the runtime before starting optional network probes", () => {
  serialPoll.mockClear();
  chatState.ready = false;
  renderToStaticMarkup(createElement(Sidebar));
  expect(serialPoll.mock.calls.map(([enabled]) => enabled)).toEqual([
    false,
    false,
  ]);

  serialPoll.mockClear();
  chatState.ready = true;
  renderToStaticMarkup(createElement(Sidebar));
  expect(serialPoll.mock.calls.map(([enabled]) => enabled)).toEqual([
    true,
    true,
  ]);
});

it("keeps Message Yourself available without peers or loaded contacts", () => {
  chatState.accounts = [];
  policyState.loaded = false;
  policyState.contacts = { "my-account": true };
  const html = renderToStaticMarkup(createElement(Sidebar));
  expect(html).toContain('data-testid="conversation-row-my-account"');
  expect(html).toContain("Message Yourself");
  expect(html).not.toContain('data-testid="contact-profile-my-account"');
  expect(html).not.toContain('data-testid="conversation-actions-my-account"');
});

it("shows the personal conversation once even when its account is discovered", () => {
  chatState.accounts.push({
    account_id: "my-account",
    names: ["My other device"],
    device_count: 2,
  });
  const html = renderToStaticMarkup(createElement(Sidebar));
  expect(html.match(/data-testid="conversation-row-my-account"/g)).toHaveLength(
    1,
  );
  expect(html).toContain("Message Yourself");
});

it("replaces the personal row with the current runtime account", () => {
  chatState.myAccountId = "adopted-account";
  const html = renderToStaticMarkup(createElement(Sidebar));
  expect(html).toContain('data-testid="conversation-row-adopted-account"');
  expect(html).not.toContain('data-testid="conversation-row-my-account"');
  chatState.accounts.push({
    account_id: "adopted-account",
    names: ["Other device"],
    device_count: 1,
  });
  chatState.ready = false;
  expect(renderToStaticMarkup(createElement(Sidebar))).not.toContain(
    'data-testid="conversation-row-adopted-account"',
  );
});

it("shows a contact's latest message and unread count in the peer list", () => {
  const html = renderToStaticMarkup(createElement(Sidebar));

  expect(html).toContain('data-testid="conversation-row-alice"');
  expect(html).toContain("See you on the LAN");
  expectConversation(html, "alice", "Alice", "See you on the LAN");
  expect(html).toContain(">2</span>");
  expect(html).toContain('data-testid="contact-profile-alice"');
});

it("excludes a hidden contact from the visible peer list", () => {
  policyState.contacts = { alice: true };
  const html = renderToStaticMarkup(createElement(Sidebar));

  expect(html).not.toContain('data-testid="conversation-row-alice"');
  expect(html).not.toContain("See you on the LAN");
});

it("keeps a pinned active contact identifiable by its personal alias", () => {
  chatState.active = { kind: "account", id: "alice", name: "Ally" };
  chatState.favorites = { alice: { pinned: true, custom_alias: "Ally" } };
  const html = renderToStaticMarkup(createElement(Sidebar));

  expect(html).toContain('aria-current="true"');
  expectConversation(html, "alice", "Ally", "See you on the LAN");
  expect(html).toContain('aria-label="More Ally"');
});

it("uses an attachment name as the latest peer preview", () => {
  chatState.messages = {
    "account:alice": [{ file: { name: "project.pdf" } }],
  };
  const html = renderToStaticMarkup(createElement(Sidebar));

  expectConversation(html, "alice", "Alice", "project.pdf");
});

it("keeps empty contacts name-only and retains group member count", () => {
  chatState.messages = {};
  chatState.channels = [
    { channel_id: "group", name: "Study", owner: "me", member_count: 3 },
  ];
  const html = renderToStaticMarkup(createElement(Sidebar));

  expectConversation(html, "alice", "Alice", null);
  expectConversation(html, "group", "Study", "3 members · 0 known online");
});

it("shows a voice invite only on its group, keeps the local preview concealed, and clears the invite when calls are disabled", async () => {
  chatState.channels = [
    { channel_id: "study", name: "Study", owner: "me", member_count: 2 },
    { channel_id: "work", name: "Work", owner: "me", member_count: 2 },
  ];
  chatState.messages = {
    "channel:study": [{ id: "message", text: "Private meeting notes" }],
  };
  const host = document.createElement("div");
  const root = createRoot(host);
  const settings = useSettings.getState();
  settings.setCallsEnabled(true);
  try {
    await act(async () => root.render(createElement(Sidebar)));
    const row = host.querySelector('[data-testid="conversation-row-study"]')!;
    const joinLabel = i18n.t("groupVoice.join");
    expect(row.textContent).not.toContain(joinLabel);
    await act(async () => {
      useGroupVoice.setState({
        invites: {
          study: {
            group: "study",
            meeting: "meeting",
            host: "peer",
            expires: Date.now() + 120_000,
          },
        },
      });
    });
    expect(row.textContent).toContain(joinLabel);
    expect(row.textContent).toContain(i18n.t("protectedMessage.localLabel"));
    expect(row.innerHTML).not.toContain("Private meeting notes");
    const other = host.querySelector('[data-testid="conversation-row-work"]')!;
    expect(other.textContent).not.toContain(joinLabel);
    await act(async () => settings.setCallsEnabled(false));
    expect(row.textContent).not.toContain(joinLabel);
    expect(row.innerHTML).not.toContain("Private meeting notes");
  } finally {
    await act(async () => root.unmount());
    settings.setCallsEnabled(false);
  }
});

it("labels a recovered channel as an archive", () => {
  chatState.messages = {};
  chatState.channels = [
    {
      channel_id: "group",
      name: "Study",
      owner: "old-device",
      member_count: 3,
      archived: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(Sidebar));
  expectConversation(html, "group", "Study", "Archived channel");
});

it("keeps a hidden channel in a restore section instead of the active list", () => {
  chatState.channels = [
    { channel_id: "group", name: "Study", owner: "me", member_count: 2 },
  ];
  chatState.favorites = {
    group: { pinned: false, custom_alias: null, hidden: true },
  };
  const html = renderToStaticMarkup(createElement(Sidebar));
  expect(html).not.toContain('data-testid="conversation-row-group"');
  expect(html).toContain("Hidden channels (1)");
  expect(html).toContain("Restore");
});

it("shows a left channel status ahead of its last message", () => {
  chatState.channels = [
    {
      channel_id: "group",
      name: "Study",
      owner: "peer",
      member_count: 2,
      left: true,
    },
  ];
  chatState.messages = { "channel:group": [{ text: "Old message" }] };
  const html = renderToStaticMarkup(createElement(Sidebar));
  expectConversation(html, "group", "Study", "Left channel");
  expect(html).not.toContain("Old message");
});

it.each([80, 81])(
  "preserves account order, preview and navigation positions with %i contacts",
  (count) => {
    chatState.accounts = Array.from({ length: count }, (_, index) => ({
      account_id: `person-${index}`,
      names: [`Person ${index}`],
      device_count: 1,
    }));
    presenceState.map = Object.fromEntries(
      chatState.accounts.map((a) => [
        a.account_id,
        { online: true, last_seen_secs: 0 },
      ]),
    );
    chatState.channels = [
      { channel_id: "group", name: "Study", owner: "me", member_count: 3 },
    ];
    chatState.favorites = {
      "person-0": { pinned: true, custom_alias: "First" },
    };
    const html = renderToStaticMarkup(createElement(Sidebar));
    expect(html).toContain('data-nav-position="1"');
    expect(html).toContain(`data-nav-position="${count + 2}"`);
    expectConversation(html, "person-0", "First", null);
    expectConversation(html, "group", "Study", "3 members · 0 known online");
    expect(html.includes('data-testid="virtual-section"')).toBe(count === 81);
    expect(html.indexOf('conversation-row-person-1"')).toBeLessThan(
      html.indexOf('conversation-row-group"'),
    );
  },
);

it("does not reveal contact rows before the visibility policy has loaded", () => {
  policyState.loaded = false;
  try {
    const html = renderToStaticMarkup(createElement(Sidebar));
    expect(html).not.toContain('data-testid="conversation-row-alice"');
  } finally {
    policyState.loaded = true;
  }
});

it.each(["owner", "member"] as const)(
  "renders the latest message for a verified account %s despite a physical shared reference",
  (role) => {
    chatState.channels = [
      {
        channel_id: "group",
        name: "Study",
        owner: "source-device",
        member_count: 3,
        shared_reference: true,
        archived: true,
        left: true,
        pending_invite: true,
        account_access: {
          account_id: "my-account",
          role,
          execution: { kind: "waiting_for_device" },
        },
      },
    ];
    chatState.messages = {
      "channel:group": [{ text: "Latest group message" }],
    };
    const html = renderToStaticMarkup(createElement(Sidebar));
    expectConversation(html, "group", "Study", "Latest group message");
    expect(html).not.toContain("Shared group information");
  },
);
it("keeps unresolved account access ahead of an old group preview", () => {
  chatState.channels = [
    {
      channel_id: "group",
      name: "Study",
      owner: "source-device",
      member_count: 3,
      account_access: {
        account_id: "my-account",
        role: "unknown",
        execution: { kind: "reconciling" },
      },
    },
  ];
  chatState.messages = { "channel:group": [{ text: "Old group preview" }] };
  const html = renderToStaticMarkup(createElement(Sidebar));
  expectConversation(html, "group", "Study", "Updating group access…");
  expect(html).not.toContain("Old group preview");
});

it.each(["Save", "Enter"])("waits for rename via %s", async (via) => {
  chatState.channels = [
    {
      channel_id: "group",
      name: "Study",
      owner: "source",
      member_count: 3,
      shared_reference: true,
      account_access: {
        account_id: "my-account",
        role: "owner",
        execution: { kind: "waiting_for_device" },
      },
    },
  ];
  const status = {
    id: "rename-op",
    account_id: "my-account",
    group: "group",
    kind: "rename" as const,
    phase: { kind: "waiting_for_executor" as const },
    executions: [],
    committed_events: [],
    primary_event: null,
  };
  chatState.renameChannel.mockResolvedValueOnce({
    kind: "pending",
    id: "rename-op",
    status,
  });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(Sidebar)));
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="conversation-actions-group"]',
        )!
        .click(),
    );
    await act(async () =>
      document.body
        .querySelector<HTMLElement>(
          '[data-testid="conversation-rename-group"]',
        )!
        .click(),
    );
    const input = document.body.querySelector<HTMLInputElement>(
      'input[placeholder="Channel name"]',
    )!;
    expect(input).not.toBeNull();
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "Renamed");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const enter = (isComposing: boolean) =>
      act(async () => {
        input.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Enter",
            isComposing,
            bubbles: true,
          }),
        );
      });
    await enter(true);
    expect(chatState.renameChannel).not.toHaveBeenCalled();
    if (via === "Enter") await enter(false);
    else
      await act(async () =>
        [...document.body.querySelectorAll<HTMLButtonElement>("button")]
          .find((button) => button.textContent === "Save")!
          .click(),
      );
    expect(chatState.renameChannel).toHaveBeenCalledExactlyOnceWith(
      "group",
      "Renamed",
    );
    expect(document.body.textContent).toContain("your linked devices");
    expect(
      document.body.querySelector('input[placeholder="Channel name"]'),
    ).not.toBeNull();
    chatState.groupOperations["rename-op"] = {
      id: "rename-op",
      account_id: "my-account",
      group: "group",
      kind: "rename",
      stage: "observed",
      observation: 1,
      status: { ...status, phase: { kind: "committed" } },
    };
    await act(async () => root.render(createElement(Sidebar)));
    expect(
      document.body.querySelector('input[placeholder="Channel name"]'),
    ).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it.each(["my-account", "alice", "group"])(
  "uses a localized image preview for conversation %s",
  async (id) => {
    await i18n.changeLanguage("zh-Hans");
    chatState.channels = [
      { channel_id: "group", name: "Study", owner: "me", member_count: 3 },
    ];
    chatState.messages = {
      [`${id === "group" ? "channel" : "account"}:${id}`]: [
        { file: { name: "screenshot.png" } },
      ],
    };
    const html = renderToStaticMarkup(createElement(Sidebar));
    expectConversation(html, id, "", "[图片]");
    expect(html).not.toContain("screenshot.png");
  },
);

it.each([
  ["en", "[Video]"],
  ["zh-Hans", "[视频]"],
])(
  "summarizes a camera clip in a pinned group in %s",
  async (language, label) => {
    await i18n.changeLanguage(language);
    chatState.channels = [
      { channel_id: "group", name: "Study", owner: "me", member_count: 3 },
    ];
    chatState.favorites = {
      "channel:group": { pinned: true, custom_alias: null },
    };
    const name = "video-1797224700248.MOV";
    chatState.messages = { "channel:group": [{ file: { name, media: true } }] };
    const html = renderToStaticMarkup(createElement(Sidebar));
    expectConversation(html, "group", "", label);
    expect(html).not.toContain(name);
  },
);

it("shows own presence only for the current owner's confirmed visibility", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const dot = () =>
    host.querySelector('[data-testid="open-profile"] [role="status"]');
  const snapshot = {
    owner: "owner",
    version: 2,
    invisible: false,
    allowed_accounts: [],
  };
  try {
    usePrivacy.setState({
      owner: "other",
      loaded: true,
      snapshot: { ...snapshot, owner: "other" },
    });
    await act(async () => root.render(createElement(Sidebar)));
    expect(dot()).toBeNull();
    await act(async () =>
      usePrivacy.setState({ owner: "owner", loaded: false, snapshot: null }),
    );
    expect(dot()).toBeNull();
    await act(async () => usePrivacy.setState({ loaded: true, snapshot }));
    expect(dot()?.getAttribute("aria-label")).toBe("online");
    await act(async () =>
      usePrivacy.setState({ snapshot: { ...snapshot, invisible: true } }),
    );
    expect(dot()?.getAttribute("aria-label")).toBe("offline");
  } finally {
    await act(async () => root.unmount());
    usePrivacy.getState().reset();
  }
});

it("keeps the personal row on failure and restores keyboard focus after saving a retry", async () => {
  const original = useSettings.getState();
  const open = vi.spyOn(chatState, "open");
  chatState.active = { kind: "account", id: "my-account", name: "Me" };
  const save = vi
    .fn(async (collapsed: boolean) => {
      useSettings.setState({ personalCollapsed: collapsed });
    })
    .mockRejectedValueOnce(new Error("disk full"));
  useSettings.setState({
    owner: "owner",
    personalCollapsed: false,
    savePersonalCollapsed: save,
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const button = (id: string) =>
    host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
  const toggle = () => button("personal-toggle");
  try {
    await act(async () => root.render(createElement(Sidebar)));
    await act(async () => toggle().click());
    expect(host.textContent).toContain(i18n.t("sidebar.personalSaveFailed"));
    await act(async () => button("direct-messages-toggle").click());
    expect(host.textContent).toContain(i18n.t("sidebar.personalSaveFailed"));
    await act(async () => button("direct-messages-toggle").click());
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
    await act(async () => {
      toggle().focus();
      toggle().click();
    });
    expect(document.activeElement).toBe(toggle());
    expect(toggle().getAttribute("aria-expanded")).toBe("false");
    expect(host.textContent).not.toContain(
      i18n.t("sidebar.personalSaveFailed"),
    );
    await act(async () => button("direct-messages-toggle").click());
    expect(button("direct-messages-toggle").getAttribute("aria-expanded")).toBe(
      "false",
    );
    await act(async () => button("direct-messages-toggle").click());
    expect(button("personal-shortcut").getAttribute("aria-current")).toBe(
      "true",
    );
    await act(async () => button("personal-shortcut").click());
    expect(open).toHaveBeenCalledWith(
      expect.objectContaining({ id: "my-account" }),
    );
    await act(async () => toggle().click());
    expect(save.mock.calls).toEqual([[true], [true], [false]]);
    expect(toggle().getAttribute("aria-expanded")).toBe("true");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    open.mockRestore();
    useSettings.setState(original);
  }
});
it("keeps the unread review at its opening height while sources change", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const height = vi
    .spyOn(HTMLElement.prototype, "offsetHeight", "get")
    .mockReturnValue(340);
  try {
    await act(async () => root.render(createElement(Sidebar)));
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="unread-review-trigger"]',
        )!
        .click(),
    );
    const review = document.querySelector<HTMLElement>(
      '[data-testid="unread-review"]',
    )!;
    expect(review.style.height).toBe("340px");
    height.mockReturnValue(200);
    await act(async () => root.render(createElement(Sidebar)));
    expect(review.style.height).toBe("340px");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    height.mockRestore();
  }
});

it("retires disabled workspaces without replacing chat or hiding message favorites", async () => {
  const { DesktopWorkspaces } = await import("./DesktopWorkspaces");
  const original = useSettings.getState();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  original.installLocal({});
  const render = (active: "chat" | "forum") =>
    root.render(
      createElement(DesktopWorkspaces, {
        active,
        owner: "alice",
        go: vi.fn(),
        toggle: vi.fn(),
        wide: true,
        split: false,
        forum: createElement("div", { "data-post": "open" }),
        children: createElement("input", { "data-chat": "open" }),
      }),
    );
  try {
    await act(async () => render("chat"));
    const chat = host.querySelector("[data-chat]")!;
    expect(chat).not.toBeNull();
    await act(async () => render("forum"));
    await act(async () => render("chat"));
    expect(host.querySelector("[data-post]")).not.toBeNull();
    await act(async () =>
      original.installLocal({
        optional_features: {
          forum: false,
          drive: false,
          driveSharing: false,
          moments: false,
          status: false,
          remoteControl: false,
        },
      }),
    );
    expect(host.querySelector("[data-post]")).toBeNull();
    for (const key of ["forum", "drive", "moments"])
      expect(host.querySelector('[data-tool="' + key + '"]')).toBeNull();
    expect(host.querySelector('[data-tool="favorites"]')).not.toBeNull();
    expect(host.querySelector("[data-chat]")).toBe(chat);
    await act(async () => original.installLocal({}));
    expect(host.querySelector('[data-tool="drive"]')).not.toBeNull();
    expect(host.querySelector("[data-chat]")).toBe(chat);
  } finally {
    await act(async () => root.unmount());
    useSettings.setState(original);
    host.remove();
  }
});

it("adapts the rail without overriding explicit choices or hiding labels on touch", async () => {
  const { navigationDisplay, splitBounds } = await import("@/lib/chatLayout");
  expect(splitBounds(834)).toEqual({ min: 51, max: 52 });
  expect(splitBounds(1300)).toEqual({ min: 38, max: 62 });
  expect(navigationDisplay("auto", "small", false, true)).toBe("icons");
  expect(navigationDisplay("auto", "large", false, true)).toBe("labels");
  expect(navigationDisplay("auto", "large", true, true)).toBe("icons");
  expect(navigationDisplay("auto", "large", true, false)).toBe("labels");
  expect(navigationDisplay("auto", "touch", true, true)).toBe("labels");
  for (const mode of ["hidden", "labels", "icons"] as const)
    expect(navigationDisplay(mode, "small", true, true)).toBe(mode);
});

it("retains both panes and their drafts when folding, hiding and restoring the rail", async () => {
  const { DesktopWorkspaces } = await import("./DesktopWorkspaces");
  const original = useSettings.getState();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const go = vi.fn();
  const saveNavigation = vi.fn(
    async (patch: {
      workspace_navigation?: "labels" | "auto" | "icons" | "hidden";
    }) => {
      useSettings.setState({ navigationMode: patch.workspace_navigation });
      return true;
    },
  );
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  try {
    original.installLocal({});
    useSettings.setState({
      preferenceState: "loaded",
      navigationMode: "labels",
      saveNavigation,
    });
    await act(async () =>
      root.render(
        createElement(DesktopWorkspaces, {
          owner: "alice",
          active: "forum",
          go,
          toggle: vi.fn(),
          split: true,
          wide: true,
          forum: createElement("textarea"),
          children: createElement("input"),
        }),
      ),
    );
    const editor = host.querySelector("textarea")!;
    editor.value = "Reading notes";
    const chat = host.querySelector("input")!;
    chat.value = "Unsent";
    const rail = host.querySelector("nav")!;
    await act(async () =>
      rail
        .querySelector<HTMLButtonElement>('[aria-label="Collapse navigation"]')!
        .click(),
    );
    expect(rail.dataset.navigation).toBe("icons");
    const shortcut = (isComposing = false) =>
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          code: "KeyB",
          ctrlKey: true,
          shiftKey: true,
          isComposing,
          bubbles: true,
          cancelable: true,
        }),
      );
    await act(async () => {
      shortcut(true);
    });
    expect(rail.dataset.navigation).toBe("icons");
    await act(async () => {
      shortcut();
    });
    expect(rail.dataset.navigation).toBe("hidden");
    const trigger = rail.querySelector<HTMLButtonElement>(
      "[data-navigation-trigger]",
    )!;
    await act(async () => trigger.click());
    await act(async () => {
      document
        .querySelector<HTMLElement>(
          '[data-navigation-menu] [data-tool="forum"]',
        )!
        .dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            bubbles: true,
            cancelable: true,
          }),
        );
    });
    expect(document.querySelector("[data-navigation-menu]")).toBeNull();
    expect(go).not.toHaveBeenCalled();
    await act(async () => trigger.click());
    const flyout = document.querySelector("[data-navigation-menu]")!;
    expect(flyout.querySelector('[data-tool="drive"]')).not.toBeNull();
    await act(async () =>
      flyout.querySelector<HTMLButtonElement>('[data-tool="chat"]')!.click(),
    );
    expect(go).toHaveBeenCalledWith("chat");
    expect(document.querySelector("[data-navigation-menu]")).toBeNull();
    await act(async () => {
      shortcut();
    });
    expect(rail.dataset.navigation).toBe("icons");
    expect(host.querySelector("textarea")).toBe(editor);
    expect(host.querySelector("input")).toBe(chat);
    const listKey = () =>
      new KeyboardEvent("keydown", {
        code: "KeyB",
        ctrlKey: true,
        bubbles: true,
        cancelable: true,
      });
    const before = saveNavigation.mock.calls.length;
    await act(async () => {
      chat.dispatchEvent(listKey());
      editor.dispatchEvent(listKey());
    });
    expect(saveNavigation).toHaveBeenCalledTimes(before);
    await act(async () => {
      document.dispatchEvent(listKey());
    });
    expect(saveNavigation).toHaveBeenLastCalledWith({
      conversation_list_collapsed: true,
    });
    await act(async () =>
      useSettings.setState({
        navigationMode: "icons",
        workspaceOrder: ["favorites", "drive"],
      }),
    );
    expect(
      Array.from(rail.querySelectorAll("[data-tool]"), (el) =>
        el.getAttribute("data-tool"),
      ),
    ).toEqual(["chat", "favorites", "drive"]);
    await act(async () => trigger.click());
    expect(
      document.querySelector('[data-navigation-menu] [data-tool="forum"]'),
    ).not.toBeNull();
    expect(host.querySelector("textarea")).toBe(editor);
    expect(editor.value).toBe("Reading notes");
    expect(chat.value).toBe("Unsent");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useSettings.setState(original);
    vi.unstubAllGlobals();
  }
});

it("reorders pinned shortcuts without changing disabled features and resets both panes", async () => {
  const { NavigationPreferences } = await import("./WorkspaceNavigation");
  const original = useSettings.getState();
  const saveNavigation = vi.fn(async () => true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    useSettings.setState({
      saveNavigation,
      preferenceState: "loaded",
      conversationListCollapsed: true,
      workspaceOrder: ["forum", "moments", "drive"],
      local: {
        ...original.local,
        features: {
          ...original.local.features,
          forum: true,
          moments: false,
          drive: true,
        },
      },
    });
    await act(async () => root.render(createElement(NavigationPreferences)));
    const rows = host.querySelectorAll("fieldset > div");
    expect(rows).toHaveLength(3);
    await act(async () => rows[1].querySelector("button")!.click());
    expect(saveNavigation).toHaveBeenLastCalledWith({
      workspace_order: ["drive", "moments", "forum"],
    });
    await act(async () =>
      rows[0].querySelector<HTMLButtonElement>('[role="switch"]')!.click(),
    );
    expect(saveNavigation).toHaveBeenLastCalledWith({
      workspace_order: ["moments", "drive"],
    });
    await act(async () =>
      host.querySelector<HTMLButtonElement>("fieldset + button")!.click(),
    );
    expect(saveNavigation).toHaveBeenLastCalledWith({
      workspace_order: ["forum", "moments", "drive", "favorites"],
      conversation_list_collapsed: false,
      workspace_navigation: "auto",
      compact_split_navigation: true,
    });
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useSettings.setState(original);
  }
});

it.each([true, false])(
  "does not change rename scope while editing with initial management permission %s",
  async (can_manage) => {
    const channel = {
      channel_id: "group",
      name: "Study",
      owner: "source",
      member_count: 3,
      can_manage,
    };
    chatState.channels = [channel];
    chatState.setAlias.mockClear();
    const host = document.body.appendChild(document.createElement("div"));
    const root = createRoot(host);
    try {
      await act(async () => root.render(createElement(Sidebar)));
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            '[data-testid="conversation-actions-group"]',
          )!
          .click(),
      );
      await act(async () =>
        document
          .querySelector<HTMLElement>(
            '[data-testid="conversation-rename-group"]',
          )!
          .click(),
      );
      const input = document.querySelector<HTMLInputElement>(
        '[role="dialog"] input',
      )!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, "private draft");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      chatState.channels = [{ ...channel, can_manage: !can_manage }];
      await act(async () => root.render(createElement(Sidebar)));
      expect(document.body.textContent).toContain(
        i18n.t("workspace.renameScopeChanged"),
      );
      await act(async () => {
        input.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
        );
      });
      expect(chatState.setAlias).not.toHaveBeenCalled();
      expect(chatState.renameChannel).not.toHaveBeenCalled();
      expect(input.value).toBe("private draft");
    } finally {
      await act(async () => root.unmount());
      host.remove();
    }
  },
);

it("ignores route and roster order changes while tracking online accounts", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const commit = vi.fn();
  const alice = {
    user_id: "alice-phone",
    account_id: "alice",
    name: "Alice",
    addr: "local",
    post_office: false,
  };
  const bob = { ...alice, user_id: "bob", account_id: null, name: "Bob" };
  const count = () =>
    host
      .querySelector('[data-testid="lan-online-count"]')
      ?.getAttribute("aria-label");
  const publish = (peers: typeof chatState.peers) =>
    act(async () => {
      chatState.peers = peers;
      chatListeners.forEach((notify) => notify());
    });
  presenceState.map.bob = { online: true, last_seen_secs: 0 };
  chatState.peers = [alice, bob];
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "sidebar", onRender: commit },
          createElement(Sidebar),
        ),
      ),
    );
    expect(count()).toMatch(/2$/);
    commit.mockClear();
    for (let i = 0; i < 5; i++) {
      const routed = {
        ...alice,
        addr: String(i),
        directly_reachable: !!(i % 2),
      };
      await publish([routed, bob]);
      await publish([bob, routed]);
    }
    expect(commit).not.toHaveBeenCalled();
    await publish([alice, { ...bob, post_office: true }]);
    expect(count()).toMatch(/1$/);
    await publish([alice, { ...bob, account_id: "alice" }]);
    expect(count()).toMatch(/1$/);
    await publish([alice, bob]);
    expect(count()).toMatch(/2$/);
    // Session replacement can change self before a new roster arrives.
    chatState.myAccountId = "alice";
    await publish(chatState.peers);
    expect(count()).toMatch(/1$/);
  } finally {
    await act(async () => root.unmount());
  }
});

it("skips roster renewals but publishes changed labels and offline folds", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const commit = vi.fn();
  const update = (online: boolean, seconds: number) =>
    act(async () => {
      presenceState.map = {
        alice: {
          online,
          last_seen_secs: seconds,
          online_expires_in_secs: online ? 15 - seconds : undefined,
        },
      };
      presenceListeners.forEach((notify) => notify());
    });
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "sidebar", onRender: commit },
          createElement(Sidebar),
        ),
      ),
    );
    commit.mockClear();
    for (let i = 1; i <= 10; i++) await update(true, i);
    expect(commit).not.toHaveBeenCalled();
    const title = () =>
      host
        .querySelector('[data-testid="contact-profile-alice"]')
        ?.getAttribute("title");
    expect(title()).toBe("Online");
    await update(false, 540);
    expect(title()).toMatch(/^Offline/);
    const earlier = title();
    commit.mockClear();
    await update(false, 559);
    expect(commit).not.toHaveBeenCalled();
    await update(false, 600);
    expect(title()).not.toBe(earlier);
    await update(false, 601);
    expect(title()).toBeUndefined();
    await update(true, 0);
    expect(title()).toBe("Online");
  } finally {
    await act(async () => root.unmount());
  }
});

it("restores the reading row after inserts above it and falls back to pixels after removal", async () => {
  const { workspacePosition, restoreWorkspacePosition } =
    await import("@/lib/chatLayout");
  const pane = document.createElement("div");
  const row = document.createElement("div");
  row.dataset.readingRow = "file-42";
  pane.append(row);
  pane.scrollTop = 140;
  const owner = document.implementation.createHTMLDocument();
  owner.body.append(pane);
  Object.defineProperty(owner, "elementFromPoint", { value: () => row });
  let top = -8;
  row.getBoundingClientRect = () => new DOMRect(0, top, 100, 44);
  const saved = workspacePosition(pane);
  top += 90;
  restoreWorkspacePosition(pane, saved);
  expect(pane.scrollTop).toBe(230);
  row.remove();
  restoreWorkspacePosition(pane, saved);
  expect(pane.scrollTop).toBe(140);
});

it("keeps a global route failure independent of channel creation and updates", () => {
  chatState.compatibilityNotice = {
    reason: "unreachable",
    retryable: true,
    canChooseDifferentMembers: true,
  };
  try {
    const host = document.createElement("div");
    host.innerHTML = renderToStaticMarkup(createElement(Sidebar));
    const notice = host.querySelector('[data-testid="compatibility-summary"]')!;
    expect(notice.textContent).toContain(
      i18n.t("compatibility.status.unreachable"),
    );
    expect(notice.textContent).not.toContain(
      i18n.t("createChannel.checkForUpdate"),
    );
    expect(notice.textContent).not.toContain(
      i18n.t("createChannel.compatibility.unreachable"),
    );
  } finally {
    chatState.compatibilityNotice = null;
  }
});

it("retries alias failures without issuing a shared rename and restores the focused hidden channel", async () => {
  chatState.channels = [
    { channel_id: "group", name: "Study", owner: "other", member_count: 2 },
  ];
  chatState.favorites = {
    group: { pinned: false, custom_alias: null, hidden: true },
  };
  chatState.setAlias
    .mockReset()
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const render = () => act(async () => root.render(createElement(Sidebar)));
  const click = (id: string) =>
    act(async () =>
      document
        .querySelector<HTMLElement>('[data-testid="' + id + '"]')!
        .click(),
    );
  try {
    chatState.ready = false;
    await render();
    chatState.ready = true;
    await render();
    const restore = Array.from(host.querySelectorAll("button")).find(
      (button) => button.textContent === "Restore",
    )!;
    chatState.setChannelHidden.mockImplementationOnce(async () => {
      chatState.favorites = {};
    });
    await act(async () => {
      restore.focus();
      restore.click();
    });
    expect(chatState.setChannelHidden).toHaveBeenCalledWith("group", false);
    await render();
    expect(document.activeElement?.getAttribute("data-testid")).toBe(
      "conversation-row-group",
    );
    await click("conversation-actions-group");
    await click("conversation-rename-group");
    const input = document.querySelector<HTMLInputElement>(
      "[role=dialog] input",
    )!;
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "New alias");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const enter = () =>
      act(async () => {
        input.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
        );
      });
    for (let i = 0; i < 2; i++) {
      await enter();
      expect(
        document.querySelector("[role=dialog] [role=alert]")?.textContent,
      ).toContain(i18n.t("workspace.renameFailed"));
    }
    await enter();
    expect(chatState.setAlias).toHaveBeenLastCalledWith("group", "New alias");
    expect(input.isConnected).toBe(false);
    expect(chatState.renameChannel).not.toHaveBeenCalled();
    await click("open-profile");
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});
it("routes global compatibility actions through refresh, About and dismissal", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const about = vi.fn();
  window.addEventListener("mesh-talk:open-about", about);
  try {
    for (const reason of ["unreachable", "outdated"] as const) {
      chatState.compatibilityNotice = {
        reason,
        retryable: true,
        canChooseDifferentMembers: true,
      };
      await act(async () => root.render(createElement(Sidebar)));
      const notice = host.querySelector(
        '[data-testid="compatibility-summary"]',
      )!;
      for (const button of notice.querySelectorAll("button"))
        await act(async () => button.click());
    }
    expect(chatState.refreshRoster).toHaveBeenCalled();
    expect(about).toHaveBeenCalled();
    expect(chatState.setCompatibilityNotice).toHaveBeenCalledWith(null);
  } finally {
    window.removeEventListener("mesh-talk:open-about", about);
    chatState.compatibilityNotice = null;
    act(() => root.unmount());
    host.remove();
  }
});

it("keeps blank shared names out of the host and restores the originating row after cancel", async () => {
  chatState.channels = [
    { channel_id: "group", name: "Study", owner: "me", member_count: 2 },
  ];
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const click = (id: string) =>
    act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="' + id + '"]')!
        .click(),
    );
  const edit = async () => {
    await click("conversation-actions-group");
    await click("conversation-rename-group");
    return document.querySelector<HTMLInputElement>("[role=dialog] input")!;
  };
  const enter = (input: HTMLInputElement) =>
    act(async () => {
      input.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
      );
    });
  try {
    await act(async () => root.render(createElement(Sidebar)));
    const row = host.querySelector<HTMLElement>(
      "[data-testid=conversation-row-group]",
    )!;
    row.getClientRects = () =>
      [new DOMRect(0, 0, 100, 20)] as unknown as DOMRectList;
    const input = await edit();
    await enter(input);
    expect(chatState.renameChannel).not.toHaveBeenCalled();
    expect(input.isConnected).toBe(false);
    await vi.waitFor(() => expect(document.activeElement).toBe(row));
    const blank = await edit();
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(blank, " ");
      blank.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await enter(blank);
    expect(blank.isConnected).toBe(true);
    expect(chatState.renameChannel).not.toHaveBeenCalled();
    await act(async () =>
      [...document.querySelectorAll<HTMLButtonElement>("[role=dialog] button")]
        .find((b) => b.textContent === "Cancel")!
        .click(),
    );
    expect(blank.isConnected).toBe(false);
    const last = await edit();
    await act(async () => {
      last.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(last.isConnected).toBe(false);
  } finally {
    act(() => root.unmount());
    host.remove();
  }
});
it("retires the confirmation for deleting a left group when account scope changes", async () => {
  chatState.channels = [
    {
      channel_id: "group",
      name: "Study",
      owner: "other",
      member_count: 2,
      left: true,
    },
  ];
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const render = () => act(async () => root.render(createElement(Sidebar)));
  try {
    await render();
    for (const action of ["actions", "delete"])
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>(
            '[data-testid="conversation-' + action + '-group"]',
          )!
          .click(),
      );
    const dialog = document.querySelector("[role=dialog]")!;
    expect(dialog.textContent).toContain("Study");
    chatState.myAccountId = "replacement";
    await render();
    expect(dialog.isConnected).toBe(false);
  } finally {
    act(() => root.unmount());
    host.remove();
    chatState.myAccountId = "my-account";
  }
});
it("does not steal focus when a hidden group returns after a failed restoration", async () => {
  chatState.channels = [
    { channel_id: "group", name: "Study", owner: "other", member_count: 2 },
  ];
  chatState.favorites = {
    group: { pinned: false, custom_alias: null, hidden: true },
  };
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host),
    other = document.body.appendChild(document.createElement("button"));
  const render = () => act(async () => root.render(createElement(Sidebar)));
  try {
    await render();
    const button = [...host.querySelectorAll("button")].find(
      (b) => b.textContent === "Restore",
    )!;
    await act(async () => button.click());
    await act(async () => {
      button.focus();
      button.click();
    });
    expect(button.isConnected).toBe(true);
    chatState.setChannelHidden.mockImplementationOnce(async () => {
      chatState.favorites = {};
      other.focus();
    });
    await act(async () => button.click());
    await render();
    expect(document.activeElement).toBe(other);
  } finally {
    act(() => root.unmount());
    host.remove();
    other.remove();
  }
});

it("moves unread focus to a neighboring clear button or the results after the last row", async () => {
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const initial = chatState.unread;
  const render = () => act(async () => root.render(createElement(Sidebar)));
  const clear = (key: string) =>
    document.querySelector<HTMLButtonElement>(
      '[data-testid="clear-unread-' + key + '"]',
    )!;
  try {
    chatState.unread = { ...initial, ["account:" + chatState.myAccountId]: 3 };
    chatState.pendingUnknownUnread = { stranger: 1 };
    await render();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          "[data-testid=unread-review-trigger]",
        )!
        .click(),
    );
    const me = "account:" + chatState.myAccountId;
    expect(clear(me).getAttribute("aria-label")).toContain(
      i18n.t("personal.title"),
    );
    await act(async () => clear(me).click());
    expect(chatState.markConversationRead).toHaveBeenCalledWith(me);
    expect(document.activeElement).toBe(clear("pending:stranger"));
    chatState.unread = initial;
    await render();
    await act(async () => clear("pending:stranger").click());
    expect(chatState.dismissPendingUnread).toHaveBeenCalledWith("stranger");
    expect(document.activeElement).toBe(clear("account:alice"));
    chatState.pendingUnknownUnread = {};
    await render();
    await act(async () => clear("account:alice").click());
    expect(document.activeElement).toBe(
      document.querySelector("[data-unread-results]"),
    );
  } finally {
    act(() => root.unmount());
    host.remove();
    chatState.unread = initial;
    chatState.pendingUnknownUnread = {};
  }
});
it("keeps refresh failure local, retries, and ignores a rejection after ownership retires", async () => {
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const refresh = () =>
    act(async () =>
      [
        ...document.querySelectorAll<HTMLButtonElement>(
          "[data-testid=unread-review] button",
        ),
      ]
        .find((b) => b.textContent === i18n.t("unread.refresh"))!
        .click(),
    );
  try {
    await act(async () => root.render(createElement(Sidebar)));
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          "[data-testid=unread-review-trigger]",
        )!
        .click(),
    );
    const review = document.querySelector("[data-testid=unread-review]")!;
    chatState.refreshRoster
      .mockReset()
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(undefined);
    await refresh();
    expect(review.textContent).toContain(i18n.t("unread.refreshFailed"));
    await refresh();
    expect(review.textContent).not.toContain(i18n.t("unread.refreshFailed"));
    chatState.ownershipCurrent = false;
    await refresh();
    expect(chatState.refreshRoster).toHaveBeenCalledTimes(2);
    chatState.ownershipCurrent = true;
    chatState.refreshRoster.mockImplementationOnce(async () => {
      chatState.ownershipCurrent = false;
      throw new Error("retired");
    });
    await refresh();
    expect(review.textContent).not.toContain(i18n.t("unread.refreshFailed"));
  } finally {
    act(() => root.unmount());
    host.remove();
    chatState.ownershipCurrent = true;
    chatState.refreshRoster.mockReset();
  }
});

it.each([
  [false, "hidden"],
  [false, "minimized"],
  [true, "hidden"],
] as const)(
  "only moves changed rows and closes gaps with reduced motion %s across a %s window",
  async (reduced, reason) => {
    const visibility = vi
      .spyOn(document, "visibilityState", "get")
      .mockReturnValue("visible");
    const minimized = vi
      .spyOn(nativeVisibility, "isNativeWindowMinimized")
      .mockReturnValue(false);
    const listeners = new Set<() => void>();
    const subscribe = vi
      .spyOn(nativeVisibility, "subscribeNativeWindowMinimized")
      .mockImplementation((notify) => {
        listeners.add(notify);
        return () => {
          listeners.delete(notify);
        };
      });
    const pause = (paused: boolean) =>
      act(async () => {
        if (reason === "hidden") {
          visibility.mockReturnValue(paused ? "hidden" : "visible");
          document.dispatchEvent(new Event("visibilitychange"));
        } else {
          minimized.mockReturnValue(paused);
          for (const notify of listeners) notify();
        }
      });
    vi.stubGlobal("matchMedia", () => ({
      matches: reduced,
      addEventListener: vi.fn(),
      removeEventListener: vi.fn(),
    }));
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const render = () =>
      act(async () => {
        root.render(createElement(Sidebar));
      });
    const animated: string[] = [];
    const cancel = vi.fn();
    const original = HTMLElement.prototype.animate;
    HTMLElement.prototype.animate = function () {
      animated.push(this.dataset.layoutKey!);
      return {
        cancel,
        finished: new Promise(() => {}),
      } as unknown as Animation;
    };
    const measure = vi
      .spyOn(HTMLElement.prototype, "getBoundingClientRect")
      .mockImplementation(function (this: HTMLElement) {
        const rows = Array.from(host.querySelectorAll("[data-layout-key]"));
        return this.dataset.testid === "conversation-nav"
          ? new DOMRect(0, 0, 284, 600)
          : new DOMRect(
              0,
              rows
                .slice(0, rows.indexOf(this))
                .reduce(
                  (top, row) =>
                    top +
                    (row.getAttribute("data-layout-key") === "offline"
                      ? 36
                      : 56),
                  0,
                ),
              284,
              56,
            );
      });
    try {
      const bob = { account_id: "bob", names: ["Bob"], device_count: 1 };
      chatState.accounts = [bob, ...chatState.accounts];
      const live = { online: true, last_seen_secs: 0 };
      const away = { online: false, last_seen_secs: 650 };
      presenceState.map = { alice: live, bob: away };
      await render();
      const nav = host.querySelector<HTMLElement>(
        '[data-testid="conversation-nav"]',
      )!;
      Object.defineProperty(nav, "clientHeight", { value: 600 });
      const option = (id: string) =>
        host.querySelector<HTMLButtonElement>(
          `[data-testid="conversation-row-${id}"]`,
        )!;
      const alice = option("alice");
      alice.focus();
      chatState.accounts = [...chatState.accounts];
      await render();
      expect(animated).toEqual([]);
      expect(measure.mock.instances).not.toContain(nav);
      presenceState.map = { alice: live, bob: live };
      await render();
      expect(option("alice")).toBe(alice);
      expect(document.activeElement).toBe(alice);
      expect(animated).toEqual(
        reduced ? [] : ["account:bob", "account:alice", "channels"],
      );
      animated.length = 0;
      presenceState.map = { alice: live, bob: away };
      option("bob").focus();
      await render();
      expect(option("bob")).toBeNull();
      expect(document.activeElement).toBe(
        host.querySelector('[data-testid="offline-contacts-toggle"]'),
      );
      expect(animated).toEqual(
        reduced ? [] : ["account:alice", "offline", "channels"],
      );
      await render();
      expect(option("alice")).toBe(alice);

      // Hide with animations still running and without a new layout commit.
      animated.length = 0;
      measure.mockClear();
      await pause(true);
      expect(cancel).toHaveBeenCalledTimes(reduced ? 0 : 6);
      presenceState.map = { alice: live, bob: live };
      await render();
      option("bob").focus();
      presenceState.map = { alice: live, bob: away };
      await render();
      expect(document.activeElement).toBe(
        host.querySelector('[data-testid="offline-contacts-toggle"]'),
      );
      expect(measure.mock.instances).not.toContain(nav);
      expect(animated).toEqual([]);

      await pause(false);
      await render();
      expect(animated).toEqual([]);
      presenceState.map = { alice: live, bob: live };
      await render();
      expect(animated).toEqual(
        reduced ? [] : ["account:bob", "account:alice", "channels"],
      );
    } finally {
      await act(async () => root.unmount());
      host.remove();
      if (original) HTMLElement.prototype.animate = original;
      else Reflect.deleteProperty(HTMLElement.prototype, "animate");
      measure.mockRestore();
      subscribe.mockRestore();
      minimized.mockRestore();
      visibility.mockRestore();
      vi.unstubAllGlobals();
    }
    expect(cancel).toHaveBeenCalledTimes(reduced ? 0 : 9);
  },
);
