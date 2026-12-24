import { startTrackedRead } from "@/lib/readDeadline";
import { isRefreshVisible, startRecoveryRefresh } from "@/lib/recoveryRefresh";
import {
  notifySyncInvalidation,
  subscribeDocumentInvalidation,
  subscribeSyncInvalidation,
} from "@/lib/syncInvalidation";
import { useEffect, useEffectEvent, useRef, useState } from "react";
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
  copying = false,
  trackCopy,
  reportCopy,
  copyFailure,
}: {
  copying?: boolean;
  copyFailure?: { stopped: boolean; importLocal: boolean };
  reportCopy?: (
    fileId: string,
    message: string,
    stopped?: boolean,
    importLocal?: boolean,
  ) => void;
  trackCopy?: (id: string, pending: boolean) => void;
  file: NonNullable<FavoriteMessage["file"]>;
}) {
  const { t } = useTranslation();
  const lease = useRef(captureRuntimeOwner()).current;
  const visit = useRef(Symbol());
  const transferring = useRef(false);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    // Activity reconnects effects with the same refs. Discard revoked preview URLs.
    setUrl(null);
    setStatus(null);
    setBusy(transferring.current);
    return () => {
      alive.current = false;
      visit.current = Symbol();
    };
  }, []);
  const [status, setStatus] = useState<FavoriteFileStatus | null>(null);
  const statusBeforeRead = useRef<FavoriteFileStatus | null>(null);
  useEffect(() => {
    statusBeforeRead.current = status;
  }, [status]);
  const [verified, setVerified] = useState(false);
  const ready = status === "retained";
  const [retaining, setRetaining] = useState(false);
  const revision = useRef(0);
  const retryRead = useRef<() => void>(() => {});
  const [availabilityError, setAvailabilityError] = useState<string | null>(
    null,
  );
  const [retryImport, setRetryImport] = useState(false);
  const clearCopyError = useEffectEvent(() => reportCopy?.(file.file_conv, ""));
  const [stopped, setStopped] = useState(false);
  const [actionError, setActionError] = useState<string | null>(null);
  const [working, setBusy] = useState(false);
  const busy = working || copying;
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
              if (available !== "card_only") setStopped(false);
              if (available === "retained") {
                clearCopyError();
                if (statusBeforeRead.current !== "retained")
                  setActionError(null);
              }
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
    setRetryImport(importLocal);
    transferring.current = true;
    setBusy(true);
    setRetaining(true);
    setStopped(false);
    reportCopy?.(file.file_conv, "");
    trackCopy?.(file.file_conv, true);
    setActionError(null);
    try {
      const result = await messageFavorites.retainFile(
        lease.owner!,
        file.file_conv,
        importLocal,
      );
      if (!lease.current()) return;
      if (lease.current()) {
        revision.current++;
        setStatus(result);
        const interrupted = result === "card_only";
        setStopped(interrupted && !reportCopy);
        setAvailabilityError(null);
        reportCopy?.(
          file.file_conv,
          interrupted ? file.name + " · " + t("messageFavorites.noCopy") : "",
          interrupted,
          importLocal,
        );
      }
      notifySyncInvalidation({ owner: lease.owner!, kind: "files" });
    } catch (e) {
      if (lease.current()) {
        if (!reportCopy) setActionError(errorMessage(e));
        reportCopy?.(
          file.file_conv,
          file.name + " · " + errorMessage(e),
          false,
          importLocal,
        );
      }
    } finally {
      transferring.current = false;
      if (lease.current()) {
        setBusy(false);
        setRetaining(false);
        trackCopy?.(file.file_conv, false);
      }
    }
  };
  const verify = async () => {
    if (busy || !ready || !lease.current()) return;
    const observed = ++revision.current;
    const started = visit.current;
    const current = () => started === visit.current && lease.current();
    setBusy(true);
    setActionError(null);
    setVerified(false);
    try {
      const result = await messageFavorites.verifyFile(
        lease.owner!,
        file.file_conv,
      );
      if (!alive.current || !current() || revision.current !== observed) return;
      revision.current++;
      setStatus(result);
      setVerified(result === "retained");
      if (result !== "retained") {
        setUrl(null);
        setSaved(false);
      }
    } catch (e) {
      if (alive.current && current()) setActionError(errorMessage(e));
    } finally {
      if (alive.current && current()) setBusy(false);
    }
  };
  const save = async () => {
    if (busy || !ready || !lease.current()) return;
    const started = visit.current;
    const current = () => started === visit.current && lease.current();
    setBusy(true);
    setActionError(null);
    try {
      setSaved(false);
      const path = await saveAttachment(
        { ...file, fileConv: file.file_conv },
        lease,
        { mode: "as", source: "favorite" },
      );
      if (current() && path) setSaved(true);
    } catch (e) {
      if (current()) setActionError(errorMessage(e));
    } finally {
      if (current()) setBusy(false);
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
    const started = visit.current;
    const current = () => started === visit.current && lease.current();
    setBusy(true);
    setActionError(null);
    try {
      const observed = revision.current;
      const bytes = await messageFavorites.readFile(
        lease.owner!,
        file.file_conv,
      );
      if (alive.current && current() && observed === revision.current)
        setUrl(
          URL.createObjectURL(
            new Blob([bytes], { type: blobMime(file.name, file.mime) }),
          ),
        );
    } catch (e) {
      if (current()) setActionError(errorMessage(e));
    } finally {
      if (current()) setBusy(false);
    }
  };
  const copyFailed = copyFailure ? !copyFailure.stopped : !!actionError;
  const retryLocal = copyFailure?.importLocal ?? retryImport;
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
      {(retaining || copying) && (
        <FavoriteProgress
          pending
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
              {t(
                status && (!copyFailed || retryLocal)
                  ? "workspace.retain"
                  : "common.retry",
              )}
            </Button>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !status}
              onClick={() => void retain(true)}
            >
              {retryLocal && copyFailed && t("common.retry") + " · "}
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
        {withinInlineCap(file.name, file.size) && (
          <Button
            size="sm"
            variant="ghost"
            disabled={!ready || busy}
            aria-expanded={!!url}
            onClick={() => (url ? setUrl(null) : void preview())}
          >
            <Eye className="mr-1 h-4 w-4" aria-hidden="true" />
            {t(url ? "common.close" : "messageFavorites.preview")}
          </Button>
        )}
      </div>
      {url &&
        (isVideo(file.name) ? (
          <video
            onError={() => {
              setUrl(null);
              setActionError(t("workspace.previewError"));
            }}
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
            onError={() => {
              setUrl(null);
              setActionError(t("workspace.previewError"));
            }}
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
      {stopped && !ready && status === "card_only" && (
        <p role="status">{t("messageFavorites.noCopy")}</p>
      )}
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
