// Only presentation data may be read before the app is unlocked. Keep the
// subscription and user's decision under the normal encrypted preference.
import { borrowDatabase, releaseDatabase } from "./device.js";
import {
  committed,
  localPreference,
  noticeCache,
  noticeSaltSlot,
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
async function backgroundView(
  view: NonNullable<View>, subscription: string, name: string, salt: Uint8Array<ArrayBuffer>,
) {
  const registration = await navigator.serviceWorker.getRegistration();
  if (!registration || registration.scope + ".notice-labels" !== name) return;
  const sub = await registration.pushManager.getSubscription();
  if (!sub || await subscriptionId(sub) !== subscription) return;
  const auth = sub.getKey("auth");
  if (!auth || auth.byteLength !== 16) return;
  const source = await crypto.subtle.importKey("raw", auth, "HKDF", false, ["deriveKey"]);
  const key = await crypto.subtle.deriveKey(
    { name: "HKDF", hash: "SHA-256", salt, info: utf8("mesh-talk/local-labels/v1/" + name) },
    source, { name: "AES-GCM", length: 256 }, false, ["encrypt"],
  );
  const { iv, encrypted } = await protect(key, name, { ...view, at: Date.now() });
  if (encrypted.byteLength <= 32768) return new Response(new Blob([salt, iv, encrypted]));
}

async function cacheLabels(
  view: NonNullable<View>, active: Notices, current: () => boolean,
  cache: { name: string; salt: Uint8Array<ArrayBuffer> },
) {
  // A sleeping registration must not hold the privacy lock indefinitely.
  // Only the winner may write. A late subscription lookup has no authority.
  let timer = 0;
  try {
    const response = await Promise.race([
      backgroundView(view, active.subscription, cache.name, cache.salt),
      new Promise<undefined>(resolve => { timer = window.setTimeout(resolve, 900); }),
    ]);
    if (response && current()) await (await caches.open(cache.name)).put(cache.name, response);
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
    // Bind the encrypted copy to this exact publication. This small value
    // can be read without cloning the presentation's non-extractable key.
    const cacheName = record && snapshot && Object.keys(snapshot.labels).length && noticeCache();
    const cache = cacheName
      ? { name: cacheName, salt: crypto.getRandomValues(new Uint8Array(32)) }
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
        if (available && cache) store.put(cache.salt, noticeSaltSlot);
        else store.delete(noticeSaltSlot);
        if (preference) store.put(preference, name);
      } catch (error) {
        tx.abort();
        await done.catch(() => {});
        throw error;
      }
      await done;
      if (available && cache && snapshot && state?.active && current())
        await cacheLabels(snapshot, state.active, current, cache).catch(() => {});
      return snapshot && !available ? "unavailable" : "saved";
    } finally {
      releaseDatabase(db);
    }
  });
}
