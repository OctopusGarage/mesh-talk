import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";

test("standalone forum recovery, compaction and selective relay experiments", () => {
  const target = mkdtempSync(join(tmpdir(), "forum-prototype-"));
  try {
    execFileSync("cargo", ["test", "--locked", "--target-dir", target], {
      cwd: import.meta.dirname,
      stdio: "inherit",
    });
  } finally {
    rmSync(target, { recursive: true, force: true });
  }
});
