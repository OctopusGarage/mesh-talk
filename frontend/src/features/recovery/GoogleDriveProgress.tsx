import { listen } from "@tauri-apps/api/event";
import { useSerialPoll } from "@/features/chat/useSerialPoll";
import { useCallback, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { googleDrive, type DriveProgress } from "@/lib/api/googleDrive";
type Props = { connectionId: string; operation: "backup" | "restore" };
export function GoogleDriveProgress(props: Props) {
  const [retry, setRetry] = useState(0);
  const region = useRef<HTMLDivElement>(null);
  return (
    <div ref={region} tabIndex={-1}>
      <ConnectionProgress
        key={props.connectionId + ":" + retry}
        {...props}
        retry={() => {
          region.current?.focus();
          setRetry((n) => n + 1);
        }}
      />
    </div>
  );
}
function ConnectionProgress({
  connectionId,
  operation,
  retry,
}: Props & { retry: () => void }) {
  const { t } = useTranslation();
  const [progress, setProgress] = useState<DriveProgress | null>(null);
  const [failed, setFailed] = useState(false);
  const subscribe = useCallback(
    (wake: () => void) =>
      listen(`drive-progress-${connectionId}`, wake, { target: "main" }),
    [connectionId],
  );
  useSerialPoll(
    true,
    500,
    () => googleDrive.progress(connectionId),
    (next) => {
      setProgress(next);
      setFailed(false);
    },
    () => setFailed(true),
    subscribe,
  );
  if (failed)
    return (
      <div role="alert" className="text-xs text-destructive">
        {t("drive.progressUnavailable")}{" "}
        <button type="button" className="underline" onClick={retry}>
          {t("contactVisibility.retry")}
        </button>
      </div>
    );
  const phase = progress?.phase;
  if (phase === "downloaded" || phase === "complete") return null;
  const label =
    phase === "snapshot"
      ? t("drive.snapshot")
      : phase === "uploading"
        ? t("drive.uploading")
        : phase === "downloading" || operation === "restore"
          ? t("drive.downloading")
          : t("common.loading");
  return (
    <div role="status" className="space-y-2 text-xs text-muted-foreground">
      <p>{label}</p>
      {progress && progress.total > 0 && (
        <progress
          className="w-full accent-signal"
          aria-label={label}
          value={progress.transferred}
          max={progress.total}
        />
      )}
    </div>
  );
}
