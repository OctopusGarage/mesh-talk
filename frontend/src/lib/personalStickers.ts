import { invoke } from "@tauri-apps/api/core";
import { useEffect, useSyncExternalStore } from "react";
import { usePacks, type PackScope } from "@/store/packs";
import { captureRuntimeOwner } from "@/store/ownership";
import { digest } from "./marketplace";
import {
  encodeDocumentBytes,
  type DocumentVersion,
} from "./api/accountDocuments";
import {
  cleanStickerLabel,
  decodeStickerMedia,
  snapshotSticker,
  STICKER_MEDIA_CAP,
} from "./stickerMedia";
import { stickerById, type Sticker } from "./stickerPacks";
import { verifyPackImages } from "./packImages";

export const undoWindow = 12000;
export function stickerTag(value: string) {
  return [...cleanStickerLabel(value)].slice(0, 80).join("");
}
export interface Saved {
  tag?: string;
  undo?: { rank: number; recent: number | null; until: number };

  hash: string;
  name: string;
  mime: string;
  size: number;
  rank: number | null;
  recent: number | null;
  pending: boolean;
  version: DocumentVersion | null;
}
type Catalog = { rows: Saved[]; selected: string | null };
type State = { revision: number; catalog: Catalog };
const empty: State = { revision: 0, catalog: { rows: [], selected: null } };
type Source = { body: string | null; pack?: string; member?: string };
export function identity(row: Saved) {
  const value = decodeStickerMedia({ ...row, media: true });
  if (!value) throw new Error("Invalid sticker metadata");
  return value;
}
export function fromBody(row: Saved, body: string): Sticker {
  const meta = identity(row);
  return {
    id: meta.id,
    emoji: meta.fallback,
    label: meta.label,
    url: "data:" + row.mime + ";base64," + body,
  };
}
export async function imageSticker(
  bytes: Uint8Array,
  mime: string,
  label?: string,
): Promise<Sticker> {
  if (
    !bytes.length ||
    bytes.length > STICKER_MEDIA_CAP ||
    !/^image\/(png|webp|jpeg|gif)$/.test(mime)
  )
    throw new Error("Invalid sticker image");
  return {
    id: "image:" + (await digest(bytes)),
    emoji: "🙂",
    label,
    url: "data:" + mime + ";base64," + encodeDocumentBytes(bytes),
  };
}
export function ordered(rows: Saved[], recent = false) {
  const key = recent ? "recent" : "rank";
  return rows
    .filter((r) => r[key] != null)
    .sort((a, b) => b[key]! - a[key]! || a.hash.localeCompare(b.hash));
}
export function isPersonalStickerSource(r: Saved) {
  return r.rank != null || r.recent != null;
}
function retained(r: Saved) {
  return isPersonalStickerSource(r) || !!r.undo;
}
export class PersonalStickers {
  private undoTimer?: ReturnType<typeof setTimeout>;
  private scheduleRelease() {
    clearTimeout(this.undoTimer);
    const until = this.state.catalog.rows.find((r) => r.undo)?.undo?.until;
    if (!until) return;
    this.undoTimer = setTimeout(
      () => {
        if (!this.current()) return;
        void this.edit(
          ({ rows }) => {
            let changed = false;
            for (const r of rows)
              if (r.undo?.until === until) {
                delete r.undo;
                changed = true;
              }
            return changed;
          },
          undefined,
          false,
        ).catch(() => {});
      },
      Math.max(0, Math.min(undoWindow, until - Date.now())),
    );
  }
  dispose() {
    clearTimeout(this.undoTimer);
  }
  retry() {
    this.check();
    this.edits.forEach((f) => f());
  }

