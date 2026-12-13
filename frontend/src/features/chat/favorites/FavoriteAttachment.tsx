import { startTrackedRead } from "@/lib/readDeadline";
import { isRefreshVisible, startRecoveryRefresh } from "@/lib/recoveryRefresh";
import {
  notifySyncInvalidation,
  subscribeDocumentInvalidation,
  subscribeSyncInvalidation,
} from "@/lib/syncInvalidation";
import { useEffect, useRef, useState } from "react";
import { Download, Eye } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  messageFavorites,
  type FavoriteMessage,
  type FavoriteFileStatus,
} from "@/lib/api/messageFavorites";
import { captureRuntimeOwner } from "@/store/ownership";
import { saveAttachment } from "@/lib/attachmentSave";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { isVideo } from "@/lib/mediaTypes";
import { attachmentLabel } from "@/lib/directoryAttachment";
import { fileGlyph, blobMime, withinInlineCap } from "../mediaFile";
import { FavoriteProgress } from "./FavoriteProgress";

type Lease = ReturnType<typeof captureRuntimeOwner>;
const pendingAvailability = new Map<
  string,
  {
    lease: Lease;
    read: ReturnType<typeof startTrackedRead<FavoriteFileStatus>>;
    failed: boolean;
    retryRequested: boolean;
  }
>();

function readAvailability(lease: Lease, fileConv: string) {
  const key = JSON.stringify([lease.owner, fileConv]);
  const pending = pendingAvailability.get(key);
  if (pending?.lease.current()) {
    if (pending.failed) pending.retryRequested = true;
    return pending;
  }
  const read = startTrackedRead(() =>
    messageFavorites.fileStatus(lease.owner!, fileConv),
  );
  const entry = { lease, read, failed: false, retryRequested: false };
  void read.result.catch(() => {
    entry.failed = true;
  });
  void read.settled.then(() => {
    if (pendingAvailability.get(key)?.read === read)
      pendingAvailability.delete(key);
  });
  pendingAvailability.set(key, entry);
  return entry;
}

