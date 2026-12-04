export function bytes(value, size) {
  if (
    !Array.isArray(value) ||
    value.length !== size ||
    !value.every((n) => Number.isInteger(n) && n >= 0 && n <= 255)
  ) {
    throw new Error("Invalid pairing key");
  }
  return Uint8Array.from(value);
}

export const utf8 = (text) => new TextEncoder().encode(text);
export function join(...parts) {
  const combined = new Uint8Array(
    parts.reduce((n, part) => n + part.length, 0),
  );
  let offset = 0;
  for (const part of parts) {
    combined.set(part, offset);
    offset += part.length;
  }
  return combined;
}

export const hex = (data) =>
  Array.from(data, (n) => n.toString(16).padStart(2, "0")).join("");
export function unhex(text, size) {
  if (
    typeof text !== "string" ||
    text.length !== 2 * size ||
    !/^[a-f0-9]+$/i.test(text)
  ) {
    throw new Error("Invalid hexadecimal value");
  }
  return Uint8Array.from(text.match(/../g), (pair) => parseInt(pair, 16));
}
export async function verify(ed, signature, data) {
  const key = await crypto.subtle.importKey("raw", ed, "Ed25519", false, [
    "verify",
  ]);
  return crypto.subtle.verify("Ed25519", key, signature, data);
}
export async function fingerprint(domain, key) {
  return hex(
    new Uint8Array(
      await crypto.subtle.digest("SHA-256", join(utf8(domain), key)),
    ).slice(0, 16),
  );
}

// Safari can persist an AES CryptoKey but can return null for a stored X25519
// CryptoKey. Persist wrapped PKCS#8 and import a non-extractable runtime key.
export async function createExchangePair() {
  const pair = await crypto.subtle.generateKey("X25519", true, ["deriveBits"]);
  const wrappingKey = await crypto.subtle.generateKey(
    { name: "AES-GCM", length: 256 },
    false,
    ["wrapKey", "unwrapKey"],
  );
  const publicBytes = await crypto.subtle.exportKey("raw", pair.publicKey);
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = await crypto.subtle.wrapKey(
    "pkcs8",
    pair.privateKey,
    wrappingKey,
    { name: "AES-GCM", iv, additionalData: publicBytes },
  );
  return restoreExchangePair({ wrappingKey, publicBytes, iv, ciphertext });
}

export async function restoreExchangePair(record) {
  if (!record?.wrappingKey) return record;
  const { wrappingKey, publicBytes, iv, ciphertext } = record;
  const privateKey = await crypto.subtle.unwrapKey(
    "pkcs8",
    ciphertext,
    wrappingKey,
    { name: "AES-GCM", iv, additionalData: publicBytes },
    "X25519",
    false,
    ["deriveBits"],
  );
  const publicKey = await crypto.subtle.importKey(
    "raw",
    publicBytes,
    "X25519",
    true,
    [],
  );
  return { privateKey, publicKey, storage: record };
}
