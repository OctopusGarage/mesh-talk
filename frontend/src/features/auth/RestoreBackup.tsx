import { AppSelect } from "@/components/ui/app-select";
import { BackupContents } from "@/features/recovery/BackupContents";
import { useEffect, useRef, useState } from "react";
import { open as openFile } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { recovery } from "@/lib/api";
import { googleDrive, type DriveArchive } from "@/lib/api/googleDrive";
import { GoogleDriveConnection } from "@/features/recovery/GoogleDriveConnection";
import { GoogleDriveProgress } from "@/features/recovery/GoogleDriveProgress";
import { useAuth } from "@/store/auth";
import type { BackupPreview, RestoreComplete } from "@/lib/api/recovery";
import { errorMessage } from "@/lib/error";

function dateLabel(ms: number) {
  return new Date(ms).toLocaleString();
}

export function RestoreBackup(props: Parameters<typeof RestoreSession>[0]) {
  const generation = useAuth((state) => state.generation);
  return <RestoreSession key={generation} {...props} />;
}
function RestoreSession({
  onRestored,
  onStartFresh,
}: {
  onRestored: (username: string) => void;
  onStartFresh: () => void;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [source, setSource] = useState("local");
  const [connectionId, setConnectionId] = useState(() => crypto.randomUUID());
  const [driveConnected, setDriveConnected] = useState(false);
  const [archives, setArchives] = useState<DriveArchive[]>([]);
  const [selectedArchive, setSelectedArchive] = useState("");
  const [downloaded, setDownloaded] = useState(false);
  const [transfer, setTransfer] = useState(false);
  const generation = useRef(0);
  const pending = useRef(false);
  const activeDownload = useRef<Promise<unknown> | null>(null);
  useEffect(() => {
    generation.current++;
    pending.current = false;
    return () => {
      generation.current = generation.current + 1;
    };
  }, [open, source, connectionId]);
  const [path, setPath] = useState("");
  const [key, setKey] = useState("");
  const [preview, setPreview] = useState<BackupPreview | null>(null);
  const [result, setResult] = useState<RestoreComplete | null>(null);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [compromised, setCompromised] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const verifiedSource = useRef<Pick<
    BackupPreview,
    "account_id" | "created_at_ms"
  > | null>(null);
  function clearLogin() {
    verifiedSource.current = null;
    setUsername("");
    setPassword("");
  }

  function resetArchive() {
    setCancellation("");
    clearLogin();
    setKey("");
    setPreview(null);
    setResult(null);
    setCompromised(false);
    setDownloaded(false);
    setError("");
  }

  const [restoring, setRestoring] = useState(false);
  const [choosing, setChoosing] = useState(false);
  const [listing, setListing] = useState(false);
  const [listFailed, setListFailed] = useState(false);
  const [cancellation, setCancellation] = useState("");
  const [canceling, setCanceling] = useState(false);
  const errorLabel = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (error) errorLabel.current?.focus();
  }, [error]);
  const stepHeading = useRef<HTMLParagraphElement>(null);
  useEffect(() => {
    if (preview || result) stepHeading.current?.focus();
  }, [preview, result]);

  const loadBackups = async () => {
    const run = generation.current;
    setBusy(true);
    setError("");
    try {
      setListing(true);
      const list = await googleDrive.list(connectionId);
      if (run === generation.current) {
        const prior = archives.find((item) => item.id === selectedArchive);
        setListFailed(false);
        setArchives(list);
        if (
          !prior ||
          !list.some(
            (item) =>
              item.id === prior.id &&
              item.checksum === prior.checksum &&
              item.size === prior.size,
          )
        ) {
          setSelectedArchive(prior ? "" : (list[0]?.id ?? ""));
          resetArchive();
          if (prior) setError(t("recovery.archiveChanged"));
        }
      }
    } catch (cause) {
      if (run === generation.current) {
        setError(errorMessage(cause));
        setListFailed(true);
      }
    } finally {
      if (run === generation.current) {
        setListing(false);
        setBusy(false);
      }
    }
  };
  const choose = async () => {
    if (pending.current) return;
    pending.current = true;
    const run = generation.current;
    setBusy(true);
    try {
      setChoosing(true);
      const selected = await openFile({
        multiple: false,
        filters: [{ name: "Mesh-Talk backup", extensions: ["mtbackup"] }],
      });
      if (run === generation.current && typeof selected === "string") {
        if (selected === path) {
          // The file can change in place. Keep typed fields but require a fresh preview.
          setPreview(null);
          setError("");
          return;
        }
        setPath(selected);
        resetArchive();
      }
    } catch (cause) {
      if (run === generation.current) setError(errorMessage(cause));
    } finally {
      if (run === generation.current) {
        setChoosing(false);
        pending.current = false;
        setBusy(false);
      }
    }
  };
  const inspect = async () => {
    if (pending.current) return;
    pending.current = true;
    const run = generation.current;
    setBusy(true);
    setError("");
    setCancellation("");
    try {
      if (source === "drive" && !downloaded) {
        setTransfer(true);
        const download = googleDrive.download(connectionId, selectedArchive);
        activeDownload.current = download;
        try {
          await download;
        } finally {
          if (activeDownload.current === download)
            activeDownload.current = null;
        }
        if (run !== generation.current) return;
        setDownloaded(true);
        setTransfer(false);
      }
      const next =
        source === "drive"
          ? await googleDrive.inspect(connectionId, key)
          : await recovery.inspect(path, key);
      if (run === generation.current) {
        const previous = verifiedSource.current;
        if (
          previous &&
          (previous.account_id !== next.account_id ||
            previous.created_at_ms !== next.created_at_ms)
        )
          clearLogin();
        verifiedSource.current = {
          account_id: next.account_id,
          created_at_ms: next.created_at_ms,
        };
        setPreview(next);
      }
    } catch (cause) {
      if (run === generation.current) {
        setError(errorMessage(cause));
        setPreview(null);
      }
    } finally {
      if (run === generation.current) {
        pending.current = false;
        setBusy(false);
        setTransfer(false);
      }
    }
  };
  const restore = async () => {
    if (pending.current) return;
    pending.current = true;
    const run = generation.current;
    setBusy(true);
    setError("");
    try {
      setRestoring(true);
      const restored =
        source === "drive"
          ? await googleDrive.restore(
              connectionId,
              key,
              username.trim(),
              password,
            )
          : await recovery.restore(path, key, username.trim(), password);
      if (run !== generation.current) return;
      setResult(restored);
      setPassword("");
      setKey("");
      onRestored(restored.username);
    } catch (cause) {
      if (run === generation.current) setError(errorMessage(cause));
    } finally {
      if (run === generation.current) {
        setRestoring(false);
        pending.current = false;
        setBusy(false);
      }
    }
  };

  function changeOpen(next: boolean) {
    if (busy) return;
    setCancellation("");
    setOpen(next);
    if (!next) {
      resetArchive();
      setPath("");
      setDriveConnected(false);
      setArchives([]);
      setSelectedArchive("");
      setConnectionId(crypto.randomUUID());
    }
  }

  return (
    <Dialog open={open} onOpenChange={changeOpen}>
      <DialogTrigger asChild>
        <Button variant="outline" className="w-full">
          {t("recovery.restoreBackup")}
        </Button>
      </DialogTrigger>
      <DialogContent
        closeDisabled={busy}
        className="max-h-[min(43rem,calc(100vh-2rem))] max-w-lg overflow-y-auto"
      >
        <DialogHeader>
          <DialogTitle>{t("recovery.restoreBackup")}</DialogTitle>
          <DialogDescription>{t("recovery.restoreIntro")}</DialogDescription>
        </DialogHeader>
        <div className="space-y-4 text-sm">
          {!result && (
            <>
              <div className="space-y-2">
                <Label htmlFor="backup-source">{t("drive.source")}</Label>
                <AppSelect
                  id="backup-source"
                  className="w-full rounded-md border bg-background p-2"
                  disabled={busy}
                  value={source}
                  onChange={(event) => {
                    setSource(event.target.value);
                    setCompromised(false);
                    resetArchive();
                    setDownloaded(false);
                    setError("");
                    setDriveConnected(false);
                    setArchives([]);
                    setSelectedArchive("");
                  }}
                >
                  <option value="local">{t("drive.local")}</option>
                  <option value="drive">{t("drive.cloud")}</option>
                </AppSelect>
              </div>
              {open && source === "drive" && (
                <div className="space-y-2">
                  <GoogleDriveConnection
                    key={connectionId}
                    connectionId={connectionId}
                    disabled={busy}
                    onConnected={() => {
                      setCancellation("");
                      setDriveConnected(true);
                      void loadBackups();
                    }}
                    onDisconnected={() => {
                      generation.current++;
                      pending.current = false;
                      setDriveConnected(false);
                      setDownloaded(false);
                      resetArchive();
                      setArchives([]);
                      setSelectedArchive("");
                    }}
                  />
                  {driveConnected && (
                    <>
                      <Button
                        variant="outline"
                        size="sm"
                        disabled={busy}
                        onClick={() => void loadBackups()}
                      >
                        {listing ? t("drive.loading") : t("drive.load")}
                      </Button>
                      {archives.length > 0 ? (
                        <>
                          <Label htmlFor="drive-backup">
                            {t("drive.choose")}
                          </Label>
                          <AppSelect
                            id="drive-backup"
                            className="w-full rounded-md border bg-background p-2"
                            value={selectedArchive}
                            disabled={busy || listFailed}
                            onChange={(event) => {
                              setSelectedArchive(event.target.value);
                              setDownloaded(false);
                              resetArchive();
                            }}
                          >
                            {!selectedArchive && (
                              <option value="">{t("drive.choose")}</option>
                            )}
                            {archives.map((item) => (
                              <option key={item.id} value={item.id}>
                                {item.name} (
                                {(Number(item.size) / 1024 / 1024).toFixed(1)}{" "}
                                MB)
                              </option>
                            ))}
                          </AppSelect>
                        </>
                      ) : (
                        !busy &&
                        !listFailed && <p role="status">{t("drive.empty")}</p>
                      )}
                    </>
                  )}
                  {cancellation && <p role="status">{cancellation}</p>}
                  {transfer && (
                    <>
                      <p className="text-xs">{t("drive.cancelWarning")}</p>
                      <GoogleDriveProgress
                        operation="restore"
                        connectionId={connectionId}
                      />
                      <Button
                        variant="outline"
                        disabled={canceling}
                        onClick={async () => {
                          const run = ++generation.current;
                          setCanceling(true);
                          let failure = "";
                          try {
                            await googleDrive.disconnect(connectionId);
                          } catch (cause) {
                            failure = errorMessage(cause);
                          }
                          if (run !== generation.current) return;
                          setCanceling(false);
                          if (failure) {
                            setCancellation(failure);
                            // A rejected disconnect does not prove the original
                            // transfer stopped. Keep Cancel available for retry.
                            await activeDownload.current?.catch(() => {});
                            if (run !== generation.current) return;
                            pending.current = false;
                            setBusy(false);
                            setTransfer(false);
                            setDownloaded(false);
                            return;
                          }
                          pending.current = false;
                          setBusy(false);
                          setTransfer(false);
                          setDriveConnected(false);
                          setDownloaded(false);
                          setArchives([]);
                          setSelectedArchive("");
                          resetArchive();
                          setCancellation(failure || t("drive.cancelled"));
                          setConnectionId(crypto.randomUUID());
                        }}
                      >
                        {canceling ? t("common.loading") : t("drive.cancel")}
                      </Button>
                    </>
                  )}
                </div>
              )}
              {source === "local" && (
                <div className="space-y-2">
                  <Label htmlFor="restore-file">
                    {t("recovery.backupFile")}
                  </Label>
                  <Button
                    variant="secondary"
                    id="restore-file"
                    aria-label={[
                      t("recovery.chooseFile"),
                      path.split(/[\\/]/).pop(),
                    ]
                      .filter(Boolean)
                      .join(" ")}
                    aria-describedby={path ? "restore-path" : undefined}
                    title={path}
                    className="h-auto max-w-full whitespace-normal break-all"
                    onClick={() => void choose()}
                    disabled={busy}
                  >
                    {path
                      ? path.split(/[\\/]/).pop()
                      : t("recovery.chooseFile")}
                  </Button>
                  {path && (
                    <p
                      id="restore-path"
                      className="break-all text-xs text-muted-foreground"
                    >
                      {path}
                    </p>
                  )}
                </div>
              )}
              {(source === "local" ? !!path : !!selectedArchive) && (
                <div className="space-y-2">
                  <Label htmlFor="restore-key">
                    {t("recovery.recoveryKey")}
                  </Label>
                  <Input
                    id="restore-key"
                    data-testid="restore-key"
                    type="password"
                    aria-describedby="backup-key-hint"
                    autoComplete="off"
                    value={key}
                    disabled={busy}
                    onChange={(event) => {
                      if (preview) setError("");
                      clearLogin();
                      setKey(event.target.value);
                      setPreview(null);
                    }}
                  />
                  <p
                    id="backup-key-hint"
                    className="text-xs text-muted-foreground"
                  >
                    {t("recovery.restoreKeyHint")}{" "}
                    {preview && t("recovery.resetHint")}
                  </p>
                </div>
              )}
              {!preview && (
                <Button
                  data-testid="restore-inspect"
                  disabled={
                    (source === "drive"
                      ? !driveConnected || listFailed || !selectedArchive
                      : !path) ||
                    !key ||
                    busy
                  }
                  onClick={() => void inspect()}
                >
                  {busy && !listing && !choosing
                    ? transfer
                      ? t("drive.downloading")
                      : t("recovery.verifying")
                    : t("recovery.inspect")}
                </Button>
              )}
            </>
          )}
          {preview && !result && (
            <>
              <div
                data-testid="restore-preview"
                className="rounded-md border bg-muted/35 p-3 space-y-1"
              >
                <p tabIndex={-1} ref={stepHeading} className="font-medium">
                  {t("recovery.previewTitle")}
                </p>
                <p>
                  {t("recovery.snapshotDate", {
                    date: dateLabel(preview.created_at_ms),
                  })}
                </p>
                <p className="break-all font-mono text-xs">
                  {preview.account_id}
                </p>
                <p>
                  {t("recovery.previewCounts", {
                    messages: preview.messages,
                    channels: preview.channels,
                    files: preview.file_cards,
                  })}
                </p>
                <BackupContents preview={preview} />
                <p className="text-xs text-muted-foreground">
                  {t("recovery.newerMissing")}
                </p>
              </div>
              <label className="flex items-start gap-2 text-muted-foreground">
                <input
                  type="checkbox"
                  checked={compromised}
                  disabled={busy}
                  onChange={(event) => setCompromised(event.target.checked)}
                  className="mt-1 accent-signal"
                />
                {t("recovery.oldDeviceRisk")}
              </label>
              {compromised ? (
                <div
                  role="alert"
                  className="rounded-md border border-amber-500/40 bg-amber-500/5 p-3"
                >
                  <p>{t("recovery.compromiseWarning")}</p>
                  <Button
                    className="mt-3"
                    disabled={busy}
                    variant="secondary"
                    onClick={() => {
                      changeOpen(false);
                      setKey("");
                      setPassword("");
                      setPreview(null);
                      setResult(null);
                      onStartFresh();
                    }}
                  >
                    {t("recovery.startFresh")}
                  </Button>
                </div>
              ) : (
                <>
                  <div className="space-y-2">
                    <Label htmlFor="restore-username">
                      {t("login.username")}
                    </Label>
                    <Input
                      id="restore-username"
                      data-testid="restore-username"
                      autoComplete="username"
                      value={username}
                      disabled={busy}
                      onChange={(event) => setUsername(event.target.value)}
                    />
                  </div>
                  <div className="space-y-2">
                    <Label htmlFor="restore-password">
                      {t("recovery.newPassword")}
                    </Label>
                    <Input
                      id="restore-password"
                      data-testid="restore-password"
                      type="password"
                      aria-describedby="restore-password-hint"
                      autoComplete="new-password"
                      value={password}
                      disabled={busy}
                      onChange={(event) => setPassword(event.target.value)}
                    />
                    <p id="restore-password-hint" className="text-xs">
                      {t("login.passwordHint")}
                    </p>
                  </div>
                  <p className="text-xs text-muted-foreground">
                    {t("recovery.newDeviceNote")}
                  </p>
                  <Button
                    data-testid="restore-commit"
                    disabled={
                      busy ||
                      (source === "drive" && listFailed) ||
                      !username.trim() ||
                      password.length < 8
                    }
                    onClick={() => void restore()}
                  >
                    {restoring
                      ? t("recovery.restoring")
                      : t("recovery.restoreNow")}
                  </Button>
                </>
              )}
            </>
          )}
          {result && (
            <div
              role="status"
              className="space-y-2 rounded-md border border-signal/40 bg-signal/5 p-3"
            >
              <p tabIndex={-1} ref={stepHeading} className="font-medium">
                {t("recovery.restoreComplete")}
              </p>
              <p className="text-xs">
                {t("recovery.accountFingerprint")}:{" "}
                <span className="break-all font-mono">
                  {result.preview.account_id}
                </span>
              </p>
              <p className="text-xs">
                {t("recovery.deviceFingerprint")}:{" "}
                <span className="break-all font-mono">{result.device_id}</span>
              </p>
              <p className="text-xs">
                {t("recovery.previewCounts", {
                  messages: result.preview.messages,
                  channels: result.preview.channels,
                  files: result.preview.file_cards,
                })}
              </p>
              <BackupContents preview={result.preview} />
              <Button onClick={() => changeOpen(false)}>
                {t("recovery.signInNext")}
              </Button>
            </div>
          )}
          {error && (
            <p
              ref={errorLabel}
              tabIndex={-1}
              role="alert"
              className="text-destructive break-words"
            >
              {error}
            </p>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
