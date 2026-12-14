import { contact, identityReply } from "./connection.js";
import { loadDevice, savedBinding } from "./device.js";
import { bytes, utf8, join, hex, unhex, fingerprint, verify } from "./wire.js";

function lengthPrefix(value) {
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, value.length);
  return join(length, value);
}

function announcementBytes(record, ed, x, account) {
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
export async function phoneAnnouncement(device, certificate) {
  const publicBytes = async (key) =>
    new Uint8Array(await crypto.subtle.exportKey("raw", key.publicKey));
  const ed = await publicBytes(device.signing);
  const x = await publicBytes(device.exchange);
  const record = {
    user_id: await fingerprint("mesh-talk-id-v1", ed),
    ed25519_pub: [...ed],
    x25519_pub: [...x],
    name: "Mesh Talk phone",
    tcp_port: 0,
    post_office: false,
    account_cert: certificate,
  };
  const signed = announcementBytes(
    record,
    ed,
    x,
    bytes(certificate.account_ed25519_pub, 32),
  );
  record.sig = [
    ...new Uint8Array(
      await crypto.subtle.sign("Ed25519", device.signing.privateKey, signed),
    ),
  ];
  return record;
}

// Match the native signed announcement and device certificate before using a
// recipient exchange key. A display name alone cannot identify an account.
export async function verifyRecipient(record, expected) {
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
    !(await verify(
      account,
      bytes(cert.signature, 64),
      join(utf8("mesh-talk-device-cert-v1"), account, ed),
    ))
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
  constructor(path, status) {
    super("Gateway HTTP " + status);
    this.path = path;
    this.status = status;
  }
}

async function post(gateway, path, body) {
  const response = await contact(new URL(path, gateway), {
    method: "POST",
    redirect: "error",
    credentials: "omit",
    cache: "no-store",
    referrerPolicy: "no-referrer",
    signal: AbortSignal.timeout(15000),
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

export async function gatewayChallenge(binding) {
  const gatewayKey = bytes(binding.source.ed25519_pub, 32);
  const client = crypto.getRandomValues(new Uint8Array(32));
  const challenge = await post(binding.gateway, "/v1/challenge", [...client]);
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
  return { nonce, gatewayKey };
}

async function authorized(domain, payload) {
  const binding = await savedBinding();
  if (!binding) throw new Error("Link this phone first");
  const { nonce, gatewayKey } = await gatewayChallenge(binding);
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

export async function findRecipient(target) {
  const record = await lookup(target);
  return verifyRecipient(record, target);
}

export async function listContacts() {
  const records = await lookup();
  if (!Array.isArray(records) || records.length > 64)
    throw Error("Recipient identity mismatch");
  const peers = [];
  for (const record of records) {
    const peer = await verifyRecipient(record, record.user_id);
    peers.push(peer);
  }
  return peers.sort((a, b) => a.name.localeCompare(b.name));
}

async function lookup(target) {
  const listing = target === undefined;
  const { binding, device, nonce, signature } = await authorized(
    listing
      ? "mesh-talk-browser-contacts-v1"
      : "mesh-talk-browser-recipient-v1",
    listing ? new Uint8Array() : unhex(target, 16),
  );
  return post(binding.gateway, listing ? "/v1/contacts" : "/v1/recipient", {
    device: {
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
    },
    nonce,
    target,
    signature,
  });
}

export async function submitEvent(row, peer, control = false) {
  const id = unhex(row.eventId, 32);
  const { binding, device, nonce, signature } = await authorized(
    "mesh-talk-browser-submit-v1",
    join(unhex(peer.device, 16), id),
  );
  const receipt = await post(binding.gateway, "/v1/submit", {
    author:
      binding.announcement ??
      (await phoneAnnouncement(device, binding.certificate)),
    target: peer.device,
    event: hex(row.event),
    nonce,
    signature,
  });
  if (
    !(await verify(
      bytes(peer.public.ed25519_pub, 32),
      unhex(receipt, 64),
      join(
        utf8(
          control
            ? "mesh-talk-browser-control-accepted-v1"
            : "mesh-talk-browser-delivered-v1",
        ),
        id,
      ),
    ))
  ) {
    throw Error("Invalid recipient delivery receipt");
  }
}

export async function fetchReply(peer, sequence) {
  const counter = new Uint8Array(8);
  new DataView(counter.buffer).setBigUint64(0, BigInt(sequence), true);
  const { binding, device, nonce, signature } = await authorized(
    "mesh-talk-browser-pull-v1",
    join(unhex(peer.device, 16), counter),
  );
  const event = await post(binding.gateway, "/v1/pull", {
    author:
      binding.announcement ??
      (await phoneAnnouncement(device, binding.certificate)),
    target: peer.device,
    sequence,
    nonce,
    signature,
  });
  if (event === "") return null;
  if (typeof event !== "string" || event.length > 24 * 1024)
    throw Error("Invalid reply size");
  return unhex(event, event.length / 2);
}
