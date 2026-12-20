import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { useAuth } from "@/store/auth";
import { useChat, captureChatOwnership } from "@/store/chat";
import { refreshFileAvailability } from "@/store/fileAvailability";
import { directFileCommand, useDirectDevices } from "./useDirectDevices";

export function PersonalDownload({ file }: { file: string }) {
  const { t } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const account = useChat((s) => s.myAccountId);
  const [open, setOpen] = useState(false);
  const { devices: routes, scope } = useDirectDevices(
    open ? owner : undefined,
    open ? account : undefined,
  );
  const [sources, update] = useState<{
    scope: typeof scope;
    file: string;
    routes: typeof routes;
    names: string[];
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
  const canDownloadDirect = !!devices?.length && sources?.routes === routes;
  const [busy, setBusy] = useState(false);
  const [failed, fail] = useState(false);
  const [mode, choose] = useState<"encrypted" | "plaintext" | "standard">(
    "encrypted",
  );
  const [queued, queue] = useState(false);
  useEffect(() => {
    if (!owner || !open) return;
    let active = true;
    void directFileCommand<boolean>(owner, {
      kind: "queue",
      file,
      wanted: null,
    })
      .then((value) => {
        if (active) queue(value === true);
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      active = false;
    };
  }, [owner, file, open]);
  async function download(schedule = false) {
    const lease = captureChatOwnership();
    if (!owner || !lease.current()) return;
    setBusy(true);
    fail(false);
    try {
      if (schedule) {
        const next = await directFileCommand<boolean>(owner, {
          kind: "queue",
          file,
          wanted: !queued,
        });
        if (lease.current()) queue(next);
        return;
      }
      await directFileCommand(owner, {
        kind: "download",
        file,
        protection: mode === "standard" ? null : mode,
      });
      if (lease.current()) await refreshFileAvailability([file]);
    } catch {
      if (lease.current()) fail(true);
    } finally {
      if (lease.current()) setBusy(false);
    }
  }
  return (
    <details
      onToggle={(e) => {
        const expanded = e.currentTarget.open;
        setOpen(expanded);
        if (!expanded) {
          choose("encrypted");
          fail(false);
          update(undefined);
        }
      }}
      className="my-1 text-xs"
    >
      <DisclosureSummary className="cursor-pointer py-1 font-medium">
        {busy
          ? t("common.loading")
          : queued
            ? t("direct.queue")
            : t("direct.download")}
      </DisclosureSummary>
      {open && (
        <div className="space-y-2 py-1">
          <p>
            {devices?.length ? (
              <>
                {t("direct.sources", { count: devices.length })} ·{" "}
                <bdi className="break-all">{devices.join(", ")}</bdi>
              </>
            ) : devices ? (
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
              disabled={busy}
              onChange={() => void download(true)}
            />
            {t("direct.queue")}
          </label>
          {failed && <p role="alert">{t("direct.unavailable")}</p>}
        </div>
      )}
    </details>
  );
}
