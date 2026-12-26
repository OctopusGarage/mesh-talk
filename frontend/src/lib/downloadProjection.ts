import { invoke } from "@tauri-apps/api/core";
import type { IncomingFile } from "@/store/chat";

export const nativeDownloads = () =>
  typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;

interface Projection {
  originals?: string[];
  scope: string;
  paths: Record<string, string>;
  queue: IncomingFile[];
  resumable: string[];
}
let ordered: Promise<unknown> = Promise.resolve();
function run<T>(owner: string, change: object) {
  const next = ordered.then(() =>
    invoke<T>("download_projection", { owner, change }),
  );
  ordered = next.catch(() => {});
  return next;
}
export async function openDownloadProjection(owner: string) {
  const keys = [
    `mesh-talk-downloads:${owner}`,
    `mesh-talk-pending-downloads:${owner}`,
  ];
  const existing = await run<Projection | { scope: string; missing: true }>(
    owner,
    { kind: "open" },
  );
  if (!("missing" in existing)) {
    // Native precedence also finishes legacy cleanup after a lost import reply.
    for (const key of keys) {
      try {
        localStorage.removeItem(key);
      } catch {
        /* Storage unavailable. */
      }
    }
    return existing;
  }
  const [paths, queue] = keys.map((key) => localStorage.getItem(key));
  const value = await run<Projection>(owner, {
    kind: "open",
    scope: existing.scope,
    legacy: {
      paths: JSON.parse(paths || "{}"),
      queue: JSON.parse(queue || "[]"),
    },
  });
  keys.forEach((key, index) => {
    try {
      if (localStorage.getItem(key) === [paths, queue][index])
        localStorage.removeItem(key);
    } catch {
      /* Retry cleanup on the next open. */
    }
  });
  return value;
}
export const writeDownloadQueue = (
  owner: string,
  scope: string,
  queue: IncomingFile[],
) => run<void>(owner, { kind: "queue", scope, queue });
export const readDownloadPaths = (owner: string, scope: string) =>
  run<Record<string, string>>(owner, { kind: "receipts", scope });

// Keep slow filesystem checks off the ordered automatic-export queue.
export const registerOriginal = (
  owner: string,
  scope: string,
  id: string,
  path: string,
) =>
  invoke<string[] | null>("download_projection", {
    owner,
    change: { kind: "original", scope, id, path },
  });
export const resolveOriginal = (owner: string, scope: string, id: string) =>
  invoke<string | null>("download_projection", {
    owner,
    change: { kind: "original", scope, id },
  });

export const checkSavedPath = (
  owner: string,
  scope: string,
  id: string,
  expected: string,
  recover: boolean,
) =>
  invoke<"present" | "missing" | "changed" | "retired">("download_projection", {
    owner,
    change: { kind: "check_saved", scope, id, expected, recover },
  });

export const readSavedTime = (owner: string, scope: string, id: string) =>
  run<number | null>(owner, { kind: "saved_time", scope, id });
