import { startRecoveryRefresh } from "./recoveryRefresh";
import {
  readLinkedSyncPolicy,
  type LinkedPolicyTrigger,
} from "./linkedSyncPolicy";
import { captureRuntimeOwner } from "@/store/ownership";
import { readWithDeadline } from "./readDeadline";
import {
  isDocumentInvalidation,
  subscribeSyncInvalidation,
} from "./syncInvalidation";
import type { FavoriteInfo } from "./types";
import { chat, type AccountPreference } from "@/lib/api/chat";
import { contactPolicy, favorites } from "@/lib/api";
import { useChat } from "@/store/chat";
import { useContactPolicy } from "@/store/contactPolicy";
import { createLinkedPreferencePublisher } from "./linkedPreferencePublisher";

function favoriteValue(record: {
  pinned: boolean;
  custom_alias: string | null;
  hidden?: boolean;
}): string {
  return JSON.stringify({
    pinned: record.pinned,
    custom_alias: record.custom_alias,
    hidden: record.hidden === true,
  });
}

async function localValues(owner: string): Promise<{
  values: Map<string, string>;
  deleted: Set<string>;
}> {
  const [pinned, hidden] = await Promise.all([
    readWithDeadline(() => favorites.get(owner)),
    readWithDeadline(() => contactPolicy.get(owner)),
  ]);
  const values = new Map<string, string>();
  for (const record of pinned)
    values.set(`favorite:${record.id}`, favoriteValue(record));
  for (const record of hidden.contacts)
    values.set(`hidden:${record.account_id}`, JSON.stringify(record.name));
  return { values, deleted: new Set(hidden.deleted ?? []) };
}

/** Preserve saved source-device choices before exposing its pairing code. */
export async function publishContactsBeforeLink(owner: string): Promise<void> {
  const lease = captureRuntimeOwner();
  const accountId = useChat.getState().myAccountId;
  if (!accountId) throw new Error("Account identity is not ready");
  const current = () =>
    lease.owner === owner &&
    lease.current() &&
    useChat.getState().myAccountId === accountId;
  const [records, snapshot] = await Promise.all([
    readWithDeadline(() => chat.getAccountPreferences("contacts", owner)),
    localValues(owner),
  ]);
  if (!current()) throw new Error("Account changed during contact preparation");
  const existing = new Map(records.map((record) => [record.key, record]));
  for (const [key, value] of snapshot.values) {
    // Seeding is not an edit: preserve canonical values and tombstones. The
    // native absent-only operation closes the snapshot-to-write arrival race.
    if (!existing.has(key)) {
      if (!current())
        throw new Error("Account changed during contact preparation");
      await chat.seedAccountPreference(
        "contacts",
        key,
        value,
        owner,
        accountId,
      );
    }
  }
  if (!current()) throw new Error("Account changed during contact preparation");
}

type HiddenChange = { account: string; hidden: boolean; name: string };

function parseContactPreference(
  key: string,
  value: string | null,
): {
  favorite?: FavoriteInfo;
  hidden?: HiddenChange;
} {
  if (key.startsWith("favorite:")) {
    const id = key.slice("favorite:".length);
    if (!/^[a-f0-9]{32}$|^[a-f0-9]{64}$/.test(id)) return {};
    let parsed: unknown = null;
    try {
      if (value !== null) parsed = JSON.parse(value);
    } catch {
      return {};
    }
    if (
      value !== null &&
      (!parsed || typeof parsed !== "object" || Array.isArray(parsed))
    )
      return {};
    const record = (parsed ?? {}) as Record<string, unknown>;
    if (
      ["pinned", "hidden"].some(
        (field) =>
          record[field] !== undefined && typeof record[field] !== "boolean",
      )
    )
      return {};
    if (
      record.custom_alias !== undefined &&
      record.custom_alias !== null &&
      (typeof record.custom_alias !== "string" ||
        Array.from(record.custom_alias).length > 256 ||
        new TextEncoder().encode(record.custom_alias).length > 1024)
    )
      return {};
    return {
      favorite: {
        id,
        pinned: record.pinned === true,
        custom_alias:
          typeof record.custom_alias === "string"
            ? record.custom_alias.trim() || null
            : null,
        hidden: record.hidden === true,
      },
    };
  }
  if (key.startsWith("hidden:")) {
    const account = key.slice("hidden:".length);
    if (!/^[a-f0-9]{32}$/.test(account)) return {};
    let name = account.slice(0, 8);
    if (value !== null) {
      try {
        const parsed: unknown = JSON.parse(value);
        if (typeof parsed === "string" && parsed.length <= 1024) name = parsed;
      } catch {
        return {};
      }
    }
    return { hidden: { account, hidden: value !== null, name } };
  }
  return {};
}

// Native favorites prune empty records and normalize missing optional fields.
function projectedFavorite(favorite: FavoriteInfo) {
  return favorite.pinned || favorite.custom_alias || favorite.hidden
    ? favoriteValue(favorite)
    : undefined;
}

