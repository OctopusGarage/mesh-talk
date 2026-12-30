import { expect, it } from "vitest";
import i18n from "@/lib/i18n";
import type { AccountInfo, ChannelInfo } from "@/lib/types";
import {
  conversationList,
  groupContacts,
  selectSidebarAccounts,
  sidebarPeopleCounts,
} from "./conversationList";

const account = (id: string): AccountInfo => ({
  account_id: id,
  names: [id],
  device_count: 1,
});
const channel = (
  id: string,
  state: Partial<ChannelInfo> = {},
): ChannelInfo => ({
  channel_id: id,
  name: id,
  owner: "me",
  member_count: 3,
  ...state,
});

it("keeps previous-account history outside the current account's group count and pins", () => {
  const current = channel("current");
  const mac = conversationList([], [current], {}, i18n.getFixedT("en"));
  const windows = conversationList(
    [],
    [
      current,
      channel("old", {
        previous_account: "previous",
        left: true,
        pending_invite: true,
      }),
      channel("actual-departure", { left: true }),
    ],
    { old: { pinned: true, custom_alias: null, hidden: false } },
    i18n.getFixedT("en"),
  );
  expect(windows.pinnedRows).toHaveLength(0);
  expect(windows.channelRows.map((row) => row.id)).toEqual([
    "current",
    "actual-departure",
  ]);
  expect(mac.channelRows.map((row) => row.id)).toEqual(["current"]);
  expect(windows.listSize).toBe(2);
  expect(windows.previousAccountRows.map((row) => row.id)).toEqual(["old"]);
  expect(windows.previousAccountRows[0].subtitle).toBe(
    i18n.t("conversation.previousAccountChannel"),
  );
});

it("keeps source order inside sections, aliases and original rename names, excluding hidden channels from navigation", () => {
  const list = conversationList(
    [account("bob"), account("alice"), account("eve")],
    [channel("study"), channel("hidden"), channel("work")],
    {
      alice: { pinned: true, custom_alias: "Ally" },
      hidden: { pinned: true, custom_alias: null, hidden: true },
      study: { pinned: true, custom_alias: "Research" },
    },
    i18n.getFixedT("en"),
  );
  expect(list.pinnedRows.map((r) => [r.id, r.conv.name, r.renameName])).toEqual(
    [
      ["alice", "Ally", "alice"],
      ["study", "Research", "study"],
    ],
  );
  expect(list.accountRows.map((r) => r.id)).toEqual(["bob", "eve"]);
  expect(list.channelRows.map((r) => r.id)).toEqual(["work"]);
  expect(list.hiddenChannels.map((r) => r.id)).toEqual(["hidden"]);
  expect(list.listSize).toBe(5);
});

it("prioritizes dissolved, archived, left and invitation states over message previews", () => {
  const list = conversationList(
    [],
    [
      channel("dissolved", { dissolved: true, archived: true, left: true }),
      channel("archive", { archived: true, left: true }),
      channel("left", { left: true, pending_invite: true }),
      channel("invite", { pending_invite: true }),
      channel("active"),
    ],
    {},
    i18n.getFixedT("en"),
  );
  expect(
    list.channelRows.map((r) => [r.subtitle, r.prioritizeSubtitle]),
  ).toEqual([
    ["Dissolved channel", true],
    ["Archived channel", true],
    ["Left channel", true],
    ["Invitation pending", true],
    ["3 members", false],
  ]);
});

it("deduplicates people across devices, excludes relays and self, and keeps hidden people in network availability only", () => {
  const peer = (
    user_id: string,
    account_id: string | null,
    post_office = false,
  ) => ({
    user_id,
    account_id,
    post_office,
    name: user_id,
    addr: "127.0.0.1",
  });
  const peers = [
    peer("a1", "alice"),
    peer("a2", "alice"),
    peer("b", "bob"),
    peer("r", "relay", true),
    peer("s", "self"),
    peer("o", "offline"),
  ];
  const presence = Object.fromEntries(
    ["alice", "bob", "relay", "self"].map((id) => [
      id,
      { online: true, last_seen_secs: 0 },
    ]),
  );
  const select = selectSidebarAccounts("self");
  const people = select({ peers });
  expect(people).toEqual(new Set(["alice", "bob", "offline"]));
  expect(select({ peers })).toBe(people);
  // A different device for the same account and a legacy device with
  // the same presentation key do not change the set of people.
  const replaced = [
    peer("o", "offline"),
    peer("bob", null),
    peer("a3", "alice"),
  ];
  expect(select({ peers: replaced })).toBe(people);
  expect(select({ peers: [...replaced].reverse() })).toBe(people);
  const rebound = select({
    peers: [...replaced.slice(0, 2), peer("a3", "carol")],
  });
  expect(rebound).toEqual(new Set(["offline", "bob", "carol"]));
  expect(sidebarPeopleCounts(rebound, presence, {}, true)).toEqual({
    networkPeople: 1,
    onlinePeople: 1,
  });
  expect(sidebarPeopleCounts(people, presence, { bob: true }, true)).toEqual({
    networkPeople: 2,
    onlinePeople: 1,
  });
  expect(sidebarPeopleCounts(people, presence, {}, true)).toEqual({
    networkPeople: 2,
    onlinePeople: 2,
  });
  expect(sidebarPeopleCounts(people, {}, {}, true, presence)).toEqual({
    networkPeople: 2,
    onlinePeople: 0,
  });
  expect(sidebarPeopleCounts(people, presence, {}, false)).toEqual({
    networkPeople: 2,
    onlinePeople: 0,
  });
});

