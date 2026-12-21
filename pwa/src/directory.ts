import { loadDevice, openDatabase, savedBinding } from "./device.js";
import type { Binding } from "./device.js";
import type { DeviceKeys } from "./message.js";
import type { Office } from "./office-request.js";
import type { Contact } from "./recipient.js";
import {
  accountChat,
  phoneAnnouncement,
  verifyRecipient,
} from "./recipient.js";
import { mailRequest, observeOfficeLeases } from "./office.js";
import { federatedMailbox } from "./mailbox.js";
import {
  localPreference,
  storageKey,
  protect,
  unprotect,
} from "./message-storage.js";
import { utf8, hex, unhex } from "./wire.js";

type Target = Pick<Contact, "account" | "device" | "public">;
type PairedDevice = DeviceKeys & { certificate: Binding["certificate"] };
type Box = Awaited<ReturnType<typeof federatedMailbox>>;
type Guard = () => void;
interface Snapshot {
  revision: number;
  contacts: Contact[];
}
interface Introduction {
  key: string;
  until: number;
  pending: Promise<number | false | undefined>;
}

// A device label is private. Only reuse the public profile received in a
// verified desktop reply. Older gateways can omit it without blocking mail.
export function profileKey(binding: Binding) {
  return (
    "profile/" +
    hex(binding.certificate.account_ed25519_pub) +
    "/" +
    hex(binding.source.ed25519_pub)
  );
}

export async function rememberProfile(binding: Binding, name: unknown) {
  if (typeof name !== "string" || !name.trim() || utf8(name).length > 256)
    return;
  const key = profileKey(binding);
  if ((await localPreference(key)) !== name) await localPreference(key, name);
}

// A restored office route can predate the account-name cache. Backfill it
// once per launch from the paired PC, without blocking delivery or submitting
// any text. A later foreground lease picks up the authenticated name.
let profileLookup: string | undefined;
async function officeName(binding: Binding, peer: Target, guard?: Guard) {
  const key = profileKey(binding);
  const name = await localPreference(key).catch(() => undefined);
  if (
    !name &&
    profileLookup !== key &&
    navigator.onLine &&
    binding.source.x25519_pub &&
    document.visibilityState === "visible"
  ) {
    guard?.();
    profileLookup = key;
    void accountChat(
      peer,
      undefined,
      undefined,
      binding,
      undefined,
      undefined,
      guard,
    )
      .then((answer) => rememberProfile(binding, answer.displayName))
      .catch((error) => {
        if (error.name === "AbortError" && profileLookup === key)
          profileLookup = undefined;
      });
  }
  return typeof name === "string" ? name : undefined;
}

// The active route and approved fallback offices share short-lived introductions.
// Its HTTPS port describes the ingress. No LAN address is published for a phone.
const introductions = new Map<string, Introduction>();
export function presenceFor(
  office: Office,
  device: PairedDevice,
  binding: Binding,
  peer: Target,
  box: Box,
) {
  const key = JSON.stringify([
    office.url,
    office.key,
    hex(box.id),
    hex(binding.certificate.signature),
  ]);
  const introduction = introductions.get(key);
  if (
    office.beforeRequest &&
    office.presence &&
    introduction?.key === key &&
    performance.now() < introduction.until
  )
    return introduction.pending;
  const pending = announceAtOffice(office, device, binding, peer, box).catch(
    () => undefined,
  );
  if (office.presence) {
    if (introductions.size >= 8) {
      const oldest = introductions.keys().next();
      if (!oldest.done) introductions.delete(oldest.value);
    }
    introductions.set(key, { key, pending, until: performance.now() + 5000 });
  }
  return pending;
}
export async function announceAtOffice(
  office: Office,
  device: PairedDevice,
  binding: Binding,
  peer: Target,
  box: Box,
) {
  if (!office.presence) return;
  const account = hex(binding.certificate.account_ed25519_pub),
    mailbox = hex(box.id);
  const announce = await phoneAnnouncement(
    device,
    binding.certificate,
    Number(new URL(office.url).port || 443),
    await officeName(binding, peer, office.beforeRequest),
  );
  const lease = JSON.stringify({
    account,
    device: hex(announce.ed25519_pub),
    mailbox,
    announce,
    target: peer.device,
    expires: Math.floor(Date.now() / 1000) + 15,
  });
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8("mesh-talk-office-presence-v1\n" + lease),
      ),
    ),
  );
  const result = await mailRequest(
    office,
    device,
    account,
    mailbox,
    "presence",
    JSON.stringify({ lease, signature, targetAccount: peer.account }),
  );
  const now = Date.now() / 1000;
  if (
    !Number.isSafeInteger(result.expires) ||
    result.expires <= now ||
    result.expires > now + 16
  )
    return;
  if (!result.peer) return false;
  const checked = await verifyRecipient(
    result.peer.announce,
    result.peer.announce.user_id,
  );
  if (
    checked.account !== peer.account ||
    (checked.device === peer.device &&
      hex(checked.public.x25519_pub) !== hex(peer.public.x25519_pub)) ||
    !Number.isSafeInteger(result.peer.expires_at_secs) ||
    result.peer.expires_at_secs > now + 16
  )
    return;
  return result.peer.expires_at_secs > now
    ? Math.min(result.peer.expires_at_secs, result.expires) * 1000
    : false;
}

