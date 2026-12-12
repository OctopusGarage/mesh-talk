// A subscriber may advertise its site office and, with consent, its own device.
// A single listener can also use its site office after its direct route fails.
export type Listener = { device: string; hosts: string[]; failedHost?: string };
export function distributionPlan(ingress: string, listeners: Listener[]) {
  const direct: string[] = [];
  const sites = new Map<string, string[]>();
  const needsBranch = new Set<string>();
  for (const { device, hosts: offered, failedHost } of listeners) {
    const hosts = offered.filter((host) => host !== failedHost);
    if (!hosts.length || hosts.includes(ingress)) {
      direct.push(device);
      continue;
    }
    const host = hosts[0];
    if (failedHost === ingress) needsBranch.add(host);
    const members = sites.get(host) ?? [];
    members.push(device);
    sites.set(host, members);
  }
  const branches = [];
  for (const [host, devices] of sites) {
    if (devices.length === 1 && !needsBranch.has(host)) direct.push(devices[0]);
    else branches.push({ host, delegate: devices[0], devices });
  }
  return { direct, branches };
}

function hex(bytes: ArrayBuffer) {
  return Array.from(new Uint8Array(bytes), (b) =>
    b.toString(16).padStart(2, "0"),
  ).join("");
}
function bytes(hex: string) {
  if (!/^(?:[0-9a-f]{2})+$/.test(hex)) throw Error("Invalid key encoding");
  return Uint8Array.from(hex.match(/../g)!, (b) => parseInt(b, 16));
}
const signatureAlgorithm = { name: "ECDSA", hash: "SHA-256" };
export async function createVoiceKey() {
  const aes = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    true,
    ["encrypt", "decrypt"],
  );
  const pair = await crypto.subtle.generateKey(
    { name: "ECDSA", namedCurve: "P-256" },
    true,
    ["sign", "verify"],
  );
  return {
    key: { aes, sign: pair.privateKey, verify: pair.publicKey },
    secret: hex(await crypto.subtle.exportKey("raw", aes)),
    publicKey: hex(await crypto.subtle.exportKey("raw", pair.publicKey)),
  };
}
export async function importVoiceKey(secret: string, publicKey: string) {
  const aes = await crypto.subtle.importKey(
    "raw",
    bytes(secret),
    "AES-GCM",
    false,
    ["decrypt"],
  );
  const verify = await crypto.subtle.importKey(
    "raw",
    bytes(publicKey),
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["verify"],
  );
  return { aes, verify };
}
// Each publication gets a fresh AES key. A counter is never reused with that key.
function cipher(scope: string, sequence: number) {
  if (!Number.isSafeInteger(sequence) || sequence < 0 || sequence > 0xffffffff)
    throw Error("Invalid frame number");
  const iv = new Uint8Array(12);
  new DataView(iv.buffer).setUint32(8, sequence);
  return {
    name: "AES-GCM",
    iv,
    additionalData: new TextEncoder().encode(scope),
  };
}
export async function sealVoiceFrame(
  key: { aes: CryptoKey; sign: CryptoKey },
  scope: string,
  sequence: number,
  frame: Uint8Array,
) {
  const encrypted = await crypto.subtle.encrypt(
    cipher(scope, sequence),
    key.aes,
    new Uint8Array(frame),
  );
  const signature = await crypto.subtle.sign(
    signatureAlgorithm,
    key.sign,
    encrypted,
  );
  const wire = new Uint8Array(signature.byteLength + encrypted.byteLength);
  wire.set(new Uint8Array(signature));
  wire.set(new Uint8Array(encrypted), signature.byteLength);
  return wire;
}
export async function openVoiceFrame(
  key: { aes: CryptoKey; verify: CryptoKey },
  scope: string,
  sequence: number,
  wire: Uint8Array,
) {
  if (wire.length < 80 || wire.length > 1200)
    throw Error("Invalid media frame");
  const body = wire.slice(64);
  if (
    !(await crypto.subtle.verify(
      signatureAlgorithm,
      key.verify,
      wire.slice(0, 64),
      body,
    ))
  )
    throw Error("Invalid media signature");
  return crypto.subtle.decrypt(cipher(scope, sequence), key.aes, body);
}
