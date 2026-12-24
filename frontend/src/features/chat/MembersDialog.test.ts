// @vitest-environment jsdom
import { act, createElement, type HTMLAttributes, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import type {
  ChannelActivityInfo,
  ChannelMemberInfo,
  ChannelMembersInfo,
  ChannelInfo,
} from "@/lib/types";
import "@/lib/i18n";
import * as memberProjection from "./channelMemberProjection";

const {
  chatState,
  authState,
  avatars,
  dialog,
  channelApi,
  bindingChanges,
  presenceMap,
} = vi.hoisted(() => ({
  presenceMap: {} as Record<
    string,
    { member_count: number; online_count: number }
  >,
  authState: {
    user: { id: "local-owner", username: "me", display_name: "Me" },
    generation: 1,
  },
  bindingChanges: vi.fn(async (owner: string) => ({ owner, changes: [] })),
  chatState: {
    runEpoch: 1,
    identityEpoch: 1,
    groupOperations: {} as Record<
      string,
      import("@/store/accountGroupOperations").GroupOperationTicket
    >,
    cancelGroupOperation: vi.fn(async () => ({ kind: "pending" })),
    refreshGroupOperations: vi.fn(async () => {}),
    refreshRoster: vi.fn(async () => {}),
    accounts: [] as Array<{
      account_id: string;
      device_count: number;
      names: string[];
    }>,
    members: [
      {
        user_id: "owner-device",
        account_id: "owner-account",
        name: "Me",
        replica_enabled: true,
      },
    ] as ChannelMemberInfo[],
    channels: [] as ChannelInfo[],
    channelOwner: "owner-device",
    active: { kind: "channel", id: "channel", name: "Group" },
    peers: [
      {
        user_id: "peer-device",
        account_id: "peer-account",
        name: "Alice",
        addr: "127.0.0.1",
        post_office: false,
      },
    ],
    favorites: {},
    myId: "owner-device",
    myAccountId: "owner-account",
    renameChannel: vi.fn(async () => ({ kind: "committed" })),
    addMember: vi.fn(async (): Promise<unknown> => ({ kind: "committed" })),
    removeMemberAccount: vi.fn(async (): Promise<unknown> => ({
      kind: "committed",
    })),
    transferChannelOwner: vi.fn(async (): Promise<unknown> => ({
      kind: "committed",
    })),
    removeMember: vi.fn(async (): Promise<unknown> => ({
      kind: "committed",
    })),
    dissolveChannel: vi.fn(async (): Promise<unknown> => ({
      kind: "committed",
    })),
    open: vi.fn(),
  },
  avatars: { "peer-account": "data:image/png;base64,AAAA" } as Record<
    string,
    string
  >,
  dialog: { onOpenChange: null as null | ((open: boolean) => void) },
  channelApi: {
    channelMembers: vi.fn(async (): Promise<ChannelMembersInfo> => ({
      owner: "owner-device",
      history_policy: "off",
      members: [
        {
          user_id: "owner-device",
          account_id: "owner-account",
          name: "Me",
          replica_enabled: true,
        },
      ],
    })),
    channelActivity: vi.fn(
      async (_channelId: string): Promise<ChannelActivityInfo[]> => [],
    ),
    setChannelReplicaEnabled: vi.fn(async () => {}),
    setGroupFileSharingOverride: vi.fn(async () => {}),
  },
}));

vi.mock("@/lib/api", () => ({ chat: channelApi }));
vi.mock("@/lib/api/privacy", () => ({ privacy: { bindingChanges } }));

vi.mock("@/store/chat", () => ({
  useChat: (selector: (state: typeof chatState) => unknown) =>
    selector(chatState),
  displayName: (_favorites: unknown, _id: string, name: string) => name,
}));
vi.mock("@/store/auth", () => ({
  useAuth: Object.assign(
    (selector: (state: typeof authState) => unknown) => selector(authState),
    {
      getState: () => authState,
      subscribe: () => () => {},
    },
  ),
}));
vi.mock("@/store/contactPolicy", () => {
  const state = { contacts: {}, loaded: true };
  return {
    useContactPolicy: (selector: (state: unknown) => unknown) =>
      selector(state),
  };
});
vi.mock("@/store/presence", () => ({
  usePresence: (selector: (state: unknown) => unknown) =>
    selector({ map: presenceMap }),
  usePresenceFor: () => ({ online: false, last_seen_secs: null }),
  OFFLINE: { online: false, last_seen_secs: 0 },
  presenceStatus: () => "offline",
  presenceLabel: () => "Offline",
}));
vi.mock("@/store/avatars", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/store/avatars")>()),
  useAvatar: (id: string) => avatars[id],
}));
vi.mock("@/components/ui/dialog", () => {
  const Wrapper = ({
    children,
    asChild: _asChild,
    ...props
  }: HTMLAttributes<HTMLDivElement> & {
    children: ReactNode;
    asChild?: boolean;
  }) => createElement("div", props, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange: (open: boolean) => void;
    }) => {
      dialog.onOpenChange = onOpenChange;
      return createElement("div", null, children);
    },
    DialogContent: Wrapper,
    DialogHeader: Wrapper,
    DialogTitle: Wrapper,
    DialogDescription: Wrapper,
    DialogTrigger: Wrapper,
  };
});

