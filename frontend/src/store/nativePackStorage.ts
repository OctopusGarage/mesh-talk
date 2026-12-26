import { digest } from "@/lib/marketplace";
import { invoke } from "@tauri-apps/api/core";
import { archivePack } from "@/lib/packArchive";
import { parsePack } from "@/lib/pack";
import { encodeDocumentBytes } from "@/lib/api/accountDocuments";
import type {
  PackCatalogRow,
  PackScope,
  PackStorage,
  StoredPack,
} from "./packs";

interface RecordSnapshot {
  references?: string[];
  indexed?: boolean;
  revision: number;
  catalog: PackCatalogRow;
  archive: string | null;
}
type Result = { record: RecordSnapshot | null; migrated?: boolean };
type Catalog = { rows: PackCatalogRow[]; migrated: boolean };
type Request =
  | { kind: "catalog" | "pending_ids" | "finish_migration" }
  | { kind: "get"; id: string; payload: boolean }
  | {
      kind: "replace";
      id: string;
      expected: number | null;
      artwork?: {
        index: Record<string, string>;
        release: Record<string, string>;
      };
      catalog: PackCatalogRow;
      archive: string | null;
    };

function nativeRequest<T>(scope: PackScope, request: Request) {
  return invoke<T>("local_pack_storage", {
    owner: scope.owner,
    account: scope.account,
    request,
  });
}

function stored(record: RecordSnapshot): StoredPack {
  let archive: Uint8Array | null = null;
  if (record.archive !== null) {
    const binary = atob(record.archive);
    archive = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i++) archive[i] = binary.charCodeAt(i);
  }
  const pack = archive ? parsePack(archive) : null;
  if ((pack?.id ?? null) !== (record.catalog.pack?.id ?? null))
    throw new Error("Local pack archive does not match its catalog");
  return { ...record.catalog, pack, archive };
}

/** Only scoped IndexedDB rows are eligible for automatic import. Once created,
 * a native row (including a tombstone) always wins over a stale browser copy. */
export function nativePackStorage(
  legacy: PackStorage,
  metadata: (row: StoredPack) => PackCatalogRow,
  request = nativeRequest,
): PackStorage {
  let active: PackScope | null = null;
  // Preserve IndexedDB's per-ID transaction order across a read/compare/write IPC.
  // Other windows still contend through the native revision predicate.
  const writes = new Map<string, Promise<unknown>>();
  function current(scope: PackScope) {
    if (
      !active ||
      active.owner !== scope.owner ||
      active.account !== scope.account ||
      active.session !== scope.session
    )
      throw new Error("Library scope changed");
  }
  async function replace(
    scope: PackScope,
    row: StoredPack,
    expected: number | null,
    previous?: RecordSnapshot | null,
  ) {
    const index: Record<string, string> = {},
      release: Record<string, string> = {};
    async function members(pack: StoredPack["pack"], old: boolean) {
      if (pack?.kind !== "sticker") return;
      for (const item of pack.stickers) {
        current(scope);
        const body = item.url.split(",")[1];
        const hash = await digest(
          Uint8Array.from(atob(body), (c) => c.charCodeAt(0)),
        );
        if (!old) index[hash] = item.id;
        else if (!index[hash] && previous?.references?.includes(hash))
          release[hash] = body;
      }
    }
    await members(row.pack, false);
    if (previous?.references?.some((hash) => !index[hash]))
      await members(stored(previous).pack, true);
    current(scope);
    const changed = await request<boolean>(scope, {
      kind: "replace",
      id: row.id,
      expected,
      catalog: metadata(row),
      artwork: { index, release },
      archive: row.archive ? encodeDocumentBytes(row.archive) : null,
    });
    current(scope);
    return changed;
  }
  async function snapshot(scope: PackScope, id: string, payload: boolean) {
    current(scope);
    const get = () => request<Result>(scope, { kind: "get", id, payload });
    const initial = await get();
    current(scope);
    if (initial.record || initial.migrated) return initial.record;
    const old = await legacy.get!(scope, id);
    current(scope);
    if (!old) return null;
    const archive = old.archive ?? (old.pack ? archivePack(old.pack) : null);
    const pack = archive ? parsePack(archive) : null;
    if ((pack?.id ?? null) !== (old.pack?.id ?? null) || old.id !== id)
      throw new Error("Invalid saved library");
    await replace(scope, { ...old, pack, archive }, null);
    current(scope);
    const committed = await get();
    current(scope);
    return committed.record;
  }
  async function catalog(scope: PackScope) {
    current(scope);
    const read = () => request<Catalog>(scope, { kind: "catalog" });
    const initial = await read();
    current(scope);
    if (initial.migrated) return initial.rows;
    const present = new Set(initial.rows.map((row) => row.id));
    for (const row of await legacy.catalog!(scope)) {
      if (!present.has(row.id)) await snapshot(scope, row.id, false);
    }
    current(scope);
    await request(scope, { kind: "finish_migration" });
    current(scope);
    legacy.setScope?.(null);
    const committed = await read();
    current(scope);
    return committed.rows;
  }
  async function pendingIds(scope: PackScope) {
    current(scope);
    const result = await request<{ ids: string[]; migrated: boolean }>(scope, {
      kind: "pending_ids",
    });
    current(scope);
    if (result.migrated) return result.ids;
    // Only a complete import makes the native index authoritative.
    return (await catalog(scope))
      .filter((row) => row.pending)
      .map((row) => row.id);
  }
  async function get(scope: PackScope, id: string) {
    const record = await snapshot(scope, id, true);
    if (!record) return undefined;
    const row = stored(record);
    // Index pre-existing native sticker archives on their first demanded read.
    if (row.pack?.kind === "sticker" && record.indexed === false) {
      if (!(await replace(scope, row, record.revision, record)))
        throw new Error("Library changed");
    }
    return row;
  }
  return {
    ...legacy,
    catalog,
    pendingIds,
    get,
    setScope(scope) {
      active = scope;
      legacy.setScope?.(scope);
    },
    async getCatalog(scope, id) {
      return (await snapshot(scope, id, false))?.catalog;
    },
    async list(scope) {
      const rows: StoredPack[] = [];
      for (const { id } of await catalog(scope)) {
        const row = await get(scope, id);
        if (row) rows.push(row);
      }
      return rows;
    },
    async pending(scope) {
      const [id] = await pendingIds(scope);
      const row = id ? await get(scope, id) : undefined;
      return row?.pending ? [row] : [];
    },
    async update(scope, id, mutate) {
      const key = JSON.stringify([scope.owner, scope.account, id]);
      const prior = writes.get(key);
      const edit = (async () => {
        if (prior) await prior.catch(() => {});
        const previous = await snapshot(scope, id, true);
        current(scope);
        const next = mutate(previous ? stored(previous) : undefined);
        if (
          next &&
          !(await replace(scope, next, previous?.revision ?? null, previous))
        )
          throw new Error("Library changed. Review and try again.");
        return next;
      })();
      writes.set(key, edit);
      try {
        return await edit;
      } finally {
        if (writes.get(key) === edit) writes.delete(key);
      }
    },
  };
}
