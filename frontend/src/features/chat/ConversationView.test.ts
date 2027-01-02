import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useSettings } from "@/store/settings";
import { useDrafts } from "@/store/drafts";
import type { ChannelMemberInfo, PeerInfo } from "@/lib/types";

const { authState, voiceEntry } = vi.hoisted(() => ({
  authState: {
    user: null as { id: string; display_name: string; username: string } | null,
    generation: 0,
  },
  voiceEntry: vi.fn(
    (_props: {
      memberDevices: () => Pick<PeerInfo, "user_id" | "account_id">[];
    }) => null,
  ),
}));

const { chatState, policyState } = vi.hoisted(() => ({
  chatState: {
    active: null as import("@/store/chat").Conversation | null,
    accounts: [] as Array<{ account_id: string }>,
    channels: [] as import("@/lib/types").ChannelInfo[],
    favorites: {},
    peers: [] as PeerInfo[],
    members: [] as ChannelMemberInfo[],
    loading: false,
    messages: {},
    historyError: null as string | null,
    historyFailure: null as string | null,
    reactions: {},
    groupOperations: {} as Record<
      string,
      import("@/store/accountGroupOperations").GroupOperationTicket
    >,
    deleted: {},
    searchTarget: null,
    expiryNow: Date.now(),
    unreadIds: {},
    lateUnreadIds: {},
    overflowUnread: {},
    reception: {},
    markMessagesViewed: vi.fn(),
    runEpoch: 0,
    identityEpoch: 0,
    myId: "local-device",
    myAccountId: "local-account",
    ready: true,
    bootFailed: false,
  },
  policyState: {
    contacts: {} as Record<string, { hidden: boolean }>,
    loaded: true,
    error: null as "load" | "save" | null,
  },
}));

vi.mock("@/store/settings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/store/settings")>();
  return {
    ...actual,
    useSettings: Object.assign(
      (
        selector: (
          state: ReturnType<typeof actual.useSettings.getState>,
        ) => unknown,
      ) => selector(actual.useSettings.getState()),
      actual.useSettings,
    ),
  };
});
vi.mock("@/store/drafts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/store/drafts")>();
  return {
    ...actual,
    useDrafts: Object.assign(
      (
        selector: (
          state: ReturnType<typeof actual.useDrafts.getState>,
        ) => unknown,
      ) => selector(actual.useDrafts.getState()),
      actual.useDrafts,
    ),
  };
});
vi.mock("@/store/chat", () => ({
  useChat: Object.assign(
    (selector: (state: typeof chatState) => unknown) => selector(chatState),
    { getState: () => chatState },
  ),
  convKey: (conv: { kind: string; id: string }) => `${conv.kind}:${conv.id}`,
  displayName: (_favorites: unknown, _id: string, name: string) => name,
  captureChatOwnership: () => ({ current: () => true }),
}));
vi.mock("@/store/auth", () => {
  return {
    useAuth: Object.assign(
      (selector: (state: typeof authState) => unknown) => selector(authState),
      { getState: () => authState, subscribe: () => () => {} },
    ),
  };
});
vi.mock("./GroupVoiceControls", () => ({ GroupVoiceEntry: voiceEntry }));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: (selector: (state: typeof policyState) => unknown) =>
    selector(policyState),
}));
vi.mock("@/lib/motion", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/motion")>()),
  useMotionOK: () => false,
}));
vi.mock("./DiagnosticsDialog", () => ({
  DiagnosticsDialog: () => null,
}));
vi.mock("./LinkDeviceDialog", () => ({ LinkDeviceDialog: () => null }));
vi.mock("./HiddenContactsDialog", () => ({
  HiddenContactsDialog: () => createElement("button", null, "Manage"),
}));
vi.mock("./PendingChannelInvite", () => ({
  PendingChannelInvite: () =>
    createElement("div", { "data-testid": "pending-invite" }),
}));
vi.mock("./ConversationHeaders", () => ({
  ChannelHeader: () => createElement("header", null, "Group"),
  ConversationBio: () => null,
  DmHeader: () => null,
  PersonalHeader: () => null,
}));

import { ConversationView } from "./ConversationView";

