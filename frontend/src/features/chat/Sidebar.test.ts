// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { usePrivacy } from "@/store/privacy";
import { useSettings } from "@/store/settings";
import { useGroupVoice } from "@/store/groupVoice";

const presenceState = vi.hoisted(() => ({
  map: {} as import("@/lib/types").PresenceMap,
}));

const { chatState, policyState, serialPoll } = vi.hoisted(() => ({
  serialPoll: vi.fn(),
  chatState: {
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
    peers: [],
    favorites: {} as Record<
      string,
      { pinned: boolean; custom_alias: string | null; hidden?: boolean }
    >,
    togglePinned: () => {},
    setChannelHidden: () => {},
    setAlias: () => {},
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

vi.mock("@/store/chat", () => ({
  useChat: (selector: (state: typeof chatState) => unknown) =>
    selector(chatState),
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
vi.mock("@/store/presence", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/store/presence")>()),
  usePresence: (selector: (state: typeof presenceState) => unknown) =>
    selector(presenceState),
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
