import { loadDevice, savedBinding } from "./device.js";
import { bytes, utf8, join, hex, unhex, fingerprint, verify } from "./wire.js";

function lengthPrefix(value) {
  const length = new Uint8Array(4);
  new DataView(length.buffer).setUint32(0, value.length);
  return join(length, value);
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
  const port = new Uint8Array(2);
  new DataView(port.buffer).setUint16(0, record.tcp_port);
  const announcement = join(
    utf8("mesh-talk-announce-v1"),
    lengthPrefix(utf8(expected)),
    ed,
    x,
    lengthPrefix(name),
    port,
    Uint8Array.of(0),
    lengthPrefix(account),
  );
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

async function post(gateway, path, body) {
  const response = await fetch(new URL(path, gateway), {
    method: "POST",
    redirect: "error",
    credentials: "omit",
    cache: "no-store",
    referrerPolicy: "no-referrer",
    signal: AbortSignal.timeout(15000),
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(body),
  });
  if (response.status === 404)
    throw new Error("Device unavailable through this gateway");
  if (!response.ok) throw new Error("Gateway declined the request");
  return response.json();
}

export async function findRecipient(target) {
  const targetBytes = unhex(target, 16);
  const binding = await savedBinding();
  if (!binding) throw new Error("Link this phone first");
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
  const device = await loadDevice();
  const signature = await crypto.subtle.sign(
    "Ed25519",
    device.signing.privateKey,
    join(
      utf8("mesh-talk-browser-recipient-v1"),
      gatewayKey,
      nonce,
      targetBytes,
    ),
  );
  const record = await post(binding.gateway, "/v1/recipient", {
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
    nonce: [...nonce],
    target,
    signature: hex(new Uint8Array(signature)),
  });
  return verifyRecipient(record, hex(targetBytes));
}
