import { expect, it } from "vitest";
import { displayIdentity, selectConversationRoster } from "./displayIdentity";
const accounts = [
  {
    account_id: "account-alice",
    device_count: 0,
    names: ["Latest Alice", "Old Alice"],
  },
];
it("uses remarks before durable account names and device or message snapshots", () => {
  expect(
    displayIdentity({
      accountId: "account-alice",
      deviceId: "device-alice",
      fallbackName: "Old message",
      accounts,
      favorites: { "account-alice": { custom_alias: "My friend" } },
    }).name,
  ).toBe("My friend");
});
it("retains the latest account name and account avatar key with an empty offline roster", () => {
  expect(
    displayIdentity({ accountId: "account-alice", accounts, peers: [] }),
  ).toMatchObject({ name: "Latest Alice", id: "account-alice" });
});
it("follows canonical roster updates instead of a captured name", () => {
  const input = {
    accountId: "account-alice",
    fallbackName: "Captured Alice",
    accounts,
  };
  expect(displayIdentity(input).name).toBe("Latest Alice");
  expect(
    displayIdentity({
      ...input,
      accounts: [{ ...accounts[0], names: ["Renamed Alice"] }],
    }).name,
  ).toBe("Renamed Alice");
});
it("resolves device IDs only through a verified roster binding", () => {
  const peer = {
    user_id: "device-alice",
    account_id: "account-alice",
    name: "Alice",
    addr: "127.0.0.1",
    post_office: false,
  };
  expect(
    displayIdentity({ deviceId: peer.user_id, peers: [peer], accounts })
      .accountId,
  ).toBe("account-alice");
  expect(
    displayIdentity({ deviceId: peer.user_id, peers: [], accounts }).accountId,
  ).toBeNull();
});
it("uses a message name before a shortened ID when no canonical name is known", () => {
  expect(
    displayIdentity({
      deviceId: "0123456789abcdef",
      fallbackName: "From message",
    }).name,
  ).toBe("From message");
  expect(
    displayIdentity({
      deviceId: "0123456789abcdef",
      fallbackName: "0123456789abcdef",
    }).name,
  ).toBe("01234567");
});

it("keeps canonical profile data separate from a personal remark", () => {
  const identity = displayIdentity({
    accountId: "account-alice",
    accounts,
    favorites: { "account-alice": { custom_alias: "My friend" } },
  });
  expect(identity).toMatchObject({
    name: "My friend",
    alias: "My friend",
    canonicalName: "Latest Alice",
  });
  expect(accounts[0].names[0]).toBe("Latest Alice");
});
it("does not borrow another account's device name over a signed member binding", () => {
  const identity = displayIdentity({
    accountId: "signed-account",
    deviceId: "rebound-device",
    fallbackName: "Signed member",
    peers: [
      {
        user_id: "rebound-device",
        account_id: "another-account",
        name: "Other person",
        addr: "127.0.0.1",
        post_office: false,
      },
    ],
  });
  expect(identity.accountId).toBe("signed-account");
  expect(identity.name).toBe("Signed member");
});

it("shares account lookups across message rows and rebuilds on directory replacement", () => {
  let reads = 0;
  const directory = Array.from({ length: 100 }, (_, i) => ({
    get account_id() {
      reads++;
      return String(i);
    },
    device_count: 0,
    names: [`Name ${i}`],
  }));
  for (let i = 0; i < 100; i++) {
    expect(
      displayIdentity({ accountId: String(i), accounts: directory }).name,
    ).toBe(`Name ${i}`);
  }
  expect(reads).toBeLessThanOrEqual(directory.length * 2);
  const renamed = { account_id: "99", names: ["Renamed"], device_count: 0 };
  expect(
    displayIdentity({ accountId: "99", accounts: [renamed, ...directory] })
      .name,
  ).toBe("Renamed");
});

it("shares transcript labels across transport changes but tracks the first contact, binding and removal", () => {
  const select = selectConversationRoster();
  const a = {
    user_id: "device-a",
    name: "Alice",
    account_id: "alice",
    addr: "lan:1",
    post_office: false,
  };
  const b = { ...a, user_id: "device-b", name: "Desktop" };
  const c = { ...a, user_id: "legacy", account_id: null, name: "Carol" };
  const initial = select({ peers: [a, b, c] });
  expect(initial.identify({ accountId: "alice" }).name).toBe("Alice");
  expect(
    select({ peers: [c, { ...a, online: false, addr: "lan:2" }, b] }),
  ).toBe(initial);
  const changed = select({ peers: [b, c, a] });
  expect(changed.identify({ accountId: "alice" }).name).toBe("Desktop");
  const infrastructure = select({ peers: [{ ...b, post_office: true }, c, a] });
  expect(infrastructure.identify({ accountId: "alice" }).name).toBe("Alice");
  const rebound = select({
    peers: [{ ...b, post_office: true }, { ...c, account_id: "carol" }, a],
  });
  expect(rebound.accountForMember({ user_id: c.user_id })).toBe("carol");
  expect(
    rebound.accountForMember({ user_id: c.user_id, account_id: "signed" }),
  ).toBe("signed");
  expect(
    select({ peers: [] }).accountForMember({ user_id: c.user_id }),
  ).toBeNull();
});