import { MembersDialog } from "./MembersDialog";
import { GroupPreferences } from "./GroupPreferences";

async function openGroupSettings(container: HTMLElement) {
  const trigger = container.querySelector<HTMLButtonElement>(
    '[data-testid="group-settings-trigger"]',
  );
  expect(trigger).not.toBeNull();
  await act(async () => trigger!.click());
}

function preferences() {
  return createElement(GroupPreferences, {
    channelId: chatState.active.id,
    myId: chatState.myId,
    channelOwner: chatState.channelOwner,
    dissolved: false,
    sharedReference: false,
    referenceOnly: false,
    canManage: true,
    selfAccepted: true,
    ownMember: chatState.members.find(
      (member) => member.user_id === chatState.myId,
    ),
  });
}

const defaultMembers = chatState.members.map((member) => ({ ...member }));
const defaultPeers = chatState.peers.map((peer) => ({ ...peer }));
const defaultActive = { ...chatState.active };

beforeEach(() => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  for (const key of Object.keys(presenceMap)) delete presenceMap[key];
  chatState.groupOperations = {};
  chatState.cancelGroupOperation.mockClear();
  chatState.refreshGroupOperations.mockClear();
  chatState.members = defaultMembers.map((member) => ({ ...member }));
  chatState.channelOwner = "owner-device";
  chatState.channels = [];
  chatState.active = { ...defaultActive };
  chatState.peers = defaultPeers.map((peer) => ({ ...peer }));
  chatState.favorites = {};
  chatState.accounts = [];
  chatState.myId = "owner-device";
  chatState.myAccountId = "owner-account";
  chatState.addMember.mockReset().mockResolvedValue({ kind: "committed" });
  chatState.removeMemberAccount
    .mockReset()
    .mockResolvedValue({ kind: "committed" });
  chatState.removeMember.mockReset().mockResolvedValue({ kind: "committed" });
  chatState.transferChannelOwner
    .mockReset()
    .mockResolvedValue({ kind: "committed" });
  chatState.dissolveChannel
    .mockReset()
    .mockResolvedValue({ kind: "committed" });
  chatState.open.mockReset();
  bindingChanges.mockClear();
  dialog.onOpenChange = null;
  channelApi.channelMembers.mockReset().mockImplementation(async () => ({
    owner: "owner-device",
    history_policy: "off",
    members: defaultMembers.map((member) => ({ ...member })),
  }));
  channelApi.channelActivity.mockReset().mockResolvedValue([]);
  channelApi.setChannelReplicaEnabled.mockReset().mockResolvedValue(undefined);
  channelApi.setGroupFileSharingOverride
    .mockReset()
    .mockResolvedValue(undefined);
});

it("projects three signed devices as two people with one stable owner badge", () => {
  chatState.members = [
    {
      user_id: "linked-device",
      account_id: "owner-account",
      name: "Messi10",
      replica_enabled: true,
    },
    {
      user_id: "owner-device",
      account_id: "owner-account",
      name: "Old name",
      replica_enabled: true,
    },
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Ronaldo",
      replica_enabled: true,
    },
  ];
  chatState.accounts = [
    {
      account_id: "owner-account",
      names: ["Canonical owner"],
      device_count: 2,
    },
    { account_id: "peer-account", names: ["Ronaldo"], device_count: 1 },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html.match(/data-member-row=/g) ?? []).toHaveLength(2);
  expect(html.match(/data-testid="member-owner-badge"/g) ?? []).toHaveLength(1);
  expect(html).toContain("Canonical owner");
  expect(html).not.toContain("Messi10");
  expect(html).not.toContain('data-testid="member-dm-linked-device"');
  expect(html).not.toContain('data-testid="member-device-linked-device"');
});

it("keeps unbound devices separate even when their display names match", () => {
  chatState.members = [
    {
      user_id: "unknown-a",
      account_id: null,
      name: "Same",
      replica_enabled: true,
    },
    {
      user_id: "unknown-b",
      account_id: null,
      name: "Same",
      replica_enabled: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html.match(/data-member-row=/g) ?? []).toHaveLength(2);
});

it("removes an account through one atomic action and transfers to a verified member account", async () => {
  chatState.members = [
    ...defaultMembers,
    { user_id: "peer-device", account_id: "peer-account", name: "Alice" },
    {
      user_id: "peer-linked",
      account_id: "peer-account",
      name: "Old device name",
    },
    {
      user_id: "peer-pending",
      account_id: "peer-account",
      name: "Pending",
      pending: true,
    },
  ];
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    expect(container.querySelectorAll("[data-member-row]")).toHaveLength(2);
    expect(
      container.querySelectorAll('[data-testid^="member-dm-"]'),
    ).toHaveLength(1);
    expect(
      container.querySelector('[data-testid="member-device-peer-pending"]'),
    ).toBeNull();
    const transfer = container.querySelector<HTMLButtonElement>(
      '[data-testid="member-transfer-account-peer-account"]',
    )!;
    await act(async () => transfer.click());
    const transferConfirm = Array.from(
      container.querySelectorAll("button"),
    ).find((button) => button.textContent === "Transfer ownership")!;
    await act(async () => transferConfirm.click());
    expect(chatState.transferChannelOwner).toHaveBeenCalledExactlyOnceWith(
      "peer-account",
    );
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="member-remove-account-peer-account"]',
        )!
        .click(),
    );
    const remove = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "Remove member",
    )!;
    await act(async () => remove.click());
    expect(chatState.removeMemberAccount).toHaveBeenCalledExactlyOnceWith(
      "peer-account",
    );
    expect(chatState.removeMember).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("does not grant owner controls to another device of the owner's account", () => {
  chatState.members = [
    ...defaultMembers,
    {
      user_id: "my-linked-device",
      account_id: "owner-account",
      name: "Other name",
    },
  ];
  chatState.myId = "my-linked-device";
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html.match(/data-member-row=/g) ?? []).toHaveLength(1);
  expect(html).toContain('data-testid="member-owner-badge"');
  expect(html).not.toContain('data-testid="dissolve-channel-trigger"');
  expect(html).not.toContain('title="Transfer ownership"');
  expect(html).not.toContain(
    'data-testid="member-remove-account-owner-account"',
  );
});

