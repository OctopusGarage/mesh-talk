import { useMarketplaceBrowser } from "@/components/usePackMarketplaces";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronRight, ArrowLeft } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  digest,
  downloadMarketplacePack,
  officialMarketplace,
  type CatalogEntry,
  type MarketplaceSource,
} from "@/lib/marketplace";
import type { IconTheme } from "@/lib/appIconTheme";
import { parsePack, type AppIconPack } from "@/lib/pack";

import {
  MarketplaceSourceControls,
  MarketplaceSourceStatus,
} from "@/components/MarketplaceSourceControls";
import { usePacks } from "@/store/packs";
import { captureRuntimeOwner } from "@/store/ownership";

const png = (url?: string) => url?.slice("data:image/png;base64,".length);

type Listing = {
  item: CatalogEntry;
  source: MarketplaceSource;
  current: () => boolean;
};

type Props = {
  busy: boolean;
  onApply: (theme: IconTheme) => void;
};

export function AppIconMarketplace({ busy, onApply }: Props) {
  const { t } = useTranslation();
  const browser = useMarketplaceBrowser("app-icon");
  const { registry } = browser;
  const entries = browser.visible.flatMap((source) =>
    browser
      .catalog(source)
      .entries.filter((item) => item.kind === "app-icon")
      .map((item) => ({ item, source })),
  );
  const [selection, setSelected] = useState<Listing>();
  const selected =
    selection?.current() &&
    registry.current(selection.source) &&
    browser.visible.some((source) => source.id === selection.source.id)
      ? selection
      : undefined;
  const [loaded, setLoaded] = useState<{
    selection: Listing;
    pack: AppIconPack;
  }>();
  const pack =
    loaded && loaded.selection === selected ? loaded.pack : undefined;
  const [attempt, setAttempt] = useState(0);
  const [failedSelection, setFailedSelection] = useState<Listing>();
  const failed = selected && failedSelection === selected;

  const panel = useRef<HTMLDivElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const previousSelection = useRef<Listing | undefined>(undefined);

  useLayoutEffect(() => {
    const previous = previousSelection.current;
    previousSelection.current = selected;
    if (selected) {
      back.current?.focus();
    } else if (previous && panel.current) {
      const listing = Array.from(
        panel.current.querySelectorAll<HTMLButtonElement>(
          "button[data-listing]",
        ),
      ).find(
        (button) =>
          button.dataset.listing ===
          previous.source.id + "/" + previous.item.file,
      );
      (
        listing ?? panel.current.querySelector<HTMLSelectElement>("select")
      )?.focus();
    }
  }, [selected]);

  useEffect(() => {
    if (!selected) return;
    const controller = new AbortController();
    const { signal } = controller;
    const current = () =>
      !signal.aborted &&
      selected.current() &&
      registry.current(selected.source);
    void (async () => {
      const { item, source } = selected;
      const bytes = await downloadMarketplacePack(source, item.file, signal);
      if (!current()) return;
      if (bytes.length !== item.bytes || (await digest(bytes)) !== item.sha256)
        throw new Error("App icon pack checksum mismatch");
      if (!current()) return;
      const candidate = parsePack(bytes, true);
      if (
        candidate.kind !== "app-icon" ||
        candidate.id !== item.id ||
        candidate.name !== item.name ||
        candidate.version !== item.version
      )
        throw new Error("App icon pack does not match its listing");
      const artwork = new Set(
        candidate.icons.flatMap(({ url, desktop, tray, brand, window }) =>
          [url, desktop, tray, brand, window].filter((image): image is string =>
            Boolean(image),
          ),
        ),
      );
      for (const url of artwork) {
        const image = new Image();
        image.src = url;
        try {
          await image.decode();
        } finally {
          image.removeAttribute("src");
        }
        if (!current()) return;
      }
      setLoaded({ selection: selected, pack: candidate });
    })().catch(() => {
      if (current()) setFailedSelection(selected);
    });
    return () => controller.abort();
  }, [selected, attempt, registry]);

  const button =
    "rounded-md border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-50";
  return (
    <div
      ref={panel}
      className="space-y-2 border-t bg-muted/25 px-4 py-3 text-xs"
    >
      <div hidden={!!selected}>
        <MarketplaceSourceControls
          browser={browser}
          disabled={busy || !!selected}
        />
      </div>
      {!selected && <MarketplaceSourceStatus browser={browser} />}
      {failed ? (
        <div className="flex items-center gap-2">
          <p role="alert">{t("settings.appIconMarketplaceFailed")}</p>
          <button
            className={button}
            type="button"
            onClick={() => {
              back.current?.focus({ preventScroll: true });
              setFailedSelection(undefined);
              setAttempt(attempt + 1);
            }}
          >
            {t("settings.appIconMarketplaceRetry")}
          </button>
        </div>
      ) : (browser.refreshing && !entries.length) || (selected && !pack) ? (
        <p role="status">{t("settings.appIconMarketplaceLoading")}</p>
      ) : null}
      {selected && (
        <button
          ref={back}
          className={button}
          type="button"
          onClick={() => {
            setLoaded(undefined);
            setFailedSelection(undefined);
            setSelected(undefined);
          }}
        >
          <ArrowLeft aria-hidden="true" className="mr-1 inline size-3.5" />
          {t("settings.appIconMarketplaceBack")}
        </button>
      )}
      {!selected &&
        !browser.refreshing &&
        entries.length === 0 &&
        !browser.visible.some((source) => browser.catalog(source).failed) && (
          <p>{t("settings.appIconMarketplaceEmpty")}</p>
        )}
      {!selected && !!entries?.length && (
        <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,12rem),1fr))] gap-2">
          {entries.map(({ item: entry, source }) => (
            <button
              className="flex min-h-11 min-w-0 items-center justify-between gap-3 rounded-lg border bg-card px-3 py-2 text-left text-[13px] font-medium hover:border-muted-foreground/50 hover:bg-accent"
              key={source.id + "/" + entry.file}
              data-listing={source.id + "/" + entry.file}
              type="button"
              onClick={() => {
                const runtime = captureRuntimeOwner();
                const scope = browser.scope;
                const current = () =>
                  usePacks.getState().scope === scope &&
                  (!scope || runtime.current());
                setSelected({ item: entry, source, current });
              }}
            >
              <span className="min-w-0 break-words">
                {entry.name}
                {browser.registry.sources.length > 1 && (
                  <small
                    className="block truncate text-muted-foreground"
                    title={source.url}
                  >
                    {source.id === officialMarketplace.id
                      ? t("packs.marketOfficial")
                      : source.url}
                  </small>
                )}
              </span>
              <ChevronRight
                aria-hidden="true"
                className="size-4 shrink-0 text-muted-foreground"
              />
            </button>
          ))}
        </div>
      )}
      {pack && (
        <div className="grid grid-cols-[repeat(auto-fill,minmax(6rem,1fr))] gap-2">
          {pack.icons.map(
            ({
              id,
              label,
              url,
              desktop,
              tray,
              brand,
              brandText,
              imageWait,
              window,
            }) => (
              <button
                className={`${button} flex min-w-0 flex-col items-center justify-start gap-2 bg-card py-3 text-center`}
                type="button"
                key={id}
                disabled={busy}
                aria-label={t("settings.appIconMarketplaceApply", {
                  name: label,
                })}
                onClick={() =>
                  selected?.current() &&
                  registry.current(selected.source) &&
                  onApply({
                    desktop: png(desktop),
                    imageWait,
                    tray: png(tray),
                    brand: png(brand),
                    ...(brandText === undefined ? {} : { brandText }),
                    window: png(window),
                  })
                }
              >
                <img
                  src={url}
                  width={48}
                  height={48}
                  className="size-12 object-contain"
                  alt=""
                />
                <span className="max-w-full break-words leading-4">
                  {t("settings.appIconMarketplaceApply", { name: label })}
                </span>
              </button>
            ),
          )}
        </div>
      )}
    </div>
  );
}
