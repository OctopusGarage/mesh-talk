import { visibleRelayNotice } from "./attachmentCustody";
import { useMemo } from "react";
import { useTranslation } from "react-i18next";
import { HardDrive, Image, ImageOff } from "lucide-react";
import { useAppBrand } from "@/lib/appIconTheme";
import { humanSize } from "@/lib/format";
import type { AttachmentPayloadMode, FileStatus } from "@/lib/types";

export function AttachmentTransferModeLabel({
  mode,
}: {
  mode?: AttachmentPayloadMode;
}) {
  const { t } = useTranslation();
  if (!mode) return null;
  return (
    <div
      className="mt-1 text-[11px] opacity-80"
      data-testid="file-transfer-mode"
    >
      {t(mode === "plainTcp" ? "files.plaintextMode" : "files.encryptedMode")}
    </div>
  );
}

export function PostOfficeCustodyDeadline({ status }: { status?: FileStatus }) {
  const { t, i18n } = useTranslation();
  const deadline = status?.short_custody_deadline_ms;
  const date = useMemo(
    () =>
      deadline === undefined
        ? undefined
        : new Date(deadline).toLocaleString(i18n.resolvedLanguage, {
            dateStyle: "medium",
            timeStyle: "short",
          }),
    [deadline, i18n.resolvedLanguage],
  );
  const notice = visibleRelayNotice(status);
  if (!date && !notice) return null;
  return (
    <>
      {date && (
        <p
          className="mt-1 text-[11px] opacity-80"
          data-testid="file-custody-deadline"
        >
          {status?.short_custody_elapsed
            ? t("files.shortCustodyElapsed")
            : t("files.shortCustodyUntil", { date })}
        </p>
      )}
      {notice && (
        <p
          className="mt-1 text-[11px] opacity-80"
          data-testid="file-relay-notice"
        >
          {t(`files.relayNotice.${notice}`)}
        </p>
      )}
    </>
  );
}

/** Decorative only. The caller owns the transfer phase and its announcement. */
export function ImageWaitSurface() {
  const artwork = useAppBrand((state) => state.imageWait);
  return (
    <span
      data-themed={artwork ? "" : undefined}
      className="image-wait-surface"
      aria-hidden="true"
    >
      {artwork ? (
        <svg
          width="24"
          height="24"
          viewBox="0 0 24 24"
          fill="none"
          stroke={artwork.color}
          strokeWidth="1.7"
          strokeLinecap="round"
          strokeLinejoin="round"
        >
          <path d={artwork.path} opacity=".4" />
          <path
            className="image-wait-trace"
            d={artwork.path}
            pathLength={1}
            style={{ animationDuration: artwork.duration + "ms" }}
          />
        </svg>
      ) : (
        <svg
          width="24"
          height="12"
          viewBox="0 0 24 12"
          fill="currentColor"
          className="image-wait-dots"
        >
          <circle cx="4" cy="6" r="2" />
          <circle cx="12" cy="6" r="2" />
          <circle cx="20" cy="6" r="2" />
        </svg>
      )}
    </span>
  );
}