it("deduplicates invite people and never offers existing-account devices as extra members", async () => {
  chatState.peers = [
    ...defaultPeers,
    { ...defaultPeers[0], user_id: "peer-linked" },
    {
      ...defaultPeers[0],
      user_id: "owner-linked",
      account_id: "owner-account",
      name: "Duplicate self",
    },
  ];
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    expect(
      container.querySelectorAll('[data-testid^="member-invite-"]'),
    ).toHaveLength(1);
    expect(
      container.querySelector('[data-testid="member-add-device-owner-linked"]'),
    ).toBeNull();
    expect(
      container.querySelector('[data-testid^="member-devices-"]'),
    ).toBeNull();
    expect(chatState.addMember).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("reuses invite candidates until their inputs change and skips projection for a non-owner", async () => {
  const projectInvites = vi.spyOn(memberProjection, "channelInviteAccounts");
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = async () => {
    await act(async () => root.render(createElement(MembersDialog)));
  };
  const invites = () =>
    container.querySelectorAll('[data-testid^="member-invite-"]');
  try {
    await render();
    expect(invites()).toHaveLength(1);
    expect(projectInvites).toHaveBeenCalledOnce();

    await render();
    expect(projectInvites).toHaveBeenCalledOnce();

    chatState.peers = [
      ...chatState.peers,
      {
        ...defaultPeers[0],
        user_id: "new-device",
        account_id: "new-account",
        name: "New peer",
      },
    ];
    await render();
    expect(invites()).toHaveLength(2);
    expect(projectInvites).toHaveBeenCalledTimes(2);

    chatState.channelOwner = "other-device";
    await render();
    expect(invites()).toHaveLength(0);
    expect(projectInvites).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
    projectInvites.mockRestore();
  }
});

it("shows an unjoined peer's account avatar in Add a peer", () => {
  const html = renderToStaticMarkup(createElement(MembersDialog));

  expect(html).toContain("Alice");
  expect(html).toContain('src="data:image/png;base64,AAAA"');
});

it("keeps post office nodes out of the Add a peer picker", () => {
  chatState.peers = [
    ...chatState.peers,
    {
      user_id: "relay-device",
      account_id: "relay-account",
      name: "mac2015-post-office",
      addr: "100.64.0.1",
      post_office: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).toContain("Alice");
  expect(html).not.toContain("mac2015-post-office");
});

it("keeps dissolution out of the member list even for the owner", () => {
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).not.toContain('data-testid="dissolve-channel-trigger"');
});

it("keeps another member's sharing preference out of the member list", () => {
  chatState.members = [
    ...chatState.members,
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Alice",
      replica_enabled: false,
    },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).not.toContain(
    'data-testid="member-replica-disabled-peer-device"',
  );
});

it("shows a newer store membership after the dialog's initial fetch", async () => {
  const previous = chatState.members;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    expect(
      container.querySelector('[data-testid="member-profile-peer-device"]'),
    ).toBeNull();

    chatState.members = [
      ...previous,
      {
        user_id: "peer-device",
        account_id: "peer-account",
        name: "Alice",
        replica_enabled: true,
      },
    ];
    await act(async () => root.render(createElement(MembersDialog)));
    expect(
      container.querySelector('[data-testid="member-profile-peer-device"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("ignores a fetch started before a membership update", async () => {
  const previous = chatState.members;
  let finish!: (members: typeof previous) => void;
  channelApi.channelMembers.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = (members) =>
          resolve({ owner: "owner-device", history_policy: "off", members });
      }),
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    chatState.members = [
      ...previous,
      {
        user_id: "peer-device",
        account_id: "peer-account",
        name: "Alice",
        replica_enabled: true,
      },
    ];
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => finish(previous));
    expect(
      container.querySelector('[data-testid="member-profile-peer-device"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("uses the fetched owner with the fetched member list", async () => {
  channelApi.channelMembers.mockResolvedValue({
    owner: "peer-device",
    history_policy: "off",
    members: [
      ...chatState.members,
      {
        user_id: "peer-device",
        account_id: "peer-account",
        name: "Alice",
        replica_enabled: true,
      },
    ],
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    expect(
      container.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).toBeNull();
    expect(
      container.querySelector('[data-testid="member-profile-peer-device"]')
        ?.parentElement?.textContent,
    ).toContain("Owner");
  } finally {
    await act(async () => root.unmount());
  }
});

it("opens a member's profile without removing the direct-message action", async () => {
  const previous = chatState.members;
  chatState.members = [
    ...previous,
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Alice",
      replica_enabled: true,
    },
  ];
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="member-profile-peer-device"]',
        )!
        .click(),
    );
    expect(
      container.querySelector('[data-testid="member-profile-dialog"]'),
    ).not.toBeNull();
    expect(container.textContent).toContain("peer-account");
    expect(container.textContent).toContain("127.0.0.1");
    expect(bindingChanges).toHaveBeenCalledWith("local-owner", "peer-account");
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="member-dm-peer-device"]',
        )!
        .click(),
    );
    expect(chatState.open).toHaveBeenCalledWith({
      kind: "account",
      id: "peer-account",
      name: "Alice",
    });
  } finally {
    await act(async () => root.unmount());
  }
});

