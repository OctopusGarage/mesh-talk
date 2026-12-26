import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { messageFavorites } from "@/lib/api/messageFavorites";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "@/store/ownership";
import { isRefreshVisible } from "@/lib/recoveryRefresh";
import { useSerialPoll } from "../useSerialPoll";

type CopyFile = { fileConv: string; size: number };

/** Observe only this selection. An unrelated import can run concurrently. */
export function CopyProgress({
  files,
  pending = false,
}: {
  files: CopyFile[];
  pending?: boolean;
}) {
  const { t } = useTranslation();
  const lease = useRef(captureRuntimeOwner()).current;
  const [copy, setCopy] = useState<(CopyFile & { bytes: number }) | null>(null);
  const cursor = useRef(0);
  const [error, setError] = useState<string | null>(null);
  const [unavailable, setUnavailable] = useState(false);
  const [canceling, setCanceling] = useState(false);
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  useSerialPoll(
    lease.current() && files.length > 0,
    500,
    async () => {
      // Follow an active file, otherwise advance through a bounded batch.
      for (let i = 0; i < Math.min(files.length, 4); i++) {
        if (!active.current || !lease.current() || !isRefreshVisible())
          return null;
        const file = files[cursor.current % files.length];
        const bytes = await messageFavorites.progress(
          lease.owner!,
          file.fileConv,
          false,
        );
        if (bytes != null) return { ...file, bytes };
        cursor.current++;
      }
      return null;
    },
    (value) => {
      if (lease.current()) {
        setCopy(value);
        setUnavailable(false);
      }
    },
    () => {
      if (lease.current()) {
        setCopy(null);
        setUnavailable(true);
      }
    },
  );
  const item =
    copy && files.some((file) => file.fileConv === copy.fileConv)
      ? copy
      : pending && files.length === 1
        ? { ...files[0], bytes: undefined }
        : null;
  if (!item) return null;
  const { fileConv, size, bytes } = item;
  const cancel = async () => {
    if (canceling || !lease.current()) return;
    setCanceling(true);
    setError(null);
    try {
      await messageFavorites.progress(lease.owner!, fileConv, true);
    } catch (e) {
      if (active.current && lease.current()) {
        setError(errorMessage(e));
        setCanceling(false);
      }
    }
  };
  return (
    <div className="space-y-1">
      <div className="flex items-center gap-2 text-xs">
        <progress
          aria-label={t("messageFavorites.saving")}
          className="min-w-0 flex-1"
          value={size ? bytes : undefined}
          max={size || undefined}
        />
        {bytes == null
          ? t(unavailable ? "workspace.progress" : "messageFavorites.saving")
          : humanSize(bytes)}
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={canceling}
          onClick={() => void cancel()}
        >
          {t(canceling ? "workspace.canceling" : "common.cancel")}
        </Button>
      </div>
      {error && (
        <p role="alert" className="text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}
