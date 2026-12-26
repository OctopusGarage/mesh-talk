import { StickerTagEditor } from "./StickerTagEditor";
import { useStickerDrag } from "./useStickerDrag";
import { useLayoutEffect, useEffect, useRef, useState } from "react";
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
  returnFocus,
  lib,
  row,
  disabled,
  editing,
  selected,
  click,
  move,
  remove,
  tag,
  drop,
}: {
  returnFocus?: () => boolean;
  tag: () => void;
  drop: boolean;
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

  const [attempt, retry] = useState(0);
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
  }, [lib, row, attempt]);
  useLayoutEffect(() => {
    if (image && returnFocus?.()) target.current?.focus();
  }, [image, returnFocus]);
  const meta = identity(row);
  const title = row.tag ?? meta.label ?? meta.fallback;
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <button
          ref={target}
          type="button"
          className={tile + (drop ? " ring-2 ring-primary bg-accent" : "")}
          aria-pressed={editing ? selected : undefined}
          aria-keyshortcuts={row.rank != null ? "Shift+F10" : undefined}
          aria-description={
            row.rank != null
              ? t("personalStickers.tag") + " (Shift+F10)"
              : undefined
          }
          title={
            failure
              ? t("common.loadFailed")
              : row.rank != null
                ? title + " · " + t("personalStickers.tag") + " (Shift+F10)"
                : title
          }
          aria-label={
            editing
              ? title
              : failure
                ? title + " · " + t("common.retry")
                : t("composer.sendSticker", { emoji: title })
          }
          disabled={!editing && (disabled || (!image && !failure))}
          draggable={false}
          data-sticker-hash={row.rank != null ? row.hash : undefined}
          onClick={
            failure && !editing
              ? () => {
                  fail(false);
                  retry(attempt + 1);
                }
              : click
          }
        >
          {failure && !editing ? (
            <span role="alert" className="text-xs">
              {t("common.loadFailed")} {t("common.retry")}
            </span>
          ) : image ? (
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
            <ContextMenuItem onSelect={tag}>
              {t("personalStickers.tag")}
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
  onTagEditing,
  recent,
  disabled,
  onSend,
}: {
  onTagEditing?: (active: boolean) => void;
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
  const undo = rows.find((r) => r.undo)?.undo;
  const [draft, setDraft] = useState<{ row: Saved; lib: PersonalStickers }>();
  const tagRow =
    draft && draft.lib === lib && draft.lib.current() ? draft.row : undefined;
  const [busy, setBusy] = useState(false);
  const [page, go] = useState(0);
  const input = useRef<HTMLInputElement>(null);
  const archive = useRef<HTMLInputElement>(null);
  const visible = ordered(rows, recent).filter((r) => {
    if (!query.trim()) return true;
    const m = identity(r);
    return [r.tag, m.label, m.fallback, m.id, r.mime.split("/")[1]]
      .join(" ")
      .toLocaleLowerCase()
      .includes(query.trim().toLocaleLowerCase());
  });
  const last = Math.max(0, Math.ceil(visible.length / 20) - 1);
  const start = Math.min(page, last) * 20;
  const drag = useStickerDrag((id, target) => move(id, target), go);
  const searchBox = useRef<HTMLInputElement>(null);
  const returnHash = useRef<string | undefined>(undefined);
  const unavailable = useRef<HTMLParagraphElement>(null);
  const tagging = Boolean(tagRow);
  useLayoutEffect(() => {
    if (draft && !tagging) {
      // A retired account must never expose private edits in another library.
      setDraft(undefined);
      show(t("personalStickers.libraryChanged"));
      (searchBox.current ?? unavailable.current)?.focus();
    }
    onTagEditing?.(tagging);
    if (!tagging && returnHash.current) {
      const input = searchBox.current;
      (input ?? unavailable.current)?.focus();
      const target = input
        ?.closest("[data-personal-grid]")
        ?.querySelector(`[data-sticker-hash="${returnHash.current}"]`);
      if (target) target.scrollIntoView?.({ block: "nearest" });
      else returnHash.current = undefined;
    }
    return () => onTagEditing?.(false);
  }, [tagging, onTagEditing, draft, t]);
  if (tagRow && draft)
    return (
      <StickerTagEditor
        lib={draft.lib}
        row={tagRow}
        unavailable={
          draft.lib !== lib ||
          !rows.some((r) => r.hash === tagRow.hash && r.rank != null)
        }
        close={() => {
          returnHash.current = tagRow.hash;
          setDraft(undefined);
        }}
      />
    );
  if (!lib)
    return (
      <p ref={unavailable} tabIndex={-1} role="alert" className="p-3 text-sm">
        {t("personalStickers.libraryChanged")}
      </p>
    );
  const run = async (work: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    show("");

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
      if (await lib.remove(hashes, true)) {
        mark(new Set());
        edit(false);
      }
    });
  return (
    <div
      className="flex min-h-0 flex-1 flex-col"
      data-personal-grid=""
      {...(recent ? {} : drag.handlers)}
    >
      <div className="flex items-center gap-1 px-2 pt-1 text-xs">
        <input
          type="search"
          ref={searchBox}
          onCompositionStart={() => {
            returnHash.current = undefined;
          }}
          onKeyDown={() => {
            returnHash.current = undefined;
          }}
          onPointerDown={() => {
            returnHash.current = undefined;
          }}
          className="h-8 min-w-0 flex-1 rounded-md bg-muted px-2"
          aria-label={t("personalStickers.search")}
          placeholder={t("personalStickers.search")}
          value={query}
          onChange={(e) => {
            returnHash.current = undefined;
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
      {editing && (
        <p className="px-3 pt-1 text-xs text-muted-foreground">
          {t("personalStickers.usage", {
            total: ordered(rows).length,
            size: (
              rows.reduce(
                (n, r) =>
                  n +
                  (r.rank != null || r.recent != null || r.undo ? r.size : 0),
                0,
              ) / 1048576
            ).toFixed(1),
          })}
        </p>
      )}
      {editing && rows.some((r) => r.pending) && (
        <p className="px-3 pt-1 text-xs text-muted-foreground">
          {t("personalStickers.pending")}{" "}
          <button
            type="button"
            className="underline"
            onClick={() => lib.retry()}
          >
            {t("common.retry")}
          </button>
        </p>
      )}
      {(notice || undo) && (
        <div role="status" className="px-3 py-1 text-xs">
          {notice || t("personalStickers.removed")}{" "}
          {undo && (
            <button
              type="button"
              className="underline"
              onClick={() => void run(() => lib.undoRemove(undo.until))}
            >
              {t("personalStickers.undo")}
            </button>
          )}
        </div>
      )}
      <div
        className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-2"
        key={start}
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
              returnFocus={() => {
                if (returnHash.current !== row.hash) return false;
                returnHash.current = undefined;
                return document.activeElement === searchBox.current;
              }}
              tag={() => setDraft({ lib, row })}
              drop={drag.target === row.hash}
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
              query.trim()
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
            aria-label={t("personalStickers.prev")}
            data-sticker-page={start ? start / 20 - 1 : undefined}
            disabled={!start}
            onClick={() => go(start / 20 - 1)}
          >
            ‹
          </button>
          {start / 20 + 1} / {last + 1}
          <button
            type="button"
            className={tool}
            aria-label={t("personalStickers.next")}
            data-sticker-page={start / 20 < last ? start / 20 + 1 : undefined}
            disabled={start / 20 >= last}
            onClick={() => go(start / 20 + 1)}
          >
            ›
          </button>
        </div>
      )}
    </div>
  );
}