  private state = empty;
  private listeners = new Set<() => void>();
  private edits = new Set<() => void>();
  private sourceAdditions = new Set<() => void>();
  private queue: Promise<unknown> = Promise.resolve();
  private loading?: Promise<void>;
  private memory = new Map<string, string>();
  private lease = captureRuntimeOwner();
  private native =
    typeof window !== "undefined" &&
    "isTauri" in window &&
    window.isTauri === true;
  constructor(readonly scope: PackScope) {}
  current = () =>
    usePacks.getState().scope === this.scope && this.lease.current();
  check = () => {
    if (!this.current()) throw new Error("Sticker account changed");
  };
  snapshot = () => this.state;
  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };
  onEdit = (listener: () => void) => {
    this.edits.add(listener);
    return () => {
      this.edits.delete(listener);
    };
  };
  // Local publication and the availability of new bytes are independent.
  // A linked edit can make a source usable without publishing it back.
  onSourceAdded = (listener: () => void) => {
    this.sourceAdditions.add(listener);
    return () => {
      this.sourceAdditions.delete(listener);
    };
  };
  private request<T>(request: unknown) {
    this.check();
    return invoke<T>("local_pack_storage", {
      owner: this.scope.owner,
      account: this.scope.account,
      request,
    });
  }
  load = () => {
    if (!this.loading)
      this.loading = (async () => {
        this.check();
        if (this.native) {
          const data = await this.request<State>({ kind: "personal" });
          this.check();
          this.state = data;
          this.scheduleRelease();
          this.listeners.forEach((f) => f());
        }
      })().catch((e) => {
        this.loading = undefined;
        throw e;
      });
    return this.loading;
  };
  edit(change: (catalog: Catalog) => boolean, asset?: Sticker, notify = true) {
    const task = this.queue.then(async () => {
      await this.load();
      this.check();
      const { revision, catalog } = this.state;
      const next = { ...catalog, rows: catalog.rows.map((r) => ({ ...r })) };
      if (!change(next)) return false;
      next.rows = next.rows.filter((r) => retained(r) || r.pending);
      if (
        next.rows.length > 2048 ||
        next.rows.reduce((n, r) => n + (retained(r) ? r.size : 0), 0) >
          256 * 1024 * 1024
      )
        throw new Error("Sticker library full");
      let body = asset?.url.split(",")[1];
      // Keep unchanged item references stable when acknowledgements or order change.
      const previous = new Map(catalog.rows.map((r) => [r.hash, r]));
      let sourceAdded = false;
      next.rows = next.rows.map((r) => {
        const old = previous.get(r.hash);
        if (
          isPersonalStickerSource(r) &&
          (!old || !isPersonalStickerSource(old) || old.size !== r.size)
        )
          sourceAdded = true;
        return old &&
          old.undo === r.undo &&
          old.tag === r.tag &&
          old.name === r.name &&
          old.mime === r.mime &&
          old.size === r.size &&
          old.rank === r.rank &&
          old.recent === r.recent &&
          old.pending === r.pending &&
          old.version === r.version
          ? old
          : r;
      });
      if (this.native) {
        // Metadata-only edits (including repeat sends) do not transfer image bytes.
        if (
          !next.rows.some((r) => {
            const prev = previous.get(r.hash);
            return retained(r) && (!prev || !retained(prev));
          })
        )
          body = undefined;
        if (
          !(await this.request<boolean>({
            kind: "save_personal",
            expected: revision,
            catalog: next,
            body,
          }))
        ) {
          this.loading = undefined;
          throw new Error("Sticker library changed");
        }
      } else {
        if (asset && body) {
          await verifyPackImages({
            kind: "sticker",
            id: "local",
            name: "local",
            format: 1,
            version: "1.0.0",
            stickers: [
              {
                id: "image",
                url: asset.url,
                label: "image",
                fallback: asset.emoji,
              },
            ],
          });
          this.memory.set(
            await digest(snapshotSticker(asset, asset.emoji).bytes),
            body,
          );
        }
        const hashes = new Set(next.rows.filter(retained).map((r) => r.hash));
        for (const h of this.memory.keys())
          if (!hashes.has(h)) this.memory.delete(h);
      }
      this.check();
      this.state = { revision: revision + 1, catalog: next };
      this.scheduleRelease();
      this.listeners.forEach((f) => f());
      if (sourceAdded) this.sourceAdditions.forEach((f) => f());
      if (notify) this.edits.forEach((f) => f());
      return true;
    });
    this.queue = task.catch(() => {});
    return task;
  }
  private reads: Promise<unknown> = Promise.resolve();
  read(row: Saved) {
    const task = this.reads.then(() => this.readOne(row));
    this.reads = task.then(
      () => {},
      () => {},
    );
    return task;
  }
  private async readOne(row: Saved) {
    this.check();
    const src: Source = this.native
      ? await this.request({ kind: "personal", hash: row.hash })
      : { body: this.memory.get(row.hash) ?? null };
    this.check();
    let body = src.body;
    if (!body && src.pack && src.member) {
      const pack = await usePacks.getState().readPack(src.pack, this.current);
      const asset =
        pack && stickerById("pack:" + src.pack + ":" + src.member, [pack]);
      body = asset?.url.split(",")[1] ?? null;
    }
    if (!body) throw new Error("Sticker missing");
    const sticker = fromBody(row, body);
    const bytes = snapshotSticker(sticker, sticker.emoji).bytes;
    if (bytes.length !== row.size || (await digest(bytes)) !== row.hash)
      throw new Error("Sticker changed");
    this.check();
    return sticker;
  }
  async add(sticker: Sticker, recent = false, tag?: string) {
    const snap = snapshotSticker(sticker, sticker.emoji);
    const hash = await digest(snap.bytes);
    return this.edit(
      ({ rows }) => {
        let row = rows.find((r) => r.hash === hash);
        if (!recent && row?.rank != null) return false;
        const meta = {
          hash,
          name: snap.name,
          mime: snap.mime,
          size: snap.bytes.length,
        };
        if (!row) {
          row = {
            ...meta,
            rank: null,
            recent: null,
            version: null,
            pending: false,
          };
          rows.push(row);
        }
        if (!recent) {
          row.version = null;
          delete row.undo;
          if (tag) row.tag = stickerTag(tag);
        }
        if (row.rank == null && !row.undo) Object.assign(row, meta);
        if (recent) {
          row.recent = Math.max(
            Date.now(),
            (ordered(rows, true)[0]?.recent ?? 0) + 1,
          );
          for (const r of ordered(rows, true).slice(24)) r.recent = null;
        } else {
          row.rank = Math.max(Date.now(), (ordered(rows)[0]?.rank ?? 0) + 1);
          row.pending = true;
        }
        return true;
      },
      sticker,
      !recent,
    );
  }
  move(hash: string, before?: string) {
    return this.edit(({ rows }) => {
      const list = ordered(rows);
      const row = list.find((r) => r.hash === hash);
      if (!row || before === hash) return false;
      const others = list.filter((r) => r !== row);
      const index = before ? list.findIndex((r) => r.hash === before) : 0;
      if (index < 0) return false;
      const high = others[index - 1]?.rank,
        low = others[index]?.rank ?? 0;
      row.rank =
        high == null ? Math.max(Date.now(), low + 1) : low + (high - low) / 2;
      row.pending = true;
      if (
        row.rank > Number.MAX_SAFE_INTEGER ||
        (high != null && (row.rank === low || row.rank === high))
      ) {
        others.splice(index, 0, row);
        const now = Date.now();
        others.forEach((r, i) => {
          r.rank = now - i;
          r.pending = true;
        });
      }
      return true;
    });
  }
  setTag(hash: string, value: string) {
    return this.edit(({ rows }) => {
      const r = rows.find((r) => r.hash === hash && r.rank != null);
      const tag = stickerTag(value) || undefined;
      if (!r || r.tag === tag) return false;
      r.tag = tag;
      r.pending = true;
      return true;
    });
  }
  undoRemove(until: number) {
    return this.edit(({ rows }) => {
      if (Date.now() >= until) return false;
      let changed = false;
      for (const r of rows)
        if (r.undo?.until === until && r.rank == null) {
          r.version = null;
          r.rank = r.undo.rank;
          r.recent = r.recent ?? r.undo.recent;
          delete r.undo;
          r.pending = true;
          changed = true;
        }
      for (const r of ordered(rows, true).slice(24)) r.recent = null;
      return changed;
    });
  }
  remove(hashes: Set<string>, allowUndo = false) {
    return this.edit(({ rows }) => {
      let changed = false;
      const until = Date.now() + undoWindow;
      for (const r of rows) delete r.undo;
      for (const r of rows)
        if (hashes.has(r.hash) && r.rank != null) {
          if (allowUndo) r.undo = { rank: r.rank, recent: r.recent, until };
          r.rank = null;
          r.recent = null;
          r.pending = true;
          changed = true;
        }
      return changed;
    });
  }
  select(selected: string) {
    return this.edit(
      (c) => {
        if (c.selected === selected) return false;
        c.selected = selected;
        return true;
      },
      undefined,
      false,
    );
  }
}
const libraries = new WeakMap<PackScope, PersonalStickers>();
export function personal(scope = usePacks.getState().scope) {
  if (!scope) return;
  let lib = libraries.get(scope);
  if (!lib) {
    lib = new PersonalStickers(scope);
    libraries.set(scope, lib);
  }
  return lib;
}
const noSubscribe = () => () => {};
const none = () => empty;
export function usePersonal() {
  const scope = usePacks((s) => s.scope);
  const lib = personal(scope);
  const state = useSyncExternalStore(
    lib?.subscribe ?? noSubscribe,
    lib?.snapshot ?? none,
  );
  useEffect(() => {
    void lib?.load().catch(() => {});
  }, [lib]);
  return { lib, ...state.catalog };
}
