// Browser adapter for the deployed Mesh Foundation Double Ratchet profile.
// Static and current ratchet private keys stay in non-extractable CryptoKeys.
import { hex, join, utf8 } from "./wire.js";

const empty = new Uint8Array(0);
const maxGap = 1000;
const maxSkipped = 2000;
const maxCounter = 0xffffffff;
const headerSize = 40;

async function derive(input, salt, info, size) {
  const material = await crypto.subtle.importKey("raw", input, "HKDF", false, [
    "deriveBits",
  ]);
  return new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "HKDF", hash: "SHA-256", salt, info: utf8(info) },
      material,
      size * 8,
    ),
  );
}
async function dh(privateKey, peer) {
  const publicKey = await crypto.subtle.importKey(
    "raw",
    peer,
    "X25519",
    false,
    [],
  );
  return new Uint8Array(
    await crypto.subtle.deriveBits(
      { name: "X25519", public: publicKey },
      privateKey,
      256,
    ),
  );
}
async function rootStep(root, privateKey, peer) {
  const shared = await dh(privateKey, peer);
  try {
    const value = await derive(shared, root, "MeshTalk-Ratchet-RK", 64);
    return [value.subarray(0, 32), value.subarray(32)];
  } finally {
    shared.fill(0);
  }
}
async function chainStep(chain) {
  const value = await derive(empty, chain, "MeshTalk-Ratchet-CK", 64);
  return [value.subarray(0, 32), value.subarray(32)];
}
async function crypt(operation, messageKey, data, header) {
  const material = await derive(empty, messageKey, "MeshTalk-Ratchet-MSG", 44);
  try {
    const key = await crypto.subtle.importKey(
      "raw",
      material.subarray(0, 32),
      "AES-GCM",
      false,
      [operation],
    );
    return new Uint8Array(
      await crypto.subtle[operation](
        {
          name: "AES-GCM",
          iv: material.subarray(32),
          additionalData: header,
          tagLength: 128,
        },
        key,
        data,
      ),
    );
  } finally {
    material.fill(0);
  }
}
async function generate() {
  return crypto.subtle.generateKey({ name: "X25519" }, false, ["deriveBits"]);
}
export async function startRatchet(exchange, peer, sending) {
  const staticShared = await dh(exchange.privateKey, peer);
  let root;
  try {
    root = await derive(staticShared, empty, "MeshTalk-DM-Root", 32);
  } finally {
    staticShared.fill(0);
  }
  const state = {
    root,
    local: exchange,
    remote: null,
    outgoing: null,
    incoming: null,
    sent: 0,
    received: 0,
    previous: 0,
    skipped: new Map(),
  };
  if (sending) {
    state.local = await generate();
    state.remote = hex(peer);
    [state.root, state.outgoing] = await rootStep(
      root,
      state.local.privateKey,
      peer,
    );
  }
  return state;
}

export async function sealRatchet(state, plaintext) {
  if (!state.outgoing || state.sent >= maxCounter)
    throw Error("Sending chain unavailable");
  const header = new Uint8Array(headerSize);
  header.set(
    new Uint8Array(await crypto.subtle.exportKey("raw", state.local.publicKey)),
  );
  const view = new DataView(header.buffer);
  view.setUint32(32, state.previous, true);
  view.setUint32(36, state.sent, true);
  const [next, mk] = await chainStep(state.outgoing);
  const ciphertext = await crypt("encrypt", mk, plaintext, header);
  mk.fill(0);
  return {
    wire: join(Uint8Array.of(0, headerSize), header, ciphertext),
    state: { ...state, outgoing: next, sent: state.sent + 1 },
  };
}

async function skip(state, until) {
  if (!state.incoming) return;
  if (until - state.received > maxGap)
    throw Error("Message gap exceeds ratchet limit");
  while (state.received < until) {
    const [next, mk] = await chainStep(state.incoming);
    state.skipped.set(state.remote + ":" + state.received, mk);
    if (state.skipped.size > maxSkipped)
      state.skipped.delete(state.skipped.keys().next().value);
    state.received++;
    state.incoming = next;
  }
}

export async function openRatchet(current, wire) {
  if (wire.length < headerSize + 18 || wire[0] !== 0 || wire[1] !== headerSize)
    throw Error("Invalid message frame");
  const header = wire.subarray(2, 2 + headerSize);
  const ciphertext = wire.subarray(2 + headerSize);
  const remote = header.subarray(0, 32);
  const remoteId = hex(remote);
  const view = new DataView(
    header.buffer,
    header.byteOffset,
    header.byteLength,
  );
  const previous = view.getUint32(32, true),
    number = view.getUint32(36, true);
  if (number === maxCounter) throw Error("Invalid message counter");
  // Work on a detached checkpoint. A bad tag never advances the committed state.
  const state = { ...current, skipped: new Map(current.skipped) };
  const id = remoteId + ":" + number;
  if (state.skipped.has(id)) {
    const plaintext = await crypt(
      "decrypt",
      state.skipped.get(id),
      ciphertext,
      header,
    );
    state.skipped.delete(id);
    return { state, plaintext };
  }
  if (state.remote !== remoteId) {
    await skip(state, previous);
    state.previous = state.sent;
    state.sent = state.received = 0;
    state.remote = remoteId;
    [state.root, state.incoming] = await rootStep(
      state.root,
      state.local.privateKey,
      remote,
    );
    state.local = await generate();
    [state.root, state.outgoing] = await rootStep(
      state.root,
      state.local.privateKey,
      remote,
    );
  }
  if (!state.incoming || number < state.received)
    throw Error("Consumed message key");
  await skip(state, number);
  const [next, mk] = await chainStep(state.incoming);
  const plaintext = await crypt("decrypt", mk, ciphertext, header);
  mk.fill(0);
  state.incoming = next;
  state.received++;
  return { state, plaintext };
}
