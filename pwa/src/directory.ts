import { observeParticipants, acceptAnnouncements, availabilityTurn, participantPage, legacyPresence, type Permission } from "./availability.js";
import {
  loadDevice,
  borrowDatabase,
  releaseDatabase,
  savedBinding,
} from "./device.js";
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
import { federatedMailbox, federatedMailboxId } from "./mailbox.js";
import {
  localPreference,
  storageKey,
  protect,
  unprotect,
} from "./message-storage.js";
import { utf8, hex, unhex, verify } from "./wire.js";

type Target = Pick<Contact, "account" | "device" | "public">;
type PairedDevice = DeviceKeys & { certificate: Binding["certificate"] };
type Box = Awaited<ReturnType<typeof federatedMailbox>>;
type Guard = () => void;
interface Snapshot {
  noteLinks?: import("./contact-notes.js").NoteLink[];
  denied?: boolean;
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
type DirectoryWatch = {
  observation?: Awaited<ReturnType<typeof observeParticipants>>;
  page: Map<string, Permission>;
  receive: (account: string, until: number, routed?: boolean) => void;
};
const introductions = new Map<string, Introduction>();
export function presenceFor(
  office: Office,
  device: PairedDevice,
  binding: Binding,
  peer: Target,
  box: Box,
  subscriptions?: DirectoryWatch,
) {
  const key = JSON.stringify([
    office.url,
    office.key,
    hex(box.id),
    hex(binding.certificate.signature),
    subscriptions?.observation?.packet.id ?? !!subscriptions,
  ]);
  const introduction = introductions.get(key);
  if (
    office.beforeRequest &&
    office.presence &&
    introduction?.key === key &&
    performance.now() < introduction.until
  )
    return introduction.pending;
  const pending = announceAtOffice(office, device, binding, peer, box, subscriptions).catch(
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
  subscriptions?: DirectoryWatch,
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
  // An additive outer field keeps the strict v1 lease readable by old
  // bridges. No names, comments or stable account ids enter the watch.
  const rows = [...(subscriptions?.page.values() ?? [])];
  const watch = rows.length ? JSON.stringify([rows[0].through,rows.map(row=>row.tag)]) : undefined;
  const watchSignature = watch ? hex(new Uint8Array(await crypto.subtle.sign(
    "Ed25519",device.signing.privateKey,utf8("mesh-talk-office-watch-v2\n"+lease+"\n"+watch),
  ))) : undefined;
  const result = await mailRequest(
    office,
    device,
    account,
    mailbox,
    "presence",
    JSON.stringify({ lease, signature, targetAccount: peer.account, watch, watchSignature,
      observe: subscriptions?.observation?.packet }),
  );
  if (subscriptions?.observation && !await subscriptions.observation.accept(result.observation)) {
    // A hibernated writer or a connection replaced mid-turn may need the
    // full signed audience again. Restore reciprocal coverage immediately.
    await availabilityTurn([office],binding,device,mailbox,subscriptions.page,
      () => office.beforeRequest?.(),subscriptions.receive,true);
  }
  if (typeof result.forwarding === "boolean" || typeof result.peerRouteMs === "number")
    office.routeHint?.(mailbox, result.forwarding, undefined, result.peerRouteMs);
  const now = Date.now() / 1000;
  if (
    !Number.isSafeInteger(result.expires) ||
    result.expires <= now ||
    result.expires > now + 16
  )
    return;
  if (subscriptions)
    await acceptAnnouncements(result.peers, subscriptions.page, result.expires,
      () => office.beforeRequest?.(), subscriptions.receive);
  if (!result.peer) return;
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
  if (result.peer.expires_at_secs <= now) return false;
  const until = Math.min(result.peer.expires_at_secs, result.expires) * 1000;
  office.routeHint?.(mailbox, undefined, until);
  return until;
}

export function accountOfficeKey(binding: Binding) {
  return "account-offices/" + hex(binding.certificate.signature);
}

interface DirectoryPage {
  slot: number;
  revision: number;
  digest: string;
}
interface Manifest {
  pages: DirectoryPage[];
}
type Replica = { revision: number; data?: string };
const pageLimit = 15;
const pageBytes = 91000;
async function checksum(value: unknown) {
  return hex(
    new Uint8Array(
      await crypto.subtle.digest("SHA-256", utf8(JSON.stringify(value))),
    ),
  );
}

// Reserve both slots per page so an interrupted upload never mutates the
// published generation. Prioritize identities over optional avatar bytes.
function partition(contacts: Contact[], limit: number) {
  // A renamed contact may move across the displayed list. Keep storage
  // order independent of the locale and display name.
  contacts = [...contacts].sort((a, b) =>
    a.account < b.account ? -1 : a.account > b.account ? 1 : 0,
  );
  const pages: Contact[][] = [[]];
  const identityBytes = contacts.reduce(
    (total, { avatar, avatarRevision, ...row }) =>
      total + utf8(JSON.stringify(row)).length + 1,
    0,
  );
  const identityLimit =
    limit === 1
      ? pageBytes
      : Math.min(
          pageBytes,
          Math.max(40000, Math.ceil(identityBytes / limit) + 2048),
        );
  const sizes = [2];
  // Keep page boundaries independent of avatar changes. An omitted image
  // must not advertise a revision that would suppress a later desktop fetch.
  for (const contact of contacts) {
    const { avatar, avatarRevision, ...row } = contact;
    const identity = avatar ? row : contact;
    const bytes = utf8(JSON.stringify(identity)).length + 1;
    if (sizes[sizes.length - 1] + bytes > identityLimit) {
      if (pages.length >= limit || bytes + 2 > pageBytes)
        throw Error("Directory too large");
      pages.push([]);
      sizes.push(2);
    }
    pages[pages.length - 1].push(identity);
    sizes[sizes.length - 1] += bytes;
  }
  let index = 0;
  for (const [i, page] of pages.entries()) {
    for (const [j, identity] of page.entries()) {
      const original = contacts[index++];
      if (original === identity) continue;
      const extra =
        utf8(JSON.stringify(original)).length -
        utf8(JSON.stringify(identity)).length;
      if (sizes[i] + extra <= pageBytes) {
        page[j] = original;
        sizes[i] += extra;
      }
    }
  }
  return pages;
}

async function directoryCodec(scope: string) {
  const db = await borrowDatabase();
  let key: CryptoKey;
  try {
    key = await storageKey(db);
  } finally {
    releaseDatabase(db);
  }

  async function seal(id: string, value: unknown) {
    const { iv, encrypted } = await protect(key, scope + "/" + id, value);
    const data = new Uint8Array(encrypted);
    let binary = "";
    for (let i = 0; i < data.length; i += 8192)
      binary += String.fromCharCode(...data.subarray(i, i + 8192));
    return hex(iv) + btoa(binary);
  }
  async function open<T = Contact[] | Manifest>(id: string, reply: Replica) {
    if (typeof reply.data !== "string" || reply.data.length > 120 * 1024)
      throw Error("Missing directory page");
    return unprotect<T>(key, scope + "/" + id, {
      iv: unhex(reply.data.slice(0, 24), 12),
      encrypted: Uint8Array.from(atob(reply.data.slice(24)), (c) =>
        c.charCodeAt(0),
      ).buffer,
    });
  }
  return { seal, open };
}

// A separate opaque row keeps gateway recovery independent of contact pages.
// Only this installation can decrypt it. No grants or active routes are restored.
interface GatewayCopy {
  revision: number;
  hints: unknown[];
}
export async function gatewayExchange(
  binding: Binding,
  office: Office,
  local: GatewayCopy | undefined,
  guard: Guard,
) {
  const scope = "gateway-hints-v1/" + hex(binding.certificate.signature);
  const mailbox = "4d544633" + (await checksum(scope)).slice(0, 56);
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const { seal, open } = await directoryCodec(scope);
  const send = (revision: number, data?: string) =>
    mailRequest(
      { ...office, beforeRequest: guard, signal: AbortSignal.timeout(5000) },
      device,
      hex(binding.certificate.account_ed25519_pub),
      mailbox,
      "directory",
      JSON.stringify({ revision, data }),
    );
  return navigator.locks.request(scope + "/" + office.key, async () => {
    guard();
    const version = local?.revision ?? 0;
    const reply = await send(version);
    guard();
    if (!Number.isSafeInteger(reply.revision) || reply.revision < 0) return;
    if (reply.revision < version && local) {
      const data = await seal(String(version), local.hints);
      guard();
      await send(version, data);
    } else if (reply.revision > version) {
      const hints = await open<unknown[]>(String(reply.revision), reply);
      guard();
      return { revision: reply.revision, hints };
    }
  });
}

// Successful publications suppress identical event-driven work. Recovery
// reads and explicit refreshes always consult the office.
const published = new Map<string, number>();
// Each office gets only the paired phone's authenticated ciphertext. The
// local key stays inside the same privacy boundary as history and drafts.
export async function directoryExchange(
  offices: Office[],
  peer: Target | undefined,
  local: Snapshot | undefined,
  guard: Guard,
  publishing = false,
) {
  if (local?.denied || !offices.length || !navigator.onLine) return;
  // A route can go offline while waiting for the lock or signing a challenge.
  // Check each send, including publication started by a previous route save.
  const beforeRequest = () => {
    guard?.();
    if (!navigator.onLine) throw new DOMException("Offline", "AbortError");
  };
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
  const { seal, open } = await directoryCodec(scope);
  const version = local?.revision ?? 0;
  const pageBox = async (slot: number) =>
    "4d544633" + (await checksum([scope, "page", slot])).slice(0, 56);
  let prepared: Contact[][] | undefined;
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
            beforeRequest,
            signal: AbortSignal.timeout(4500),
          },
          device,
          account,
          mailbox,
          "directory",
          JSON.stringify(body),
        );
      return navigator.locks.request(
        "directory/" + scope + "/" + office.key,
        async () => {
          guard?.();
          const id = [scope,office.key,office.url,version].join("/");
          if (publishing && stable && local && (published.get(id) ?? 0) > performance.now())
            return;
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
          if (!Number.isSafeInteger(reply.revision) || reply.revision < 0)
            return;
          if (reply.revision < version && local) {
            const chunks = stable
              ? (prepared ??= partition(local.contacts, pageLimit))
              : partition(local.contacts, 1);
            let root: Contact[] | Manifest = chunks[0];
            if (chunks.length > 1) {
              const prior = reply.revision
                ? await send({ revision: 0 })
                : undefined;
              const old = prior && (await open(String(prior.revision), prior));
              const pages: DirectoryPage[] = [];
              for (const [i, chunk] of chunks.entries()) {
                guard?.();
                const prev =
                  old && !Array.isArray(old) ? old.pages[i] : undefined;
                const digest = await checksum(chunk);
                if (prev?.digest === digest) {
                  pages.push(prev);
                  continue;
                }
                const slot = prev?.slot === i * 2 ? i * 2 + 1 : i * 2;
                const data = await seal("page/" + slot + "/" + version, chunk);
                const written = await send(
                  { revision: version, data },
                  await pageBox(slot),
                );
                if (written.revision !== version)
                  throw Error("Directory write superseded");
                pages.push({ slot, revision: version, digest });
              }
              root = { pages };
            }
            guard?.();
            reply = await send({
              revision: version,
              data: await seal(String(version), root),
            });
          } else if (reply.revision > version) {
            const root = await open(String(reply.revision), reply);
            const contacts: Contact[] = [];
            if (Array.isArray(root)) contacts.push(...root);
            else {
              if (
                !stable ||
                !root.pages.length ||
                root.pages.length > pageLimit
              )
                return;
              // A newer manifest can reuse authenticated local pages. A cache
              // too large for this replica must not block recovery of a smaller one.
              if (local && !prepared) {
                try {
                  prepared = partition(local.contacts, pageLimit);
                } catch {
                  // Fall back to fetching the published pages.
                }
              }
              for (const [i, page] of root.pages.entries()) {
                guard?.();
                if (page.slot !== i * 2 && page.slot !== i * 2 + 1) return;
                const cached = prepared?.[i];
                if (cached && (await checksum(cached)) === page.digest) {
                  contacts.push(...cached);
                  continue;
                }
                const row = await send(
                  { revision: 0 },
                  await pageBox(page.slot),
                );
                if (row.revision !== page.revision) return;
                const chunk = await open(
                  "page/" + page.slot + "/" + page.revision,
                  row,
                );
                if (
                  !Array.isArray(chunk) ||
                  (await checksum(chunk)) !== page.digest
                )
                  return;
                contacts.push(...chunk);
              }
            }
            if (contacts.length <= 2048)
              return { revision: reply.revision, contacts };
          }
          if (stable && local && reply.revision === version) {
            guard?.();
            published.delete(id);
            if (published.size >= 16) published.delete(published.keys().next().value!);
            published.set(id, performance.now() + 300000);
          }
        },
      );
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
  interests?: Map<string, Permission | undefined>,
  receive?: (account: string, until: number, routed?: boolean) => void,
) {
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, peer);
  const participating = offices.filter(o => o.presence && o.participantOnly);
  const page = interests?.size && receive && participating.length
    ? await participantPage(binding, device, interests.keys(), guard) : undefined;
  guard();
  const observers = new Map<string,DirectoryWatch["observation"]>();
  if (page && receive) {
    await Promise.all(participating.map(async office => {
      const observer = await observeParticipants(office,binding,device,hex(box.id),page,guard,receive);
      if (observer) observers.set(office.key + "/" + office.url,observer);
    }));
  }
  guard();
  const availability = async () => {
    if (!receive || !interests?.size) return;
    if (page) {
      const modern = participating.filter(o => !legacyPresence(o) && !observers.has(o.key + "/" + o.url));
      await availabilityTurn(modern,binding,device,hex(box.id),page,guard,receive,true);
    }
    // A host that did not advertise participation can still accept the
    // original scoped permit. Transport and authorization failures never
    // imply missing protocol support.
    guard();
    const old = offices.filter(o => !o.participantOnly || legacyPresence(o));
    if (!old.length) return;
    const scoped = new Map<string, Permission>();
    for (const [id,grant] of interests) if (grant) scoped.set(id,grant);
    await availabilityTurn(old,binding,device,hex(box.id),scoped,guard,receive);
  };
  await Promise.all([availability().catch(() => {}), observeOfficeLeases(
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
            office.participantOnly && page && receive ? {page,receive,observation:observers.get(office.key + "/" + office.url)} : undefined,
          );
        },
      ),
    ),
    guard,
    onPresence,
  )]);
}