/** Sync local pin/alias/visibility choices through the account preference log. */
export function startLinkedContacts(owner: string): () => void {
  let active = true;
  const lease = captureRuntimeOwner();
  const accountId = useChat.getState().myAccountId;
  const current = () =>
    active &&
    lease.owner === owner &&
    lease.current() &&
    Boolean(accountId) &&
    useChat.getState().myAccountId === accountId;
  let polling = false;
  let dirty = false;
  let baseline: Map<string, string> | undefined;
  const publisher = createLinkedPreferencePublisher(
    (key, value) => {
      if (!current())
        return Promise.reject(
          new Error("Account changed during contact synchronization"),
        );
      return chat.setAccountPreference(
        "contacts",
        key,
        value,
        owner,
        accountId,
      );
    },
    (error) => console.warn("Could not save linked contact preference", error),
  );
  const reconcile = async (trigger?: LinkedPolicyTrigger) => {
    if (!current()) return;
    if (polling) {
      dirty = true;
      return;
    }
    polling = true;
    try {
      // Hold retries until the current policy and latest committed edits are known.
      publisher.setEnabled(false);
      let initial;
      if (!baseline) {
        // A joining device's existing choices are not edits. Keep this one
        // snapshot across paused checks, even if the first policy read fails.
        initial = await localValues(owner);
        if (!current()) return;
        baseline = initial.values;
        trigger = undefined;
      }
      const policy = await readLinkedSyncPolicy(owner, accountId!, trigger);
      if (!current() || !policy.contacts) return;
      const [remote, snapshot] = await Promise.all([
        readWithDeadline(() => chat.getAccountPreferences("contacts", owner)),
        initial ?? localValues(owner),
      ]);
      if (!current()) return;
      const local = snapshot.values;
      if (!initial) {
        for (const [key, value] of local) {
          if (baseline.get(key) !== value) publisher.publish(key, value);
        }
        for (const key of baseline.keys()) {
          if (!local.has(key)) publisher.publish(key, null);
        }
        baseline = local;
      }
      publisher.setEnabled(true);
      const pinned = new Map<AccountPreference, FavoriteInfo>();
      const hidden = new Map<AccountPreference, HiddenChange>();
      const acknowledge = (record: AccountPreference) =>
        publisher.markApplied(record.key, record.revision, record.device_id);
      for (const record of remote) {
        if (
          !publisher.shouldApply(record.key, record.revision, record.device_id)
        )
          continue;
        const change = parseContactPreference(record.key, record.value);
        const before = local.get(record.key);
        if (change.favorite && projectedFavorite(change.favorite) !== before) {
          pinned.set(record, change.favorite);
        } else if (change.hidden) {
          if (snapshot.deleted.has(change.hidden.account)) continue;
          const after = change.hidden.hidden
            ? JSON.stringify(change.hidden.name)
            : undefined;
          if (after !== before) hidden.set(record, change.hidden);
          else acknowledge(record);
        } else {
          // Equal and unsupported values need no write. Unknown formats must
          // never turn into local deletions.
          acknowledge(record);
        }
      }

      // The two native stores commit independently. Advance the baseline for
      // each successful batch before another write or UI reload can fail.
      const committed = (
        record: AccountPreference,
        value: string | undefined,
      ) => {
        if (value === undefined) local.delete(record.key);
        else local.set(record.key, value);
        acknowledge(record);
      };
      if (pinned.size) {
        await favorites.apply(
          owner,
          accountId,
          [...pinned.values()],
          Object.fromEntries(
            Array.from(pinned, ([record, favorite]) => [
              favorite.id,
              JSON.parse(local.get(record.key) ?? "null"),
            ]),
          ),
        );
        if (!current()) return;
        for (const [record, favorite] of pinned)
          committed(record, projectedFavorite(favorite));
        await useChat.getState().loadFavorites();
        if (!current()) return;
      }
      if (hidden.size) {
        const saved = await contactPolicy.apply(
          owner,
          accountId,
          [...hidden.values()],
          Object.fromEntries(
            Array.from(hidden, ([record, change]) => [
              change.account,
              JSON.parse(local.get(record.key) ?? "null"),
            ]),
          ),
        );
        if (!current()) return;
        // Use the native normalized names, including removals.
        const names = new Map(
          saved.contacts.map((entry) => [entry.account_id, entry.name]),
        );
        for (const [record, change] of hidden)
          committed(record, JSON.stringify(names.get(change.account)));
        await useContactPolicy.getState().load(owner);
      }
    } catch (error) {
      if (import.meta.env.PROD)
        console.warn("Could not reconcile linked contacts", error);
    } finally {
      polling = false;
      if (current() && dirty) {
        dirty = false;
        queueMicrotask(() => void reconcile());
      }
    }
  };
  const unlisten = subscribeSyncInvalidation((change) => {
    if (
      change.owner === owner &&
      (isDocumentInvalidation(change) || change.kind === "contacts")
    )
      void reconcile(change);
  });
  void reconcile();
  const stopRecovery = startRecoveryRefresh(() => void reconcile("recovery"));
  return () => {
    active = false;
    publisher.stop();
    unlisten();
    stopRecovery();
  };
}
