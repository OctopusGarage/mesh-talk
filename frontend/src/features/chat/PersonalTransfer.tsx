import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useAuth } from "@/store/auth";
import { useChat, captureChatOwnership } from "@/store/chat";
import { refreshFileAvailability } from "@/store/fileAvailability";
import { directFileCommand, useDirectDevices } from "./useDirectDevices";

export function PersonalDownload({ file }: { file: string }) {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const account = useChat((s) => s.myAccountId);
  return (
    <ScopedDownload
      key={JSON.stringify([owner, generation, account])}
      file={file}
    />
  );
}
function ScopedDownload({ file }: { file: string }) {
  const { t } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const account = useChat((s) => s.myAccountId);
  const [open, setOpen] = useState(false);
  const {
    devices: routes,
    scope,
    failed: routeFailure,
    refresh: refreshRoutes,
  } = useDirectDevices(open ? owner : undefined, open ? account : undefined);
  const [sources, update] = useState<{
    scope: typeof scope;
    file: string;
    routes: typeof routes;
    names: string[];
    incomplete: boolean;
  }>();
  useEffect(() => {
    if (!owner || !account || !routes || !open) return;
    let active = true;
    void Promise.all(
      routes.slice(0, 8).map((d) =>
        directFileCommand<string>(owner, {
          kind: "label",
          device: d.id,
          account,
          file,
        }).catch(() => null),
      ),
    ).then((names) => {
      if (active)
        update({
          scope,
          file,
          routes,
          incomplete: names.includes(null),
          names: names.filter(
            (name): name is string => typeof name === "string" && !!name,
          ),
        });
    });
    return () => {
      active = false;
    };
  }, [owner, account, routes, open, file, scope]);
  const devices =
    sources?.scope === scope && sources.file === file
      ? sources.names
      : undefined;
  const probeFailed =
    routeFailure || (sources?.routes === routes && sources?.incomplete);
  const canDownloadDirect = !!devices?.length && sources?.routes === routes;
  const [busy, setBusy] = useState(false);
  const [failed, fail] = useState(false);
  const [mode, choose] = useState<"encrypted" | "plaintext" | "standard">(
    "encrypted",
  );
  const [refresh, retry] = useState(0);
  const queueWrite = useRef(false);
  const [activeFile, setActiveFile] = useState(file);
  const operation = useRef(0);
  const [queueReadFailed, setQueueReadFailed] = useState(false);
  const [queueReady, setQueueReady] = useState(false);
  const [queued, queue] = useState(false);
  if (activeFile !== file) {
    setActiveFile(file);
    queue(false);
    fail(false);
    choose("encrypted");
    setQueueReady(false);
    setQueueReadFailed(false);
    setBusy(false);
  }
  useEffect(() => {
    operation.current++;
    queueWrite.current = false;
  }, [file]);
  useEffect(() => {
    if (queueWrite.current) return;
    if (!owner || !open) return;
    setQueueReady(false);
    setQueueReadFailed(false);
    queue(false);
    let active = true;
    void directFileCommand<boolean>(owner, {
      kind: "queue",
      file,
      wanted: null,
    })
      .then((value) => {
        if (active) {
          queue(value === true);
          setQueueReady(true);
        }
      })
      .catch(() => {
        if (active) setQueueReadFailed(true);
      });
    return () => {
      active = false;
    };
  }, [owner, file, open, refresh]);
  async function download(schedule = false) {
    const lease = captureChatOwnership();
    if (
      !owner ||
      !lease.current() ||
      busy ||
      queueWrite.current ||
      (schedule && !queueReady)
    )
      return;
    const ticket = ++operation.current;
    const current = () => ticket === operation.current && lease.current();
    queueWrite.current = schedule;
    setBusy(true);
    fail(false);
    try {
      if (schedule) {
        const next = await directFileCommand<boolean>(owner, {
          kind: "queue",
          file,
          wanted: !queued,
        });
        if (current()) queue(next);
        return;
      }
      await directFileCommand(owner, {
        kind: "download",
        file,
        protection: mode === "standard" ? null : mode,
      });
      if (lease.current()) await refreshFileAvailability([file]);
    } catch {
      if (current()) {
        if (!schedule) fail(true);
        if (schedule) {
          queue(false);
          setQueueReady(false);
          setQueueReadFailed(true);
        }
      }
    } finally {
      if (current()) {
        queueWrite.current = false;
        setBusy(false);
      }
    }
  }
  return (
    <details
      onToggle={(e) => {
        const expanded = e.currentTarget.open;
        setOpen(expanded);
        if (!expanded) {
          choose("encrypted");
          update(undefined);
        }
      }}
      className="my-1 text-xs"
    >
      <DisclosureSummary className="cursor-pointer py-1 font-medium">
        {busy
          ? t("common.loading")
          : [
              queued && queueReady && t("direct.queued"),
              (failed || queueReadFailed) && t("direct.unavailable"),
            ]
              .filter(Boolean)
              .join(" · ") || t("direct.download")}
      </DisclosureSummary>
      {open && (
        <div className="space-y-2 py-1">
          <p>
            {devices?.length ? (
              <>
                {sources?.routes === routes
                  ? t("direct.sources", { count: devices.length })
                  : t("common.loading")}{" "}
                · <bdi className="break-all">{devices.join(", ")}</bdi>
              </>
            ) : probeFailed ? null : devices && sources?.routes === routes ? (
              t("direct.noSource")
            ) : (
              t("common.loading")
            )}
          </p>
          <AppSelect
            aria-label={t("composer.transferMode")}
            disabled={busy}
            className="w-full rounded-md border bg-popover p-2 text-foreground"
            value={mode}
            onChange={(e) => {
              choose(e.target.value as typeof mode);
              fail(false);
            }}
          >
            <option value="encrypted" disabled={!canDownloadDirect}>
              {t("direct.title")} · {t("files.encryptedMode")}
            </option>
            <option value="plaintext" disabled={!canDownloadDirect}>
              {t("direct.title")} · {t("files.plaintextMode")} ·{" "}
              {t("composer.plainSpeed")}
            </option>
            <option value="standard">{t("direct.standard")}</option>
          </AppSelect>
          {mode === "plaintext" && (
            <p role="alert">{t("direct.plainWarning")}</p>
          )}
          <Button
            size="sm"
            disabled={busy || (!canDownloadDirect && mode !== "standard")}
            onClick={() => void download()}
          >
            {busy ? t("common.loading") : t("direct.download")}
          </Button>
          <label className="flex items-start gap-2">
            <input
              type="checkbox"
              checked={queued}
              disabled={busy || !queueReady}
              onChange={() => void download(true)}
            />
            {t("direct.queue")}
          </label>
          {probeFailed && (
            <p role="alert">
              {t("direct.probeFailed")}{" "}
              <Button
                size="sm"
                variant="ghost"
                disabled={busy}
                onClick={refreshRoutes}
              >
                {t("common.retry")}
              </Button>
            </p>
          )}
          {(failed || queueReadFailed) && (
            <p role="alert">
              {t("direct.unavailable")}{" "}
              {queueReadFailed && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => {
                    retry((n) => n + 1);
                  }}
                >
                  {t("common.retry")}
                </Button>
              )}
            </p>
          )}
        </div>
      )}
    </details>
  );
}