it("explains previous-account history without offering its pending invitation", () => {
  chatState.active = { kind: "channel", id: "old", name: "Prior group" };
  chatState.channels = [
    {
      channel_id: "old",
      name: "Prior group",
      owner: "owner",
      member_count: 2,
      previous_account: "previous",
      pending_invite: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(ConversationView));
  expect(html).not.toContain('data-testid="pending-invite"');
  expect(html).toContain(i18n.t("conversation.previousAccountChannelHint"));
  expect(html).toContain(i18n.t("conversation.previousAccountEmpty"));
  expect(html).not.toContain(i18n.t("redesign.emptyConversation"));
});

it("does not count a previous account's history as a current conversation", () => {
  chatState.channels = [
    {
      channel_id: "old",
      name: "Prior group",
      owner: "owner",
      member_count: 2,
      previous_account: "previous",
      left: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(ConversationView));
  expect(html).toContain(i18n.t("redesign.noPeersTitle"));
  expect(html).not.toContain(i18n.t("conversation.noneSelectedTitle"));
});

it.each(["left", "archived", "dissolved"] as const)(
  "does not offer invitation actions for an unavailable %s group",
  (state) => {
    chatState.active = {
      kind: "channel",
      id: "previous",
      name: "Historical group",
    };
    chatState.channels = [
      {
        channel_id: "previous",
        name: "Historical group",
        owner: "owner",
        member_count: 2,
        pending_invite: true,
        [state]: true,
      },
    ];
    const html = renderToStaticMarkup(createElement(ConversationView));
    expect(html).not.toContain('data-testid="pending-invite"');
    expect(html).toContain('role="status"');
  },
);

it("retains invitation actions for a current pending group", () => {
  chatState.active = {
    kind: "channel",
    id: "invited",
    name: "Current invitation",
  };
  chatState.channels = [
    {
      channel_id: "invited",
      name: "Current invitation",
      owner: "owner",
      member_count: 2,
      pending_invite: true,
    },
  ];
  expect(renderToStaticMarkup(createElement(ConversationView))).toContain(
    'data-testid="pending-invite"',
  );
});

it.each(["unknown", "invited", "left", "dissolved"])(
  "does not offer group voice to a %s account",
  (role) => {
    authState.user = { id: "local", display_name: "Local", username: "local" };
    chatState.active = { kind: "channel", id: "group", name: "Group" };
    chatState.channels = [
      {
        channel_id: "group",
        name: "Group",
        owner: "remote",
        member_count: 3,
        account_access: { role },
      },
    ] as typeof chatState.channels;
    renderToStaticMarkup(createElement(ConversationView));
    expect(voiceEntry).not.toHaveBeenCalled();
  },
);

it("starts group voice with direct or office-reachable accepted member devices", () => {
  authState.user = { id: "local", display_name: "Local", username: "local" };
  chatState.active = { kind: "channel", id: "group", name: "Group" };
  chatState.channels = [
    {
      channel_id: "group",
      name: "Group",
      owner: "local-device",
      member_count: 3,
    },
  ];
  chatState.members = [
    { user_id: "legacy", name: "Legacy" },
    { user_id: "old-device", name: "Member", account_id: "member" },
    {
      user_id: "pending",
      name: "Pending",
      account_id: "invitee",
      pending: true,
    },
  ];
  renderToStaticMarkup(createElement(ConversationView));
  expect(voiceEntry).toHaveBeenCalledOnce();
  const { memberDevices } = voiceEntry.mock.calls[0][0];
  const peer = (user_id: string, account_id: string | null): PeerInfo => ({
    user_id,
    account_id,
    addr: "127.0.0.1:47474",
    name: user_id,
    post_office: false,
  });
  chatState.peers = [
    peer("legacy", null),
    peer("new-device", "member"),
    {
      ...peer("remote", "member"),
      directly_reachable: false,
      relay_call_available: true,
    },
    {
      ...peer("remote-pending", "invitee"),
      directly_reachable: false,
      relay_call_available: true,
    },
    peer("pending", "invitee"),
    { ...peer("old-device", "member"), directly_reachable: false },
    { ...peer("relay", "member"), post_office: true },
    peer("other", null),
  ];
  expect(memberDevices()).toEqual([
    { user_id: "legacy", account_id: null },
    { user_id: "new-device", account_id: "member" },
    { user_id: "remote", account_id: "member" },
  ]);
});

beforeEach(async () => {
  useSettings.setState({ preferenceState: "loaded" });
  useDrafts.setState({
    owner: null,
    generation: 0,
    loaded: true,
    texts: {},
    protections: {},
    pending: {},
  });
  chatState.active = null;
  chatState.loading = false;
  chatState.messages = {};
  chatState.historyError = null;
  chatState.historyFailure = null;
  chatState.groupOperations = {};
  chatState.accounts = [];
  chatState.channels = [];
  chatState.peers = [];
  chatState.members = [];
  authState.user = null;
  voiceEntry.mockClear();
  chatState.ready = true;
  chatState.bootFailed = false;
  policyState.contacts = {};
  policyState.loaded = true;
  policyState.error = null;
  await i18n.changeLanguage("en");
});

it("offers connection guidance when no conversation exists", () => {
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).toContain(i18n.t("redesign.noPeersTitle"));
  expect(html).toContain(i18n.t("redesign.noPeersBody"));
  expect(html).toContain(i18n.t("redesign.connectionHelp"));
  expect(html).toContain(i18n.t("redesign.connectToSomeone"));
});

it("prompts for a selection when a conversation exists", () => {
  chatState.accounts = [{ account_id: "alice" }];
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).toContain(i18n.t("conversation.noneSelectedTitle"));
  expect(html).toContain(i18n.t("conversation.noneSelectedDesc"));
  expect(html).not.toContain(i18n.t("redesign.connectionHelp"));
});

