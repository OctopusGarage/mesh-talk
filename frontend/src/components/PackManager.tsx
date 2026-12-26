import { matchesListing, verifiedArchive } from "@/lib/marketplaceInstall";
import { useMarketplaceBrowser } from "./usePackMarketplaces";
import { useLayoutEffect, useEffect, useRef, useState } from "react";
import { Download, FolderOpen, Trash2 } from "lucide-react";
import { isTauri } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import { useTranslation } from "react-i18next";
import { PackIdConflictError, usePacks } from "@/store/packs";
import { useTheme } from "@/lib/theme";
import { MAX_PACK_ZIP_BYTES } from "@/lib/pack";
import {
  MARKET_BASE,
  officialMarketplace,
  type CatalogEntry,
  type MarketplaceSource,
} from "@/lib/marketplace";
import {
  MarketplaceSourceControls,
  MarketplaceSourceStatus,
} from "./MarketplaceSourceControls";
import { captureRuntimeOwner } from "@/store/ownership";
import { readWithDeadline } from "@/lib/readDeadline";

function marketKey(item: CatalogEntry, source: MarketplaceSource) {
  return `${source.url}/${item.file}`;
}

export function PackManager({
  kind,
  category,
  focusPack,
}: {
  focusPack?: string;
  kind: "avatar" | "theme" | "sticker";
  category?: "personal" | "group";
}) {
  const { t } = useTranslation();
  const fileRef = useRef<HTMLInputElement>(null);
  const packs = usePacks((s) => s.packs).filter(
    (pack) =>
      (!focusPack || pack.id === focusPack) &&
      pack.kind === kind &&
      (pack.kind !== "avatar" || pack.category === category),
  );
  const install = usePacks((s) => s.install);
  const remove = usePacks((s) => s.remove);
  const installedOrigin = usePacks((s) => s.marketplaceOrigin);
  const browser = useMarketplaceBrowser();
  const { registry, refreshing, catalog, scope } = browser;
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
  const [installing, setInstalling] = useState("");
  const [completed, setCompleted] = useState("");
  const [busy, setBusy] = useState<string | null>(null);
  const [removing, setRemoving] = useState<(typeof packs)[number]>();
  const [error, setError] = useState<string | { key: string; message: string }>(
    "",
  );
  const errorMessage = (cause: unknown) =>
    cause instanceof PackIdConflictError
      ? t("packs.idConflict")
      : cause instanceof Error
        ? cause.message
        : String(cause);

  const installBytes = async (
    bytes: Uint8Array,
    current: () => boolean,
    listing?: CatalogEntry,
    marketplace?: Parameters<typeof install>[2],
  ) => {
    if (!current()) return;
    const requirePack: NonNullable<Parameters<typeof install>[1]> = (pack) => {
      if (listing && !matchesListing(pack, listing)) {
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
    setCompleted("");
    setInstalling(file.name);
    setBusy("local");
    try {
      if (file.size > MAX_PACK_ZIP_BYTES)
        throw new Error("Pack ZIP is too large");
      await installBytes(new Uint8Array(await file.arrayBuffer()), current);
      if (current()) setCompleted(file.name);
    } catch (cause) {
      if (current()) setError(errorMessage(cause));
    } finally {
      setInstalling("");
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
    const activeRuntime = () => runtime.current() && !controller.signal.aborted;
    const key = marketKey(item, source);
    // Load durable metadata before authorizing replacement, including a pack
    // installed while this manager was closed.
    const store = usePacks.getState();
    request.current = controller;
    setCompleted("");
    setInstalling(item.name);
    setBusy(key);
    setError("");
    try {
      await readWithDeadline(() => store.load(), 15_000);
      // Account retirement or dialog teardown is an intentional cancellation.
      // A source disappearing while the operation is in flight is actionable,
      // though. Previously both cases returned silently, leaving the user with
      // a click that appeared to do nothing.
      if (!activeRuntime()) return;
      if (!registry.current(source))
        throw new Error(t("packs.marketUnavailable"));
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
      const bytes = await verifiedArchive(
        source,
        item,
        controller.signal,
        current,
        t("packs.checksumFailed"),
      );
      if (!bytes) {
        if (activeRuntime() && !registry.current(source))
          throw new Error(t("packs.marketUnavailable"));
        return;
      }
      if (current()) setInstalling(item.name);
      await installBytes(bytes, current, item, {
        expected: token,
        origin: { url: source.url, sha256: item.sha256 },
        current,
        allowSourceChange: changesSource,
      });
      if (current()) setCompleted(item.name);
    } catch (cause) {
      if (activeRuntime()) {
        setError({ key, message: errorMessage(cause) });
      }
    } finally {
      setInstalling("");
      setBusy(null);
    }
  };

  const removeTrigger = useRef<HTMLButtonElement | null>(null);
  const importTrigger = useRef<HTMLButtonElement | null>(null);
  useLayoutEffect(() => {
    if (removing || busy !== null || !removeTrigger.current) return;
    const trigger = removeTrigger.current;
    removeTrigger.current = null;
    if (document.activeElement === document.body)
      (trigger.isConnected ? trigger : importTrigger.current)?.focus();
  }, [removing, busy]);
  const uninstall = async (id: string) => {
    setCompleted("");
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

  const available = browser.visible.flatMap((source) =>
    catalog(source)
      .entries.filter(
        (item) =>
          (!focusPack || item.id === focusPack) &&
          item.kind === kind &&
          (kind !== "avatar" || item.category === category),
      )
      .map((item) => ({ item, source, key: marketKey(item, source) })),
  );
  const marketError = typeof error === "string" ? undefined : error;
  const generalError =
    typeof error === "string"
      ? error
      : available.some(({ key }) => key === error.key)
        ? ""
        : error.message;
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
            tabIndex={-1}
            disabled={busy !== null}
            accept=".zip,application/zip"
            className="sr-only"
            aria-label={t("packs.importZip")}
            onChange={(event) => void localInstall(event.target.files?.[0])}
          />
          <button
            type="button"
            disabled={busy !== null}
            ref={importTrigger}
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
          {kind === "theme" && (
            <p className="text-xs text-muted-foreground">
              {t("packs.applyThemeHint")}
            </p>
          )}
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
                onClick={(event) => {
                  removeTrigger.current = event.currentTarget;
                  setRemoving(pack);
                }}
                aria-label={`${t("packs.remove")} ${pack.name}`}
                className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-destructive disabled:opacity-50"
              >
                <Trash2 className="h-3.5 w-3.5" />
              </button>
              {removing === pack && (
                <div
                  role="group"
                  aria-label={pack.name}
                  className="flex flex-wrap gap-2"
                >
                  <button
                    type="button"
                    autoFocus
                    onClick={() => setRemoving(undefined)}
                  >
                    {t("common.cancel")}
                  </button>
                  <button
                    type="button"
                    disabled={busy !== null}
                    onClick={() => {
                      setRemoving(undefined);
                      void uninstall(pack.id);
                    }}
                    className="text-destructive"
                  >
                    {t("packs.confirmRemoveSource")} · {pack.name}
                  </button>
                </div>
              )}
            </div>
          ))}
        </div>
      )}
      {focusPack && (
        <p role="status" className="break-all text-xs text-muted-foreground">
          {focusPack}
          {!refreshing &&
            !available.length &&
            !packs.length &&
            " · " + t("composer.noMatchingStickerPacks")}
        </p>
      )}
      <MarketplaceSourceControls browser={browser} disabled={busy !== null} />
      {kind === "theme" &&
        !refreshing &&
        !available.length &&
        browser.visible.length > 0 &&
        browser.visible.every(
          (source) => catalog(source).checkedAt && !catalog(source).failed,
        ) && (
          <p role="status" className="text-xs text-muted-foreground">
            {t("packs.emptyThemes")}
          </p>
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
          {available.map(({ item, source, key }) => {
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
                  {marketError?.key === key && (
                    <span
                      role="alert"
                      className="block break-words text-destructive"
                    >
                      {marketError.message}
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
                  {busy === key
                    ? t("packs.installing")
                    : confirming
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
      <MarketplaceSourceStatus browser={browser} />
      {(installing || completed) && (
        <p role="status" className="break-all text-sm">
          {t(installing ? "packs.installing" : "packs.installed")} ·{" "}
          {installing || completed}
        </p>
      )}
      {generalError && (
        <p role="alert" className="text-xs text-destructive">
          {generalError}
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
        {t("packs.openMarketWebsite")}
      </a>
    </div>
  );
}
