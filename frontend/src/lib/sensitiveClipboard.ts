import { invoke } from "@tauri-apps/api/core";
import { isMacOverlay } from "./platform";
import { useSettings } from "@/store/settings";

let clearTimer: number | undefined;
let generation = 0;

/** Only clear text that this app copied and that the user has not replaced. */
export async function copySensitiveText(
  value: string,
  confirmMessage: string,
  // A native copy event must write its DataTransfer synchronously; the async
  // Clipboard API can lack user-gesture permission for system-menu commands.
  writeText: (text: string) => void | Promise<void> = (text) =>
    navigator.clipboard.writeText(text),
  canWrite?: () => boolean,
): Promise<boolean> {
  const policy = useSettings.getState().privacy;
  if (policy.confirm_sensitive_copy && !window.confirm(confirmMessage)) {
    return false;
  }
  // A blocking confirmation can outlive the operation that requested it.
  if (canWrite && !canWrite()) return false;
  // A content comparison cannot distinguish an identical external copy.
  // macOS owns the timed write and expiry together, including for ⌘C.
  if (policy.clipboard_clear_seconds > 0 && isMacOverlay()) {
    await invoke<void>("copy_expiring_text", {
      text: value,
      seconds: policy.clipboard_clear_seconds,
    });
    return true;
  }
  await writeText(value);
  const write = ++generation;
  window.clearTimeout(clearTimer);
  if (policy.clipboard_clear_seconds > 0) {
    clearTimer = window.setTimeout(() => {
      void clearIfUnchanged(value, write);
    }, policy.clipboard_clear_seconds * 1000);
  }
  return true;
}

async function clearIfUnchanged(value: string, write: number): Promise<void> {
  try {
    if (
      (await navigator.clipboard.readText()) === value &&
      write === generation
    ) {
      await navigator.clipboard.writeText("");
    }
  } catch {
    // Clipboard read permission is platform dependent; never overwrite an unknown value.
  }
}
