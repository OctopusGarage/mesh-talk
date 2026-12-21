import { Heart, History } from "lucide-react";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { usePersonal, type Saved } from "@/lib/personalStickers";
import { PersonalStickerGrid } from "./PersonalStickerGrid";
import { AddSticker } from "./PersonalStickerActions";
import { ArrowLeft, Check, ChevronDown, Settings2 } from "lucide-react";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { PackManager } from "@/components/PackManager";
import { officialMarketplace } from "@/lib/marketplace";
import { installedStickers } from "@/lib/stickerPacks";
import { usePackRequest } from "@/lib/usePack";
import { usePacks } from "@/store/packs";
import { StickerThumb } from "./StickerThumb";

type View = "grid" | "packs" | "manage";

const action =
  "inline-flex min-h-9 items-center gap-2 rounded-md px-2 text-sm hover:bg-accent focus-visible:outline-2 focus-visible:outline-ring";
const scrollArea = "min-h-0 flex-1 overflow-y-auto overscroll-none p-2";

export function StickerPicker({
  selected,
  onSelect,
  disabled,
  onSend,
}: {
  selected: string | null;
  onSelect: (id: string) => void;
  disabled: boolean;
  onSend: (
    id: string,
    fallback: string,
    saved?: Saved,
    shareUrl?: string,
  ) => void;
}) {
  const { t } = useTranslation();
  const { lib, selected: last } = usePersonal();
  const category = selected ?? last;
  const personal = category === ":mine" || category === ":recent";
  const installed = usePacks((s) => s.packs);
  const packs = useMemo(
    () => installed.filter((item) => item.kind === "sticker"),
    [installed],
  );
  const current =
    packs.find((pack) => pack.id === category) ??
    packs.find((pack) => pack.id === "google-noto") ??
    packs[0];
  const [shared, setShared] = useState<string>();
  const url = current && usePacks.getState().marketplaceOrigin(current.id)?.url;
  const shareKey = JSON.stringify([current?.id, url]);
  const name = (pack: (typeof packs)[number]) =>
    pack.id === "cats" && pack.name === "Cat Stickers"
      ? t("composer.stickerPackCats")
      : pack.name;
  const source = selected?.startsWith(":source:")
    ? selected.slice(8)
    : undefined;
  const [panelView, setView] = useState<View>("grid");
  const view = source ? "manage" : panelView;
  const [query, setQuery] = useState("");
  const panel = useRef<HTMLDivElement>(null);
  const showSearch = packs.length >= 6 || query.length > 0;
  const previousView = useRef(view);
  useLayoutEffect(() => {
    if (previousView.current === view) return;
    const from = previousView.current;
    previousView.current = view;
    let selector = "[data-primary-focus]";
    if (view === "packs") {
      if (from === "manage" || !packs.length)
        selector = "[data-testid=sticker-pack-manage]";
      else selector = showSearch ? "input[type=search]" : "[aria-pressed=true]";
    }
    panel.current?.querySelector<HTMLElement>(selector)?.focus();
  }, [view, showSearch, packs.length]);
  const request = usePackRequest(current?.id, view === "grid" && !personal);
  const stickers = useMemo(
    () => installedStickers(request.pack ? [request.pack] : []),
    [request.pack],
  );
  const back = () => {
    if (source)
      onSelect(packs.some((p) => p.id === source) ? source : (last ?? ":mine"));
    setView(source ? "grid" : view === "manage" ? "packs" : "grid");
  };
  const choose = (id: string) => {
    onSelect(id);
    void lib?.select(id).catch(() => {});
    setView("grid");
    setQuery("");
  };
  const search = query.trim().toLocaleLowerCase();
  const visible =
    view === "packs"
      ? packs.filter((pack) => name(pack).toLocaleLowerCase().includes(search))
      : [];
  return (
    <div
      ref={panel}
      id="composer-sticker-panel"
      role="tabpanel"
      aria-labelledby="composer-sticker-tab"
      data-testid="sticker-panel"
      className="flex h-72 min-h-0 flex-col"
      onKeyDown={(event) => {
        if (event.nativeEvent.isComposing) return;
        if (view !== "grid" && event.key === "Escape") {
          event.preventDefault();
          event.stopPropagation();
          back();
        }
        if (
          view === "packs" &&
          (event.key === "ArrowDown" || event.key === "ArrowUp")
        ) {
          const rows = Array.from(
            event.currentTarget.querySelectorAll<HTMLButtonElement>(
              "[aria-pressed]",
            ),
          );
          if (!rows.length) return;
          event.preventDefault();
          const index = rows.indexOf(
            document.activeElement as HTMLButtonElement,
          );
          const next =
            event.key === "ArrowDown"
              ? Math.min(index + 1, rows.length - 1)
              : index < 0
                ? rows.length - 1
                : Math.max(index - 1, 0);
          rows[next].focus();
        }
      }}
    >
      <div className="shrink-0 border-b px-2 py-1">
        {view === "grid" ? (
          <div className="flex items-center gap-1">
            {([":recent", ":mine"] as const).map((id) => {
              const Icon = id === ":mine" ? Heart : History;
              const label = t(
                id === ":mine"
                  ? "personalStickers.mine"
                  : "personalStickers.recent",
              );
              return (
                <button
                  key={id}
                  type="button"
                  className={action + " shrink-0 aria-pressed:bg-accent"}
                  title={label}
                  aria-label={label}
                  aria-pressed={category === id}
                  onClick={() => choose(id)}
                >
                  <Icon
                    className="size-4"
                    fill={
                      id === ":mine" && category === id
                        ? "currentColor"
                        : "none"
                    }
                  />
                </button>
              );
            })}
            {current ? (
              <button
                type="button"
                data-testid="sticker-pack-switcher"
                data-primary-focus
                className={
                  action + " min-w-0 flex-1 justify-between font-medium"
                }
                aria-label={t("composer.chooseStickerPack", {
                  name: name(current),
                })}
                onClick={() => {
                  setQuery("");
                  setView("packs");
                }}
              >
                <span className="truncate">
                  {personal
                    ? t(
                        category === ":mine"
                          ? "personalStickers.mine"
                          : "personalStickers.recent",
                      )
                    : name(current)}
                </span>
                <ChevronDown aria-hidden="true" className="size-4 shrink-0" />
              </button>
            ) : (
              <button
                type="button"
                data-testid="sticker-pack-manage"
                data-primary-focus
                className={action}
                onClick={() => setView("manage")}
              >
                <Settings2 aria-hidden="true" className="size-4" />
                {t("composer.manageStickers")}
              </button>
            )}
          </div>
        ) : (
          <>
            <div className="flex items-center justify-between gap-2">
              <button
                type="button"
                data-testid="sticker-pack-back"
                data-primary-focus
                aria-label={t("common.back")}
                className={action}
                onClick={back}
              >
                <ArrowLeft className="size-4" aria-hidden="true" />
                <span>
                  {t(
                    view === "manage"
                      ? "composer.manageStickers"
                      : "composer.stickerPacks",
                  )}
                </span>
              </button>
              {view === "packs" && (
                <button
                  type="button"
                  data-testid="sticker-pack-manage"
                  className={action}
                  aria-label={t("composer.manageStickers")}
                  title={t("composer.manageStickers")}
                  onClick={() => setView("manage")}
                >
                  <Settings2 aria-hidden="true" className="size-4 shrink-0" />
                  {t("common.manage")}
                </button>
              )}
            </div>
            {view === "packs" && showSearch && (
              <input
                type="search"
                data-testid="sticker-pack-search"
                className="mb-1 h-9 w-full rounded-md border bg-background px-2 text-sm"
                aria-label={t("composer.searchStickerPacks")}
                placeholder={t("composer.searchStickerPacks")}
                value={query}
                onChange={(event) => setQuery(event.target.value)}
              />
            )}
          </>
        )}
      </div>
      {view === "manage" ? (
        <div className={scrollArea}>
          <PackManager kind="sticker" focusPack={source} />
        </div>
      ) : view === "packs" ? (
        <div className={scrollArea} aria-label={t("composer.stickerPacks")}>
          {visible.map((pack) => (
            <button
              key={pack.id}
              type="button"
              data-testid={`sticker-pack-${pack.id}`}
              aria-pressed={pack.id === current?.id}
              className={
                action +
                " w-full justify-between text-left aria-pressed:bg-accent"
              }
              onClick={() => choose(pack.id)}
            >
              <span className="min-w-0 [overflow-wrap:anywhere]">
                {name(pack)}
              </span>
              {pack.id === current?.id && (
                <Check className="size-4 shrink-0" aria-hidden="true" />
              )}
            </button>
          ))}
          {!visible.length && (
            <p role="status" className="p-2 text-sm text-muted-foreground">
              {t(
                packs.length
                  ? "composer.noMatchingStickerPacks"
                  : "composer.noStickerPacks",
              )}
            </p>
          )}
        </div>
      ) : personal ? (
        <PersonalStickerGrid
          key={category}
          recent={category === ":recent"}
          disabled={disabled}
          onSend={onSend}
        />
      ) : (
        <div
          key={current?.id}
          className={scrollArea}
          data-testid="sticker-grid-scroll"
        >
          {url && url !== officialMarketplace.url && (
            <label className="flex items-center gap-2 p-1 text-xs text-muted-foreground">
              <input
                type="checkbox"
                checked={shared === shareKey}
                onChange={(e) =>
                  setShared(e.target.checked ? shareKey : undefined)
                }
              />
              <span className="break-all">
                {t("personalStickers.shareSource", { url })}
              </span>
            </label>
          )}
          {request.error && (
            <p role="alert" className="p-2 text-sm">
              {t("common.loadFailed")}{" "}
              <button
                type="button"
                className="underline"
                onClick={request.retry}
              >
                {t("common.retry")}
              </button>
            </p>
          )}
          {request.loading && (
            <p role="status" className="p-2 text-sm">
              {t("common.loading")}
            </p>
          )}
          {!current && (
            <p className="p-2 text-sm text-muted-foreground">
              {t("composer.noStickerPacks")}
            </p>
          )}
          <div className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,3.5rem),1fr))] gap-1">
            {stickers.map((s) => (
              <ContextMenu key={s.id}>
                <ContextMenuTrigger asChild>
                  <button
                    type="button"
                    data-testid={`sticker-option-${s.id}`}
                    disabled={disabled}
                    onClick={() =>
                      shared === shareKey && url
                        ? onSend(s.id, s.emoji, undefined, url)
                        : onSend(s.id, s.emoji)
                    }
                    title={s.label ?? s.emoji}
                    aria-label={t("composer.sendSticker", {
                      emoji: s.label ?? s.emoji,
                    })}
                    className="grid min-w-0 place-items-center rounded-lg p-1 hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                  >
                    <StickerThumb
                      src={s.url}
                      alt={s.label ?? s.emoji}
                      fallback={s.emoji}
                    />
                  </button>
                </ContextMenuTrigger>
                <ContextMenuContent data-composer-popover="">
                  <AddSticker asset={s} />
                </ContextMenuContent>
              </ContextMenu>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