it("loads live replica state, toggles the local replica, and preserves it on a failed request", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    expect(channelApi.channelMembers).toHaveBeenCalledWith("channel");
    expect(channelApi.channelActivity).not.toHaveBeenCalled();
    await openGroupSettings(container);
    expect(channelApi.channelActivity).toHaveBeenCalledWith("channel");
    const toggle = () =>
      Array.from(container.querySelectorAll<HTMLButtonElement>("button")).find(
        (button) => button.textContent?.includes("sharing"),
      )!;
    await act(async () => toggle().click());
    expect(channelApi.setChannelReplicaEnabled).toHaveBeenCalledWith(
      "channel",
      false,
    );
    expect(container.textContent).toContain("Sharing is off");

    channelApi.setChannelReplicaEnabled.mockRejectedValueOnce(
      new Error("offline"),
    );
    await act(async () => toggle().click());
    expect(channelApi.setChannelReplicaEnabled).toHaveBeenLastCalledWith(
      "channel",
      true,
    );
    expect(container.textContent).toContain("Sharing is off");
    expect(container.textContent).toContain("Could not update");
  } finally {
    await act(async () => root.unmount());
  }
});

it("offers personal chat deletion only in settings after dissolution", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(MembersDialog, { dissolved: true })),
    );
    await openGroupSettings(host);
    expect(
      host.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).toBeNull();
    expect(host.textContent).toContain("The owner dissolved this channel.");
    expect(host.textContent).toContain("Delete chat");
  } finally {
    act(() => root.unmount());
  }
});
it("requires confirmation and closes the dialog after successful dissolution", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  chatState.dissolveChannel.mockResolvedValue({ kind: "committed" });
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-trigger"]',
        )!
        .click(),
    );
    expect(container.textContent).toContain("Dissolve");
    expect(chatState.dissolveChannel).not.toHaveBeenCalled();
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-confirm"]',
        )!
        .click(),
    );
    expect(chatState.dissolveChannel).toHaveBeenCalledWith("channel");
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps confirmation available after a failed dissolution", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  chatState.dissolveChannel.mockResolvedValue({
    kind: "not_admitted",
    error: new Error("not authorized"),
  });
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-trigger"]',
        )!
        .click(),
    );
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-confirm"]',
        )!
        .click(),
    );
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).not.toBeNull();
    await act(async () =>
      Array.from(container.querySelectorAll("button"))
        .find((button) => button.textContent === "Cancel")!
        .click(),
    );
    expect(
      container.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("does not carry a removal confirmation into another channel", async () => {
  const previousMembers = chatState.members;
  chatState.members = [
    ...previousMembers,
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Alice",
      replica_enabled: true,
    },
  ];
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>('[aria-label="Remove Alice"]')!
        .click(),
    );
    expect(container.textContent).toContain("Remove Alice from this channel");

    chatState.active = { kind: "channel", id: "other", name: "Other" };
    await act(async () => root.render(createElement(MembersDialog)));
    expect(container.textContent).not.toContain(
      "Remove Alice from this channel",
    );
    expect(chatState.removeMember).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("does not carry a dissolution confirmation into another channel", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-trigger"]',
        )!
        .click(),
    );
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).not.toBeNull();

    chatState.active = { kind: "channel", id: "other", name: "Other" };
    await act(async () => root.render(createElement(MembersDialog)));
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).toBeNull();
    expect(chatState.dissolveChannel).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("does not show the previous channel's activity while the new channel loads", async ({
  onTestFailed,
}) => {
  let finishPrevious!: (items: ChannelActivityInfo[]) => void;
  let finishCurrent!: (items: ChannelActivityInfo[]) => void;
  const previous = new Promise<ChannelActivityInfo[]>((resolve) => {
    finishPrevious = resolve;
  });
  const current = new Promise<ChannelActivityInfo[]>((resolve) => {
    finishCurrent = resolve;
  });
  channelApi.channelActivity.mockImplementation((channelId: string) =>
    channelId === "channel" ? previous : current,
  );
  let stage = "render previous channel";
  onTestFailed(() => {
    console.error("members activity fixture", {
      stage,
      channel: chatState.active.id,
      previousRequests: channelApi.channelActivity.mock.calls.filter(
        ([id]) => id === "channel",
      ).length,
      currentRequests: channelApi.channelActivity.mock.calls.filter(
        ([id]) => id === "other",
      ).length,
    });
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  const openSettings = () => {
    const trigger = container.querySelector<HTMLButtonElement>(
      '[data-testid="group-settings-trigger"]',
    );
    expect(trigger).not.toBeNull();
    act(() => trigger!.click());
  };
  try {
    act(() => root.render(createElement(MembersDialog)));
    act(() => dialog.onOpenChange?.(true));
    openSettings();
    expect(channelApi.channelActivity).toHaveBeenCalledWith("channel");
    stage = "deliver previous channel activity";
    await act(async () => {
      finishPrevious([
        { kind: "created", actor: "owner-device", target: null, wall_clock: 1 },
      ]);
      await previous;
    });
    expect(container.textContent).toContain("Me created this channel");

    stage = "switch to pending current channel";
    chatState.active = { kind: "channel", id: "other", name: "Other" };
    act(() => root.render(createElement(MembersDialog)));
    openSettings();
    expect(channelApi.channelActivity).toHaveBeenCalledWith("other");
    expect(container.textContent).not.toContain("Me created this channel");

    stage = "deliver current channel activity";
    await act(async () => {
      finishCurrent([
        { kind: "created", actor: "peer-device", target: null, wall_clock: 2 },
      ]);
      await current;
    });
    expect(container.textContent).toContain("Alice created this channel");
    expect(container.textContent).not.toContain("Me created this channel");
  } finally {
    act(() => root.unmount());
    finishPrevious([]);
    finishCurrent([]);
    await Promise.all([previous, current]);
  }
});

it("allows manual dismissal while dissolution remains pending without requesting cancellation", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  let finish!: (success: unknown) => void;
  chatState.dissolveChannel.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    act(() =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-trigger"]',
        )!
        .click(),
    );
    act(() =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-confirm"]',
        )!
        .click(),
    );
    act(() => dialog.onOpenChange!(false));
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).toBeNull();
    expect(chatState.cancelGroupOperation).not.toHaveBeenCalled();
    await act(async () =>
      finish({
        kind: "pending",
        id: "background-op",
        status: { phase: { kind: "waiting_for_executor" } },
      }),
    );
    expect(chatState.dissolveChannel).toHaveBeenCalledOnce();
    act(() => dialog.onOpenChange!(false));
    await openGroupSettings(container);
    expect(
      container.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("uses the latest durable account name instead of a stale member snapshot offline", () => {
  chatState.members = [
    ...defaultMembers,
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Old Alice",
      replica_enabled: true,
    },
  ];
  chatState.peers = [];
  chatState.accounts = [
    { account_id: "peer-account", device_count: 0, names: ["Renamed Alice"] },
  ];
  let html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).toContain("Renamed Alice");
  expect(html).not.toContain("Old Alice");
  expect(html).toContain('src="data:image/png;base64,AAAA"');
  chatState.accounts = [{ ...chatState.accounts[0], names: ["Newest Alice"] }];
  html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).toContain("Newest Alice");
  expect(html).not.toContain("Renamed Alice");
});
it("uses a personal remark in the member list without replacing the canonical account name", () => {
  chatState.members = [
    ...defaultMembers,
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Old Alice",
      replica_enabled: true,
    },
  ];
  chatState.accounts = [
    { account_id: "peer-account", device_count: 0, names: ["Canonical Alice"] },
  ];
  chatState.favorites = { "peer-account": { custom_alias: "My colleague" } };
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).toContain('aria-label="My colleague"');
  expect(chatState.accounts[0].names).toEqual(["Canonical Alice"]);
});