export function accountOfficeKey(binding: Binding) {
  return "account-offices/" + hex(binding.certificate.signature);
}

// Each office gets only the paired phone's authenticated ciphertext. The
// local key stays inside the same privacy boundary as history and drafts.
export async function directoryExchange(
  offices: Office[],
  peer: Target | undefined,
  local: Snapshot | undefined,
  guard: Guard,
) {
  if (!offices.length || !navigator.onLine) return;
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  // A certified account grant has one stable directory per installation.
  // Only a legacy single-mailbox grant needs a conversation to locate it.
  const approved = await localPreference<Office[]>(accountOfficeKey(binding));
  let shared: Promise<Box> | undefined, legacy: Promise<Box> | undefined;
  const account = hex(binding.certificate.account_ed25519_pub);
  const scope =
    "contacts-v1/" + account + "/" + hex(binding.certificate.signature);
  const db = await openDatabase();
  let key: CryptoKey;
  try {
    key = await storageKey(db);
  } finally {
    db.close();
  }
  const version = local?.revision ?? 0;
  let sealed: Promise<string> | undefined;
  async function seal() {
    if (!local) throw Error("Missing directory snapshot");
    const contacts: Contact[] = local.contacts.map(
      ({ avatar, ...peer }) => peer,
    );
    let remaining = 91000 - utf8(JSON.stringify(contacts)).length;
    if (remaining < 0) throw Error("Directory too large");
    for (const [i, p] of local.contacts.entries()) {
      if (!p.avatar) continue;
      if (p.avatar.length + 16 > remaining) {
        delete contacts[i].avatarRevision;
        continue;
      }
      contacts[i].avatar = p.avatar;
      remaining -= p.avatar.length + 16;
    }
    const { iv, encrypted } = await protect(
      key,
      scope + "/" + version,
      contacts,
    );
    const data = new Uint8Array(encrypted);
    let binary = "";
    for (let i = 0; i < data.length; i += 8192)
      binary += String.fromCharCode(...data.subarray(i, i + 8192));
    return hex(iv) + btoa(binary);
  }
  const rows = await Promise.allSettled(
    offices.map(async (office) => {
      const stable =
        binding.source.x25519_pub &&
        approved?.some(
          (route) => route.key === office.key && route.url === office.url,
        );
      if (!stable && !peer) return;
      const box = stable
        ? await (shared ??= federatedMailbox(device, {
            public: binding.source,
          }))
        : await (legacy ??= federatedMailbox(device, peer!));
      const send = (
        body: { revision: number; data?: string },
        mailbox = hex(box.id),
      ) =>
        mailRequest(
          {
            ...office,
            beforeRequest: guard,
            signal: AbortSignal.timeout(4500),
          },
          device,
          account,
          mailbox,
          "directory",
          JSON.stringify(body),
        );
      let reply = await send({ revision: version });
      if (
        stable &&
        peer &&
        !local &&
        reply.revision === 0 &&
        hex(peer.public.ed25519_pub) !== hex(binding.source.ed25519_pub)
      ) {
        const previous = await (legacy ??= federatedMailbox(device, peer));
        reply = await send({ revision: 0 }, hex(previous.id));
      }
      if (!Number.isSafeInteger(reply.revision) || reply.revision < 0) return;
      if (reply.revision < version) {
        sealed ??= seal();
        await send({ revision: version, data: await sealed });
      } else if (
        reply.revision > version &&
        typeof reply.data === "string" &&
        reply.data.length <= 120 * 1024
      ) {
        const contacts = await unprotect(key, scope + "/" + reply.revision, {
          iv: unhex(reply.data.slice(0, 24), 12),
          encrypted: Uint8Array.from(atob(reply.data.slice(24)), (c) =>
            c.charCodeAt(0),
          ).buffer,
        });
        if (Array.isArray(contacts) && contacts.length <= 64)
          return { revision: reply.revision, contacts };
      }
    }),
  );
  return rows
    .flatMap((r) => (r.status === "fulfilled" && r.value ? [r.value] : []))
    .sort((a, b) => b.revision - a.revision)[0];
}

export async function renewPhone(
  offices: Office[],
  peer: Target,
  guard: Guard,
  onPresence: (until: number) => void,
) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, peer);
  await observeOfficeLeases(
    offices.map(async (office) =>
      navigator.locks.request(
        "phone-lease/" + office.key,
        { ifAvailable: true },
        async (lock) => {
          if (!lock) return;
          guard();
          return presenceFor(
            {
              ...office,
              beforeRequest: guard,
              signal: AbortSignal.timeout(5000),
            },
            device,
            binding,
            peer,
            box,
          );
        },
      ),
    ),
    guard,
    onPresence,
  );
}

// Resolve opaque account hints locally. No contact identifiers go to the relay.
// Build at most once per directory generation and only on an unmatched hint.
export async function inboxIndex(binding: Binding) {
  const owner = hex(binding.certificate.signature);
  const directory = await localPreference<Snapshot>("directory/" + owner);
  const entries = new Map<string, Contact>();
  if (!directory) return entries;
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  for (const peer of directory.contacts.slice(0, 64)) {
    if (document.hidden) break;
    const box = await federatedMailbox(device, peer);
    entries.set(hex(box.id), peer);
  }
  return entries;
}
