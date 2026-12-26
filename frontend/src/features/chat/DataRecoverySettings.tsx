import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { BackupContents } from "@/features/recovery/BackupContents";
import { useCallback, useEffect, useRef, useState } from "react";
import { save } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { BackupRecoveryKey } from "@/features/recovery/BackupRecoveryKey";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { useAuth } from "@/store/auth";
import { useChat, captureChatOwnership } from "@/store/chat";
import { captureRuntimeOwner } from "@/store/ownership";
import { recovery } from "@/lib/api";
import { googleDrive } from "@/lib/api/googleDrive";
import { GoogleDriveConnection } from "@/features/recovery/GoogleDriveConnection";
import { GoogleDriveProgress } from "@/features/recovery/GoogleDriveProgress";
import { errorMessage, isVerificationCanceled } from "@/lib/error";
import type {
  BackupCreated,
  BackupStatus,
  BackupSetup,
  BackupDestination,
} from "@/lib/api/recovery";

type CloudReceipt = Pick<
  BackupCreated["preview"],
  "account_id" | "created_at_ms"
>;
export function DataRecoverySettings({
  enabled = true,
  cloud,
  onBackupCreated,
  open,
  onOpenChange,
}: {
  enabled?: boolean;
  cloud?: CloudReceipt;
  onBackupCreated?: (cloud?: CloudReceipt) => void;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const owner = useAuth((state) => state.generation);
  const run = useChat((state) => state.runEpoch);
  const identity = useChat((state) => state.identityEpoch);
  return enabled ? (
    <BackupDialog
      key={`${owner}:${run}:${identity}`}
      cloud={cloud}
      onBackupCreated={onBackupCreated}
      controlledOpen={open}
      onOpenChange={onOpenChange}
    />
  ) : null;
}

export function BackupStatusSummary({
  enabled = true,
  refreshToken = 0,
  cloud,
  showRestoreHint = true,
}: {
  enabled?: boolean;
  refreshToken?: number;
  cloud?: CloudReceipt;
  showRestoreHint?: boolean;
}) {
  const { t } = useTranslation();
  const owner = useAuth((state) => state.generation);
  const run = useChat((state) => state.runEpoch);
  const identity = useChat((state) => state.identityEpoch);
  const account = useChat((state) => state.myAccountId);
  const [status, setStatus] = useState<BackupStatus | null>(null);
  const [loading, setLoading] = useState(true);
  const [failed, setFailed] = useState<string | null>(null);
  const [retry, setRetry] = useState(0);
  useEffect(() => {
    let current = true;
    const lease = captureRuntimeOwner();
    setStatus(null);
    setLoading(true);
    setFailed(null);
    if (enabled)
      void recovery.status().then(
        (next) => {
          if (current && lease.current()) {
            setStatus(next);
            setLoading(false);
          }
        },
        (reason) => {
          if (current && lease.current()) {
            setFailed(errorMessage(reason));
            setLoading(false);
          }
        },
      );
    return () => {
      current = false;
    };
  }, [enabled, owner, run, identity, retry, refreshToken]);
  const missingRecord =
    !!cloud &&
    cloud.account_id === account &&
    (!status ||
      status.preview.account_id !== account ||
      status.preview.created_at_ms < cloud.created_at_ms);
  return (
    <div
      className="space-y-2 text-xs text-muted-foreground"
      data-testid="backup-status-summary"
    >
      <p
        className="break-all"
        role={failed || (!loading && missingRecord) ? "alert" : "status"}
      >
        {loading
          ? t("common.loading")
          : missingRecord
            ? t("drive.recordUnavailable")
            : failed
              ? t("recovery.statusUnavailable", { error: failed })
              : status
                ? t("recovery.lastBackup", {
                    date: new Date(
                      status.preview.created_at_ms,
                    ).toLocaleString(),
                    path: status.destination,
                  })
                : t("recovery.noBackup")}
      </p>
      {(failed || (!loading && missingRecord)) && (
        <Button
          variant="secondary"
          size="sm"
          onClick={() => setRetry((value) => value + 1)}
        >
          {t("contactVisibility.retry")}
        </Button>
      )}
      {showRestoreHint && <p>{t("recovery.restoreHint")}</p>}
    </div>
  );
}

function BackupDialog({
  cloud,
  onBackupCreated,
  controlledOpen,
  onOpenChange,
}: {
  onBackupCreated?: (cloud?: CloudReceipt) => void;
  cloud?: CloudReceipt;
  controlledOpen?: boolean;
  onOpenChange?: (open: boolean) => void;
}) {
  const { t } = useTranslation();
  const [localOpen, setOpen] = useState(false);
  const open = controlledOpen ?? localOpen;
  const [setup, setSetup] = useState<BackupSetup | null>(null);
  const [split, setSplit] = useState(false);
  const [migration, setMigration] = useState(false);
  const [savedKey, setSavedKey] = useState(false);
  const [busy, setBusy] = useState(false);
  const [loading, setLoading] = useState(false);
  const [savingDestination, setSavingDestination] = useState(false);
  const [error, setError] = useState("");
  const [destinationKind, setDestinationKind] =
    useState<BackupDestination>("local");
  const [connectionId, setConnectionId] = useState(() => crypto.randomUUID());
  const [driveConnected, setDriveConnected] = useState(false);
  const [created, setCreated] = useState<BackupCreated | null>(null);
  const pending = useRef(false);
  const cancelling = useRef(false);
  const [transferring, setTransferring] = useState(false);
  const [cancelPending, setCancelPending] = useState(false);
  const [cancelSettled, setCancelSettled] = useState(false);
  const [cancelFailed, setCancelFailed] = useState(false);
  const preparation = useRef(0);
  const confirmKey = useRef<HTMLInputElement>(null);
  const exportAction = useRef<HTMLButtonElement>(null);
  const result = useRef<HTMLDivElement>(null);
  const failure = useRef<HTMLParagraphElement>(null);
  const cancelled = useRef<HTMLParagraphElement>(null);
  const retiringConnection = useRef<string | null>(null);
  const focusAfterConnect = useRef(false);
  const focusAfterTransfer = useRef(false);
  useEffect(() => {
    if (!open) return;
    if (focusAfterConnect.current && driveConnected && !savingDestination) {
      focusAfterConnect.current = false;
      (confirmKey.current ?? exportAction.current)?.focus();
    }
    if (focusAfterTransfer.current && !busy) {
      focusAfterTransfer.current = false;
      (
        result.current ??
        cancelled.current ??
        failure.current ??
        exportAction.current
      )?.focus();
    }
  }, [
    open,
    driveConnected,
    savingDestination,
    busy,
    created,
    cancelSettled,
    error,
  ]);
  useEffect(
    () => () => {
      preparation.current++;
    },
    [],
  );

  const prepare = useCallback(async () => {
    if (pending.current) return;
    const lease = captureChatOwnership();
    if (!lease.current()) return;
    const generation = ++preparation.current;
    setError("");
    setLoading(true);
    try {
      const next = await recovery.setup();
      if (generation !== preparation.current || !lease.current()) return;
      setMigration(false);
      setSplit(false);
      setSetup(next);
      setDestinationKind(next.destination);
    } catch (cause) {
      if (generation === preparation.current && lease.current())
        setError(errorMessage(cause));
    } finally {
      if (generation === preparation.current && lease.current())
        setLoading(false);
    }
  }, []);

  useEffect(() => {
    preparation.current++;
    pending.current = false;
    focusAfterConnect.current = false;
    focusAfterTransfer.current = false;
    setBusy(false);
    setTransferring(false);
    setCancelPending(false);
    setCancelSettled(false);
    setSavingDestination(false);
    setSetup(null);
    setSavedKey(false);
    setCreated(null);
    setError("");
    setDriveConnected(false);
    setConnectionId(crypto.randomUUID());
    if (open) void prepare();
  }, [open, prepare]);

  const changeOpen = (next: boolean) => {
    if (pending.current) return;
    setOpen(next);
    onOpenChange?.(next);
  };

  const changeDestination = async (next: BackupDestination) => {
    if (pending.current) return;
    const lease = captureRuntimeOwner();
    const generation = preparation.current;
    const current = () => generation === preparation.current && lease.current();
    pending.current = true;
    setSavingDestination(true);
    setError("");
    try {
      await recovery.setDestination(next);
      if (!current()) return;
      setCancelSettled(false);
      setDestinationKind(next);
      setMigration(false);
      setSplit(false);
      setDriveConnected(false);
      setConnectionId(crypto.randomUUID());
    } catch (cause) {
      if (current()) setError(errorMessage(cause));
    } finally {
      if (current()) {
        pending.current = false;
        setSavingDestination(false);
      }
    }
  };

  const create = async () => {
    if (pending.current || created || !setup || (!setup.confirmed && !savedKey))
      return;
    if (
      destinationKind === "drive" &&
      (!driveConnected || retiringConnection.current === connectionId)
    )
      return;
    if (!captureChatOwnership().current()) return;
    // Snapshot creation pauses messaging; completion belongs to the runtime owner,
    // independent of temporary node readiness during the restart.
    const lease = captureRuntimeOwner();
    const generation = preparation.current;
    const current = () => generation === preparation.current && lease.current();
    pending.current = true;
    cancelling.current = false;
    setCancelSettled(false);
    setCancelFailed(false);
    setBusy(true);
    setError("");
    try {
      await recovery.setDestination(destinationKind);
      if (!current() || cancelling.current) return;
      if (!setup.confirmed) {
        await recovery.confirmKey(setup.recovery_key);
        if (!current()) return;
        setSetup({ ...setup, confirmed: true });
      }
      if (cancelling.current) return;
      let backup: BackupCreated;
      if (destinationKind === "drive") {
        setTransferring(true);
        backup = await googleDrive.create(connectionId);
      } else {
        const destination = await save({
          defaultPath: `mesh-talk-${migration ? "migration-" : ""}${new Date().toISOString().replace(/[:.]/g, "-")}.mtbackup`,
          filters: [{ name: "Mesh-Talk backup", extensions: ["mtbackup"] }],
        });
        if (!destination || !current()) return;
        backup = migration
          ? await recovery.create(
              destination,
              undefined,
              split ? "split_migration" : "migration",
            )
          : await recovery.create(destination);
      }
      if (current()) {
        setError("");
        setCreated(backup);
        const { account_id, created_at_ms } = backup.preview;
        onBackupCreated?.(
          destinationKind === "drive"
            ? { account_id, created_at_ms }
            : undefined,
        );
      }
    } catch (cause) {
      if (current() && !(cancelling.current && isVerificationCanceled(cause))) {
        setError(
          isVerificationCanceled(cause)
            ? t("recovery.verificationCanceled")
            : errorMessage(cause),
        );
        focusAfterTransfer.current = true;
      }
    } finally {
      if (current()) {
        pending.current = false;
        focusAfterTransfer.current ||= destinationKind === "drive";
        setBusy(false);
        setTransferring(false);
        if (cancelling.current) {
          setCancelSettled(true);
          setCancelPending(false);
          setDriveConnected(false);
          setConnectionId(crypto.randomUUID());
        }
      }
    }
  };

  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button variant="secondary" size="sm">
          {t("recovery.createBackup")}
        </Button>
      </DialogTrigger>
      <DialogContent
        closeDisabled={busy || savingDestination}
        frame="form"
        className="flex flex-col gap-0 overflow-clip p-0"
      >
        <DialogHeader className="shrink-0 p-6 pb-4">
          <DialogTitle>{t("recovery.createBackup")}</DialogTitle>
          <DialogDescription>{t("recovery.simpleIntro")}</DialogDescription>
        </DialogHeader>
        <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-6 pb-4 text-sm">
          {!created && (
            <>
              <div className="space-y-2">
                <label
                  className="block text-xs font-medium"
                  htmlFor="backup-destination"
                >
                  {t("drive.destination")}
                </label>
                <AppSelect
                  id="backup-destination"
                  className="w-full rounded-md border bg-background p-2"
                  value={destinationKind}
                  disabled={busy || savingDestination || loading || !setup}
                  onChange={(event) =>
                    void changeDestination(
                      event.target.value as BackupDestination,
                    )
                  }
                >
                  <option value="local">{t("drive.local")}</option>
                  <option value="drive">{t("drive.cloud")}</option>
                </AppSelect>
                {open && setup && destinationKind === "drive" && (
                  <div hidden={cancelPending}>
                    <GoogleDriveConnection
                      key={connectionId}
                      connectionId={connectionId}
                      disabled={busy || savingDestination}
                      onConnected={(source) => {
                        retiringConnection.current = null;
                        focusAfterConnect.current = source === "connect";
                        setDriveConnected(true);
                      }}
                      onDisconnecting={() => {
                        retiringConnection.current = connectionId;
                        setDriveConnected(false);
                      }}
                      onDisconnected={() => setDriveConnected(false)}
                    />
                  </div>
                )}
              </div>
              {destinationKind === "local" && setup && (
                <label className="flex cursor-pointer items-start gap-3 rounded-lg border p-3">
                  <input
                    type="checkbox"
                    className="mt-1 shrink-0 accent-primary"
                    checked={migration}
                    disabled={busy || savingDestination || loading}
                    onChange={(event) => setMigration(event.target.checked)}
                  />
                  <span className="space-y-1">
                    <span className="block text-sm font-medium">
                      {t("recovery.migration")}
                    </span>
                    <span className="block text-xs leading-relaxed text-muted-foreground">
                      {t("recovery.migrationHint")}
                    </span>
                  </span>
                </label>
              )}
              {destinationKind === "local" && migration && setup && (
                <label className="flex cursor-pointer items-start gap-2 pl-3 text-xs leading-relaxed">
                  <input
                    type="checkbox"
                    className="mt-0.5 shrink-0 accent-primary"
                    checked={split}
                    disabled={busy || savingDestination || loading}
                    onChange={(event) => setSplit(event.target.checked)}
                  />
                  {t("recovery.split")}
                </label>
              )}
              {loading && (
                <p role="status" className="text-muted-foreground">
                  {t("common.loading")}
                </p>
              )}
              {setup && (destinationKind === "local" || driveConnected) && (
                <BackupRecoveryKey
                  recoveryKey={setup.recovery_key}
                  confirmed={setup.confirmed}
                  disabled={busy || savingDestination}
                />
              )}
              <details className="text-xs text-muted-foreground">
                <DisclosureSummary className="cursor-pointer py-1 font-medium text-foreground">
                  {t("recovery.backupDetails")}
                </DisclosureSummary>
                <div className="mt-2 space-y-2 leading-relaxed">
                  <p>{t("recovery.included")}</p>
                  {(!migration || destinationKind !== "local") && (
                    <>
                      <p>{t("recovery.excluded")}</p>
                      <p>{t("recovery.pauseNotice")}</p>
                    </>
                  )}
                </div>
              </details>
            </>
          )}
          {transferring && destinationKind === "drive" && (
            <div className="space-y-2">
              {(!cancelPending || cancelFailed) && (
                <GoogleDriveProgress
                  operation="backup"
                  connectionId={connectionId}
                />
              )}
              <Button
                variant="outline"
                size="sm"
                aria-live="polite"
                disabled={cancelPending && !cancelFailed}
                onClick={() => {
                  if (cancelling.current && !cancelFailed) return;
                  const lease = captureRuntimeOwner();
                  const generation = preparation.current;
                  cancelling.current = true;
                  setCancelPending(true);
                  setCancelFailed(false);
                  setError("");
                  void googleDrive.disconnect(connectionId).catch((cause) => {
                    if (
                      generation === preparation.current &&
                      lease.current() &&
                      pending.current &&
                      cancelling.current
                    ) {
                      setCancelFailed(true);
                      setError(errorMessage(cause));
                    }
                  });
                  setDriveConnected(false);
                  // Keep the operation owned until the snapshot safely restarts messaging.
                }}
              >
                {t(
                  cancelPending && !cancelFailed
                    ? "workspace.canceling"
                    : "drive.cancel",
                )}
              </Button>
            </div>
          )}
          {error && (
            <p
              ref={failure}
              tabIndex={-1}
              role="alert"
              className="break-words text-destructive"
            >
              {error}
            </p>
          )}
          {!loading && !setup && error && (
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void prepare()}
            >
              {t("contactVisibility.retry")}
            </Button>
          )}
          {cancelSettled && !created && (
            <p ref={cancelled} tabIndex={-1} role="status">
              {t("drive.cancelOutcome")}
            </p>
          )}
          {created && (
            <div
              ref={result}
              tabIndex={-1}
              role="status"
              className="space-y-2 py-2"
            >
              <p className="font-medium">
                {destinationKind === "drive"
                  ? t(cancelSettled ? "drive.lateComplete" : "drive.complete")
                  : t("recovery.backupComplete")}
              </p>
              {(created.parts ?? 0) > 1 && (
                <p className="font-medium">
                  {t("recovery.parts", { count: created.parts })}
                </p>
              )}
              {migration && destinationKind === "local" && (
                <BackupContents preview={created.preview} />
              )}
              <p className="text-xs text-muted-foreground">
                {t("recovery.backupSummary", {
                  count: created.preview.messages,
                  size: (created.archive_bytes / 1024 / 1024).toFixed(1),
                })}
              </p>
            </div>
          )}
          {!created && (
            <BackupStatusSummary
              cloud={cloud}
              enabled={open}
              showRestoreHint={false}
            />
          )}
        </div>
        <div className="shrink-0 space-y-3 border-t bg-background px-6 py-4">
          {setup &&
            !setup.confirmed &&
            !created &&
            (destinationKind === "local" || driveConnected) && (
              <label className="flex items-start gap-2 text-sm leading-relaxed">
                <input
                  ref={confirmKey}
                  data-testid="recovery-key-saved"
                  type="checkbox"
                  checked={savedKey}
                  disabled={busy || savingDestination}
                  onChange={(event) => setSavedKey(event.target.checked)}
                  className="mt-1 accent-signal"
                />
                {t("recovery.keySaved")}
              </label>
            )}
          <div className="flex justify-end gap-2">
            {created ? (
              <Button onClick={() => changeOpen(false)}>
                {t("common.done")}
              </Button>
            ) : (
              <Button
                ref={exportAction}
                data-testid="recovery-export"
                disabled={
                  busy ||
                  savingDestination ||
                  loading ||
                  !setup ||
                  (destinationKind === "drive" && !driveConnected) ||
                  (!setup.confirmed && !savedKey)
                }
                onClick={() => void create()}
              >
                {busy ? t("recovery.exporting") : t("drive.backUpNow")}
              </Button>
            )}
          </div>
        </div>
      </DialogContent>
    </Dialog>
  );
}
