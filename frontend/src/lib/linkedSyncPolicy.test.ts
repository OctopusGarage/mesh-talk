import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePacks } from "@/store/packs";
import { chat, contactPolicy, favorites } from "./api";
import { accountDocuments } from "./api/accountDocuments";
import { startLinkedAppearance } from "./linkedAppearance";
import { startLinkedContacts } from "./linkedContacts";
import { startLinkedReadReceipts } from "./linkedReadReceipts";
import { readLinkedSyncPolicy } from "./linkedSyncPolicy";
import { RECOVERY_REFRESH_MS } from "./recoveryRefresh";
import { notifySyncInvalidation } from "./syncInvalidation";

vi.mock("./api/settings", async (original) => ({
  ...(await original<typeof import("./api/settings")>()),
  reconcileAccountSettings: async () => null,
}));
vi.mock("./personalStickers", () => ({ personal: () => null }));
vi.mock("./linkedAvatarOverrides", () => ({
  startLinkedAvatarOverrides: () => () => {},
}));

const owner = "local";
const disabled = {
  contacts: false,
  history: false,
  appearance: false,
  attachments: false,
  profile: false,
};
const stop: Array<() => void> = [];
beforeEach(() => {
  vi.useFakeTimers();
  const auth = useAuth.getState();
  const chatState = useChat.getState();
  const packs = usePacks.getState();
  stop.push(() => {
    useAuth.setState(auth);
    useChat.setState(chatState);
    usePacks.setState(packs, true);
  });
  useAuth.setState({
    user: { id: owner, username: owner, display_name: owner },
  });
  useChat.setState({ ready: true, myAccountId: "account" });
  vi.spyOn(favorites, "get").mockResolvedValue([]);
  vi.spyOn(contactPolicy, "get").mockResolvedValue({ owner, contacts: [] });
  vi.spyOn(usePacks.getState(), "load").mockImplementation(async () => {
    usePacks.setState({ loaded: true });
  });
  vi.spyOn(usePacks.getState(), "forEachPending").mockResolvedValue();
});
afterEach(() => {
  while (stop.length) stop.pop()!();
  vi.restoreAllMocks();
  vi.useRealTimers();
});

it.each([true, false])(
  "shares one policy read per wake (appearance first: %s)",
  async (appearanceFirst) => {
    const policy = vi
      .spyOn(chat, "getDeviceSyncPolicy")
      .mockResolvedValue(disabled);
    // Appearance also starts the linked customization library.
    if (appearanceFirst) stop.push(startLinkedAppearance(owner));
    stop.push(startLinkedContacts(owner));
    stop.push(startLinkedReadReceipts(owner));
    if (!appearanceFirst) stop.push(startLinkedAppearance(owner));
    await vi.advanceTimersByTimeAsync(0);
    const preferences = vi
      .spyOn(chat, "getAccountPreferences")
      .mockResolvedValue([]);
    const list = vi
      .spyOn(accountDocuments, "list")
      .mockResolvedValue({ items: [], next: null, digest: [] });
    policy.mockResolvedValue({
      ...disabled,
      history: true,
      contacts: true,
      appearance: true,
    });
    policy.mockClear();

    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(policy).toHaveBeenCalledTimes(1);
    expect(preferences.mock.calls.map(([key]) => key).sort()).toEqual([
      "appearance",
      "contacts",
    ]);
    expect(list.mock.calls.map(([, , key]) => key).sort()).toEqual([
      "customization_pack",
      "read_receipt",
    ]);
    policy.mockResolvedValue(disabled);
    notifySyncInvalidation({ owner, kind: "state", scope: "documents" });
    await vi.advanceTimersByTimeAsync(0);
    expect(policy).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(RECOVERY_REFRESH_MS);
    expect(policy).toHaveBeenCalledTimes(3);
    expect(preferences).toHaveBeenCalledTimes(2);
    expect(list).toHaveBeenCalledTimes(2);
  },
);

