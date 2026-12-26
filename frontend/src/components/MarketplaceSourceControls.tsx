import { AppSelect } from "@/components/ui/app-select";
import {
  useContext,
  useLayoutEffect,
  useEffect,
  useRef,
  useState,
} from "react";
import { useTranslation } from "react-i18next";
import { captureRuntimeOwner } from "@/store/ownership";
import { errorMessage } from "@/lib/error";
import {
  MAX_CUSTOM_MARKETS,
  fetchMarketplace,
  marketplaceUrl,
  officialMarketplace,
  type MarketplaceSource,
} from "@/lib/marketplace";
import {
  MarketplaceDrafts,
  type MarketplaceBrowser,
  type SourceDraft,
} from "./usePackMarketplaces";

type SourceProps = { browser: MarketplaceBrowser; disabled?: boolean };
export function MarketplaceSourceControls(props: SourceProps) {
  const { scope, section } = props.browser;
  const draftKey = JSON.stringify([
    scope?.owner,
    scope?.account,
    scope?.session,
    section,
  ]);
  return <ScopedSources key={draftKey} draftKey={draftKey} {...props} />;
}
function ScopedSources({
  browser,
  disabled = false,
  draftKey,
}: SourceProps & { draftKey: string }) {
  const { registry, refresh, refreshing, scope, filter, setFilter } = browser;
  const { t } = useTranslation();
  const [busy, setBusy] = useState<string | null>(null);
  const manageTrigger = useRef<HTMLButtonElement>(null);
  const restoreRemove = useRef<string | null>(null);
  const [removing, setRemoving] = useState<MarketplaceSource>();
  const drafts = useContext(MarketplaceDrafts);
  const saved = drafts?.get(draftKey);
  const [manage, setManage] = useState(!!saved);
  const [link, setLink] = useState(saved?.link ?? "");
  const [editing, setEditing] = useState<MarketplaceSource | undefined>(
    saved?.editing,
  );
  const [preview, setPreview] = useState<SourceDraft["preview"]>(() =>
    saved?.preview?.current() ? saved.preview : undefined,
  );
  useLayoutEffect(() => {
    if (!drafts) return;
    if (link || editing) drafts.set(draftKey, { link, editing, preview });
    else drafts.delete(draftKey);
  }, [drafts, draftKey, link, editing, preview]);
  useLayoutEffect(() => {
    if (removing || !restoreRemove.current || busy) return;
    const id = restoreRemove.current;
    restoreRemove.current = null;
    if (document.activeElement === document.body)
      (document.getElementById(id) ?? manageTrigger.current)?.focus();
  }, [removing, busy]);
  const request = useRef<AbortController | undefined>(undefined);
  useEffect(
    () => () => request.current?.abort(),
    [scope?.owner, scope?.account, scope?.session],
  );

  const [error, setError] = useState("");
  const working = disabled || busy !== null;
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
        setError(t("packs.marketAlreadyAdded"));
        return;
      }
      const source = { id: editing?.id ?? crypto.randomUUID(), url };
      const entries = await fetchMarketplace(
        source,
        controller.signal,
        browser.section,
      );
      if (current() && !controller.signal.aborted)
        setPreview({ source, entries, current, replacing: editing });
    } catch (cause) {
      if (current() && !controller.signal.aborted)
        setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const sourceName = (source: MarketplaceSource) =>
    source.id === officialMarketplace.id
      ? t("packs.marketOfficial")
      : source.url.replace(/^https:\/\//, "");
  return (
    <>
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <label>
          {t("packs.marketSource")}{" "}
          <AppSelect
            value={filter}
            disabled={!registry.loaded && !!filter}
            onChange={(event) => setFilter(event.target.value)}
            className="rounded border border-border bg-background px-2 py-1"
          >
            <option value="">{t("packs.marketAllSources")}</option>
            {!registry.loaded &&
              filter &&
              !registry.sources.some((source) => source.id === filter) && (
                <option value={filter}>{t("common.loading")}</option>
              )}
            {registry.sources.map((source) => (
              <option key={source.id} value={source.id}>
                {source.id === officialMarketplace.id
                  ? sourceName(source)
                  : source.url}
              </option>
            ))}
          </AppSelect>
        </label>
        {scope && (
          <button
            type="button"
            className="text-primary underline"
            aria-expanded={manage}
            ref={manageTrigger}
            onClick={() => {
              setRemoving(undefined);
              setManage(!manage);
            }}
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
                    disabled={working || !!editing || !!link}
                    className="text-primary underline"
                    onClick={() => {
                      setRemoving(undefined);
                      setEditing(source);
                      setLink(source.url);
                      setPreview(undefined);
                    }}
                  >
                    {t("packs.marketChangeLink")}
                  </button>
                )}
                {source.id !== officialMarketplace.id &&
                  (removing?.id === source.id && removing.url === source.url ? (
                    <>
                      <button
                        autoFocus
                        type="button"
                        disabled={working}
                        onClick={() => setRemoving(undefined)}
                      >
                        {t("common.cancel")}
                      </button>
                      <button
                        type="button"
                        disabled={working}
                        className="text-destructive underline"
                        onClick={async () => {
                          const { current } = captureRuntimeOwner();
                          setBusy("remove");
                          setError("");
                          try {
                            await registry.remove(source);
                            if (!current()) return;
                            if (filter === source.id) setFilter("");
                            if (editing?.id === source.id) {
                              setEditing(undefined);
                              setLink("");
                              setPreview(undefined);
                            }
                            setRemoving(undefined);
                          } catch (cause) {
                            if (current()) setError(errorMessage(cause));
                          } finally {
                            setBusy(null);
                          }
                        }}
                      >
                        {t("packs.confirmRemoveSource")}
                      </button>
                    </>
                  ) : (
                    <button
                      type="button"
                      className="text-destructive underline"
                      disabled={
                        working ||
                        (editing?.id === source.id && link !== source.url)
                      }
                      id={"market-remove-" + source.id}
                      onClick={(event) => {
                        restoreRemove.current = event.currentTarget.id;
                        setRemoving(source);
                      }}
                    >
                      {t("packs.marketRemoveSource")}
                    </button>
                  ))}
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
                  setError("");
                  setLink(event.target.value);
                  setPreview(undefined);
                }}
                disabled={working}
                className="min-w-0 flex-1 rounded border border-border bg-background px-2 py-1"
              />
              {(editing || !!link) && (
                <button
                  type="button"
                  disabled={working}
                  onClick={() => {
                    setError("");
                    setEditing(undefined);
                    setLink("");
                    setPreview(undefined);
                  }}
                >
                  {t("packs.marketCancel")}
                </button>
              )}
              <button type="submit" disabled={working}>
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
                {t(
                  browser.section === "app-icon"
                    ? "packs.marketPreviewIconCount"
                    : "packs.marketPreviewCount",
                  {
                    count: preview.entries.length,
                  },
                )}
              </p>
              <button
                type="button"
                className="text-primary underline"
                disabled={working}
                onClick={async () => {
                  if (working || !preview.current()) return;
                  setBusy("save");
                  setError("");
                  try {
                    await registry.save(preview.source, preview.replacing);
                    if (!preview.current()) return;
                    registry.cache(
                      preview.source,
                      preview.entries,
                      Date.now(),
                      browser.section,
                    );
                    setFilter(preview.source.id);
                    setPreview(undefined);
                    setLink("");
                    setEditing(undefined);
                  } catch (cause) {
                    if (preview.current()) setError(errorMessage(cause));
                  } finally {
                    setBusy(null);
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
      {(error || registry.error) && (
        <p role="alert" className="text-xs text-destructive">
          {error || registry.error}
        </p>
      )}
    </>
  );
}

export function MarketplaceSourceStatus({
  browser,
}: {
  browser: MarketplaceBrowser;
}) {
  const { refresh, refreshing, catalog, visible } = browser;
  const { t } = useTranslation();
  const sourceName = (source: MarketplaceSource) =>
    source.id === officialMarketplace.id
      ? t("packs.marketOfficial")
      : source.url.replace(/^https:\/\//, "");
  return (
    <>
      {visible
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
    </>
  );
}
