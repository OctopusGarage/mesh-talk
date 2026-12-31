// Only presentation data may be read before the app is unlocked. Keep the
// subscription and user's decision under the normal encrypted preference.
import { borrowDatabase, releaseDatabase } from "./device.js";
import {
  committed,
  localPreference,
  noticeCache,
  noticeBackgroundSlot,
  noticeSlot as slot,
  protect,
  retireNoticeCache,
  storageKey,
} from "./message-storage.js";
import type { Contact } from "./recipient.js";
import { fingerprint, utf8 } from "./wire.js";

export function subscriptionId(sub: PushSubscription) {
  const { endpoint, keys } = sub.toJSON();
  return fingerprint(
    "mesh-talk-push-v1",
    utf8(JSON.stringify([endpoint, keys?.auth, keys?.p256dh])),
  );
}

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

// WebKit 283793: a background push can lack IndexedDB. Keep one local
// encrypted projection, scoped to this live push subscription. Its random
// salt, IV and ciphertext stay here. Never use a chat or identity key.
async function backgroundView(view: NonNullable<View>, subscription: string, name: string) {
  const registration = await navigator.serviceWorker.getRegistration();
  if (!registration || registration.scope + ".notice-labels" !== name) return;
  const manager = registration.pushManager;
  const sub = await manager.getSubscription() ?? await manager.getSubscription();
  if (!sub || await subscriptionId(sub) !== subscription) return;
  const auth = sub.getKey("auth");
  if (!auth || auth.byteLength !== 16) return;
  const salt = crypto.getRandomValues(new Uint8Array(32));
  const source = await crypto.subtle.importKey("raw", auth, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt, info: utf8("mesh-talk/local-labels/v1/" + name) },
    source, { name: "AES-GCM", length: 256 }, false, ["encrypt"],
  );
  const { iv, encrypted } = await protect(key, name, { ...view, at: Date.now() });
  if (encrypted.byteLength > 32768) return;
  return new Uint8Array(await new Blob([salt, iv, encrypted]).arrayBuffer());
}

async function prepareBackground(view: NonNullable<View>, active: Notices, name: string) {
  // A sleeping registration must not hold the privacy lock indefinitely.
  // Only the winner may write. A late subscription lookup has no authority.
  let timer = 0;
  try {
    return await Promise.race([
      backgroundView(view, active.subscription, name),
      new Promise<undefined>(resolve => { timer = window.setTimeout(resolve, 900); }),
    ]);
  } finally {
    clearTimeout(timer);
  }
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
    // Prepare once. A worker that cannot clone a CryptoKey can still read
    // the sealed bytes from the same transaction without opening a cache.
    const nameForCache = snapshot && Object.keys(snapshot.labels).length ? noticeCache() : undefined;
    const background = record && snapshot && nameForCache && state?.active && current()
      ? await prepareBackground(snapshot, state.active, nameForCache).catch(() => undefined)
      : undefined;
    const db = await borrowDatabase();
    try {
      const preference =
        write && (await protect(await storageKey(db), name, write));
      if (!current()) return;
      await retireNoticeCache();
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
        if (available && background) store.put(background, noticeBackgroundSlot);
        else store.delete(noticeBackgroundSlot);
        if (preference) store.put(preference, name);
      } catch (error) {
        tx.abort();
        await done.catch(() => {});
        throw error;
      }
      await done;
      if (snapshot && !available) return "unavailable";
      if (nameForCache && current()) {
        if (!background) return "limited";
        // Only workers without IndexedDB need this second copy. A failed
        // cache write must not undo a committed privacy change.
        try {
          const cache = await caches.open(nameForCache);
          if (current()) await cache.put(nameForCache, new Response(background));
        } catch {
          return "limited";
        }
      }
      return "saved";
    } finally {
      releaseDatabase(db);
    }
  });
}