it("keeps a new notification independent of a pending read and observes policy changes after writes", async () => {
  const policy = vi
    .spyOn(chat, "getDeviceSyncPolicy")
    .mockResolvedValue(disabled);
  const list = vi
    .spyOn(accountDocuments, "list")
    .mockResolvedValue({ items: [], next: null, digest: [] });
  stop.push(startLinkedContacts(owner), startLinkedReadReceipts(owner));
  await vi.advanceTimersByTimeAsync(0);
  policy.mockClear();
  let release!: (policy: typeof disabled) => void;
  policy.mockReturnValueOnce(
    new Promise((resolve) => {
      release = resolve;
    }),
  );
  notifySyncInvalidation({ owner, kind: "contacts" });
  notifySyncInvalidation({ owner, kind: "state", scope: "read_receipts" });
  expect(policy).toHaveBeenCalledTimes(2);
  await vi.advanceTimersByTimeAsync(0);
  expect(list).not.toHaveBeenCalled();
  const enabled = { ...disabled, history: true };
  vi.spyOn(chat, "setDeviceSyncCategory").mockResolvedValue(enabled);
  await chat.setDeviceSyncCategory("history", true, owner);
  policy.mockResolvedValue(enabled);
  notifySyncInvalidation({ owner, kind: "state", scope: "read_receipts" });
  await vi.advanceTimersByTimeAsync(0);
  expect(list).toHaveBeenCalledOnce();
  release(disabled);
  await vi.advanceTimersByTimeAsync(0);
});

it("keeps the shared deadline, releases late results and starts fresh after a timeout", async () => {
  let release!: (policy: typeof disabled) => void;
  const policy = vi
    .spyOn(chat, "getDeviceSyncPolicy")
    .mockResolvedValue(disabled);
  stop.push(startLinkedReadReceipts(owner), startLinkedContacts(owner));
  await vi.advanceTimersByTimeAsync(0);
  policy.mockClear();
  const list = vi.spyOn(accountDocuments, "list");
  policy.mockReturnValueOnce(
    new Promise((resolve) => {
      release = resolve;
    }),
  );
  notifySyncInvalidation({ owner, kind: "state" });
  await vi.advanceTimersByTimeAsync(10_000);
  expect(policy).toHaveBeenCalledOnce();
  notifySyncInvalidation({ owner, kind: "state" });
  expect(policy).toHaveBeenCalledTimes(2);
  release({ ...disabled, history: true });
  await vi.advanceTimersByTimeAsync(0);
  expect(list).not.toHaveBeenCalled();
});

it("never joins another account or retired runtime even in the same dispatch", async () => {
  const policy = vi
    .spyOn(chat, "getDeviceSyncPolicy")
    .mockResolvedValue(disabled);
  const read = () => readLinkedSyncPolicy(owner, "account", "recovery");
  const first = read();
  expect(read()).toBe(first);
  useChat.setState((s) => ({ identityEpoch: s.identityEpoch + 1 }));
  const replacement = read();
  const other = readLinkedSyncPolicy(owner, "other", "recovery");
  await Promise.all([first, replacement, other]);
  expect(policy).toHaveBeenCalledTimes(3);
});

it("reads policy after a delayed library load so a revocation takes effect", async () => {
  const policy = vi
    .spyOn(chat, "getDeviceSyncPolicy")
    .mockResolvedValue(disabled);
  const preferences = vi
    .spyOn(chat, "getAccountPreferences")
    .mockResolvedValue([]);
  const list = vi
    .spyOn(accountDocuments, "list")
    .mockResolvedValue({ items: [], next: null, digest: [] });
  stop.push(startLinkedAppearance(owner));
  await vi.advanceTimersByTimeAsync(0);

  let loaded!: () => void;
  usePacks.setState({ loaded: false });
  vi.mocked(usePacks.getState().load).mockReturnValueOnce(
    new Promise((resolve) => {
      loaded = resolve;
    }),
  );
  policy.mockClear().mockResolvedValue({ ...disabled, appearance: true });
  notifySyncInvalidation({ owner, kind: "state", scope: "documents" });
  await vi.advanceTimersByTimeAsync(0);
  expect(preferences).toHaveBeenCalledOnce();
  expect(policy).toHaveBeenCalledOnce();
  policy.mockResolvedValue(disabled);
  loaded();
  await vi.advanceTimersByTimeAsync(0);
  expect(policy).toHaveBeenCalledTimes(2);
  expect(list).not.toHaveBeenCalled();
});