it.each([false, true])(
  "preserves case-distinct group IDs in pinned=%s lists and prioritizes shared information",
  (pinned) => {
    const list = conversationList(
      [],
      [
        channel("Labali", {
          name: "Labali",
          shared_reference: true,
          archived: true,
          dissolved: true,
          left: true,
          pending_invite: true,
        }),
        channel("labali", { name: "labali" }),
      ],
      pinned
        ? {
            Labali: { pinned: true, custom_alias: null },
            labali: { pinned: true, custom_alias: null },
          }
        : {},
      i18n.getFixedT("en"),
    );
    const rows = pinned ? list.pinnedRows : list.channelRows;
    expect(rows.map((row) => row.id)).toEqual(["Labali", "labali"]);
    expect(rows[0].subtitle).toBe("Shared group information");
    expect(rows[0].prioritizeSubtitle).toBe(true);
    const actual = conversationList(
      [],
      [channel("Labali")],
      {},
      i18n.getFixedT("en"),
    );
    expect(actual.channelRows).toHaveLength(1);
    expect(actual.channelRows[0].subtitle).toBe("3 members");
  },
);

it.each(["owner", "member"] as const)(
  "preserves verified %s participation while its execution is reconciling",
  (role) => {
    const list = conversationList(
      [],
      [
        channel("shared", {
          shared_reference: true,
          dissolved: true,
          archived: true,
          left: true,
          pending_invite: true,
          account_access: {
            account_id: "my-account",
            role,
            execution: { kind: "reconciling" },
          },
        }),
      ],
      {},
      i18n.getFixedT("en"),
    );
    expect(list.channelRows[0]).toMatchObject({
      subtitle: "3 members",
      prioritizeSubtitle: false,
    });
  },
);
it.each([
  ["invited", "Invitation pending"],
  ["left", "Left channel"],
  ["dissolved", "Dissolved channel"],
  ["unknown", "Updating group access…"],
] as const)(
  "uses the authoritative account %s state over physical group flags",
  (role, subtitle) => {
    const list = conversationList(
      [],
      [
        channel("shared", {
          shared_reference: true,
          archived: true,
          account_access: {
            account_id: "my-account",
            role,
            execution: { kind: "reconciling" },
          },
        }),
      ],
      {},
      i18n.getFixedT("en"),
    );
    expect(list.channelRows[0]).toMatchObject({
      subtitle,
      prioritizeSubtitle: true,
    });
  },
);

it("keeps recent chats through ten minutes and folds never-chatted contacts immediately offline", () => {
  const accounts = [
    "new",
    "recent",
    "exact",
    "older",
    "unknown",
    "online",
    "recovering",
  ].map((id) => ({
    ...account(id),
    contact_expires_at_ms: ["new", "online", "recovering"].includes(id)
      ? 123456
      : null,
  }));
  const { accountRows } = conversationList(
    accounts,
    [],
    {},
    i18n.getFixedT("en"),
  );
  const { visible, folded } = groupContacts(accountRows, {
    new: { online: false, last_seen_secs: 1 },
    recent: { online: false, last_seen_secs: 599 },
    exact: { online: false, last_seen_secs: 600 },
    older: { online: false, last_seen_secs: 601 },
    online: { online: true, last_seen_secs: 0 },
    recovering: {
      online: false,
      last_seen_secs: 10,
      reconnect_expires_in_secs: 3,
    },
  });
  expect(visible.map((row) => row.id)).toEqual([
    "online",
    "recovering",
    "recent",
    "exact",
    "unknown",
  ]);
  expect(folded.map((row) => row.id)).toEqual(["older", "new"]);
});

it("reserves five slots for the most recently seen offline chats, with stable ties and pins outside the cap", () => {
  const contacts = [
    "new2",
    "old",
    "six",
    "pin",
    "four",
    "three",
    "two",
    "one",
    "five",
    "new1",
    "live",
  ].map((id) => ({
    ...account(id),
    contact_expires_at_ms: id.startsWith("new") ? 123456 : null,
  }));
  const { accountRows, pinnedRows } = conversationList(
    contacts,
    [],
    { pin: { pinned: true, custom_alias: null } },
    i18n.getFixedT("en"),
    "self",
  );
  const presence = Object.fromEntries(
    contacts.map((a, i) => [
      a.account_id,
      {
        online: a.account_id === "live",
        last_seen_secs: [2, 700, 60, 0, 40, 30, 20, 10, 40, 1, 0][i],
      },
    ]),
  );
  const ids = (rows: typeof accountRows) => rows.map((row) => row.id);
  const collapsed = groupContacts(accountRows, presence);
  expect(ids(pinnedRows)).toEqual(["pin"]);
  expect(ids(collapsed.visible)).toEqual([
    "self",
    "live",
    "one",
    "two",
    "three",
    "four",
    "five",
  ]);
  expect(ids(collapsed.folded)).toEqual(["six", "old", "new1", "new2"]);
  presence.one.online = true;
  expect(ids(groupContacts(accountRows, presence).visible)).toEqual([
    "self",
    "one",
    "live",
    "two",
    "three",
    "four",
    "five",
    "six",
  ]);
});

it.each([true, false])(
  "uses only the temporary title for fixed_pair=%s",
  (fixed_pair) => {
    const pair = channel("Topic", {
      temporary_peer: "bob",
      temporary: {
        fixed_pair,
        created_at_ms: 1,
        expires_at_ms: 2,
        idle_ms: null,
        hard_deadline_ms: 2,
      },
      account_access: {
        account_id: "me",
        role: "owner",
        execution: { kind: "local" },
      },
    });
    const list = conversationList(
      [account("bob")],
      [pair],
      { bob: { pinned: false, custom_alias: "Bobby" } },
      i18n.getFixedT("en"),
      "me",
    );
    expect(list.channelRows[0].conv.name).toBe("Topic");
    expect(list.channelRows[0].renameName).toBe("Topic");
  },
);