/** Favorites use their own retained-file authority, independent of cleared history. */
export function FavoriteAttachment({
  file,
}: {
  file: NonNullable<FavoriteMessage["file"]>;
}) {
  const { t } = useTranslation();
  const lease = useRef(captureRuntimeOwner()).current;
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const [status, setStatus] = useState<FavoriteFileStatus | null>(null);
  const [verified, setVerified] = useState(false);
  const ready = status === "retained";
  const [retaining, setRetaining] = useState(false);
  const revision = useRef(0);
  const retryRead = useRef<() => void>(() => {});
  const [availabilityError, setAvailabilityError] = useState<string | null>(
    null,
  );
  const [actionError, setActionError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [saved, setSaved] = useState(false);
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let active = true;
    let reading = false;
    let dirty = false;
    const refresh = async () => {
      if (!active || !lease.current() || !isRefreshVisible()) return;
      if (reading) {
        dirty = true;
        return;
      }
      reading = true;
      try {
        do {
          dirty = false;
          const observed = revision.current;
          const entry = readAvailability(lease, file.file_conv);
          const { read } = entry;
          try {
            const available = await read.result;
            if (active && lease.current() && observed === revision.current) {
              setVerified(false);
              setStatus(available);
              if (available !== "retained") {
                revision.current++;
                setUrl(null);
                setSaved(false);
              }
              setAvailabilityError(null);
            }
          } catch (e) {
            if (active && lease.current() && observed === revision.current) {
              revision.current++;
              setStatus(null);
              setSaved(false);
              setUrl(null);
              setAvailabilityError(errorMessage(e));
            }
          }
          await read.settled;
          dirty ||= entry.retryRequested;
        } while (active && lease.current() && dirty && isRefreshVisible());
      } finally {
        reading = false;
      }
    };
    retryRead.current = () => void refresh();
    const stopDocuments = subscribeDocumentInvalidation(
      lease.owner!,
      () => void refresh(),
    );
    const stopFiles = subscribeSyncInvalidation((change) => {
      if (change.owner === lease.owner && change.kind === "files")
        void refresh();
    });
    const stopRecovery = startRecoveryRefresh(() => void refresh(), {
      background: false,
    });
    void refresh();
    return () => {
      active = false;
      stopDocuments();
      stopFiles();
      stopRecovery();
    };
  }, [file.file_conv, lease]);
  useEffect(
    () => () => {
      if (url) URL.revokeObjectURL(url);
    },
    [url],
  );
  const retain = async (importLocal: boolean) => {
    if (busy || !lease.current()) return;
    setBusy(true);
    setRetaining(true);
    setActionError(null);
    try {
      const result = await messageFavorites.retainFile(
        lease.owner!,
        file.file_conv,
        importLocal,
      );
      if (!lease.current()) return;
      revision.current++;
      if (alive.current) {
        setStatus(result);
        setAvailabilityError(null);
      }
      notifySyncInvalidation({ owner: lease.owner!, kind: "files" });
    } catch (e) {
      if (alive.current && lease.current()) setActionError(errorMessage(e));
    } finally {
      if (alive.current && lease.current()) {
        setBusy(false);
        setRetaining(false);
      }
    }
  };
  const verify = async () => {
    if (busy || !ready || !lease.current()) return;
    const observed = ++revision.current;
    setBusy(true);
    setActionError(null);
    setVerified(false);
    try {
      const result = await messageFavorites.verifyFile(
        lease.owner!,
        file.file_conv,
      );
      if (!alive.current || !lease.current() || revision.current !== observed)
        return;
      revision.current++;
      setStatus(result);
      setVerified(result === "retained");
      if (result !== "retained") {
        setUrl(null);
        setSaved(false);
      }
    } catch (e) {
      if (alive.current && lease.current()) setActionError(errorMessage(e));
    } finally {
      if (alive.current && lease.current()) setBusy(false);
    }
  };
  const save = async () => {
    if (busy || !ready || !lease.current()) return;
    setBusy(true);
    setActionError(null);
    try {
      const path = await saveAttachment(
        { ...file, fileConv: file.file_conv },
        lease,
        { mode: "as", source: "favorite" },
      );
      if (lease.current() && path) setSaved(true);
    } catch (e) {
      if (lease.current()) setActionError(errorMessage(e));
    } finally {
      if (lease.current()) setBusy(false);
    }
  };
  const preview = async () => {
    if (
      busy ||
      !ready ||
      !lease.current() ||
      !withinInlineCap(file.name, file.size)
    )
      return;
    setBusy(true);
    setActionError(null);
    try {
      const observed = revision.current;
      const bytes = await messageFavorites.readFile(
        lease.owner!,
        file.file_conv,
      );
      if (alive.current && lease.current() && observed === revision.current)
        setUrl(
          URL.createObjectURL(
            new Blob([bytes], { type: blobMime(file.name, file.mime) }),
          ),
        );
    } catch (e) {
      if (lease.current()) setActionError(errorMessage(e));
    } finally {
      if (lease.current()) setBusy(false);
    }
  };
  const error = actionError ?? availabilityError;
  return (
    <div className="space-y-2 rounded-md border p-3">
      <div className="flex items-start gap-2">
        {fileGlyph(file.name, file.mime)}
        <div className="min-w-0 flex-1">
          <p className="break-words text-sm font-medium">
            {attachmentLabel(file.name, file.mime, file, t("message.sticker"))}
          </p>
          <p className="text-xs text-muted-foreground">
            {humanSize(file.size)} ·{" "}
            {status
              ? t(`messageFavorites.status.${status}`)
              : availabilityError
                ? t("common.loadFailed")
                : t("common.loading")}
          </p>
        </div>
      </div>
      {retaining && (
        <FavoriteProgress
          files={[{ fileConv: file.file_conv, size: file.size }]}
        />
      )}
      <div className="flex flex-wrap gap-2">
        {ready && (
          <Button
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => void verify()}
          >
            {t(
              verified
                ? "messageFavorites.verified"
                : "messageFavorites.verifyFile",
            )}
          </Button>
        )}
        {!ready && status !== "expired" && (
          <>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || (!status && !availabilityError)}
              onClick={() =>
                status ? void retain(false) : retryRead.current()
              }
            >
              {t("common.retry")}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !status}
              onClick={() => void retain(true)}
            >
              {t("messageFavorites.chooseFile")}
            </Button>
          </>
        )}
        <Button
          size="sm"
          variant="outline"
          disabled={!ready || busy}
          onClick={() => void save()}
        >
          <Download className="mr-1 h-4 w-4" aria-hidden="true" />
          {t("common.save")}
        </Button>
        {withinInlineCap(file.name, file.size) && !url && (
          <Button
            size="sm"
            variant="ghost"
            disabled={!ready || busy}
            onClick={() => void preview()}
          >
            <Eye className="mr-1 h-4 w-4" aria-hidden="true" />
            {t("messageFavorites.preview")}
          </Button>
        )}
      </div>
      {url &&
        (isVideo(file.name) ? (
          <video
            src={url}
            controls
            preload="metadata"
            className="max-h-80 max-w-full"
            aria-label={attachmentLabel(
              file.name,
              file.mime,
              file,
              t("message.sticker"),
            )}
          />
        ) : (
          <img
            src={url}
            alt={attachmentLabel(
              file.name,
              file.mime,
              file,
              t("message.sticker"),
            )}
            className="max-h-80 max-w-full object-contain"
          />
        ))}
      {saved && (
        <p role="status" className="text-xs text-muted-foreground">
          {t("personal.saved")}
        </p>
      )}
      {error && (
        <p role="alert" className="break-words text-sm text-destructive">
          {error}
        </p>
      )}
    </div>
  );
}