it("shows owner controls and authoritative account badge for a linked owner device", () => {
  chatState.myId = "linked-owner-device";
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      member_count: 1,
      owner: "old-owner-device",
      owner_account_id: "owner-account",
      can_manage: true,
    },
  ];
  chatState.channelOwner = "old-owner-device";
  chatState.members = [
    { user_id: "linked-owner-device", account_id: "owner-account", name: "Me" },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).not.toContain('data-testid="dissolve-channel-trigger"');
  expect(html).toContain('data-testid="member-owner-badge"');
});
it("does not infer management from account roster identity or matching display names", () => {
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      member_count: 1,
      owner: "owner-device",
      owner_account_id: "owner-account",
      can_manage: false,
    },
  ];
  chatState.members = [
    { user_id: "owner-device", account_id: "owner-account", name: "Me" },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).not.toContain('data-testid="dissolve-channel-trigger"');
});

it("shows a partial reference roster count without membership controls or invented presence", () => {
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      owner: "owner-device",
      member_count: 256,
      shared_reference: true,
      reference_members_complete: false,
      can_manage: true,
    },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html).toContain("256 members");
  expect(html).toContain("Only known members are shown");
  for (const text of [
    "dissolve-channel-trigger",
    "Disable replica",
    "Leave channel",
    "Add member",
    "Updating member presence",
    "known online",
  ])
    expect(html).not.toContain(text);
});

