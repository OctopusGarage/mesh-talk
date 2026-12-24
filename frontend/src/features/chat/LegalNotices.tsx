import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { openUrl } from "@tauri-apps/plugin-opener";
import { ChevronRight } from "lucide-react";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";

interface Notice {
  name: string;
  version: string;
  license: string;
  source?: string;
  texts: number[];
}

interface LicenseCatalog {
  project: string;
  packages: Notice[];
  texts: string[];
}

export function LegalNotices() {
  const { t } = useTranslation();
  const [catalog, setCatalog] = useState<LicenseCatalog>();
  const [failed, setFailed] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const [query, setQuery] = useState("");
  const [expanded, setExpanded] = useState<Notice>();
  useEffect(() => {
    const request = new AbortController();
    fetch("./licenses/desktop.json", { signal: request.signal })
      .then((response) => {
        if (!response.ok) throw Error(String(response.status));
        return response.json() as Promise<LicenseCatalog>;
      })
      .then((data) => {
        if (!request.signal.aborted) setCatalog(data);
      })
      .catch(() => {
        if (!request.signal.aborted) setFailed(true);
      });
    return () => request.abort();
  }, [attempt]);

  if (failed)
    return (
      <div role="alert" className="text-sm">
        {t("common.loadFailed")}
        <Button
          variant="link"
          onClick={() => {
            setFailed(false);
            setAttempt(attempt + 1);
          }}
        >
          {t("common.retry")}
        </Button>
      </div>
    );
  if (!catalog)
    return (
      <p role="status" className="text-sm text-muted-foreground">
        {t("common.loading")}
      </p>
    );
  const filter = query.trim().toLowerCase();
  const packages = catalog.packages.filter((entry) =>
    entry.name.toLowerCase().includes(filter),
  );
  return (
    <div className="min-w-0 space-y-4 text-sm">
      <details className="rounded-md border p-3">
        <DisclosureSummary className="cursor-pointer font-medium">
          {t("about.projectLicense")}
        </DisclosureSummary>
        <pre className="mt-3 max-h-[24vh] overflow-y-auto whitespace-pre-wrap break-words font-sans text-xs leading-relaxed">
          {catalog.project}
        </pre>
      </details>
      <h3 className="font-medium">{t("about.thirdParty")}</h3>
      <Input
        type="search"
        value={query}
        onChange={(event) => setQuery(event.target.value)}
        aria-label={t("about.filter")}
        placeholder={t("about.filter")}
      />
      {packages.length === 0 && (
        <p role="status" className="text-muted-foreground">
          {t("about.noMatches")}
        </p>
      )}
      <ul className="max-h-[min(50vh,28rem)] overflow-y-auto divide-y px-1">
        {packages.map((entry) => (
          <li key={entry.name + "@" + entry.version}>
            <button
              type="button"
              aria-expanded={expanded === entry}
              className="flex w-full items-baseline gap-2 rounded-sm py-2 text-left focus-visible:outline-2 focus-visible:outline-ring"
              onClick={() =>
                setExpanded(expanded === entry ? undefined : entry)
              }
            >
              <ChevronRight
                aria-hidden="true"
                className={`size-3 shrink-0 self-center ${expanded === entry ? "rotate-90" : ""}`}
              />
              <span className="min-w-0 flex-1 break-words">
                {entry.name}{" "}
                <small className="text-muted-foreground">{entry.version}</small>
              </span>
              <small className="min-w-0 max-w-[40%] [overflow-wrap:anywhere] text-right text-muted-foreground">
                {entry.license}
              </small>
            </button>
            {expanded === entry && (
              <div className="space-y-2 pb-3 pl-5">
                {entry.source && /^https?:\/\//.test(entry.source) && (
                  <NoticeSource url={entry.source} />
                )}
                {entry.texts.map((id) => (
                  <pre
                    key={id}
                    className="whitespace-pre-wrap break-words font-sans text-xs leading-relaxed"
                  >
                    {catalog.texts[id]}
                  </pre>
                ))}
              </div>
            )}
          </li>
        ))}
      </ul>
    </div>
  );
}

function NoticeSource({ url }: { url: string }) {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  return (
    <>
      <button
        type="button"
        className="break-all text-left text-xs underline"
        disabled={busy}
        onClick={async () => {
          setBusy(true);
          setFailed(false);
          try {
            await openUrl(url);
          } catch {
            setFailed(true);
          } finally {
            setBusy(false);
          }
        }}
      >
        {failed ? t("common.retry") : url}
      </button>
      {failed && (
        <p role="alert" className="text-xs text-destructive">
          {t("about.sourceFailed")}{" "}
          <span className="select-text break-all">{url}</span>
        </p>
      )}
    </>
  );
}
