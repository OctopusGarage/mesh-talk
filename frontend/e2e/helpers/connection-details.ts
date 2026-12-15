import { expect, type Page } from "@playwright/test";

// Let the sidebar finish its own inventory first. The diagnostics controller
// reads before its portal is visible and can mount twice in development.
export async function interruptConnectionDetails(
  page: Page,
  error: string | null,
) {
  await expect(page.getByText("TestNet-5G", { exact: true })).toBeVisible();
  return page.evaluateHandle((message) => {
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, ...args: unknown[]) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = bridge.invoke;
    let reads = 0;
    let rejectPending!: (error: Error) => void;
    const pending = new Promise<never>((_, reject) => {
      rejectPending = reject;
    });
    bridge.invoke = function (cmd, ...args) {
      if (cmd !== "diag_network_info") return original.call(this, cmd, ...args);
      reads++;
      return message === null ? pending : Promise.reject(new Error(message));
    };
    return {
      reads: () => reads,
      restore: () => {
        bridge.invoke = original;
      },
      rejectPending: () => rejectPending(new Error("stale network failure")),
    };
  }, error);
}
