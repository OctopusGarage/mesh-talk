import { installationReport } from "./install.js";
import { officeCandidateLimit } from "./office.js";
import { verifyCertificate } from "./envelope.js";
import { contact, identityReply, ConnectionProblem } from "./connection.js";
import { loadDevice, savedBinding } from "./device.js";
import { bytes, utf8, join, hex, unhex, fingerprint, verify } from "./wire.js";

import type { Binding, PublicDevice } from "./device.js";
import type { DeviceKeys, Peer } from "./message.js";
import type { Bytes } from "./wire.js";

export type Gateway = Pick<Binding, "gateway" | "source"> & { root?: string };
// The enrolled account stays fixed while the foreground socket owner selects
// a reachable computer. Never use another tab's replacement enrollment.
let selectDesktop: ((binding: Binding) => Gateway) | undefined;
export function desktopSelector(select: (binding: Binding) => Gateway) {
  selectDesktop = select;
}
export function activeDesktop(binding: Binding): Binding {
  const source = selectDesktop?.(binding);
  return source
    ? { ...binding, gateway: source.gateway, source: source.source }
    : binding;
}
interface ContactReply {
  noteLinks?: unknown;
  availability?: unknown;
  remarks?: unknown;
  next?: string | null;
  pageProof?: string;
  records: Announcement[];
  gateways: [string, string, string, string | null][];
  offices: unknown[];
  gatewayProof: string;
}
export interface Announcement extends PublicDevice {
  user_id: string;
  name: string;
  tcp_port: number;
  post_office: boolean;
  account_cert: Binding["certificate"];
  sig: number[];
  profileProof?: unknown;
  online?: unknown;
  avatarRevision?: unknown;
  avatar?: unknown;
}
export interface Contact extends Peer {
  noteConflict?: string[];
  availability?: import("./availability.js").Permission;
  // Private to the linked account. Undefined is a legacy host, null a clear.
  remark?: string | null;
  name: string;
  device: string;
  avatarRevision?: string;
  avatar?: string | null;
}
interface Directory {
  availability?: Contact["availability"][];
  complete: boolean;
  remarks?: (string | null)[];
  next?: string | null;
  offices: unknown[];
  desktops: Gateway[];
  records: Announcement[];
  nonce: Bytes;
  gateway: Bytes;
}
interface SendText {
  id: string;
  text: string;
}
interface SentCopy extends SendText {
  clock: number;
}
interface HistoryRow extends SentCopy {
  own: boolean;
  delivered: boolean;
}
interface AccountReply {
  nonce: string;
  account: string;
  online: boolean;
  delivered: boolean;
  messages: HistoryRow[];
  historyVersion?: string | null;
  unchanged?: boolean;
  accepted?: string | null;
  displayName?: string | null;
  historySync?: boolean;
  copied?: boolean;
  offices?: unknown;
}
function lengthPrefix(value: Bytes) {
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, value.length);
  return join(length, value);
}

function announcementBytes(
  record: Pick<Announcement, "name" | "user_id" | "tcp_port">,
  ed: Bytes,
  x: Bytes,
  account: Bytes,
) {
  const expected = record.user_id;
  const name = utf8(record.name);
  const port = new Uint8Array(2);
  new DataView(port.buffer).setUint16(0, record.tcp_port);
  return join(
    utf8("mesh-talk-announce-v1"),
    lengthPrefix(utf8(expected)),
    ed,
    x,
    lengthPrefix(name),
    port,
    Uint8Array.of(0),
    lengthPrefix(account),
  );
}

// Port zero binds the author's identity without advertising a dialable endpoint.
export async function phoneAnnouncement(
  device: DeviceKeys,
  certificate: Binding["certificate"],
  port = 0,
  name = "",
) {
  const publicBytes = async (key: CryptoKeyPair) =>
    new Uint8Array(await crypto.subtle.exportKey("raw", key.publicKey));
  const ed = await publicBytes(device.signing);
  const x = await publicBytes(device.exchange);
  const record = {
    user_id: await fingerprint("mesh-talk-id-v1", ed),
    ed25519_pub: [...ed],
    x25519_pub: [...x],
    name,
    tcp_port: port,
    post_office: false,
    account_cert: certificate,
  };
  const signed = announcementBytes(
    record,
    ed,
    x,
    bytes(certificate.account_ed25519_pub, 32),
  );
  const sig = [
    ...new Uint8Array(
      await crypto.subtle.sign("Ed25519", device.signing.privateKey, signed),
    ),
  ];
  return { ...record, sig };
}