it("offers restoration when every contact is hidden", () => {
  chatState.accounts = [{ account_id: "alice" }];
  policyState.contacts = { alice: { hidden: true } };
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).toContain(i18n.t("contactVisibility.allHidden"));
  expect(html).toContain("Manage");
  expect(html).not.toContain(i18n.t("redesign.noPeersTitle"));
});

it("waits for an account before offering contact recovery", () => {
  authState.user = null;
  policyState.loaded = false;
  policyState.error = "load";
  const html = renderToStaticMarkup(createElement(ConversationView));
  expect(html).toContain(i18n.t("contactVisibility.initializing"));
  expect(html).not.toContain(i18n.t("contactVisibility.retry"));
  expect(html).not.toContain(i18n.t("redesign.noPeersTitle"));
});

it("shows contact-policy failure before claiming no peers", () => {
  authState.user = { id: "local", display_name: "Local", username: "local" };
  policyState.loaded = false;
  policyState.error = "load";
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).toContain(i18n.t("contactVisibility.loadError"));
  expect(html).toContain(i18n.t("contactVisibility.retry"));
  expect(html).not.toContain(i18n.t("redesign.noPeersTitle"));
});

it("shows the unlock state while the node is starting", () => {
  chatState.ready = false;
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).toContain("unlock-orbit");
  expect(html).toContain(i18n.t("conversation.unlockingTitle"));
  expect(html).not.toContain(i18n.t("redesign.connectionHelp"));
});

it("replaces the unlock orbit with recovery when startup fails", () => {
  chatState.ready = false;
  chatState.bootFailed = true;
  const html = renderToStaticMarkup(createElement(ConversationView));

  expect(html).not.toContain("unlock-orbit");
  expect(html).toContain("Couldn’t start Mesh-Talk");
  expect(html).toContain(i18n.t("diagnostics.revealLogs"));
  expect(html).not.toContain(i18n.t("conversation.unlockingTitle"));
});

it("only shows history placeholders until real messages are available", () => {
  chatState.active = { kind: "channel", id: "group", name: "Group" };
  chatState.loading = true;
  const pending = renderToStaticMarkup(createElement(ConversationView));
  expect(pending).toContain("history-skeleton");
  expect(pending).toContain(i18n.t("redesign.loadingHistory"));
  chatState.messages = {
    "channel:group": [{ id: "kept", text: "Hello", at: 1 }],
  };
  const cached = renderToStaticMarkup(createElement(ConversationView));
  expect(cached).not.toContain("history-skeleton");
  expect(cached).toContain('role="log"');
});

it.each(["loading", "failed"] as const)(
  "guards sending while saved expiry preferences are %s",
  (preferenceState) => {
    chatState.active = { kind: "account", id: "alice", name: "Alice" };
    useSettings.setState({ preferenceState });
    const html = renderToStaticMarkup(createElement(ConversationView));
    expect(html).not.toContain("<textarea");
    if (preferenceState === "failed")
      expect(html).toContain(i18n.t("common.retry"));
  },
);