it("retires a pending removal when the same group becomes shared information", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  chatState.members = [
    ...defaultMembers,
    { user_id: "peer-device", account_id: "peer-account", name: "Alice" },
  ];
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="member-remove-account-peer-account"]',
        )!
        .click(),
    );
    expect(container.textContent).toContain("Remove Alice");
    chatState.channels = [
      {
        channel_id: "channel",
        name: "Group",
        owner: "owner-device",
        member_count: 2,
        shared_reference: true,
        can_manage: true,
      },
    ];
    await act(async () => root.render(createElement(MembersDialog)));
    expect(container.textContent).not.toContain("Remove Alice");
    expect(container.textContent).not.toContain("Transfer ownership");
    expect(chatState.removeMemberAccount).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("shows a temporary file-sharing pause without presenting the saved replica preference as off", async () => {
  chatState.members = [
    {
      user_id: "owner-device",
      account_id: "owner-account",
      name: "Me",
      replica_enabled: true,
      file_sharing: {
        network_cost: "restricted",
        paused: true,
        override_enabled: false,
      },
    },
  ];
  const html = renderToStaticMarkup(preferences());
  expect(html).toContain("Automatic attachment sharing is paused to save data");
  expect(html).toContain("There is no daily upload cap");
  expect(html).toContain("Allow temporarily");
  expect(html).toContain("Stop sharing");
  expect(html).not.toContain("Replica off");
});

it("keeps unknown cost explicit and sends an owner-bound exception without claiming success after failure", async () => {
  chatState.members = [
    {
      ...defaultMembers[0],
      file_sharing: {
        network_cost: "unknown",
        paused: true,
        override_enabled: false,
      },
    },
  ];
  channelApi.setGroupFileSharingOverride.mockRejectedValueOnce(
    new Error("network changed"),
  );
  channelApi.channelMembers.mockResolvedValue({
    owner: "owner-device",
    history_policy: "off",
    members: chatState.members,
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    expect(container.textContent).toContain("network cost is unknown");
    const allow = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "Allow temporarily",
    )!;
    await act(async () => allow.click());
    expect(channelApi.setGroupFileSharingOverride).toHaveBeenCalledWith(
      "local-owner",
      "unknown",
      true,
    );
    expect(container.textContent).toContain("network cost is unknown");
    expect(container.textContent).not.toContain(
      "Automatic attachment sharing is temporarily allowed",
    );
    expect(container.textContent).toContain(
      "Could not change temporary file sharing",
    );
    expect(channelApi.setChannelReplicaEnabled).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("lets the local device revoke an exception while manual share-off hides temporary controls", async () => {
  chatState.members = [
    {
      ...defaultMembers[0],
      file_sharing: {
        network_cost: "restricted",
        paused: false,
        override_enabled: true,
      },
    },
  ];
  channelApi.channelMembers.mockResolvedValue({
    owner: "owner-device",
    history_policy: "off",
    members: chatState.members,
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    expect(container.textContent).toContain(
      "Automatic attachment sharing is temporarily allowed",
    );
    const revoke = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "Resume data protection",
    )!;
    await act(async () => revoke.click());
    expect(channelApi.setGroupFileSharingOverride).toHaveBeenCalledWith(
      "local-owner",
      "restricted",
      false,
    );
    chatState.members = [{ ...chatState.members[0], replica_enabled: false }];
    await act(async () => root.render(createElement(MembersDialog)));
    expect(container.textContent).not.toContain("Resume data protection");
    expect(container.textContent).toContain("Resume sharing");
  } finally {
    await act(async () => root.unmount());
  }
});

it("labels the owner account on a shared sibling reference even when the original owner device is absent", () => {
  chatState.myId = "linked-owner-device";
  chatState.channelOwner = "old-owner-device";
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      member_count: 2,
      owner: "old-owner-device",
      shared_reference: true,
      account_access: {
        account_id: "owner-account",
        role: "owner",
        execution: { kind: "waiting_for_device" },
      },
    },
  ];
  chatState.members = [
    { user_id: "linked-owner-device", account_id: "owner-account", name: "Me" },
  ];
  const html = renderToStaticMarkup(createElement(MembersDialog));
  expect(html.match(/data-testid="member-owner-badge"/g)).toHaveLength(1);
  expect(html).not.toContain(
    "Transfer ownership to another member before you leave this channel.",
  );
  expect(html).not.toContain("Membership and sending stay on the device");
  expect(html).not.toContain("Disable replica");
});

it("uses refreshed account ownership when the local signer and source owner device differ", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  chatState.myId = "linked-owner-device";
  chatState.channelOwner = "old-owner-device";
  chatState.members = [
    { user_id: "linked-owner-device", account_id: "owner-account", name: "Me" },
  ];
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      member_count: 2,
      owner: "old-owner-device",
      shared_reference: true,
      account_access: {
        account_id: "owner-account",
        role: "member",
        execution: { kind: "waiting_for_device" },
      },
    },
  ];
  channelApi.channelMembers.mockResolvedValue({
    owner: "old-owner-device",
    owner_account_id: null,
    can_manage: false,
    history_policy: "off",
    members: chatState.members,
    account_access: {
      account_id: "owner-account",
      role: "owner",
      execution: { kind: "waiting_for_device" },
    },
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    expect(
      container.querySelector('[data-testid="member-owner-badge"]'),
    ).toBeNull();
    await act(async () => dialog.onOpenChange?.(true));
    expect(
      container.querySelectorAll('[data-testid="member-owner-badge"]'),
    ).toHaveLength(1);
    await openGroupSettings(container);
    expect(
      container.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("keeps dissolution confirmation open after accepted pending work", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  const root = createRoot(container);
  chatState.dissolveChannel.mockResolvedValueOnce({
    kind: "pending",
    id: "op",
    status: { phase: { kind: "waiting_for_executor" } },
  });
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(container);
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-trigger"]',
        )!
        .click(),
    );
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>(
          '[data-testid="dissolve-channel-confirm"]',
        )!
        .click(),
    );
    expect(
      container.querySelector('[data-testid="dissolve-channel-confirm"]'),
    ).not.toBeNull();
    expect(container.textContent).toContain("your linked devices");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("offers an account transfer on a shared owner sibling and retains its pending confirmation", async () => {
  chatState.myId = "linked-owner-device";
  chatState.channelOwner = "source-device";
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      member_count: 2,
      owner: "source-device",
      shared_reference: true,
      account_access: {
        account_id: "owner-account",
        role: "owner",
        execution: { kind: "waiting_for_device" },
      },
    },
  ];
  chatState.members = [
    { user_id: "linked-owner-device", account_id: "owner-account", name: "Me" },
    { user_id: "peer-device", account_id: "peer-account", name: "Alice" },
  ];
  chatState.transferChannelOwner.mockResolvedValueOnce({
    kind: "pending",
    id: "transfer-op",
    status: { phase: { kind: "waiting_for_executor" } },
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="member-transfer-account-peer-account"]',
        )!
        .click(),
    );
    await act(async () =>
      [...host.querySelectorAll<HTMLButtonElement>("button")]
        .find((button) => button.textContent === "Transfer ownership")!
        .click(),
    );
    expect(chatState.transferChannelOwner).toHaveBeenCalledExactlyOnceWith(
      "peer-account",
    );
    expect(host.textContent).toContain("Make Alice the channel owner?");
    expect(host.textContent).toContain("your linked devices");
    expect(host.textContent).not.toContain("Disable replica");
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps account member order and privacy identical on a sibling reference", () => {
  chatState.members = [
    { user_id: "owner-device", account_id: "owner-account", name: "Me" },
    { user_id: "peer-device", account_id: "peer-account", name: "Alice" },
  ];
  presenceMap.channel = { member_count: 2, online_count: 1 };
  const local = renderToStaticMarkup(createElement(MembersDialog));
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      owner: "owner-device",
      member_count: 2,
      shared_reference: true,
      reference_members_complete: true,
    },
  ];
  chatState.members.reverse();
  const reference = renderToStaticMarkup(createElement(MembersDialog));
  const rows = (html: string) =>
    [...html.matchAll(/data-testid="member-profile-([^"]*)"/g)].map(
      (match) => match[1],
    );
  expect(rows(reference)).toEqual(rows(local));
  expect(reference).toContain("2 members");
  expect(reference).toContain("1 known online");
  for (const html of [local, reference]) {
    expect(html).not.toContain('data-testid="member-devices-');
    expect(html).not.toContain("Devices (");
  }
  expect(reference).not.toContain("Disable replica");
});