// Match the native signed announcement and device certificate before using a
// recipient exchange key. A display name alone cannot identify an account.
export async function verifyRecipient(
  record: Announcement,
  expected: string,
): Promise<Contact> {
  const ed = bytes(record.ed25519_pub, 32);
  const x = bytes(record.x25519_pub, 32);
  const cert = record.account_cert;
  const account = bytes(cert?.account_ed25519_pub, 32);
  const name = utf8(record.name);
  if (
    record.user_id !== expected ||
    record.post_office !== false ||
    typeof record.name !== "string" ||
    name.length > 1024 ||
    !Number.isInteger(record.tcp_port) ||
    record.tcp_port < 1 ||
    record.tcp_port > 65535 ||
    (await fingerprint("mesh-talk-id-v1", ed)) !== expected ||
    hex(bytes(cert.device_ed25519_pub, 32)) !== hex(ed)
  ) {
    throw new Error("Recipient identity mismatch");
  }
  const announcement = announcementBytes(record, ed, x, account);
  if (
    !(await verify(ed, bytes(record.sig, 64), announcement)) ||
    !(await verifyCertificate(account, ed, bytes(cert.signature, 64)))
  ) {
    throw new Error("Recipient signature verification failed");
  }
  return {
    name: record.name,
    device: expected,
    public: { ed25519_pub: [...ed], x25519_pub: [...x] },
    account: await fingerprint("mesh-talk-account-v1", account),
  };
}

export class GatewayError extends Error {
  path: string;
  status: number;
  constructor(path: string, status: number) {
    super("Gateway HTTP " + status);
    this.path = path;
    this.status = status;
  }
}

