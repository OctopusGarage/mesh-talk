import { AppSelect } from "@/components/ui/app-select";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { useEffect, useRef, useState } from "react";
import { openUrl, revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  ArrowDownToLine,
  CheckCircle2,
  ExternalLink,
  LoaderCircle,
  RefreshCw,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/error";
import type { UpdateChannel } from "@/lib/types";
import { useUpdates } from "@/store/updates";
import { UpdateNotes } from "./UpdateNotes";

function readableSize(bytes: number): string {
  return `${(bytes / 1_000_000).toFixed(2)} MB`;
}

export function UpdatePanel({ compact = false }: { compact?: boolean } = {}) {
  const appName = useAppDisplayName();
  const { t } = useTranslation();
  const {
    mode,
    modePending,
    setMode,
    phase,
    channel,
    currentVersion,
    setChannel,
    loadChannel,
    channelPending,
    release,
    download,
    progress,
    error,
    canceling,
    check,
    startDownload,
    install,
    cancel,
  } = useUpdates();

  useEffect(() => {
    void loadChannel();
  }, [loadChannel]);

  const primary = useRef<HTMLButtonElement>(null);
  const checkButton = useRef<HTMLButtonElement>(null);
  const currentNotice = useRef<HTMLParagraphElement>(null);
  const followAction = useRef<"check" | "primary" | null>(null);
  const rememberFocus = () => {
    followAction.current =
      document.activeElement === primary.current ? "primary" : null;
  };
  useEffect(() => {
    if (!followAction.current) return;
    if (document.activeElement === document.body) {
      const target =
        followAction.current === "check"
          ? (checkButton.current ?? primary.current ?? currentNotice.current)
          : primary.current;
      if (!target || target.matches(":disabled")) {
        if (
          phase === "installing" ||
          phase === "restarting" ||
          phase === "checking" ||
          canceling
        )
          return;
      } else target.focus({ preventScroll: true });
    }
    followAction.current = null;
  }, [phase, download, canceling]);
  const [openerError, setOpenerError] = useState("");
  const opener = useRef(0);
  const openTarget = async (action: () => Promise<void>) => {
    const request = ++opener.current;
    setOpenerError("");
    try {
      await action();
    } catch (cause) {
      if (request === opener.current) setOpenerError(errorMessage(cause));
    }
  };
  const reveal = async () => {
    if (!download) return;
    await openTarget(() => revealItemInDir(download.path));
  };

  const openRelease = async (url = release?.release_url) => {
    if (!url) return;
    await openTarget(() => openUrl(url));
  };

  const installing = phase === "installing" || phase === "restarting";
  const busy =
    channelPending ||
    phase === "checking" ||
    phase === "downloading" ||
    installing;
  const preparing = progress?.phase === "preparing";
  const progressLabel = t(
    preparing
      ? "about.updates.preparing"
      : progress?.phase === "fallback"
        ? "about.updates.fallback"
        : "about.updates.downloading",
  );
  const percent =
    !preparing && progress?.total
      ? Math.min(
          100,
          Math.max(0, Math.floor((progress.downloaded / progress.total) * 100)),
        )
      : null;
  const installKey = release?.package_name?.includes("_macos_")
    ? "mac"
    : release?.package_name?.includes("_windows_")
      ? "windows"
      : "linux";

  return (
    <section
      className="rounded-xl border border-border/70 bg-muted/35 p-3.5"
      aria-label={t("about.updates.title")}
      data-testid="update-panel"
    >
      {!compact && (
        <>
          <div className="flex flex-wrap items-center justify-between gap-2">
            <h3 className="text-sm font-semibold">
              {t("about.updates.title")}
            </h3>
            <Button
              size="sm"
              variant="outline"
              ref={checkButton}
              onClick={(e) => {
                followAction.current =
                  document.activeElement === e.currentTarget ? "check" : null;
                void check();
              }}
              disabled={busy || download?.installable}
              data-testid="check-for-updates"
            >
              {phase === "checking" ? (
                <LoaderCircle
                  className="h-4 w-4 animate-spin motion-reduce:animate-none"
                  aria-hidden="true"
                />
              ) : (
                <RefreshCw className="h-4 w-4" />
              )}
              {phase === "checking"
                ? t("about.updates.checking")
                : t("about.updates.check")}
            </Button>
          </div>

          {!release && (!mode || mode === "manual") && (
            <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
              {t("about.updates.manual")}
            </p>
          )}
          {mode && (
            <label className="mt-3 flex flex-wrap items-center gap-2 text-xs">
              {t("about.updates.background")}
              <AppSelect
                className="h-8 max-w-full rounded-md border border-input bg-background px-2"
                value={mode}
                disabled={modePending || busy}
                onChange={(e) => void setMode(e.target.value as typeof mode)}
              >
                {(["manual", "check", "download"] as const).map((v) => (
                  <option key={v} value={v}>
                    {t(`about.updates.mode_${v}`)}
                  </option>
                ))}
              </AppSelect>
            </label>
          )}
          <div className="mt-3 space-y-2">
            <div className="flex flex-wrap items-center gap-2">
              <label htmlFor="update-channel" className="text-xs font-medium">
                {t("about.updates.channel")}
              </label>
              <AppSelect
                id="update-channel"
                className="h-8 rounded-md border border-input bg-background px-2 text-sm disabled:cursor-not-allowed disabled:opacity-50"
                value={channel}
                disabled={busy}
                onChange={(event) =>
                  setChannel(event.target.value as UpdateChannel)
                }
                aria-describedby="update-channel-help"
              >
                <option value="stable">{t("about.updates.stable")}</option>
                <option value="nightly">{t("about.updates.nightly")}</option>
              </AppSelect>
              {currentVersion && (
                <p className="ml-auto min-w-0 break-words text-xs text-muted-foreground">
                  {t("about.updates.installed", { version: currentVersion })}
                </p>
              )}
            </div>
            <p
              id="update-channel-help"
              className={
                release && channel === "stable"
                  ? "sr-only"
                  : "text-xs leading-relaxed text-muted-foreground"
              }
            >
              {channel === "nightly"
                ? t("about.updates.nightlyWarning")
                : t("about.updates.stableHelp")}
            </p>
          </div>
        </>
      )}
      {compact && phase === "checking" && (
        <p role="status">{t("about.updates.checking")}</p>
      )}
      {release && (
        <div
          className={
            compact
              ? "space-y-2.5"
              : "mt-3 space-y-2.5 border-t border-border/70 pt-3"
          }
        >
          {!release.is_newer ? (
            <p
              ref={currentNotice}
              tabIndex={-1}
              role="status"
              className="flex items-center gap-2 text-sm"
            >
              <CheckCircle2 className="h-4 w-4 text-emerald-600" />
              {t("about.updates.current", { version: release.current_version })}
            </p>
          ) : (
            <>
              <div className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
                <p className="text-sm font-medium" role="status">
                  {t("about.updates.available", {
                    version: release.latest_version,
                  })}
                </p>
                {!installing && (
                  <Button
                    size="sm"
                    variant="link"
                    className="h-auto p-0 text-xs"
                    onClick={() => void openRelease()}
                  >
                    {t(
                      release.automatic_install
                        ? "about.updates.downloadManually"
                        : "about.updates.releaseNotes",
                    )}
                    <ExternalLink aria-hidden="true" className="h-3.5 w-3.5" />
                  </Button>
                )}
              </div>
              {release.notes && (
                <UpdateNotes
                  key={release.latest_version}
                  notes={release.notes}
                />
              )}
              {release.package_name ? (
                <>
                  <p className="break-words text-xs leading-relaxed text-muted-foreground">
                    {release.automatic_install
                      ? t(
                          installKey === "windows"
                            ? "about.updates.automaticWindowsHelp"
                            : "about.updates.automaticHelp",
                          { appName },
                        )
                      : release.package_name}
                    {release.automatic_install &&
                    phase === "ready" &&
                    release.estimated_patch_size ? (
                      <span className="block font-medium text-foreground">
                        {t("about.updates.patchEstimate", {
                          size: readableSize(release.estimated_patch_size),
                        })}
                      </span>
                    ) : null}
                    {!release.automatic_install && release.package_size
                      ? ` · ${readableSize(release.package_size)}`
                      : ""}
                  </p>
                  {phase === "downloading" && (
                    <div role="status" aria-live="polite">
                      {progress ? (
                        <>
                          <div className="mb-1 flex flex-wrap justify-between gap-x-2 text-xs tabular-nums text-muted-foreground">
                            <span>{progressLabel}</span>
                            <span>
                              {percent !== null
                                ? `${percent}% · ${readableSize(progress.downloaded)} / ${readableSize(progress.total)}`
                                : preparing
                                  ? ""
                                  : readableSize(progress.downloaded)}
                            </span>
                          </div>
                          <progress
                            className="h-2 w-full accent-primary"
                            aria-label={progressLabel}
                            max={progress.total || 1}
                            value={
                              !preparing && progress.total
                                ? Math.min(progress.downloaded, progress.total)
                                : undefined
                            }
                          />
                        </>
                      ) : (
                        <span>{progressLabel}</span>
                      )}
                      <Button
                        size="sm"
                        variant="ghost"
                        className="mt-2"
                        ref={primary}
                        onClick={() => {
                          rememberFocus();
                          void cancel();
                        }}
                        disabled={canceling}
                      >
                        {t(
                          canceling
                            ? "workspace.canceling"
                            : "about.updates.cancel",
                        )}
                      </Button>
                    </div>
                  )}
                  {installing ? (
                    <p
                      className="flex items-center gap-2 text-sm"
                      role="status"
                      aria-live="polite"
                      data-testid="update-install-status"
                    >
                      <LoaderCircle
                        className="h-4 w-4 shrink-0 animate-spin motion-reduce:animate-none"
                        aria-hidden="true"
                      />
                      {t(
                        phase === "restarting"
                          ? "about.updates.restarting"
                          : "about.updates.installing",
                        { appName },
                      )}
                    </p>
                  ) : download ? (
                    <div className="space-y-3" data-testid="update-downloaded">
                      <p className="flex items-center gap-2 text-sm font-medium">
                        <CheckCircle2 className="h-4 w-4 text-emerald-600" />
                        {t("about.updates.verified")}
                      </p>
                      <p className="text-xs leading-relaxed text-muted-foreground">
                        {download.installable
                          ? t("about.updates.readyToRestart")
                          : t(`about.updates.install.${installKey}`)}
                      </p>
                      <Button
                        size="sm"
                        ref={primary}
                        disabled={download.installable && channelPending}
                        onClick={() => {
                          if (download.installable) rememberFocus();
                          void (download.installable ? install() : reveal());
                        }}
                      >
                        {t(
                          download.installable
                            ? "about.updates.restartToUpdate"
                            : "about.updates.showDownload",
                        )}
                      </Button>
                    </div>
                  ) : phase !== "downloading" ? (
                    <Button
                      size="sm"
                      ref={primary}
                      onClick={() => {
                        rememberFocus();
                        void startDownload();
                      }}
                      disabled={busy}
                      data-testid="download-update"
                    >
                      <ArrowDownToLine className="h-4 w-4" aria-hidden="true" />
                      {t("about.updates.download")}
                    </Button>
                  ) : null}
                </>
              ) : (
                <p className="text-xs leading-relaxed text-muted-foreground">
                  {t("about.updates.noPackage")}
                </p>
              )}
            </>
          )}
        </div>
      )}
      {openerError && (
        <p role="alert" className="mt-3 break-words text-xs text-destructive">
          {openerError}
        </p>
      )}
      {error && (
        <p
          className="mt-3 text-xs leading-relaxed text-destructive"
          role="alert"
          data-testid="update-error"
        >
          {t("about.updates.failed", { error })}
          {compact && !download?.installable && (
            <Button
              size="sm"
              variant="link"
              disabled={busy}
              ref={checkButton}
              onClick={(event) => {
                followAction.current =
                  document.activeElement === event.currentTarget
                    ? "check"
                    : null;
                void check();
              }}
            >
              {t("about.updates.check")}
            </Button>
          )}
        </p>
      )}
      <div className="mt-3">
        <Button
          size="sm"
          variant="link"
          className="h-auto px-0 text-xs"
          onClick={() =>
            void openRelease(
              "https://github.com/OctopusGarage/mesh-talk/releases/latest",
            )
          }
        >
          {t("about.updates.stableDownload")}
          <ExternalLink className="h-3.5 w-3.5" />
        </Button>
      </div>
    </section>
  );
}