it.each(["owner", "member"] as const)(
  "renders the real composer for a shared account %s while its signer is unavailable",
  (role) => {
    chatState.active = { kind: "channel", id: "shared", name: "Study" };
    chatState.channels = [
      {
        channel_id: "shared",
        name: "Study",
        owner: "source-device",
        member_count: 2,
        shared_reference: true,
        pending_invite: true,
        left: true,
        archived: true,
        account_access: {
          account_id: "local-account",
          role,
          execution: { kind: "waiting_for_device" },
        },
      },
    ];
    const html = renderToStaticMarkup(createElement(ConversationView));
    expect(html).toContain("<textarea");
    expect(html).not.toContain('data-testid="pending-invite"');
    expect(html).not.toContain(i18n.t("conversation.sharedReferenceHint"));
  },
);
it("renders invitation actions from the account role despite an absent physical invitation", () => {
  chatState.active = { kind: "channel", id: "shared", name: "Study" };
  chatState.channels = [
    {
      channel_id: "shared",
      name: "Study",
      owner: "source-device",
      member_count: 2,
      shared_reference: true,
      pending_invite: false,
      account_access: {
        account_id: "local-account",
        role: "invited",
        execution: { kind: "via_device", device_id: "source-device" },
      },
    },
  ];
  const html = renderToStaticMarkup(createElement(ConversationView));
  expect(html).toContain('data-testid="pending-invite"');
  expect(html).not.toContain("<textarea");
});
it.each(["left", "dissolved", "unknown"] as const)(
  "does not render a composer when the account role is %s",
  (role) => {
    chatState.active = { kind: "channel", id: "shared", name: "Study" };
    chatState.channels = [
      {
        channel_id: "shared",
        name: "Study",
        owner: "source-device",
        member_count: 2,
        account_access: {
          account_id: "local-account",
          role,
          execution: { kind: "reconciling" },
        },
      },
    ];
    const html = renderToStaticMarkup(createElement(ConversationView));
    expect(html).not.toContain("<textarea");
    expect(html).toContain('role="status"');
  },
);

it.each(["file", "reaction", "recall"] as const)(
  "shows pending %s controls only for recalls in the conversation",
  (kind) => {
    chatState.active = { kind: "channel", id: "group", name: "Group" };
    chatState.channels = [
      {
        channel_id: "group",
        name: "Group",
        owner: "sibling",
        member_count: 2,
        shared_reference: true,
        account_access: {
          account_id: "local-account",
          role: "member",
          execution: { kind: "waiting_for_device" },
        },
      },
    ];
    chatState.groupOperations = {
      original: {
        id: "original",
        account_id: "local-account",
        group: "group",
        kind,
        recallTarget: kind === "recall" ? "target-12345678" : undefined,
        stage: "observed",
        observation: 1,
        status: {
          id: "original",
          account_id: "local-account",
          group: "group",
          kind,
          phase: { kind: "waiting_for_executor" },
          executions: [],
          committed_events: [],
          primary_event: null,
        },
      },
    };
    const html = renderToStaticMarkup(createElement(ConversationView));
    if (kind === "recall") {
      expect(html).toContain("Recall message");
      expect(html).toContain("12345678");
      expect(html).toContain("Waiting for one of your linked devices");
      expect(html).toContain("Request cancellation");
      return;
    }
    expect(html).not.toContain("Recall message");
    expect(html).not.toContain("Waiting for one of your linked devices");
    expect(html).not.toContain("Request cancellation");
    expect(html).not.toContain("Technical details");
    expect(chatState.groupOperations.original.id).toBe("original");
    expect(html).not.toContain("The account action completed");
  },
);

it("keeps pending group files inside the virtual log without a second upload tray", () => {
  chatState.active = { kind: "channel", id: "group", name: "Group" };
  chatState.channels = [
    { channel_id: "group", owner: "local", name: "Group", member_count: 3 },
  ];
  const photo = {
    id: null,
    fromMe: true,
    pending: true,
    file: { name: "photo.jpg" },
    wallClock: 1000,
  };
  chatState.messages = {
    "channel:group": [
      { ...photo, clientId: "first" },
      { ...photo, clientId: "second" },
      {
        ...photo,
        clientId: "private",
        protection: {},
        file: { name: "private.jpg" },
      },
      { ...photo, clientId: "failed", failed: true },
      { ...photo, clientId: "committed", id: "event" },
    ],
  };
  const html = renderToStaticMarkup(createElement(ConversationView));
  expect(html).not.toContain('data-testid="group-upload"');
  expect(html).toContain('role="log"');
  expect(html).not.toContain("File details pending");
  expect(html).not.toContain("private.jpg");
});

it.each([
  ["pending", "redesign.historyPending"],
  ["busy", "redesign.historyBusy"],
  ["failed", "redesign.historyRefreshFailed"],
] as const)(
  "keeps %s group refresh notices outside a populated log",
  (failure, notice) => {
    chatState.active = { kind: "channel", id: "group", name: "Group" };
    chatState.historyError = "channel:group";
    chatState.historyFailure = failure;
    const empty = renderToStaticMarkup(createElement(ConversationView));
    expect(empty).toContain('role="alert"');
    expect(empty).toContain(
      i18n.t(failure === "failed" ? "redesign.historyFailed" : notice),
    );
    chatState.messages = {
      "channel:group": [{ id: "kept", text: "Hello", at: 1 }],
    };
    const cached = renderToStaticMarkup(createElement(ConversationView));
    expect(cached).toContain('data-testid="history-refresh-issue"');
    expect(cached).toContain(i18n.t(notice));
    expect(cached).not.toContain('role="alert"');
  },
);