interface Challenge {
  deviceInfo?: unknown;
  availability?: unknown;
  nonce: unknown;
  signature: string;
  events?: unknown;
}
function post(
  gateway: string,
  path: "/v1/challenge",
  body: number[],
  timeout?: number,
): Promise<Challenge>;
function post(
  gateway: string,
  path: "/v1/account-chat",
  body: unknown,
): Promise<unknown>;
function post(
  gateway: string,
  path: "/v1/gateways",
  body: unknown,
): Promise<GatewayReply | undefined>;
function post(
  gateway: string,
  path: "/v1/contacts",
  body: unknown,
): Promise<ContactReply>;
function post(
  gateway: string,
  path: "/v1/recipient",
  body: unknown,
  timeout?: number,
): Promise<Announcement>;
async function post(
  gateway: string,
  path: string,
  body: unknown,
  timeout = 15000,
): Promise<unknown> {
  const response = await contact(new URL(path, gateway), {
    method: "POST",
    redirect: "error",
    credentials: "omit",
    cache: "no-store",
    referrerPolicy: "no-referrer",
    signal: AbortSignal.timeout(timeout),
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (path === "/v1/challenge") return identityReply(response);
  if (path === "/v1/gateways" && response.status === 404) return;
  if (path === "/v1/contacts" && response.status === 404)
    throw Error("Update Mesh Talk on your computer to load contacts.");
  if (response.status === 404)
    throw new Error("Device unavailable through this gateway");
  if (!response.ok) throw new GatewayError(path, response.status);
  return response.json();
}

export async function gatewayChallenge(binding: Gateway, timeout?: number) {
  const gatewayKey = bytes(binding.source.ed25519_pub, 32);
  const client = crypto.getRandomValues(new Uint8Array(32));
  const challenge = await post(
    binding.gateway,
    "/v1/challenge",
    [...client],
    timeout,
  );
  const nonce = bytes(challenge.nonce, 32);
  if (
    !(await verify(
      gatewayKey,
      unhex(challenge.signature, 64),
      join(utf8("mesh-talk-browser-challenge-v1"), client, nonce),
    ))
  ) {
    throw new Error("Gateway identity changed");
  }
  return {
    nonce,
    gatewayKey,
    events: challenge.events === 1,
    reports: challenge.deviceInfo === 1,
    availability: challenge.availability === 1,
  };
}

// During cold restore a standby may authenticate while the original
// computer is unreachable. Only a transport failure before disclosure
// permits one fresh challenge on a newly selected connection.
async function desktopChallenge(enrolled: Binding, timeout?: number) {
  const binding = activeDesktop(enrolled);
  try {
    return { binding, ...(await gatewayChallenge(binding, timeout)) };
  } catch (error) {
    const next = activeDesktop(enrolled);
    if (
      !(error instanceof ConnectionProblem) ||
      error.status ||
      document.hidden ||
      hex(next.source.ed25519_pub) === hex(binding.source.ed25519_pub)
    )
      throw error;
    return { binding: next, ...(await gatewayChallenge(next, timeout)) };
  }
}
type DirectoryRead = { onLinks?: (links: import("./contact-notes.js").NoteLink[]) => void; availability?: boolean; owner: Binding; guard: () => void; source?: string };

async function authorized(
  domain: string,
  payload: Bytes | ((binding: Binding, reports: boolean) => Bytes),
  timeout?: number,
  read?: DirectoryRead,
) {
  read?.guard();
  const enrolled = await savedBinding();
  read?.guard();
  if (
    read &&
    (!enrolled ||
      hex(enrolled.certificate.signature) !==
        hex(read.owner.certificate.signature))
  )
    throw Error("Paired account changed");
  if (!enrolled) throw new Error("Link this phone first");
  const { binding, nonce, gatewayKey, availability, reports } = await desktopChallenge(
    enrolled,
    timeout,
  );
  read?.guard();
  if (read?.source && hex(gatewayKey) !== read.source)
    throw Error("Desktop changed during directory refresh");
  const requestAvailability = availability && read?.availability && domain === "mesh-talk-browser-contacts-v1";
  const device = await loadDevice();
  const signature = await crypto.subtle.sign(
    "Ed25519",
    device.signing.privateKey,
    join(
      utf8(requestAvailability ? "mesh-talk-browser-availability-v1" : domain),
      gatewayKey,
      nonce,
      typeof payload === "function" ? payload(binding, reports) : payload,
    ),
  );
  return {
    binding,
    requestAvailability,
    device,
    nonce: [...nonce],
    signature: hex(new Uint8Array(signature)),
  };
}

export async function findRecipient(target: string) {
  const record = await lookup(target);
  return verifyRecipient(record, target);
}

// Legacy contact replies authenticate gateway hints independently of the
// contact rows. Only the first page is needed for an explicit office refresh.
export async function legacyOfficeHints(owner: Binding, guard: () => void) {
  const reply = await lookup(undefined, undefined, undefined, { owner, guard });
  guard();
  return reply.offices;
}

export async function listContacts(
  previous: Contact[] = [],
  online = new Set<string>(),
  discovered?: (desktops: Gateway[], offices: unknown[], source: string) => void,
  read?: DirectoryRead,
) {
  const known = new Map(previous.map((p) => [p.account, p]));
  const peers: Contact[] = [];
  let after: string | undefined, source: string | undefined;
  const ordered = previous
    .slice()
    .sort((a, b) => a.account.localeCompare(b.account));
  for (;;) {
    const avatars = Object.fromEntries(
      ordered
        .filter((p) => !after || p.account > after)
        .slice(0, 64)
        .filter((p) => p.avatarRevision)
        .map((p) => [p.account, p.avatarRevision]),
    );
    const { records, nonce, gateway, desktops, offices, next, remarks, complete, availability } =
      await lookup(
        undefined,
        Object.keys(avatars).length ? avatars : undefined,
        after,
        read && { ...read, source },
      );
    read?.guard();
    if (source && hex(gateway) !== source)
      throw Error("Desktop changed during directory refresh");
    source = hex(gateway);
    if (!Array.isArray(records) || records.length > 64)
      throw Error("Recipient identity mismatch");
    // A legacy signature authenticates each row, but cannot prove deletion.
    if (!complete) {
      const ids = new Set(records.map((record) => record.user_id));
      if (previous.some((peer) => !ids.has(peer.device)))
        throw Error("Invalid desktop directory");
    }
    for (const [index, record] of records.entries()) {
      read?.guard();
      const peer = await verifyRecipient(record, record.user_id);
      const projection = utf8(
        JSON.stringify([
          "mesh-talk-phone-profile-v1",
          hex(nonce),
          peer.device,
          record.online,
          record.avatarRevision,
          record.avatar,
        ]),
      );
      if (
        typeof record.online !== "boolean" ||
        typeof record.profileProof !== "string" ||
        !/^[0-9a-f]{128}$/.test(record.profileProof) ||
        !(await verify(gateway, unhex(record.profileProof, 64), projection))
      )
        throw Error("Recipient signature verification failed");
      if (record.online === true) online.add(peer.account);
      if (availability?.[index]) peer.availability = availability[index];
      const saved = known.get(peer.account);
      if (remarks) peer.remark = remarks[index];
      else if (saved?.remark !== undefined) peer.remark = saved.remark;
      if (saved?.avatarRevision)
        Object.assign(peer, {
          avatar: saved.avatar,
          avatarRevision: saved.avatarRevision,
        });
      if (
        typeof record.avatarRevision === "string" &&
        /^\d{1,20}$/.test(record.avatarRevision) &&
        BigInt(record.avatarRevision) > BigInt(saved?.avatarRevision ?? -1) &&
        (record.avatar === null ||
          (typeof record.avatar === "string" &&
            record.avatar.length <= 49152 &&
            /^data:image\/(png|jpeg|webp|gif);base64,[a-zA-Z0-9+/]+=*$/.test(
              record.avatar,
            )))
      ) {
        peer.avatarRevision = record.avatarRevision;
        peer.avatar = record.avatar;
      }
      peers.push(peer);
    }
    if (!next) {
      discovered?.(desktops, offices, source);
      break;
    }
    if (
      records.length !== 64 ||
      peers.at(-1)?.account !== next ||
      (after && after >= next) ||
      peers.length >= 2048 ||
      document.hidden
    )
      throw Error("Incomplete desktop directory");
    after = next;
  }
  return peers.sort((a, b) => a.name.localeCompare(b.name));
}

export async function desktopProof(binding: Gateway) {
  const { nonce, gatewayKey, events } = await gatewayChallenge(binding, 3000);
  if (!events) return;
  const device = await loadDevice();
  const signature = await crypto.subtle.sign(
    "Ed25519",
    device.signing.privateKey,
    join(utf8("mesh-talk-browser-events-v1"), gatewayKey, nonce),
  );
  return {
    device: await publicDevice(device),
    nonce: [...nonce],
    signature: hex(new Uint8Array(signature)),
  };
}

async function publicDevice(device: DeviceKeys) {
  return {
    ed25519_pub: [
      ...new Uint8Array(
        await crypto.subtle.exportKey("raw", device.signing.publicKey),
      ),
    ],
    x25519_pub: [
      ...new Uint8Array(
        await crypto.subtle.exportKey("raw", device.exchange.publicKey),
      ),
    ],
  };
}

function parseDesktops(binding: Binding, gateways: ContactReply["gateways"]) {
  const desktops = gateways.map(([gateway, ed, x, root]) => {
    const url = new URL(gateway);
    if (
      url.protocol !== "https:" ||
      url.origin !== gateway ||
      (root !== null && (typeof root !== "string" || root.length > 1090)) ||
      gateway.length > 255
    )
      throw Error("Invalid desktop origin");
    return {
      gateway,
      ...(root ? { root } : {}),
      source: {
        ed25519_pub: [...unhex(ed, 32)],
        x25519_pub: [...unhex(x, 32)],
      },
    };
  });
  desktops.unshift({ gateway: binding.gateway, source: binding.source });
  return desktops;
}

export const suggestionLimit = 8 + 32;
interface GatewayReply {
  revision: string;
  data: [ContactReply["gateways"], unknown[]] | null;
  signature: string;
}

export interface DirectoryVersion {
  owner: string;
  revision: string;
}
// Scope the conditional request to the desktop that answered the challenge,
// including when a transport failure moved us to a different desktop.
export async function readGateways(previous?: DirectoryVersion) {
  let revision = "",
    owner = "",
    deviceInfo: string | undefined;
  const { binding, device, nonce, signature } = await authorized(
    "mesh-talk-browser-gateways-v1",
    (source, reports) => {
      owner = source.gateway + "/" + hex(source.source.ed25519_pub);
      revision = previous?.owner === owner ? previous.revision : "";
      if (reports) deviceInfo = installationReport();
      return utf8(deviceInfo ? revision + "\n" + deviceInfo : revision);
    },
    3000,
  );
  const reply = await post(binding.gateway, "/v1/gateways", {
    device: await publicDevice(device),
    nonce,
    signature,
    revision,
    deviceInfo,
  });
  if (!reply) return; // Legacy desktop. Keep its existing signed contacts path.
  const { revision: next, data } = reply;
  if (
    !/^[0-9a-f]{64}$/.test(next) ||
    !(await verify(
      bytes(binding.source.ed25519_pub, 32),
      unhex(reply.signature, 64),
      utf8(
        JSON.stringify([
          "mesh-talk-phone-directory-v1",
          hex(nonce),
          next,
          data,
        ]),
      ),
    ))
  )
    throw Error("Invalid desktop directory");
  if (data === null && next === revision) return { revision, owner };
  if (
    !Array.isArray(data) ||
    data.length !== 2 ||
    !Array.isArray(data[0]) ||
    data[0].length > 64 ||
    !Array.isArray(data[1]) ||
    data[1].length > suggestionLimit
  )
    throw Error("Invalid desktop directory");
  return {
    revision: next,
    owner,
    desktops: parseDesktops(binding, data[0]),
    offices: data[1],
  };
}

type Avatars = Record<string, string | undefined>;
function lookup(target: string): Promise<Announcement>;
function lookup(
  target?: undefined,
  avatars?: Avatars,
  after?: string,
  read?: DirectoryRead,
): Promise<Directory>;
async function lookup(
  target?: string,
  avatars?: Avatars,
  after?: string,
  read?: DirectoryRead,
): Promise<Directory | Announcement> {
  const listing = target === undefined;
  const { binding, device, nonce, signature, requestAvailability } = await authorized(
    listing
      ? "mesh-talk-browser-contacts-v1"
      : "mesh-talk-browser-recipient-v1",
    listing ? utf8(after ?? "") : unhex(target, 16),
    3000,
    read,
  );
  const request = {
    device: await publicDevice(device),
    nonce,
    availability: requestAvailability || undefined,
    avatars,
    after,
    target,
    signature,
  };
  read?.guard();
  if (!listing) return post(binding.gateway, "/v1/recipient", request, 3000);
  const { records, gateways, offices, gatewayProof, next, pageProof, remarks, availability, noteLinks } =
    await post(binding.gateway, "/v1/contacts", request).catch((error) => {
      read?.guard();
      // Older gateways reject a large revision map before consuming the nonce.
      if (
        !after &&
        avatars &&
        error instanceof GatewayError &&
        error.status === 413
      )
        return post(binding.gateway, "/v1/contacts", {
          ...request,
          avatars: undefined,
        });
      throw error;
    });
  if (
    !Array.isArray(gateways) ||
    gateways.length > 64 ||
    !Array.isArray(offices) ||
    offices.length > officeCandidateLimit ||
    !(await verify(
      bytes(binding.source.ed25519_pub, 32),
      unhex(gatewayProof, 64),
      utf8(
        JSON.stringify([
          "mesh-talk-phone-gateways-v2",
          hex(nonce),
          gateways,
          offices,
        ]),
      ),
    ))
  )
    throw Error("Invalid desktop directory");
  if (pageProof !== undefined || after || next != null) {
    if (
      !Array.isArray(records) ||
      records.length > 64 ||
      typeof pageProof !== "string" ||
      (next !== null &&
        (typeof next !== "string" || !/^[0-9a-f]{32}$/.test(next))) ||
      !(await verify(
        bytes(binding.source.ed25519_pub, 32),
        unhex(pageProof, 64),
        utf8(
          JSON.stringify([
            "mesh-talk-phone-page-v1",
            hex(nonce),
            after ?? null,
            next,
            records.map((r) => r.user_id),
          ]),
        ),
      ))
    )
      throw Error("Invalid desktop directory");
  }
  const desktops = parseDesktops(binding, gateways);
  let permissions: Contact["availability"][] | undefined;
  try {
    if (requestAvailability && typeof availability === "string" && availability.length <= 32768 && pageProof) {
      const payload = await openCommand(device, binding.source, unhex(availability, availability.length / 2));
      const [tag,generation,through,rows,query] = JSON.parse(new TextDecoder().decode(payload));
      if (query === hex(nonce) && tag === "mesh-talk-availability-v1" && typeof generation === "string" &&
          Number.isSafeInteger(through) && Array.isArray(rows) && rows.length === records.length) {
        permissions = rows.map(row => Array.isArray(row) && /^[0-9a-f]{64}$/.test(row[0]) &&
          /^[0-9a-f]{128}$/.test(row[1]) ? {generation,through,tag:row[0],proof:row[1]} : undefined);
      }
    }
  } catch {
    // An unavailable optional permission never invalidates a signed directory.
  }
  let names: (string | null)[] | undefined;
  if (remarks != null) {
    try {
      if (
        typeof remarks !== "string" ||
        remarks.length > 256 * 1024 ||
        !Array.isArray(records) ||
        records.length > 64
      )
        throw Error();
      const plain = await openCommand(
        device,
        binding.source,
        unhex(remarks, remarks.length / 2),
      );
      const [tag, query, ids, values] = JSON.parse(
        new TextDecoder("utf-8", { fatal: true }).decode(plain),
      );
      if (
        tag !== "mesh-talk-phone-remarks-v1" ||
        query !== hex(nonce) ||
        JSON.stringify(ids) !== JSON.stringify(records.map((r) => r.user_id)) ||
        !Array.isArray(values) ||
        values.length !== records.length ||
        values.some(
          (value) =>
            value !== null &&
            (typeof value !== "string" ||
              Array.from(value).length > 256 ||
              utf8(value).length > 1024),
        )
      )
        throw Error();
      names = values;
    } catch {
      throw Error("Invalid desktop directory");
    }
  }
  if (requestAvailability && !after && pageProof && names && typeof noteLinks === "string" && noteLinks.length <= 65536) {
    try {
      const sealed = await openCommand(device,binding.source,unhex(noteLinks,noteLinks.length/2));
      const [tag,query,links] = JSON.parse(new TextDecoder().decode(sealed));
      if (tag === "mesh-talk-contact-notes-v1" && query === hex(nonce) &&
          Array.isArray(links) && links.length <= 32 && links.every(link =>
            Array.isArray(link) && link.length === 3 && link.every(field => typeof field === "string")))
        read?.onLinks?.(links);
    } catch {
      // A malformed optional permission cannot authorize any exchange.
    }
  }
  return {
    desktops,
    offices,
    availability: permissions,
    complete: pageProof !== undefined,
    remarks: names,
    records,
    next,
    nonce: Uint8Array.from(nonce),
    gateway: bytes(binding.source.ed25519_pub, 32),
  };
}

import { sealCommand, openCommand } from "./receipt.js";
const accountDomain = utf8("mesh-talk-phone-account-v1");
export async function saveRemark(
  peer: Contact,
  owner: Binding,
  value: string,
  guard: () => void,
) {
  if (peer.remark === undefined) throw Error("Contact unavailable");
  const { result } = await accountCommand(
    peer,
    undefined,
    undefined,
    owner,
    undefined,
    undefined,
    guard,
    { previous: peer.remark ?? "", value },
  );
  if (result.remarkSaved !== true) throw Error("Invalid desktop response");
}

async function accountCommand(
  peer: Pick<Contact, "device" | "account">,
  send?: SendText & { desktop: Gateway; beforeSubmit: () => Promise<void> },
  copies?: SentCopy[],
  expectedBinding?: Binding,
  version?: string,
  previous?: HistoryRow[],
  guard?: () => void,
  remark?: { previous: string; value: string },
) {
  // Profile and history reads also cross the asynchronous signing boundary.
  // Sending and copying use their own durable submission policy.
  function beforeRequest() {
    if (!send && !copies && (document.hidden || !navigator.onLine))
      throw new DOMException("Conversation suspended", "AbortError");
    guard?.();
  }
  const enrolled = await savedBinding();
  if (!enrolled) throw Error("Link this phone first");
  if (
    expectedBinding &&
    (hex(enrolled.certificate.account_ed25519_pub) !==
      hex(expectedBinding.certificate.account_ed25519_pub) ||
      hex(enrolled.source.ed25519_pub) !==
        hex(expectedBinding.source.ed25519_pub))
  )
    throw Error("Paired account changed");
  const pinned = send
    ? {
        ...enrolled,
        gateway: send.desktop.gateway,
        source: send.desktop.source,
      }
    : undefined;
  const device = await loadDevice();
  beforeRequest();
  const { binding, nonce, gatewayKey } = pinned
    ? { binding: pinned, ...(await gatewayChallenge(pinned)) }
    : await desktopChallenge(enrolled);
  // Only a sealed response for this version can authorize reuse.
  const knownHistory = !send && !copies ? version : undefined;
  const sealed = await sealCommand(
    device,
    binding.source,
    join(
      accountDomain,
      utf8(
        JSON.stringify({
          target: peer.device,
          account: peer.account,
          remark,
          send: send && { id: send.id, text: send.text },
          copies,
          knownHistory,
          reuseRows: knownHistory && previous ? true : undefined,
        }),
      ),
    ),
  );
  const signature = await crypto.subtle.sign(
    "Ed25519",
    device.signing.privateKey,
    join(accountDomain, gatewayKey, nonce, sealed),
  );
  const raw = async (pair: CryptoKeyPair) => [
    ...new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
  ];
  const body = {
    device: {
      ed25519_pub: await raw(device.signing),
      x25519_pub: await raw(device.exchange),
    },
    nonce: [...nonce],
    sealed: hex(sealed),
    signature: hex(new Uint8Array(signature)),
  };
  beforeRequest();
  if (send) await send.beforeSubmit();
  const response = await post(binding.gateway, "/v1/account-chat", body);
  if (!send && !copies) {
    beforeRequest();
    if (
      hex(activeDesktop(enrolled).source.ed25519_pub) !==
      hex(binding.source.ed25519_pub)
    )
      throw new DOMException("Desktop changed", "AbortError");
  }
  try {
    if (typeof response !== "string" || response.length > 4 * 1024 * 1024)
      throw Error();
    const bytes = await openCommand(
      device,
      binding.source,
      unhex(response, response.length / 2),
    );
    if (hex(bytes.slice(0, accountDomain.length)) !== hex(accountDomain))
      throw Error();
    const result: Omit<AccountReply, "messages"> & {
      messages: (number | HistoryRow)[];
      remarkSaved?: boolean;
    } = JSON.parse(
      new TextDecoder().decode(bytes.subarray(accountDomain.length)),
    );
    if (result.nonce !== hex(nonce) || result.account !== peer.account)
      throw Error();
    return { result, knownHistory };
  } catch {
    throw Error("Invalid desktop response");
  }
}

export async function accountChat(
  peer: Pick<Contact, "device" | "account">,
  send?: SendText & { desktop: Gateway; beforeSubmit: () => Promise<void> },
  copies?: SentCopy[],
  expectedBinding?: Binding,
  version?: string,
  previous?: HistoryRow[],
  guard?: () => void,
): Promise<AccountReply> {
  const { result, knownHistory } = await accountCommand(
    peer,
    send,
    copies,
    expectedBinding,
    version,
    previous,
    guard,
  );
  try {
    if (
      typeof result.online !== "boolean" ||
      typeof result.delivered !== "boolean" ||
      !Array.isArray(result.messages) ||
      result.messages.length > 32 ||
      (result.historyVersion != null &&
        (typeof result.historyVersion !== "string" ||
          !/^[0-9a-f]{64}$/.test(result.historyVersion))) ||
      (result.unchanged !== undefined &&
        typeof result.unchanged !== "boolean") ||
      (result.unchanged &&
        (!knownHistory ||
          result.historyVersion !== knownHistory ||
          result.messages.length !== 0))
    )
      throw Error();
    if (send) {
      if (typeof result.accepted !== "string") throw Error();
      unhex(result.accepted, 32);
    }
    const used = new Set();
    const messages = result.messages.map((m) => {
      if (typeof m === "number") {
        if (
          !knownHistory ||
          !result.historyVersion ||
          !Number.isInteger(m) ||
          m < 0 ||
          m >= 32 ||
          !previous?.[m] ||
          used.has(m)
        )
          throw Error();
        used.add(m);
        m = previous[m];
      }
      unhex(m.id, 32);
      if (
        typeof m.text !== "string" ||
        typeof m.own !== "boolean" ||
        typeof m.delivered !== "boolean" ||
        !Number.isSafeInteger(m.clock)
      )
        throw Error();
      return m;
    });
    return { ...result, messages };
  } catch {
    throw Error("Invalid desktop response");
  }
}
