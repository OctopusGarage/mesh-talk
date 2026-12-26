import { voiceMessage } from "@/lib/voiceMessage";
import { useAuth } from "@/store/auth";
import {
  concealmentKey,
  useConcealmentLookup,
} from "@/store/messageConcealment";
import { createAttachmentDecision } from "./attachments/attachmentDecision";
import { open as openDialog } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Download, ExternalLink, FolderOpen, Search, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Badge } from "@/components/ui/badge";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { IdentityGlyph } from "@/components/identity";
import { chat, settings as settingsApi } from "@/lib/api";
import {
  retryAutomaticDownload,
  useAutomaticDownloads,
} from "@/lib/automaticDownloads";
import { revealSavedAttachment, saveAttachment } from "@/lib/attachmentSave";
import { attachmentLabel } from "@/lib/directoryAttachment";
import { useSavedDownloads, manualRecovery } from "@/lib/savedDownloads";
import { errorMessage } from "@/lib/error";
import { humanSize } from "@/lib/format";
import { useChat, captureChatOwnership } from "@/store/chat";
import {
  useFileAvailability,
  watchFileAvailability,
  refreshFileAvailability,
  markUnavailableFileError,
} from "@/store/fileAvailability";
import { TransferBar } from "./TransferBar";
import {
  AttachmentTransferModeLabel,
  PostOfficeCustodyDeadline,
  ReceiveProgress,
} from "./ReceiveProgress";
import { fileGlyph } from "./mediaFile";

const NO_FAILURES: ReturnType<
  typeof useAutomaticDownloads.getState
>["failures"] = {};
const NO_STATUSES: ReturnType<typeof useFileAvailability.getState>["statuses"] =
  {};

const filters = [
  "allFiles",
  "pendingFiles",
  "failedFiles",
  "savedFiles",
] as const;

