// Shared by the module worker and the bounded compatibility path.
import { hex, utf8 } from "./wire.js";
import type { Sealed } from "./message-storage.js";
export type Task = { key: CryptoKey; scope: string } & (
  { op: "seal"; value: unknown; slot?: number } | { op: "open"; record: Sealed }
);
const size = 256 * 1024;
const random = () => crypto.getRandomValues(new Uint8Array(12));
interface Pointer {
  slot: number;
  version: string;
  length: number;
}
async function file(scope: string, slot: number, create: boolean) {
  const name = hex(
    new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(scope))),
  );
  return (await navigator.storage.getDirectory()).getFileHandle(
    "mesh-directory-" + name + "-" + slot,
    { create },
  );
}
function chunk(
  pointer: Pointer,
  scope: string,
  i: number,
  iv: Uint8Array<ArrayBuffer>,
) {
  return {
    name: "AES-GCM",
    iv,
    additionalData: utf8(
      JSON.stringify([
        "directory/v1",
        scope,
        pointer.version,
        pointer.length,
        i,
      ]),
    ),
  };
}
// Only a rebuildable directory uses OPFS. The caller holds the per-directory
// lock through the IDB pointer commit. Never overwrite the published slot.
async function write(
  key: CryptoKey,
  scope: string,
  slot: number,
  bytes: Uint8Array<ArrayBuffer>,
) {
  const pointer = { slot, version: hex(random()), length: bytes.length };
  const stream = await (await file(scope, slot, true)).createWritable();
  try {
    for (let i = 0; i < bytes.length; i += size) {
      const iv = random();
      const data = await crypto.subtle.encrypt(
        chunk(pointer, scope, i, iv),
        key,
        bytes.subarray(i, i + size),
      );
      await stream.write(iv);
      await stream.write(data);
    }
    await stream.close();
    return pointer;
  } catch (e) {
    await stream.abort().catch(() => {});
    throw e;
  }
}
async function read(key: CryptoKey, scope: string, pointer: Pointer) {
  const { length, slot } = pointer;
  if (
    ![0, 1].includes(slot) ||
    !Number.isSafeInteger(length) ||
    length < 1 ||
    length > 32 * 1024 * 1024
  )
    throw Error("Invalid directory file");
  const blob = await (await file(scope, slot, false)).getFile();
  if (blob.size !== length + 28 * Math.ceil(length / size))
    throw Error("Incomplete directory");
  const bytes = new Uint8Array(length);
  for (let i = 0, offset = 0; i < length; i += size, offset += size + 28) {
    const data = new Uint8Array(
      await blob.slice(offset, offset + size + 28).arrayBuffer(),
    );
    const plain = await crypto.subtle.decrypt(
      chunk(pointer, scope, i, data.slice(0, 12)),
      key,
      data.subarray(12),
    );
    bytes.set(new Uint8Array(plain), i);
  }
  return bytes;
}
export async function encode(task: Task) {
  const { key, scope } = task;
  if (task.op === "seal") {
    let bytes = utf8(JSON.stringify(task.value));
    let slot: number | undefined;
    if (
      task.slot !== undefined &&
      bytes.length >= size &&
      bytes.length <= 32 * 1024 * 1024
    ) {
      try {
        const pointer = await write(key, scope, task.slot, bytes);
        bytes = utf8(JSON.stringify(pointer));
        slot = task.slot;
      } catch {
        // Private browsing and older browsers may only have IndexedDB.
      }
    }
    const iv = random();
    const encrypted = await crypto.subtle.encrypt(
      {
        name: "AES-GCM",
        iv,
        additionalData: utf8(
          slot === undefined ? scope : "directory-pointer/v1/" + scope,
        ),
      },
      key,
      bytes,
    );
    return { iv, encrypted, slot };
  }
  const { iv, encrypted, slot } = task.record;
  const plain = await crypto.subtle.decrypt(
    {
      name: "AES-GCM",
      iv,
      additionalData: utf8(
        slot === undefined ? scope : "directory-pointer/v1/" + scope,
      ),
    },
    key,
    encrypted,
  );
  const value = JSON.parse(new TextDecoder().decode(plain));
  if (slot === undefined) return value;
  if (value.slot !== slot) throw Error("Wrong directory slot");
  return JSON.parse(new TextDecoder().decode(await read(key, scope, value)));
}
