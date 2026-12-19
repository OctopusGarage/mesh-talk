// Operator key generation only. Deployed routes belong to the native connector.
import { open } from "node:fs/promises";
import { hex } from "../../packages/web-protocol/wire.js";

async function write(file, value) {
  const out = await open(file, "wx", 0o600);
  try {
    await out.writeFile(JSON.stringify(value) + "\n");
    await out.sync();
  } finally {
    await out.close();
  }
}
async function generateKey(file) {
  const pair = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const publicKey = hex(
    new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
  );
  const pkcs8 = hex(
    new Uint8Array(await crypto.subtle.exportKey("pkcs8", pair.privateKey)),
  );
  await write(file, { publicKey, pkcs8 });
  console.log(publicKey);
}

const args = process.argv.slice(2);
if (args.length !== 2 || args[0] !== "keygen")
  throw Error("Usage: node office-cli.mjs keygen KEY_FILE");
await generateKey(args[1]);