it("shows authenticated group activity on a sibling reference", async () => {
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Group",
      owner: "owner-device",
      member_count: 1,
      shared_reference: true,
      reference_members_complete: true,
    },
  ];
  channelApi.channelActivity.mockResolvedValue([
    { kind: "created", actor: "owner-device", target: null, wall_clock: 1000 },
  ]);
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    expect(container.textContent).not.toContain("Activity");
    await openGroupSettings(container);
    expect(container.textContent).toContain("Activity");
    expect(container.textContent).toContain("created this channel");
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps the member list about people without device details or personal settings", () => {
  chatState.members = [
    ...defaultMembers,
    {
      user_id: "linked-device",
      account_id: "owner-account",
      name: "Other login",
    },
    {
      user_id: "peer-device",
      account_id: "peer-account",
      name: "Alice",
      replica_enabled: false,
    },
  ];
  const container = document.createElement("div");
  container.innerHTML = renderToStaticMarkup(createElement(MembersDialog));
  expect(container.querySelectorAll("[data-member-row]")).toHaveLength(2);
  expect(
    container.querySelectorAll('[data-testid="member-owner-badge"]'),
  ).toHaveLength(1);
  expect(
    container.querySelector('[data-testid^="member-devices-"]'),
  ).toBeNull();
  expect(
    container.querySelector('[data-testid^="member-replica-disabled-"]'),
  ).toBeNull();
  expect(container.textContent).not.toMatch(
    /Devices|linked-device|owner-device|History for new members|Stop sharing/,
  );
  expect(container.textContent).not.toContain("owne … ount");
  expect(
    container.querySelector('[data-testid="group-settings-trigger"]'),
  ).not.toBeNull();
});

it("keeps group preferences behind a separate settings view and returns to members", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    expect(container.textContent).not.toContain("History for new members");
    const settings = container.querySelector<HTMLButtonElement>(
      '[data-testid="group-settings-trigger"]',
    );
    expect(settings).not.toBeNull();
    await act(async () => settings!.click());
    expect(container.textContent).toContain("Group settings");
    expect(container.textContent).toContain("History for new members");
    expect(container.querySelectorAll("[data-member-row]")).toHaveLength(0);
    expect(
      container.querySelector('[data-testid^="member-devices-"]'),
    ).toBeNull();
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>('[data-testid="members-trigger"]')!
        .click(),
    );
    expect(container.querySelectorAll("[data-member-row]")).toHaveLength(1);
    expect(container.textContent).not.toContain("History for new members");
  } finally {
    await act(async () => root.unmount());
  }
});

