import { verifyCertificate } from "./envelope.js";
import { contact, identityReply } from "./connection.js";
import { loadDevice, savedBinding } from "./device.js";
import { bytes, utf8, join, hex, unhex, fingerprint, verify } from "./wire.js";

import type { Binding, PublicDevice } from "./device.js";
import type { DeviceKeys, Peer } from "./message.js";
import type { Bytes } from "./wire.js";

type Gateway = Pick<Binding, "gateway" | "source">;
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
  name: string;
  device: string;
  avatarRevision?: string;
  avatar?: string | null;
}
interface Directory {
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
  nonce: unknown;
  signature: string;
  events?: unknown;
  conditionalHistory?: unknown;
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
  path: "/v1/contacts",
  body: unknown,
): Promise<Announcement[]>;
function post(
  gateway: string,
  path: "/v1/recipient",
  body: unknown,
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
    conditionalHistory: challenge.conditionalHistory === true,
  };
}

async function authorized(domain: string, payload: Bytes, timeout?: number) {
  const binding = await savedBinding();
  if (!binding) throw new Error("Link this phone first");
  const { nonce, gatewayKey } = await gatewayChallenge(binding, timeout);
  const device = await loadDevice();
  const signature = await crypto.subtle.sign(
    "Ed25519",
    device.signing.privateKey,
    join(utf8(domain), gatewayKey, nonce, payload),
  );
  return {
    binding,
    device,
    nonce: [...nonce],
    signature: hex(new Uint8Array(signature)),
  };
}

export async function findRecipient(target: string) {
  const record = await lookup(target);
  return verifyRecipient(record, target);
}

export async function listContacts(
  previous: Contact[] = [],
  online = new Set<string>(),
) {
  const known = new Map(previous.map((p) => [p.account, p]));
  const avatars = Object.fromEntries(
    previous
      .filter((p) => p.avatarRevision)
      .map((p) => [p.account, p.avatarRevision]),
  );
  const { records, nonce, gateway } = await lookup(
    undefined,
    Object.keys(avatars).length ? avatars : undefined,
  ).catch((error) => {
    // An older paired desktop can reject the optional revision map.
    if (
      error instanceof GatewayError &&
      error.status === 422 &&
      Object.keys(avatars).length
    )
      return lookup();
    throw error;
  });
  if (!Array.isArray(records) || records.length > 64)
    throw Error("Recipient identity mismatch");
  const peers = [];
  for (const record of records) {
    const peer = await verifyRecipient(record, record.user_id);
    if (
      record.profileProof !== undefined ||
      record.online !== undefined ||
      record.avatarRevision !== undefined
    ) {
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
        typeof record.profileProof !== "string" ||
        !/^[0-9a-f]{128}$/.test(record.profileProof) ||
        !(await verify(gateway, unhex(record.profileProof, 64), projection))
      )
        throw Error("Recipient signature verification failed");
      if (record.online === true) online.add(peer.account);
    }
    const saved = known.get(peer.account);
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

type Avatars = Record<string, string | undefined>;
function lookup(target: string): Promise<Announcement>;
function lookup(target?: undefined, avatars?: Avatars): Promise<Directory>;
async function lookup(target?: string, avatars?: Avatars) {
  const listing = target === undefined;
  const { binding, device, nonce, signature } = await authorized(
    listing
      ? "mesh-talk-browser-contacts-v1"
      : "mesh-talk-browser-recipient-v1",
    listing ? new Uint8Array() : unhex(target, 16),
    listing ? 3000 : undefined,
  );
  const request = {
    device: await publicDevice(device),
    nonce,
    avatars,
    target,
    signature,
  };
  if (!listing) return post(binding.gateway, "/v1/recipient", request);
  return {
    records: await post(binding.gateway, "/v1/contacts", request),
    nonce: Uint8Array.from(nonce),
    gateway: bytes(binding.source.ed25519_pub, 32),
  };
}

import { sealCommand, openCommand } from "./receipt.js";
const accountDomain = utf8("mesh-talk-phone-account-v1");
export async function accountChat(
  peer: Pick<Contact, "device" | "account">,
  send?: SendText,
  copies?: SentCopy[],
  expectedBinding?: Binding,
  version?: string,
  previous?: HistoryRow[],
  guard?: () => void,
): Promise<AccountReply> {
  // Profile and history reads also cross the asynchronous signing boundary.
  // Sending and copying use their own durable submission policy.
  function beforeRequest() {
    if (!send && !copies && (document.hidden || !navigator.onLine))
      throw new DOMException("Conversation suspended", "AbortError");
    guard?.();
  }
  const binding = await savedBinding();
  if (!binding) throw Error("Link this phone first");
  if (
    expectedBinding &&
    (hex(binding.certificate.account_ed25519_pub) !==
      hex(expectedBinding.certificate.account_ed25519_pub) ||
      hex(binding.source.ed25519_pub) !==
        hex(expectedBinding.source.ed25519_pub))
  )
    throw Error("Paired account changed");
  const device = await loadDevice();
  beforeRequest();
  const { nonce, gatewayKey, conditionalHistory } =
    await gatewayChallenge(binding);
  // Old gateways deny unknown command fields. Only a sealed response can
  // confirm a match. The capability hint alone never authorizes cache reuse.
  const knownHistory =
    conditionalHistory && !send && !copies ? version : undefined;
  const sealed = await sealCommand(
    device,
    binding.source,
    join(
      accountDomain,
      utf8(
        JSON.stringify({
          target: peer.device,
          account: peer.account,
          send,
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
  const response = await post(binding.gateway, "/v1/account-chat", body);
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
    } = JSON.parse(
      new TextDecoder().decode(bytes.subarray(accountDomain.length)),
    );
    if (
      result.nonce !== hex(nonce) ||
      result.account !== peer.account ||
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
