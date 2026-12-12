import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Plus, Download, Upload, Trash2 } from "lucide-react";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import {
  identity,
  imageSticker,
  ordered,
  usePersonal,
  type Saved,
  type PersonalStickers,
} from "@/lib/personalStickers";
import { importLibrary, exportLibrary } from "@/lib/personalStickerSync";
import { STICKER_MEDIA_CAP } from "@/lib/stickerMedia";
import type { Sticker } from "@/lib/stickerPacks";
import { StickerThumb } from "./StickerThumb";
import { AddSticker, SourceAction } from "./PersonalStickerActions";

const tile =
  "grid min-w-0 aspect-square place-items-center rounded-lg p-1 hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring aria-pressed:bg-accent aria-pressed:ring-2 aria-pressed:ring-primary";
const tool =
  "inline-flex min-h-8 items-center gap-1 rounded-md px-2 hover:bg-accent disabled:opacity-40";
function Cell({
  lib,
  row,
  disabled,
  editing,
  selected,
  click,
  move,
  remove,
}: {
  lib: PersonalStickers;
  row: Saved;
  disabled: boolean;
  editing: boolean;
  selected: boolean;
  click: () => void;
  move: (id: string, before?: string) => void;
  remove: () => void;
}) {
  const { t } = useTranslation();
  const [image, set] = useState<Sticker>();
  const [failure, fail] = useState(false);

  const target = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    let live = true;
    const load = () =>
      void lib
        .read(row)
        .then((asset) => {
          if (live) set(asset);
        })
        .catch(() => {
          if (live) fail(true);
        });
    if (!target.current || typeof IntersectionObserver === "undefined") {
      load();
      return () => {
        live = false;
      };
    }
    const observer = new IntersectionObserver(([e]) => {
      if (e.isIntersecting) {
        observer.disconnect();
        load();
      }
    });
    observer.observe(target.current);
    return () => {
      live = false;
      observer.disconnect();
    };
  }, [lib, row]);
  const meta = identity(row);
  const title = meta.label ?? meta.fallback;
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <button
          ref={target}
          type="button"
          className={tile}
          aria-pressed={editing ? selected : undefined}
          title={failure ? t("common.loadFailed") : title}
          aria-label={
            editing ? title : t("composer.sendSticker", { emoji: title })
          }
          disabled={!editing && (disabled || !image)}
          draggable={row.rank != null}
          onDragStart={(e) =>
            e.dataTransfer.setData("application/x-mesh-sticker", row.hash)
          }
          onDragOver={(e) => {
            if (row.rank != null) e.preventDefault();
          }}
          onDrop={(e) => {
            e.preventDefault();
            const id = e.dataTransfer.getData("application/x-mesh-sticker");
            if (id && row.rank != null) move(id, row.hash);
          }}
          onClick={click}
        >
          {image ? (
            <span className="pointer-events-none contents">
              <StickerThumb
                src={image.url}
                alt={title}
                fallback={meta.fallback}
              />
            </span>
          ) : (
            meta.fallback
          )}
        </button>
      </ContextMenuTrigger>
      <ContextMenuContent data-composer-popover="">
        {row.rank != null ? (
          <>
            <ContextMenuItem onSelect={() => move(row.hash)}>
              {t("personalStickers.front")}
            </ContextMenuItem>
            <SourceAction id={meta.id} />
            <ContextMenuItem onSelect={remove}>
              {t("personalStickers.remove")}
            </ContextMenuItem>
          </>
        ) : (
          image && <AddSticker asset={image} />
        )}
      </ContextMenuContent>
    </ContextMenu>
  );
}
export function PersonalStickerGrid({
  recent,
  disabled,
  onSend,
}: {
  recent: boolean;
  disabled: boolean;
  onSend: (id: string, fallback: string, row: Saved) => void;
}) {
  const { t } = useTranslation();
  const { rows, lib } = usePersonal();
  const [query, search] = useState("");
  const [editing, edit] = useState(false);
  const [marked, mark] = useState(new Set<string>());
  const [notice, show] = useState("");
  const [undo, remember] = useState<Sticker>();
  const [busy, setBusy] = useState(false);
  const [page, go] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const archive = useRef<HTMLInputElement>(null);
  const visible = ordered(rows, recent).filter((r) => {
    if (!query.trim()) return true;
    const m = identity(r);
    return [m.label, m.fallback, m.id]
      .join(" ")
      .toLocaleLowerCase()
      .includes(query.trim().toLocaleLowerCase());
  });
  const last = Math.max(0, Math.ceil(visible.length / 20) - 1);
  const start = Math.min(page, last) * 20;
  if (!lib) return null;
  const run = async (work: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    show("");
    remember(undefined);
    try {
      await work();
    } catch {
      show(t("personalStickers.failed"));
    } finally {
      setBusy(false);
    }
  };
  const move = (hash: string, before?: string) =>
    void run(async () => {
      await lib.move(hash, before);
      if (!before) go(0);
    });
  const remove = (hashes: Set<string>) =>
    void run(async () => {
      const row =
        hashes.size === 1 ? rows.find((r) => hashes.has(r.hash)) : null;
      const saved = row
        ? await lib.read(row).catch(() => undefined)
        : undefined;
      if (await lib.remove(hashes)) {
        remember(saved);
        show(t("personalStickers.removed"));
        mark(new Set());
        edit(false);
      }
    });
  return (
    <>
      <div className="flex items-center gap-1 px-2 pt-1 text-xs">
        <input
          type="search"
          className="h-8 min-w-0 flex-1 rounded-md bg-muted px-2"
          aria-label={t("personalStickers.search")}
          placeholder={t("personalStickers.search")}
          value={query}
          onChange={(e) => {
            search(e.target.value);
            go(0);
          }}
        />
        {!recent && (
          <>
            <button
              type="button"
              className={tool}
              onClick={() => {
                edit(!editing);
                mark(new Set());
              }}
            >
              {t(editing ? "personalStickers.done" : "personalStickers.edit")}
            </button>
            {editing && (
              <>
                <button
                  type="button"
                  className={tool}
                  aria-label={t("personalStickers.import")}
                  title={t("personalStickers.import")}
                  onClick={() => archive.current?.click()}
                >
                  <Upload size={15} />
                </button>
                <button
                  type="button"
                  className={tool}
                  disabled={busy || !rows.some((r) => r.rank != null)}
                  aria-label={t("personalStickers.export")}
                  title={t("personalStickers.export")}
                  onClick={() =>
                    void run(async () => {
                      const url = URL.createObjectURL(await exportLibrary(lib));
                      const a = document.createElement("a");
                      a.href = url;
                      a.download = "my-stickers.mtstickers";
                      a.click();
                      setTimeout(() => URL.revokeObjectURL(url), 30000);
                    })
                  }
                >
                  <Download size={15} />
                </button>
                <button
                  type="button"
                  className={tool}
                  disabled={busy || !marked.size}
                  aria-label={t("personalStickers.remove")}
                  onClick={() => remove(marked)}
                >
                  <Trash2 size={15} />
                  {marked.size}
                </button>
              </>
            )}
            <input
              ref={archive}
              type="file"
              hidden
              accept=".mtstickers"
              onChange={(e) => {
                const file = e.target.files?.[0];
                e.target.value = "";
                if (file)
                  void run(async () => {
                    await importLibrary(lib, file);
                    show(t("personalStickers.saved"));
                    edit(false);
                  });
              }}
            />
            <input
              ref={input}
              type="file"
              hidden
              accept="image/png,image/jpeg,image/webp,image/gif"
              multiple
              onChange={(e) => {
                const files = Array.from(e.target.files ?? []);
                e.target.value = "";
                if (files.length)
                  void run(async () => {
                    for (const file of files) {
                      if (file.size > STICKER_MEDIA_CAP)
                        throw new Error("Image too large");
                      await lib.add(
                        await imageSticker(
                          new Uint8Array(await file.arrayBuffer()),
                          file.type,
                        ),
                      );
                    }
                    show(t("personalStickers.saved"));
                    search("");
                    go(0);
                  });
              }}
            />
          </>
        )}
      </div>
      {editing && rows.some((r) => r.pending) && (
        <p className="px-3 pt-1 text-xs text-muted-foreground">
          {t("personalStickers.pending")}
        </p>
      )}
      {notice && (
        <div role="status" className="px-3 py-1 text-xs">
          {notice}{" "}
          {undo && (
            <button
              type="button"
              className="underline"
              onClick={() => void run(() => lib.add(undo))}
            >
              {t("personalStickers.undo")}
            </button>
          )}
        </div>
      )}
      <div
        className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-2"
        aria-busy={busy}
      >
        <div className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,3.5rem),1fr))] gap-1">
          {!recent && !editing && !start && (
            <button
              type="button"
              className={tile + " border border-dashed text-muted-foreground"}
              disabled={busy}
              aria-label={t("personalStickers.local")}
              title={t("personalStickers.local")}
              onClick={() => input.current?.click()}
            >
              <Plus size={20} />
            </button>
          )}
          {visible.slice(start, start + 20).map((row) => (
            <Cell
              key={row.hash}
              lib={lib}
              row={row}
              disabled={disabled || busy}
              editing={editing}
              selected={marked.has(row.hash)}
              move={move}
              remove={() => remove(new Set([row.hash]))}
              click={() => {
                if (editing) {
                  const next = new Set(marked);
                  if (next.has(row.hash)) next.delete(row.hash);
                  else next.add(row.hash);
                  mark(next);
                } else {
                  const m = identity(row);
                  onSend(m.id, m.fallback, row);
                }
              }}
            />
          ))}
        </div>
        {!visible.length && (
          <p className="px-2 py-3 text-center text-xs text-muted-foreground">
            {t(
              query
                ? "personalStickers.none"
                : recent
                  ? "personalStickers.emptyRecent"
                  : "personalStickers.empty",
            )}
          </p>
        )}
      </div>
      {last > 0 && (
        <div className="flex items-center justify-center gap-2 text-xs">
          <button
            type="button"
            className={tool}
            disabled={!start}
            onClick={() => go(start / 20 - 1)}
          >
            ‹
          </button>
          {start / 20 + 1} / {last + 1}
          <button
            type="button"
            className={tool}
            disabled={start / 20 >= last}
            onClick={() => go(start / 20 + 1)}
          >
            ›
          </button>
        </div>
      )}
    </>
  );
}