export function ReceiveProgress({
  status,
  presentation = "file",
  size,
  preparing = false,
}: {
  status: FileStatus | undefined;
  presentation?: "file" | "image";
  size?: number;
  preparing?: boolean;
}) {
  const { t } = useTranslation();
  const total = status?.total ?? 0;
  const done = status?.done ?? 0;
  const hasProgress =
    Number.isFinite(done) && Number.isFinite(total) && done >= 0 && total > 0;
  const ratio = hasProgress ? Math.min(1, done / total) : 0;
  const percent = hasProgress ? Math.floor(ratio * 100) : undefined;
  const receiving = hasProgress && done > 0;

  const shortfall = status?.receive_space_shortfall ?? 0;
  if (
    !preparing &&
    !status?.ready &&
    !status?.unavailable &&
    (status?.consent === "accepted" || status?.consent === "pending") &&
    Number.isFinite(shortfall) &&
    shortfall > 0
  ) {
    const pending = status.consent === "pending";
    return (
      <span
        role="status"
        aria-live="polite"
        aria-atomic="true"
        data-testid="receive-space"
        className="flex min-w-0 items-start gap-2 py-1 text-xs leading-relaxed"
      >
        <HardDrive
          size={16}
          aria-hidden
          className="mt-0.5 shrink-0 text-signal"
        />
        <span className="min-w-0 break-words">
          <strong className="block font-medium">
            {t(pending ? "files.spaceNeeded" : "files.spacePaused")}
            {!pending &&
              receiving &&
              percent !== undefined &&
              percent < 100 && (
                <span className="tabular-nums"> · {percent}%</span>
              )}
          </strong>
          <span className="text-muted-foreground">
            {t(pending ? "files.spaceBefore" : "files.spaceResume", {
              amount: `${Math.ceil(shortfall / 1048576)} MiB`,
            })}
          </span>
        </span>
      </span>
    );
  }

  if (presentation === "image") {
    const terminalKey = status?.unavailable
      ? "files.unavailable"
      : status?.consent === "pending"
        ? "files.approvalRequired"
        : status?.consent === "declined"
          ? "files.declined"
          : undefined;
    const imagePreparing = preparing || status?.ready || ratio === 1;
    const phase = t(
      terminalKey ??
        (imagePreparing
          ? "transfer.imagePreparing"
          : receiving
            ? "transfer.imageReceiving"
            : "transfer.imageWaiting"),
    );
    const transferring = !terminalKey && !imagePreparing;
    const showRing = transferring && receiving;
    if (!terminalKey && !showRing)
      return (
        <>
          <div
            role={transferring ? "progressbar" : undefined}
            aria-label={transferring ? phase : undefined}
            aria-valuemin={transferring ? 0 : undefined}
            aria-valuemax={transferring ? 100 : undefined}
            aria-valuenow={transferring ? percent : undefined}
          >
            <ImageWaitSurface />
          </div>
          <span
            role="status"
            aria-live="polite"
            className="absolute inset-x-2 bottom-2 truncate text-center text-xs text-muted-foreground"
          >
            {phase}
          </span>
        </>
      );
    const PhotoIcon =
      status?.unavailable || status?.consent === "declined" ? ImageOff : Image;
    return (
      <div className="flex min-w-0 max-w-full flex-col items-center gap-3 text-center text-card-foreground [overflow-wrap:anywhere]">
        <span className="sr-only" role="status" aria-live="polite">
          {phase}
        </span>
        <div
          role={transferring ? "progressbar" : undefined}
          aria-label={transferring ? phase : undefined}
          aria-valuemin={transferring ? 0 : undefined}
          aria-valuemax={transferring ? 100 : undefined}
          aria-valuenow={transferring ? percent : undefined}
          className="relative flex h-12 w-12 items-center justify-center"
        >
          {showRing && (
            <svg
              width="48"
              height="48"
              viewBox="0 0 48 48"
              fill="none"
              aria-hidden="true"
              className="absolute inset-0 -rotate-90"
            >
              <circle
                cx="24"
                cy="24"
                r="22.5"
                stroke="currentColor"
                strokeWidth="3"
                className="text-muted-foreground/25"
              />
              <circle
                cx="24"
                cy="24"
                r="22.5"
                pathLength="100"
                stroke="currentColor"
                strokeWidth="3"
                strokeLinecap="round"
                strokeDasharray="100"
                strokeDashoffset={100 - ratio * 100}
                className="text-signal transition-[stroke-dashoffset] duration-[160ms] ease-out motion-reduce:transition-none"
              />
            </svg>
          )}
          <PhotoIcon
            size={showRing ? 18 : 24}
            className="text-muted-foreground"
            aria-hidden="true"
          />
        </div>
        <div className="min-w-0 max-w-full space-y-1">
          <p className="text-xs font-medium tabular-nums">
            {showRing
              ? t("transfer.imageReceivingProgress", { percent })
              : phase}
          </p>
          <p className="text-[11px] text-muted-foreground">
            {size !== undefined && Number.isFinite(size) && size > 0
              ? t("transfer.imageDetails", { size: humanSize(size) })
              : t("transfer.image")}
          </p>
        </div>
      </div>
    );
  }

  if (status?.ready) return null;
  if (status?.unavailable)
    return (
      <div className="mt-2 text-[11px] opacity-75" role="status">
        {t("files.unavailable")}
      </div>
    );
  if (status?.consent === "pending" || status?.consent === "declined")
    return (
      <div className="mt-2 text-[11px] opacity-75" role="status">
        {t(
          status.consent === "pending"
            ? "files.approvalRequired"
            : "files.declined",
        )}
      </div>
    );
  return (
    <div
      className="mt-2"
      role="status"
      aria-label={
        receiving
          ? t("transfer.receivingProgress", { percent })
          : t("transfer.waiting")
      }
    >
      <div className="mb-1 flex items-center justify-between gap-3 text-[11px] opacity-75">
        <span>
          {receiving ? t("transfer.receiving") : t("transfer.waiting")}
        </span>
        {hasProgress && (
          <span className="font-mono tabular-nums">{percent}%</span>
        )}
      </div>
      <div
        role="progressbar"
        aria-label={t(receiving ? "transfer.receiving" : "transfer.waiting")}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={percent}
        className="h-1 w-full overflow-hidden rounded-full bg-current/15"
      >
        <div
          className="transfer-progress h-full origin-left bg-current"
          style={{ transform: `scaleX(${ratio})` }}
        />
      </div>
    </div>
  );
}
