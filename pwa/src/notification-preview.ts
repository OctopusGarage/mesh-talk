// Only presentation data may be read before the app is unlocked. Keep the
// subscription and user's decision under the normal encrypted preference.
import { borrowDatabase, releaseDatabase } from "./device.js";
import {
  committed,
  localPreference,
  noticeSlot as slot,
  protect,
  storageKey,
} from "./message-storage.js";
import type { Contact } from "./recipient.js";

export type Notices = {
  provider: string;
  revision: string;
  subscription: string;
  roster: string;
  muted: string[];
  tokens: Record<string, string>;
};
export type Preference = {
  active?: Notices;
  pending?: Notices;
  muted?: string[];
  showSender?: boolean;
};

export const contactId = (peer: Contact) => peer.account + "/" + peer.device;

// A verified directory supplies the label. Neither the push nor an address
// can supply text. Bound the result even for a pathological grapheme.
function label(peer: Contact) {
  const clean = (value?: string | null) =>
    (value ?? "")
      .replace(/[\p{Cc}\p{Bidi_Control}\u2028\u2029]/gu, " ")
      .replace(/\s+/gu, " ")
      .trim();
  const text = clean(peer.remark) || clean(peer.name);
  return Array.from(text).slice(0, 48).join("").trim();
}

export function presentation(
  saved: Preference,
  contacts: Map<string, Contact> | undefined,
  zh: boolean,
) {
  const { active } = saved;
  if (!active || saved.pending) return;
  const labels: Record<string, string> = {};
  if (saved.showSender === true && contacts) {
    const targets = Object.entries(active.tokens);
    if (targets.length > 96) return;
    for (const [id, token] of targets) {
      const peer = contacts.get(id);
      if (
        !peer ||
        active.muted.includes(peer.account) ||
        !/^[0-9a-f]{32}$/.test(token)
      )
        continue;
      const value = label(peer);
      if (value) labels[token] = value;
    }
  }
  return { test: active.revision, labels, zh };
}

type View = ReturnType<typeof presentation>;

// The push handler can use this independent, non-exportable key while the
// app is locked. It must never receive the message key or a directory row.
async function seal(view: NonNullable<View>) {
  const key = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
  return { key, payload: await protect(key, slot, view) };
}

// Order local publication separately from the network subscription lock.
// A delayed directory callback cannot resurrect an earlier privacy choice.
export async function publishNotice(
  name: string,
  write: Preference | undefined,
  view: (state: Preference) => View,
  current: () => boolean,
) {
  return navigator.locks.request(slot, async () => {
    if (!current()) return;
    const state = write ?? (await localPreference<Preference>(name));
    const snapshot = state && view(state);
    // A browser that cannot persist a second CryptoKey must still be able
    // to turn off names, mute a chat and unsubscribe.
    const record = snapshot && (await seal(snapshot).catch(() => undefined));
    const db = await borrowDatabase();
    try {
      const preference =
        write && (await protect(await storageKey(db), name, write));
      if (!current()) return;
      const tx = db.transaction("identity", "readwrite");
      const store = tx.objectStore("identity");
      const done = committed(tx);
      let available = false;
      try {
        if (record) {
          try {
            store.put(record, slot);
            available = true;
          } catch (error) {
            if (!(
              error instanceof DOMException && error.name === "DataCloneError"
            ))
              throw error;
          }
        }
        if (!available) store.delete(slot);
        if (preference) store.put(preference, name);
      } catch (error) {
        tx.abort();
        await done.catch(() => {});
        throw error;
      }
      await done;
      return snapshot && !available ? "unavailable" : "saved";
    } finally {
      releaseDatabase(db);
    }
  });
}
