import { mkdir, open, readFile, stat, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { accountClass } from "./office-core.mjs";
import { pwaOrigins } from "./mobile.mjs";
import { checks } from "./node-office-verifier.mjs";
import {
  exportOfficeSnapshot,
  importOfficeSnapshot,
  maxSnapshotFileBytes,
} from "./office-snapshot.mjs";
import { openOfficeStorage } from "./node-office-storage.mjs";
import { acquireWriterLease } from "./node-writer-lease.mjs";

async function loadSnapshot(path) {
  const file = await open(path, "r");
  try {
    const { size } = await file.stat();
    if (size > maxSnapshotFileBytes)
      throw Error("Office snapshot file exceeds limit");
    const contents = Buffer.alloc(size + 1);
    let offset = 0;
    while (offset < contents.length) {
      const { bytesRead } = await file.read(
        contents,
        offset,
        contents.length - offset,
      );
      if (!bytesRead) break;
      offset += bytesRead;
    }
    if (offset !== size)
      throw Error("Office snapshot file changed while reading");
    return JSON.parse(contents.toString("utf8", 0, size));
  } finally {
    await file.close();
  }
}

async function run([
  operation,
  bindings,
  directory,
  account,
  identity,
  snapshot,
  ...extra
]) {
  if (
    !["export", "import"].includes(operation) ||
    !bindings ||
    !directory ||
    !snapshot ||
    !/^[a-f0-9]{64}$/.test(account) ||
    !/^[a-f0-9]{64}$/.test(identity) ||
    extra.length
  )
    throw Error(
      "Usage: node office-snapshot-cli.mjs export|import BINDINGS DIRECTORY ACCOUNT OFFICE_KEY SNAPSHOT",
    );
  process.umask(0o077);
  const env = JSON.parse(await readFile(bindings, "utf8"));
  if (
    !pwaOrigins(env.PWA_ORIGIN).length ||
    !env.ADMIN_TOKEN_HASH ||
    !(env.ACCOUNT_KEYS ?? "").split(",").includes(account)
  )
    throw Error("Incomplete bindings for snapshot account");
  if (operation === "import")
    await mkdir(directory, { recursive: true, mode: 0o700 });
  const lease = acquireWriterLease(
    join(directory, ".office-writer.sqlite"),
    "post-office directory",
  );
  try {
    const path = join(directory, account + ".sqlite");
    if (operation === "export") await stat(path);
    const storage = openOfficeStorage(path);
    try {
      // Initialize the same versioned schema as the serving process.
      const Account = accountClass(class {}, checks);
      new Account({ storage }, env);
      if (operation === "export") {
        const value = await exportOfficeSnapshot(
          storage,
          env,
          account,
          identity,
        );
        await writeFile(snapshot, JSON.stringify(value), {
          mode: 0o600,
          flag: "wx",
        });
      } else {
        await importOfficeSnapshot(
          storage,
          env,
          account,
          identity,
          await loadSnapshot(snapshot),
          checks,
        );
      }
    } finally {
      storage.close();
    }
  } finally {
    lease.close();
  }
}

try {
  await run(process.argv.slice(2));
} catch (error) {
  // SQLite diagnostics can contain private data. Only print known operational errors.
  console.error(
    /^(Usage:|Office snapshot|Snapshot |Incomplete bindings|Could not acquire the post-office directory)/.test(
      error.message,
    )
      ? error.message
      : "Office snapshot operation failed",
  );
  process.exitCode = 1;
}
