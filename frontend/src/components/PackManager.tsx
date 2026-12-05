import { useEffect, useRef, useState } from "react";
import { Download, FolderOpen, Trash2 } from "lucide-react";
import { isTauri } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { PackIdConflictError, usePacks } from "@/store/packs";
import { useTheme } from "@/lib/theme";
import { MAX_PACK_ZIP_BYTES } from "@/lib/pack";
import {
  MARKET_BASE,
  MAX_CUSTOM_MARKETS,
  digest,
  downloadMarketplacePack,
  fetchMarketplace,
  marketplaceUrl,
  officialMarketplace,
  type CatalogEntry,
  type MarketplaceSource,
} from "@/lib/marketplace";
import { usePackMarketplaces } from "./usePackMarketplaces";
import { captureRuntimeOwner } from "@/store/ownership";

export function PackManager({
  kind,
  category,
}: {
  kind: "avatar" | "theme" | "sticker";
  category?: "personal" | "group";
}) {
  const { t } = useTranslation();
  const fileRef = useRef<HTMLInputElement>(null);
  const packs = usePacks((s) => s.packs).filter(
    (pack) =>
      pack.kind === kind &&
      (pack.kind !== "avatar" || pack.category === category),
  );
  const install = usePacks((s) => s.install);
  const remove = usePacks((s) => s.remove);
  const installedOrigin = usePacks((s) => s.marketplaceOrigin);
  const scope = usePacks((s) => s.scope);
  const { registry, refresh, refreshing, catalog } = usePackMarketplaces(
    scope?.owner,
    scope?.account,
    scope?.session,
  );
  const [manage, setManage] = useState(false);
  const [filter, setFilter] = useState("");
  const [link, setLink] = useState("");
  const [editing, setEditing] = useState<MarketplaceSource>();
  const [preview, setPreview] = useState<{
    source: MarketplaceSource;
    entries: CatalogEntry[];
    current: () => boolean;
    replacing?: MarketplaceSource;
  }>();
  const [replacement, setReplacement] = useState<{
    key: string;
    expected: string;
    from?: string;
  }>();
  const request = useRef<AbortController | undefined>(undefined);
  useEffect(
    () => () => request.current?.abort(),
    [scope?.owner, scope?.account, scope?.session],
  );
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState("");
  const errorMessage = (cause: unknown) =>
    cause instanceof PackIdConflictError
      ? t("packs.idConflict")
      : cause instanceof Error
        ? cause.message
        : String(cause);

  const previewMarketplace = async () => {
    const { current } = captureRuntimeOwner();
    const controller = new AbortController();
    request.current = controller;
    setBusy("preview");
    setPreview(undefined);
    setError("");
    try {
      if (!scope) return;
      const url = marketplaceUrl(link);
      const existing = registry.find(url);
      if (existing) {
        setFilter(existing.id);
        setLink("");
        setError(t("packs.marketAlreadyAdded"));
        return;
      }
      const source = { id: editing?.id ?? crypto.randomUUID(), url };
      const entries = await fetchMarketplace(source, controller.signal);
      if (current() && !controller.signal.aborted)
        setPreview({ source, entries, current, replacing: editing });
    } catch (cause) {
      if (current() && !controller.signal.aborted)
        setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const installBytes = async (
    bytes: Uint8Array,
    current: () => boolean,
    listing?: CatalogEntry,
    marketplace?: Parameters<typeof install>[2],
  ) => {
    if (!current()) return;
    const requirePack: NonNullable<Parameters<typeof install>[1]> = (pack) => {
      if (
        listing &&
        (pack.id !== listing.id ||
          pack.name !== listing.name ||
          (listing.version !== undefined && pack.version !== listing.version) ||
          pack.kind !== listing.kind ||
          (pack.kind === "avatar" && pack.category !== listing.category))
      ) {
        throw new Error(t("packs.listingMismatch"));
      }
      if (
        pack.kind !== kind ||
        (pack.kind === "avatar" && pack.category !== category)
      ) {
        throw new Error(t("packs.wrongType"));
      }
    };
    if (marketplace) await install(bytes, requirePack, marketplace);
    else await install(bytes, requirePack);
    if (!current()) return;
    useTheme.getState().refresh();
    setError("");
  };

  const localInstall = async (file?: File) => {
    if (!file) return;
    const { current } = captureRuntimeOwner();
    setBusy("local");
    try {
      if (file.size > MAX_PACK_ZIP_BYTES)
        throw new Error("Pack ZIP is too large");
      await installBytes(new Uint8Array(await file.arrayBuffer()), current);
    } catch (cause) {
      if (current()) setError(errorMessage(cause));
    } finally {
      setBusy(null);
      if (fileRef.current) fileRef.current.value = "";
    }
  };

  const marketInstall = async (
    item: CatalogEntry,
    source: MarketplaceSource,
  ) => {
    const runtime = captureRuntimeOwner();
    const controller = new AbortController();
    const current = () =>
      runtime.current() &&
      !controller.signal.aborted &&
      registry.current(source);
    const key = `${source.id}/${item.file}`;
    // Load durable metadata before authorizing replacement, including a pack
    // installed while this manager was closed.
    const store = usePacks.getState();
    request.current = controller;
    setBusy(key);
    setError("");
    try {
      await store.load();
      if (!current()) return;
      const latest = usePacks.getState();
      const token = latest.contentToken(item.id);
      const installed = latest.packs.some((pack) => pack.id === item.id);
      const from = latest.marketplaceOrigin(item.id);
      if (
        from?.url === source.url &&
        latest.packs.some(
          (pack) => pack.id === item.id && pack.version === item.version,
        ) &&
        from.sha256 !== item.sha256
      )
        throw new Error(t("packs.marketChangedRelease"));
      const changesSource = installed && from?.url !== source.url;
      if (
        changesSource &&
        (replacement?.key !== key || replacement.expected !== token)
      ) {
        setReplacement({ key, expected: token, from: from?.url });
        return;
      }
      setReplacement(undefined);
      const bytes = await downloadMarketplacePack(
        source,
        item.file,
        controller.signal,
      );
      if (!current()) return;
      if (
        bytes.byteLength !== item.bytes ||
        (await digest(bytes)) !== item.sha256
      )
        throw new Error(t("packs.checksumFailed"));
      await installBytes(bytes, current, item, {
        expected: token,
        origin: { url: source.url, sha256: item.sha256 },
        current,
        allowSourceChange: changesSource,
      });
    } catch (cause) {
      if (current()) setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const uninstall = async (id: string) => {
    setBusy(id);
    try {
      await remove(id);
      useTheme.getState().refresh();
      setError("");
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };

  const available = registry.sources
    .filter(
      (source) =>
        !filter ||
        !registry.sources.some(({ id }) => id === filter) ||
        source.id === filter,
    )
    .flatMap((source) =>
      catalog(source)
        .entries.filter(
          (item) =>
            item.kind === kind &&
            (kind !== "avatar" || item.category === category),
        )
        .map((item) => ({ item, source })),
    );
  const sourceName = (source: MarketplaceSource) =>
    source.id === officialMarketplace.id
      ? t("packs.marketOfficial")
      : source.url.replace(/^https:\/\//, "");
  return (
    <div className="space-y-3" data-testid={`pack-manager-${kind}`}>
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-xs font-medium text-muted-foreground">
          {t("packs.libraries")}
        </p>
        <>
          <input
            ref={fileRef}
            type="file"
            accept=".zip,application/zip"
            className="sr-only"
            aria-label={t("packs.importZip")}
            onChange={(event) => void localInstall(event.target.files?.[0])}
          />
          <button
            type="button"
            disabled={busy !== null}
            onClick={() => fileRef.current?.click()}
            className="inline-flex items-center gap-1.5 rounded-md border border-border px-2.5 py-1.5 text-xs font-medium hover:bg-accent disabled:opacity-50"
          >
            <FolderOpen className="h-3.5 w-3.5" />
            {t("packs.importZip")}
          </button>
        </>
      </div>
      {packs.length > 0 && (
        <div className="space-y-1" aria-label={t("packs.installed")}>
          {packs.map((pack) => (
            <div
              key={pack.id}
              className="flex items-center justify-between gap-2 rounded-md border border-border bg-muted/30 px-3 py-2 text-xs"
            >
              <span className="min-w-0 truncate">
                {pack.name}{" "}
                <span className="text-muted-foreground">v{pack.version}</span>
              </span>
              <button
                type="button"
                disabled={busy !== null}
                onClick={() => void uninstall(pack.id)}
                aria-label={`${t("packs.remove")} ${pack.name}`}
                className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-destructive disabled:opacity-50"
              >
                <Trash2 className="h-3.5 w-3.5" />
              </button>
            </div>
          ))}
        </div>
      )}
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <label>
          {t("packs.marketSource")}{" "}
          <select
            value={
              registry.sources.some(({ id }) => id === filter) ? filter : ""
            }
            onChange={(event) => setFilter(event.target.value)}
            className="rounded border border-border bg-background px-2 py-1"
          >
            <option value="">{t("packs.marketAllSources")}</option>
            {registry.sources.map((source) => (
              <option key={source.id} value={source.id}>
                {source.id === officialMarketplace.id
                  ? sourceName(source)
                  : source.url}
              </option>
            ))}
          </select>
        </label>
        {scope && (
          <button
            type="button"
            className="text-primary underline"
            aria-expanded={manage}
            onClick={() => setManage(!manage)}
          >
            {t("packs.marketManage")}
          </button>
        )}
      </div>
      {manage && scope && (
        <div className="space-y-2 rounded-md border border-border p-2 text-xs">
          <ul className="space-y-1">
            {registry.sources.map((source) => (
              <li key={source.id} className="flex flex-wrap items-center gap-2">
                <span className="min-w-0 break-all">
                  {source.id === officialMarketplace.id
                    ? sourceName(source)
                    : source.url}
                </span>
                <button
                  type="button"
                  className="text-primary underline"
                  disabled={refreshing}
                  onClick={() => refresh(source)}
                >
                  {t("packs.marketRefresh")}
                </button>
                {source.id !== officialMarketplace.id && (
                  <button
                    type="button"
                    disabled={busy !== null}
                    className="text-primary underline"
                    onClick={() => {
                      setEditing(source);
                      setLink(source.url);
                      setPreview(undefined);
                    }}
                  >
                    {t("packs.marketChangeLink")}
                  </button>
                )}
                {source.id !== officialMarketplace.id && (
                  <button
                    type="button"
                    className="text-destructive underline"
                    onClick={async () => {
                      try {
                        await registry.remove(source);
                        setReplacement(undefined);
                      } catch (cause) {
                        setError(errorMessage(cause));
                      }
                    }}
                  >
                    {t("packs.marketRemoveSource")}
                  </button>
                )}
              </li>
            ))}
          </ul>
          {(editing || registry.sources.length <= MAX_CUSTOM_MARKETS) && (
            <form
              className="flex flex-wrap gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                void previewMarketplace();
              }}
            >
              <input
                aria-label={t("packs.marketUrl")}
                type="url"
                required
                maxLength={2048}
                placeholder="https://example.com/catalog.json"
                value={link}
                onChange={(event) => {
                  setLink(event.target.value);
                  setPreview(undefined);
                }}
                disabled={busy !== null}
                className="min-w-0 flex-1 rounded border border-border bg-background px-2 py-1"
              />
              {editing && (
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => {
                    setEditing(undefined);
                    setLink("");
                    setPreview(undefined);
                  }}
                >
                  {t("packs.marketCancel")}
                </button>
              )}
              <button type="submit" disabled={busy !== null}>
                {t("packs.marketPreview")}
              </button>
            </form>
          )}
          {preview && preview.current() && (
            <div className="space-y-1">
              {preview.replacing && (
                <p className="break-all">
                  {t("packs.marketPreviousLink", {
                    url: preview.replacing.url,
                  })}
                </p>
              )}
              <p className="break-all">{preview.source.url}</p>
              <p>
                {t("packs.marketPreviewCount", {
                  count: preview.entries.length,
                })}
              </p>
              <button
                type="button"
                className="text-primary underline"
                onClick={async () => {
                  try {
                    if (!preview.current()) return;
                    await registry.save(preview.source, preview.replacing);
                    if (!preview.current()) return;
                    registry.cache(preview.source, preview.entries);
                    setFilter(preview.source.id);
                    setPreview(undefined);
                    setLink("");
                    setEditing(undefined);
                  } catch (cause) {
                    setError(errorMessage(cause));
                  }
                }}
              >
                {t(
                  preview.replacing
                    ? "packs.marketSaveLink"
                    : "packs.marketAdd",
                )}
              </button>
            </div>
          )}
        </div>
      )}
      {available.length > 0 && (
        <div
          className="space-y-1"
          aria-label={t("packs.marketplace")}
          aria-busy={refreshing}
        >
          <p className="text-xs font-medium text-muted-foreground">
            {t("packs.marketplace")}
          </p>
          {available.map(({ item, source }) => {
            const key = `${source.id}/${item.file}`;
            const confirming = replacement?.key === key;
            const installed = packs.find((pack) => pack.id === item.id);
            const changesSource =
              installed && installedOrigin(item.id)?.url !== source.url;
            return (
              <div
                key={key}
                className="grid grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 gap-y-2 border-b border-border/70 py-3 text-xs last:border-b-0"
              >
                <span className="min-w-0">
                  <strong className="block break-words text-[13px] font-semibold">
                    {item.name}{" "}
                    {item.version && (
                      <span className="ml-1 text-xs font-normal text-muted-foreground">
                        v{item.version}
                      </span>
                    )}
                  </strong>
                  <span className="line-clamp-2 text-muted-foreground">
                    {item.description}
                  </span>
                  <span
                    title={source.url}
                    className="mt-1 block truncate text-[11px] text-muted-foreground"
                  >
                    {sourceName(source)}
                  </span>
                  {item.rightsStatus === "pending" && (
                    <span className="block text-muted-foreground">
                      {t("packs.rightsPending")}
                    </span>
                  )}
                </span>
                <button
                  type="button"
                  disabled={busy !== null}
                  onClick={() => void marketInstall(item, source)}
                  className="inline-flex max-w-36 items-center justify-center gap-1.5 rounded-md border px-2.5 py-1.5 font-medium text-foreground hover:bg-accent disabled:opacity-50"
                >
                  <Download className="h-3.5 w-3.5" />
                  {confirming
                    ? t("packs.marketConfirmReplacement")
                    : changesSource
                      ? t("packs.marketReplaceFromSource")
                      : installed
                        ? item.version && installed.version === item.version
                          ? t("packs.reinstall")
                          : t("packs.replace")
                        : t("packs.install")}
                </button>
                {confirming && (
                  <div className="col-span-full min-w-0">
                    <p className="break-all">
                      {t("packs.marketReplacingFrom", {
                        origin:
                          replacement.from ?? t("packs.marketUnknownSource"),
                        target: source.url,
                      })}
                    </p>
                    <button
                      type="button"
                      className="text-primary underline"
                      onClick={() => setReplacement(undefined)}
                    >
                      {t("packs.marketCancel")}
                    </button>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
      {registry.sources
        .filter((source) => catalog(source).failed)
        .map((source) => (
          <div
            key={source.id}
            className="flex items-center gap-2 text-xs text-muted-foreground"
            role="status"
          >
            <span>
              {sourceName(source)} · {t("packs.marketUnavailable")}
              {catalog(source).checkedAt && (
                <span className="block">
                  {t("packs.marketLastChecked", {
                    time: new Date(catalog(source).checkedAt!).toLocaleString(),
                  })}
                </span>
              )}
            </span>
            <button
              type="button"
              disabled={refreshing}
              onClick={() => refresh(source)}
              className="shrink-0 text-primary underline"
            >
              {t("packs.retry")}
            </button>
          </div>
        ))}
      {(error || registry.error) && (
        <p role="alert" className="text-xs text-destructive">
          {error || registry.error}
        </p>
      )}
      <a
        href={MARKET_BASE}
        target="_blank"
        rel="noreferrer"
        onClick={(event) => {
          if (isTauri()) {
            event.preventDefault();
            void openUrl(event.currentTarget.href).catch((cause) =>
              setError(cause instanceof Error ? cause.message : String(cause)),
            );
          }
        }}
        className="inline-block text-xs text-primary underline"
      >
        {t("packs.browseMarket")}
      </a>
    </div>
  );
}