it("can explicitly declare a default-on replica without switching sharing off first", async () => {
  channelApi.channelMembers.mockResolvedValue({
    owner: "owner-device",
    history_policy: "off",
    members: [
      {
        user_id: "owner-device",
        account_id: "owner-account",
        name: "Me",
        replica_enabled: true,
        replica_declared: false,
      },
    ],
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await openGroupSettings(container);
    const declare = () =>
      Array.from(container.querySelectorAll("button")).find(
        (button) => button.textContent === "Declare sharing",
      );
    expect(declare()).toBeDefined();
    await act(async () => declare()!.click());
    expect(channelApi.setChannelReplicaEnabled).toHaveBeenCalledWith(
      "channel",
      true,
    );
    expect(declare()).toBeUndefined();
    expect(container.textContent).toContain(
      "This device has declared sharing in this group.",
    );
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps member and invitation searches independent", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  for (let i = 0; i < 10; i++) {
    chatState.members.push({
      user_id: "joined" + i,
      account_id: "member" + i,
      name: "Member " + i,
      replica_enabled: true,
    });
    chatState.peers.push({
      ...defaultPeers[0],
      user_id: "new" + i,
      account_id: "invite" + i,
      name: "Invite " + i,
    });
  }
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    const fields = container.querySelectorAll<HTMLInputElement>(
      'input[type="search"]',
    );
    expect(fields.length).toBe(2);
    await act(async () =>
      fields.forEach((input, i) => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, i ? "Invite ９" : "Member ３");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      }),
    );
    expect(container.textContent).toContain("Member 3");
    expect(container.textContent).toContain("Invite 9");
    expect(container.textContent).not.toContain("Member 9");
    expect(chatState.addMember).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("lets the temporary owner rename, invite and remove without transferring ownership", async () => {
  chatState.channels = [
    {
      channel_id: "channel",
      name: "Generated",
      owner: "owner-device",
      member_count: 2,
      temporary: {
        fixed_pair: false,
        created_at_ms: 1,
        idle_ms: null,
        hard_deadline_ms: null,
        expires_at_ms: Date.now() + 60000,
      },
    } as ChannelInfo,
  ];
  chatState.members = [
    ...defaultMembers,
    { user_id: "other", account_id: "other", name: "Other" },
  ];
  channelApi.channelMembers.mockResolvedValue({
    owner: "owner-device",
    history_policy: "off",
    members: chatState.members,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await act(async () => dialog.onOpenChange!(true));
    await openGroupSettings(host);
    const input = host.querySelector<HTMLInputElement>('input[name="title"]')!;
    expect(input.value).toBe("Generated");
    for (const title of [" Generated ", "  "]) {
      input.value = title;
      await act(async () => {
        input.form!.dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
      });
    }
    expect(chatState.renameChannel).not.toHaveBeenCalled();
    input.value = " Updated ";
    await act(async () => {
      input.form!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      );
    });
    expect(chatState.renameChannel).toHaveBeenCalledWith("channel", "Updated");
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="members-trigger"]')!
        .click(),
    );
    expect(
      host.querySelector('[data-testid="member-remove-account-other"]'),
    ).not.toBeNull();
    expect(
      host.querySelector('[data-testid="member-transfer-account-other"]'),
    ).toBeNull();
    expect(host.textContent).toContain("Alice");
    expect(host.textContent).not.toContain("You’re the only member");
    chatState.members = [...defaultMembers];
    await act(async () => root.render(createElement(MembersDialog)));
    expect(host.textContent).toContain("You’re the only member");
  } finally {
    await act(async () => root.unmount());
  }
});

it("suspends owner actions after refresh failure until an explicit retry succeeds", async () => {
  channelApi.channelMembers.mockRejectedValue(new Error("offline"));
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await openGroupSettings(host);
    expect(
      host.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).toBeNull();
    expect(host.textContent).toContain("Member list may be outdated.");
    channelApi.channelMembers.mockResolvedValue({
      owner: "owner-device",
      members: defaultMembers,
      history_policy: "off",
    });
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
    expect(
      host.querySelector('[data-testid="dissolve-channel-trigger"]'),
    ).not.toBeNull();
    expect(host.textContent).not.toContain("Member list may be outdated.");
  } finally {
    act(() => root.unmount());
  }
});

it("replaces a pending removal with transfer and invalidates it when authority changes", async () => {
  chatState.members = [
    ...defaultMembers,
    { user_id: "peer-device", account_id: "peer-account", name: "Ronaldo" },
  ];
  const host = document.createElement("div");
  const root = createRoot(host);
  const click = (kind: string) =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          `[data-testid="member-${kind}-account-peer-account"]`,
        )!
        .click(),
    );
  try {
    await act(async () => root.render(createElement(MembersDialog)));
    await click("remove");
    await click("transfer");
    expect(host.textContent).not.toContain("from this channel?");
    expect(host.textContent).toContain("the channel owner?");
    chatState.channelOwner = "peer-device";
    await act(async () => root.render(createElement(MembersDialog)));
    expect(host.textContent).not.toContain("the channel owner?");
    expect(chatState.transferChannelOwner).not.toHaveBeenCalled();
    expect(chatState.removeMemberAccount).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
  }
});
