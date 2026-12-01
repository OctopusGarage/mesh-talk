import { listen } from "@tauri-apps/api/event";
import { useSerialPoll } from "@/features/chat/useSerialPoll";
import { useCallback, useState } from "react";
import { useTranslation } from "react-i18next";
import { googleDrive, type DriveProgress } from "@/lib/api/googleDrive";
export function GoogleDriveProgress({
  connectionId,
}: {
  connectionId: string;
}) {
  return <ConnectionProgress key={connectionId} connectionId={connectionId} />;
}
function ConnectionProgress({ connectionId }: { connectionId: string }) {
  const { t } = useTranslation();
  const [progress, setProgress] = useState<DriveProgress | null>(null);
  const subscribe = useCallback(
    (wake: () => void) =>
      listen(`drive-progress-${connectionId}`, wake, { target: "main" }),
    [connectionId],
  );
  useSerialPoll(
    true,
    500,
    () => googleDrive.progress(connectionId),
    setProgress,
    () => {},
    subscribe,
  );
  const phase = progress?.phase;
  const label =
    phase === "uploading"
      ? t("drive.uploading")
      : phase === "downloading"
        ? t("drive.downloading")
        : t("drive.snapshot");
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