export function FilesTray({
  navigation = false,
  compact = false,
}: {
  navigation?: boolean;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  // Images sent as media appear inline automatically. Files, folders and videos
  // can require approval, so keep them discoverable in the Received files tray.
  const incoming = useChat((s) => s.incomingFiles);
  const localUser = useAuth((s) => s.user?.id);
  const concealed = useConcealmentLookup();
  const files = useMemo(
    () =>
      incoming.filter(
        (f) =>
          (!f.media || !f.mime.startsWith("image/")) &&
          !voiceMessage(f) &&
          !concealed(concealmentKey(localUser, f.conversationKey, f.messageId)),
      ),
    [incoming, localUser, concealed],
  );
  const [filter, setFilter] = useState<(typeof filters)[number]>("allFiles");
  const searchInput = useRef<HTMLInputElement>(null);
  const [query, setQuery] = useState("");
  const clearFilters = () => {
    setQuery("");
    setFilter("allFiles");
    searchInput.current?.focus();
  };
  const automaticSaving = useAutomaticDownloads((s) =>
    open ? s.saving : null,
  );
  const downloadFailures = useAutomaticDownloads((s) =>
    open ? s.failures : NO_FAILURES,
  );
  const trayGeneration = useRef(0);
  const [saveFailures, setSaveFailures] = useState<Record<string, string>>({});
  const session = useAuth((s) => s.generation);
  const [failureOwner, setFailureOwner] = useState(session);
  if (session !== failureOwner) {
    setFailureOwner(session);
    setSaveFailures({});
  }
  const forgetFailure = (id: string) =>
    setSaveFailures((previous) => {
      if (!(id in previous)) return previous;
      const next = { ...previous };
      delete next[id];
      return next;
    });
  const [savingFile, setSavingFile] = useState<string | null>(null);
  const visibleFiles = useMemo(() => {
    if (!open) return [];
    const search = query.trim().toLocaleLowerCase();
    return search
      ? files.filter((f) =>
          `${f.name} ${f.fromName}`.toLocaleLowerCase().includes(search),
        )
      : files;
  }, [open, files, query]);
  // Saved destinations survive restart, so rows reveal the local copy after chunks are pruned.
  const savedPaths = useSavedDownloads(open);
  const visibleFileKeys = visibleFiles
    .filter((file) => !savedPaths[file.fileConv])
    .map((file) => file.fileConv)
    .join("|");
  const statuses = useFileAvailability((s) =>
    open ? s.statuses : NO_STATUSES,
  );
  useEffect(() => {
    if (!open) return;
    const stop = visibleFileKeys
      .split("|")
      .filter(Boolean)
      .map((fileConv) => watchFileAvailability(fileConv));
    return () => stop.forEach((unwatch) => unwatch());
  }, [open, visibleFileKeys]);
  // Watch the whole search result so changes can move rows into the active filter.
  const pendingFiles = visibleFiles.filter(
    ({ fileConv }) =>
      !savedPaths[fileConv] &&
      !statuses[fileConv]?.unavailable &&
      !statuses[fileConv]?.ready &&
      statuses[fileConv]?.consent === "pending",
  );
  const failedFiles = visibleFiles.filter(
    ({ fileConv }) =>
      !savedPaths[fileConv] &&
      !!(downloadFailures[fileConv] || saveFailures[fileConv]),
  );
  const savedFiles = visibleFiles.filter(
    ({ fileConv }) => !!savedPaths[fileConv],
  );
  const groups = {
    allFiles: visibleFiles,
    pendingFiles,
    failedFiles,
    savedFiles,
  };
  const results = groups[filter];
  const dismissFile = useChat((s) => s.dismissFile);
  const [actionError, setActionError] = useState<string | null>(null);
  const presentation = trayGeneration.current;
  const setError = (message: string) => {
    if (presentation === trayGeneration.current) setActionError(message);
  };
  const submitDecision = createAttachmentDecision({
    captureOwnership: captureChatOwnership,
    decideAttachment: chat.decideAttachment,
    refreshAvailability: refreshFileAvailability,
    getStatus: (id) => useFileAvailability.getState().statuses[id],
    reportError: (error) =>
      setError(t("files.approvalFailed", { error: errorMessage(error) })),
  });

  const [deciding, setDeciding] = useState(false);
  async function decide(fileConv: string, accept: boolean) {
    if (deciding) return;
    setActionError(null);
    setDeciding(true);
    try {
      await submitDecision(fileConv, accept);
    } finally {
      setDeciding(false);
    }
  }

  // Remembered default download folder ("" = use the OS Downloads folder). Loaded on open, kept as
  // a primitive (memory: zustand selectors returning fresh objects can black-screen).
  const [downloadDir, setDownloadDir] = useState("");
  const [folderLoaded, setFolderLoaded] = useState(false);
  const [folderError, setFolderError] = useState<string | null>(null);
  const [folderOpenError, setFolderOpenError] = useState<string | null>(null);
  const [openingDir, setOpeningDir] = useState(false);
  const folderRequest = useRef(0);
  const loadDir = useCallback(async () => {
    const lease = captureChatOwnership();
    if (!lease.current()) return;
    const request = ++folderRequest.current;
    const current = () => request === folderRequest.current && lease.current();
    setFolderLoaded(false);
    setFolderError(null);
    setFolderOpenError(null);
    try {
      const settings = await settingsApi.get();
      if (!current()) return;
      setDownloadDir(settings.download_dir);
      setFolderLoaded(true);
    } catch (e) {
      if (current()) setFolderError(errorMessage(e));
    }
  }, []);
  useEffect(() => {
    if (!open) return;
    void loadDir();
    return () => {
      folderRequest.current = folderRequest.current + 1;
    };
  }, [open, loadDir]);

  // Pick (and persist) the remembered default download folder.
  const chooseDir = async () => {
    const lease = captureChatOwnership();
    if (!lease.current()) return;
    try {
      setActionError(null);
      const dir = await openDialog({
        directory: true,
        defaultPath: downloadDir || undefined,
      });
      if (lease.current() && typeof dir === "string") {
        if (!lease.current()) return;
        await settingsApi.update({ download_dir: dir });
        if (lease.current()) {
          folderRequest.current++;
          setDownloadDir(dir);
          setFolderLoaded(true);
          setFolderError(null);
          setFolderOpenError(null);
        }
      }
    } catch (e) {
      if (lease.current())
        setError(t("files.couldntSave", { error: errorMessage(e) }));
    }
  };

  const openDownloadDir = async () => {
    const lease = captureChatOwnership();
    if (!lease.current() || !folderLoaded || folderError || openingDir) return;
    setOpeningDir(true);
    setFolderOpenError(null);
    try {
      const dir = downloadDir || (await chat.defaultDownloadDir());
      if (!lease.current()) return;
      if (!dir) {
        setFolderOpenError(t("files.folderUnknown"));
        return;
      }
      await chat.openDownloadDir(lease.owner!);
    } catch (e) {
      if (lease.current())
        setFolderOpenError(t("files.couldntOpen", { error: errorMessage(e) }));
    } finally {
      setOpeningDir(false);
    }
  };

  // Always-prompt "Save as…" override; the dialog opens at the Downloads folder.
  const saveAs = async (
    fileConv: string,
    name: string,
    mime: string,
    size: number,
    media: boolean,
  ) => {
    const lease = captureChatOwnership();
    if (
      !lease.current() ||
      savingFile !== null ||
      !useFileAvailability.getState().statuses[fileConv]?.ready
    )
      return;
    searchInput.current?.focus();
    try {
      setSavingFile(fileConv);
      const saved = await saveAttachment(
        { fileConv, name, mime, size, media },
        lease,
        {
          mode: "as",
        },
      );
      if (saved && lease.current()) forgetFailure(fileConv);
    } catch (e) {
      if (lease.current() && markUnavailableFileError(fileConv, e)) return;
      if (
        lease.current() &&
        useChat
          .getState()
          .incomingFiles.some((file) => file.fileConv === fileConv)
      ) {
        const reason = errorMessage(e);
        setSaveFailures((previous) => ({ ...previous, [fileConv]: reason }));
      }
    } finally {
      setSavingFile(null);
    }
  };

  const reveal = (file: Parameters<typeof revealSavedAttachment>[0]) =>
    revealSavedAttachment(file, captureChatOwnership(), (error) =>
      setError(t("files.couldntOpen", { error: errorMessage(error) })),
    );

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setOpen(next);
        if (!next) {
          setQuery("");
          trayGeneration.current++;
          setActionError(null);
          setFilter("allFiles");
        }
      }}
    >
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          data-testid="sidebar-action-files"
          title={t("files.received")}
          aria-label={t("files.received")}
          className={
            navigation
              ? "relative min-h-11 min-w-0 w-full justify-start gap-1.5 px-1 text-[13px] text-muted-foreground hover:text-foreground"
              : "relative h-9 w-9 shrink-0 p-0 text-muted-foreground"
          }
        >
          <Download className="h-4 w-4 shrink-0" />
          <span
            className={
              navigation ? "sidebar-tool-label min-w-0 truncate" : "sr-only"
            }
          >
            {t(compact ? "files.shortLabel" : "files.received")}
          </span>
          {files.length > 0 && (
            <Badge
              className={
                navigation
                  ? "ml-auto h-5 min-w-5 justify-center bg-muted px-1.5 text-muted-foreground"
                  : "absolute -right-0.5 -top-0.5 h-4 min-w-4 justify-center bg-primary px-1 text-primary-foreground"
              }
            >
              {compact && files.length > 999 ? "999+" : files.length}
            </Badge>
          )}
        </Button>
      </DialogTrigger>
      <DialogContent
        frame="browser"
        className="flex flex-col gap-0 overflow-clip p-0"
        data-testid="files-tray"
      >
        <DialogHeader className="border-b px-6 pb-5 pt-6 pr-14">
          <DialogTitle>{t("files.received")}</DialogTitle>
          <DialogDescription>{t("files.description")}</DialogDescription>
        </DialogHeader>
        <div className="flex flex-wrap items-center gap-3 border-b px-6 py-3">
          <div className="relative min-w-40 flex-1">
            <Search
              className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground"
              aria-hidden="true"
            />
            <Input
              ref={searchInput}
              data-testid="files-search"
              type="search"
              autoComplete="off"
              spellCheck={false}
              value={query}
              onChange={(event) => setQuery(event.target.value)}
              placeholder={t("files.searchPlaceholder")}
              aria-label={t("files.searchPlaceholder")}
              className="h-9 pl-9"
            />
          </div>
          <button
            type="button"
            onClick={() => void chooseDir()}
            title={
              folderLoaded && downloadDir
                ? downloadDir
                : t("files.chooseFolder")
            }
            className="group flex min-h-9 min-w-0 max-w-full items-center gap-2 rounded-md px-2 text-xs text-muted-foreground hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <FolderOpen className="h-4 w-4 shrink-0" />
            <span className="max-w-44 truncate [overflow-wrap:anywhere] group-focus-visible:whitespace-normal">
              {folderError
                ? t("files.folderUnknown")
                : folderLoaded
                  ? downloadDir || t("files.noDefaultFolder")
                  : t("common.loading")}
            </span>
          </button>
          <Button
            type="button"
            size="sm"
            variant="secondary"
            data-testid="files-open-folder"
            disabled={!folderLoaded || !!folderError || openingDir}
            onClick={() => void openDownloadDir()}
            className="h-9 shrink-0 gap-1.5"
          >
            <ExternalLink className="h-3.5 w-3.5" aria-hidden="true" />
            {t("files.openFolder")}
          </Button>
        </div>
        {folderError && (
          <div
            role="alert"
            data-testid="files-folder-error"
            className="flex items-center justify-between gap-3 border-b px-6 py-2 text-xs text-destructive"
          >
            <span>{t("files.folderLoadFailed", { error: folderError })}</span>
            <button
              type="button"
              onClick={() => void loadDir()}
              className="shrink-0 font-medium underline underline-offset-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("contactVisibility.retry")}
            </button>
          </div>
        )}
        {folderOpenError && (
          <div
            role="alert"
            data-testid="files-open-folder-error"
            className="border-b px-6 py-2 text-xs text-destructive"
          >
            {folderOpenError}
          </div>
        )}
        {actionError && (
          <div
            role="alert"
            className="flex items-center justify-between gap-2 border-b px-6 py-2 text-xs text-destructive"
          >
            <span className="max-h-20 overflow-auto [overflow-wrap:anywhere]">
              {actionError}
            </span>
            <Button
              size="sm"
              variant="ghost"
              onClick={() => setActionError(null)}
            >
              {t("common.dismiss")}
            </Button>
          </div>
        )}
        {files.length > 0 && (
          <div className="flex flex-wrap gap-1 border-b px-6 py-2">
            {filters.map((name) => (
              <Button
                key={name}
                variant={filter === name ? "secondary" : "ghost"}
                size="sm"
                aria-pressed={filter === name}
                onClick={() => setFilter(name)}
                className="gap-2 text-xs"
              >
                {t(`files.${name}`)}{" "}
                <span className="tabular-nums text-muted-foreground">
                  {groups[name].length}
                </span>
              </Button>
            ))}
            {results.length > 0 && (query || filter !== "allFiles") && (
              <Button size="sm" variant="link" onClick={clearFilters}>
                {t("common.clear")}
              </Button>
            )}
          </div>
        )}
        {files.length === 0 ? (
          <div className="flex flex-1 flex-col items-center justify-center gap-3 px-6 py-8 text-center">
            <Download className="h-8 w-8 text-muted-foreground/40" />
            <p className="text-sm text-muted-foreground">
              {t("files.nothingReceived")}
            </p>
          </div>
        ) : results.length === 0 ? (
          <div className="flex flex-1 items-center justify-center px-6 py-8 text-center text-sm text-muted-foreground">
            <span role="status">{t("files.noMatches")}</span>
            <Button variant="link" size="sm" onClick={clearFilters}>
              {t("common.clear")}
            </Button>
          </div>
        ) : (
          <div className="min-h-0 overflow-y-auto px-4 py-2">
            {results.map((f) => (
              <div
                key={f.fileConv}
                className="rounded-lg px-2 py-3 hover:bg-accent/50"
              >
                <div className="flex items-center gap-2">
                  {fileGlyph(f.name, f.mime)}
                  <div className="min-w-0 flex-1">
                    <div className="text-sm font-medium [overflow-wrap:anywhere]">
                      {attachmentLabel(f.name, f.mime, f, t("message.sticker"))}
                    </div>
                    <div className="flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
                      <IdentityGlyph
                        seed={f.fromName}
                        size={14}
                        className="shrink-0"
                        title={f.fromName}
                      />
                      <span className="truncate">{f.fromName}</span>
                      <span aria-hidden>·</span>
                      <span className="shrink-0 font-mono">
                        {humanSize(f.size)}
                      </span>
                    </div>
                    {savedPaths[f.fileConv] && (
                      <div
                        className="select-text text-[11px] text-muted-foreground [overflow-wrap:anywhere]"
                        title={savedPaths[f.fileConv]}
                      >
                        {t("files.savedTo", { path: savedPaths[f.fileConv] })}
                      </div>
                    )}
                  </div>
                  {savedPaths[f.fileConv] ? (
                    <Button
                      size="sm"
                      variant="secondary"
                      className="min-h-9"
                      // Title shows WHERE it was saved; click reveals it in the file manager.
                      title={t("files.savedTo", {
                        path: savedPaths[f.fileConv],
                      })}
                      onClick={() => {
                        setActionError(null);
                        void reveal(f);
                      }}
                    >
                      <FolderOpen className="h-3.5 w-3.5" />
                      {t("files.reveal")}
                    </Button>
                  ) : statuses[f.fileConv]?.unavailable ||
                    statuses[f.fileConv]?.consent === "pending" ||
                    statuses[f.fileConv]?.consent ===
                      "declined" ? null : f.media ||
                    manualRecovery(f.fileConv) ? (
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={
                        savingFile !== null || !statuses[f.fileConv]?.ready
                      }
                      onClick={() =>
                        void saveAs(f.fileConv, f.name, f.mime, f.size, f.media)
                      }
                    >
                      {t("common.save")}
                    </Button>
                  ) : (
                    <Button
                      size="sm"
                      variant="secondary"
                      className="min-h-9"
                      disabled={
                        !downloadFailures[f.fileConv] ||
                        savingFile !== null ||
                        automaticSaving === f.fileConv
                      }
                      onClick={() => {
                        if (filter === "failedFiles")
                          searchInput.current?.focus();
                        retryAutomaticDownload(f.fileConv);
                      }}
                    >
                      {t(
                        downloadFailures[f.fileConv]
                          ? "contactVisibility.retry"
                          : "common.loading",
                      )}
                    </Button>
                  )}
                  <button
                    onClick={() => {
                      searchInput.current?.focus();
                      forgetFailure(f.fileConv);
                      dismissFile(f.fileConv);
                    }}
                    type="button"
                    title={t("common.dismiss")}
                    aria-label={t("common.dismiss")}
                    className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11"
                  >
                    <X className="h-3.5 w-3.5" />
                  </button>
                </div>
                {!savedPaths[f.fileConv] &&
                  (saveFailures[f.fileConv] ||
                    downloadFailures[f.fileConv]) && (
                    <div
                      role="alert"
                      className="mt-1 pl-6 text-xs text-destructive"
                    >
                      {t("files.couldntSave", {
                        error:
                          saveFailures[f.fileConv] ||
                          downloadFailures[f.fileConv],
                      })}
                    </div>
                  )}
                {!savedPaths[f.fileConv] && downloadFailures[f.fileConv] && (
                  <button
                    type="button"
                    disabled={
                      !statuses[f.fileConv]?.ready || savingFile !== null
                    }
                    onClick={() =>
                      void saveAs(f.fileConv, f.name, f.mime, f.size, f.media)
                    }
                    className="mt-1 pl-6 text-xs text-muted-foreground hover:text-foreground hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-not-allowed disabled:opacity-40"
                  >
                    {t("files.saveAs")}
                  </button>
                )}
                <AttachmentTransferModeLabel
                  mode={statuses[f.fileConv]?.transfer_mode}
                />
                {!savedPaths[f.fileConv] && !statuses[f.fileConv]?.ready && (
                  <PostOfficeCustodyDeadline status={statuses[f.fileConv]} />
                )}
                {!savedPaths[f.fileConv] && (
                  <ReceiveProgress status={statuses[f.fileConv]} />
                )}
                {!savedPaths[f.fileConv] &&
                  !statuses[f.fileConv]?.ready &&
                  !statuses[f.fileConv]?.unavailable &&
                  statuses[f.fileConv]?.consent && (
                    <div className="mt-2 flex flex-wrap gap-2 pl-6">
                      {statuses[f.fileConv]?.consent !== "accepted" && (
                        <Button
                          disabled={deciding}
                          size="sm"
                          onClick={() => {
                            searchInput.current?.focus();
                            void decide(f.fileConv, true);
                          }}
                        >
                          {t("files.approve")}
                        </Button>
                      )}
                      {statuses[f.fileConv]?.consent !== "declined" && (
                        <Button
                          disabled={deciding}
                          size="sm"
                          variant="outline"
                          onClick={() => {
                            searchInput.current?.focus();
                            void decide(f.fileConv, false);
                          }}
                        >
                          {t(
                            statuses[f.fileConv]?.consent === "pending"
                              ? "files.decline"
                              : "files.stopReceiving",
                          )}
                        </Button>
                      )}
                    </div>
                  )}
                <TransferBar transferKey={f.fileConv} />
              </div>
            ))}
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
