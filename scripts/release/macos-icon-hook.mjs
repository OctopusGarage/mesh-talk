/** Prepare nested code before Tauri seals the app and creates DMG/updater bytes. */
import { execFileSync } from "node:child_process";
import { fileURLToPath } from "node:url";

const platform = process.env.TAURI_ENV_PLATFORM;
if (platform === "macos" || platform === "darwin" || (!platform && process.platform === "darwin")) {
  execFileSync("python3", ["-B", fileURLToPath(new URL("../../src-tauri/macos/default-icons/package.py", import.meta.url)), "prepare"], {
    stdio: "inherit",
    timeout: 120_000,
  });
}
