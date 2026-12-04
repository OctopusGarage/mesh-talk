import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  digest,
  downloadMarketplacePack,
  fetchAppIconMarketplace,
  officialMarketplace,
  type CatalogEntry,
} from "@/lib/marketplace";
import type { IconTheme } from "@/lib/appIconTheme";
import { parsePack, type AppIconPack } from "@/lib/pack";

const png = (url?: string) => url?.slice("data:image/png;base64,".length);

type Listing = CatalogEntry<"app-icon">;

type Props = {
  busy: boolean;
  onApply: (theme: IconTheme) => void;
};

export function AppIconMarketplace({ busy, onApply }: Props) {
  const { t } = useTranslation();
  const [entries, setEntries] = useState<Listing[]>();
  const [selected, setSelected] = useState<Listing>();
  const [pack, setPack] = useState<AppIconPack>();
  const [attempt, setAttempt] = useState(0);
  const [failed, setFailed] = useState(false);

  useEffect(() => {
    const controller = new AbortController();
    const { signal } = controller;
    if (!selected) {
      void fetchAppIconMarketplace(signal).then(
        (list) => {
          if (!signal.aborted) setEntries(list);
        },
        () => {
          if (!signal.aborted) setFailed(true);
        },
      );
    } else {
      void (async () => {
        const bytes = await downloadMarketplacePack(
          officialMarketplace,
          selected.file,
          signal,
        );
        if (signal.aborted) return;
        if (
          bytes.length !== selected.bytes ||
          (await digest(bytes)) !== selected.sha256
        )
          throw new Error("App icon pack checksum mismatch");
        if (signal.aborted) return;
        const candidate = parsePack(bytes, true);
        if (
          candidate.kind !== "app-icon" ||
          candidate.id !== selected.id ||
          candidate.name !== selected.name ||
          candidate.version !== selected.version
        )
          throw new Error("App icon pack does not match its listing");
        const artwork = new Set(
          candidate.icons.flatMap(({ url, desktop, tray, brand, window }) =>
            [url, desktop, tray, brand, window].filter(
              (image): image is string => Boolean(image),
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
          if (signal.aborted) return;
        }
        setPack(candidate);
      })().catch(() => {
        if (!signal.aborted) setFailed(true);
      });
    }
    return () => controller.abort();
  }, [selected, attempt]);

  const button =
    "rounded-md border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-50";
  return (
    <div className="space-y-2 text-xs">
      {failed ? (
        <div className="flex items-center gap-2">
          <p role="alert">{t("settings.appIconMarketplaceFailed")}</p>
          <button
            className={button}
            type="button"
            onClick={() => {
              setFailed(false);
              setAttempt(attempt + 1);
            }}
          >
            {t("settings.appIconMarketplaceRetry")}
          </button>
        </div>
      ) : !entries || (selected && !pack) ? (
        <p role="status">{t("settings.appIconMarketplaceLoading")}</p>
      ) : null}
      {selected && (
        <button
          className={button}
          type="button"
          onClick={() => {
            setPack(undefined);
            setFailed(false);
            setSelected(undefined);
          }}
        >
          {t("settings.appIconMarketplaceBack")}
        </button>
      )}
      {!selected && entries?.length === 0 && (
        <p>{t("settings.appIconMarketplaceEmpty")}</p>
      )}
      {!selected &&
        entries?.map((entry) => (
          <button
            className={button}
            key={entry.id}
            type="button"
            onClick={() => setSelected(entry)}
          >
            {entry.name}
          </button>
        ))}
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
                className={`${button} flex flex-col items-center gap-1`}
                type="button"
                key={id}
                disabled={busy}
                aria-label={t("settings.appIconMarketplaceApply", {
                  name: label,
                })}
                onClick={() =>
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
                {label}
              </button>
            ),
          )}
        </div>
      )}
    </div>
  );
}