// Resolve opaque account hints locally. No contact identifiers go to the relay.
// Build at most once per directory generation and only on an unmatched hint.
function address(peer: Target) {
  return JSON.stringify([
    peer.account,
    peer.device,
    peer.public.ed25519_pub,
    peer.public.x25519_pub,
  ]);
}

export function sameAddresses(before: Contact[], after: Contact[]) {
  if (before.length !== after.length) return false;
  const known = new Set(before.map(address));
  return after.every((peer) => known.delete(address(peer)));
}

export async function inboxIndex(
  binding: Binding,
  previous = new Map<string, Contact>(),
  active = () => true,
) {
  const owner = hex(binding.certificate.signature);
  const directory = await localPreference<Snapshot>("directory/" + owner);
  const entries = new Map<string, Contact>();
  if (!directory || directory.denied) return entries;
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const known = new Map(
    Array.from(previous, ([id, peer]) => [address(peer), id]),
  );
  for (const peer of directory.contacts) {
    if (document.hidden || !active())
      throw new DOMException("Inactive", "AbortError");
    const id =
      known.get(address(peer)) ?? hex(await federatedMailboxId(device, peer));
    entries.set(id, peer);
  }
  return entries;
}

// Only an approved LAN office can introduce other local listeners. Bind
// the answer to this request even when the WSS session is multiplexed.
export async function nearbyListeners(
  binding: Binding,
  office: Office,
  guard: Guard,
) {
  const device = { ...(await loadDevice()), certificate: binding.certificate };
  const box = await federatedMailbox(device, { public: binding.source });
  const challenge = hex(crypto.getRandomValues(new Uint8Array(32)));
  guard();
  const result = (await mailRequest(
    { ...office, beforeRequest: guard, signal: AbortSignal.timeout(5500) },
    device,
    hex(binding.certificate.account_ed25519_pub),
    hex(box.id),
    "directory",
    JSON.stringify({ gateways: challenge }),
  )) as unknown as { offices: unknown[]; signature: string };
  if (
    !Array.isArray(result.offices) ||
    result.offices.length > 32 ||
    !(await verify(
      unhex(office.key, 32),
      unhex(result.signature, 64),
      utf8(
        JSON.stringify([
          "mesh-talk-lan-directory-v1",
          challenge,
          result.offices,
        ]),
      ),
    ))
  )
    throw Error("Invalid office suggestion");
  guard();
  return result.offices;
}
