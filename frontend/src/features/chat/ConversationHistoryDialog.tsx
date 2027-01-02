import {
  concealmentKey,
  useConcealmentLookup,
} from "@/store/messageConcealment";
import { useAuth } from "@/store/auth";
import { HighlightedText } from "./HighlightedText";
import { useEffect, useMemo, useRef, useState } from "react";
import {
  FileX,
  History,
  Image as ImageIcon,
  Link as LinkIcon,
  Search,
  SearchX,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Badge } from "@/components/ui/badge";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { IdentityGlyph } from "@/components/identity";
import { chat } from "@/lib/api";
import { revealSavedAttachment, saveAttachment } from "@/lib/attachmentSave";
import {
  attachmentLabel,
  isDirectoryAttachment,
} from "@/lib/directoryAttachment";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  useSavedDownloads,
  useOriginals,
  withOriginal,
  originalLocationLabel,
} from "@/lib/savedDownloads";
import {
  useFileAvailability,
  watchFileAvailability,
  markUnavailableFileError,
} from "@/store/fileAvailability";
import { errorMessage } from "@/lib/error";
import { formatDay, formatTime, humanSize } from "@/lib/format";
import { renderWithMentions } from "@/lib/mentions";
import { useSettings } from "@/store/settings";
import { visibleUntil } from "@/store/chatExpiry";
import { useFavoriteClock } from "./favorites/useFavoriteClock";
import { categorize, matchesQuery } from "@/lib/conversationHistory";
import {
  convKey,
  fromHistoryItem,
  useChat,
  captureChatOwnership,
  type ChatMessage,
  type Conversation,
} from "@/store/chat";
import { MediaPreview } from "./MediaPreview";
import { fileGlyph } from "./mediaFile";
import {
  AttachmentTransferModeLabel,
  PostOfficeCustodyDeadline,
  ReceiveProgress,
} from "./ReceiveProgress";
import { ClearHistoryButton } from "./ClearHistoryButton";
import { messageSticker, messageSummary } from "@/lib/messagePresentation";
import { usePacks } from "@/store/packs";
import { MediaSticker } from "./stickers/MediaSticker";
import { CompatibilityNotice } from "./CompatibilityNotice";

function HistoryMedia({ message }: { message: ChatMessage }) {
  const packs = usePacks((s) => s.packs);
  const sticker = messageSticker(message, packs);
  const file = message.file!;
  return sticker?.media ? (
    <MediaSticker
      fileConv={file.fileConv}
      mime={file.mime}
      fallback={sticker.fallback}
      label={sticker.label}
      readOnly
    />
  ) : (
    <MediaPreview
      imageDimensions={file.imageDimensions}
      readOnly
      fileConv={file.fileConv}
      name={file.name}
      size={file.size}
      mime={file.mime}
    />
  );
}

// Local display remains capped at 500, independently of remote paging.
const FULL_HISTORY_LIMIT = 500;
const NO_HISTORY: ChatMessage[] = [];

/** Author + timestamp line shared by the text + link rows. */
function RowMeta({ m }: { m: ChatMessage }) {
  const { t } = useTranslation();
  return (
    <div className="mb-0.5 flex items-center gap-2 text-xs text-muted-foreground">
      <IdentityGlyph
        seed={m.fromMe ? "me" : m.who}
        size={16}
        className="shrink-0"
      />
      <span className="truncate font-medium text-foreground/70">
        {m.fromMe ? t("common.you") : m.who || t("common.unnamed")}
      </span>
      <span aria-hidden>·</span>
      <span className="shrink-0 font-mono">
        {formatDay(m.wallClock)} {formatTime(m.wallClock)}
      </span>
    </div>
  );
}

function EmptyTab({ icon, label }: { icon: React.ReactNode; label: string }) {
  return (
    <div className="flex flex-col items-center gap-2 py-10 text-center text-muted-foreground/70">
      {icon}
      <p className="text-sm">{label}</p>
    </div>
  );
}

export function ConversationHistoryDialog(props: {
  conversation: Conversation;
}) {
  const session = useAuth((s) => JSON.stringify([s.user?.id, s.generation]));
  return <SessionHistory key={session} {...props} />;
}
function SessionHistory({ conversation }: { conversation: Conversation }) {
  const { t } = useTranslation();
  const packs = usePacks((s) => s.packs);
  const ready = useChat((s) => s.ready);
  const [open, setOpen] = useState(false);
  const chatClock = useChat((s) => (open ? s.expiryNow : 0));
  const local = useSettings((s) => s.local);
  const [query, setQuery] = useState("");
  const [history, setHistory] = useState<{
    key: string;
    items: ChatMessage[];
    loading: boolean;
    error: string | null;
  } | null>(null);

  const [refresh, setRefresh] = useState(0);
  const [remote, setRemote] = useState<{
    status: string;
    interrupted?: boolean;
    cursor: string | null;
    busy: boolean;
    hasGaps: boolean;
  } | null>(null);
  const continuation = useRef<{
    channel: string;
    resume: boolean;
    cursor: string | null;
    hasGaps: boolean;
  } | null>(null);
  const requestRemote = useRef<((cursor: string | null) => void) | null>(null);
  useEffect(() => {
    if (
      !open ||
      conversation.kind === "account" ||
      continuation.current?.channel !== conversation.id
    ) {
      continuation.current = null;
      setRemote(null);
    }
    if (!open || !ready || conversation.kind === "account") return;
    const lease = captureChatOwnership();
    let alive = true;
    let busy = false;
    let hasGaps = continuation.current?.hasGaps ?? false;
    const request = async (cursor: string | null) => {
      if (busy || !alive || !lease.current()) return;
      busy = true;
      continuation.current = {
        channel: conversation.id,
        cursor,
        hasGaps,
        resume: true,
      };
      setRemote((previous) => ({
        status: previous?.status ?? "loading",
        cursor,
        busy: true,
        hasGaps,
      }));
      try {
        const page = await chat.fetchChannelHistoryPage(
          conversation.id,
          cursor,
        );
        if (!alive || !lease.current()) return;
        if (page.status === "blocked") hasGaps = true;
        else if (cursor === null && page.status === "page") hasGaps = false;
        continuation.current = {
          channel: conversation.id,
          resume: false,
          cursor: page.status === "reset" ? null : page.cursor,
          hasGaps,
        };
        setRemote({
          hasGaps,
          status: page.status,
          cursor: page.status === "reset" ? null : page.cursor,
          busy: false,
        });
        if (page.status === "page") setRefresh((value) => value + 1);
      } catch {
        if (alive && lease.current())
          setRemote({
            status: "offline",
            interrupted: true,
            cursor,
            busy: false,
            hasGaps,
          });
      } finally {
        busy = false;
      }
    };
    requestRemote.current = (cursor) => {
      void request(cursor);
    };
    if (!continuation.current || continuation.current.resume)
      void request(continuation.current?.cursor ?? null);
    return () => {
      alive = false;
      requestRemote.current = null;
    };
  }, [open, ready, conversation.kind, conversation.id]);

  const key = convKey(conversation);
  const owner = useAuth((s) => s.user?.id);
  const isConcealed = useConcealmentLookup();
  const view = history?.key === key ? history : null;
  const deadlines = useMemo(
    () =>
      open && view?.items
        ? view.items.map((row) => visibleUntil(row, local))
        : [],
    [open, view?.items, local],
  );
  const deadlineClock = useFavoriteClock(deadlines, false, () => open);
  const expiryNow = Math.max(chatClock, deadlineClock);
  const items = useMemo(
    () =>
      (view?.items ?? NO_HISTORY).filter(
        (m) =>
          visibleUntil(m, local) > expiryNow &&
          !isConcealed(concealmentKey(owner, key, m.id)),
      ),
    [view?.items, expiryNow, owner, key, isConcealed, local],
  );
  useEffect(() => {
    setHistory((previous) =>
      previous?.items.some((m) => visibleUntil(m, local) <= expiryNow)
        ? {
            ...previous,
            items: previous.items.filter(
              (m) => visibleUntil(m, local) > expiryNow,
            ),
          }
        : previous,
    );
  }, [expiryNow, local]);
  const loading = view?.loading ?? false;
  const error = view?.error ?? null;

  // Load the full conversation history when the dialog opens (and re-load if the active
  // conversation changed under it). Re-scoping is automatic: a new `key` re-runs this.
  useEffect(() => {
    if (!open) {
      setHistory(null);
      return;
    }
    if (!ready) return;
    const lease = captureChatOwnership();
    let alive = true;
    setHistory((previous) => ({
      key,
      items: previous?.key === key ? previous.items : NO_HISTORY,
      loading: true,
      error: null,
    }));
    const load =
      conversation.kind === "account"
        ? chat.ownerHistory(lease.owner!, conversation.id, FULL_HISTORY_LIMIT)
        : chat.channelHistory(conversation.id, FULL_HISTORY_LIMIT);
    load
      .then((hist) => {
        if (alive && lease.current())
          setHistory({
            key,
            items: hist.map(fromHistoryItem),
            loading: false,
            error: null,
          });
      })
      .catch((e) => {
        if (alive && lease.current())
          setHistory((previous) => ({
            key,
            items: previous?.key === key ? previous.items : NO_HISTORY,
            loading: false,
            error: errorMessage(e),
          }));
      });
    return () => {
      alive = false;
    };
  }, [open, ready, key, conversation.kind, conversation.id, refresh]);

  // Reset the search box each time the dialog opens / re-scopes.
  useEffect(() => {
    if (open) setQuery("");
  }, [open, key]);

  // Partition once; the per-tab arrays are newest-first (history is oldest-first).
  const {
    all,
    media: allMedia,
    files: allFiles,
    links: allLinks,
  } = useMemo(() => {
    const media: ChatMessage[] = [];
    const files: ChatMessage[] = [];
    const links: ChatMessage[] = [];
    for (const m of items) {
      const cat = categorize(m);
      if (cat === "media") media.push(m);
      else if (cat === "files") files.push(m);
      else if (cat === "links") links.push(m);
    }
    const newestFirst = (a: ChatMessage[]) => [...a].reverse();
    return {
      all: items,
      media: newestFirst(media),
      files: newestFirst(files),
      links: newestFirst(links),
    };
  }, [items]);
  const statuses = useFileAvailability((s) => s.statuses);
  const savedPaths = useSavedDownloads(open);
  const originals = useOriginals(open);
  const hasOriginal = (message: ChatMessage) =>
    message.fromMe &&
    !message.protection &&
    !message.recalled &&
    !!message.file &&
    originals.has(message.file.fileConv);
  const [fileError, setFileError] = useState<{
    id: string;
    message: string;
  } | null>(null);
  const fileAction = useRef<symbol | null>(null);
  useEffect(() => {
    setFileError(null);
    return () => {
      fileAction.current = null;
    };
  }, [open, key]);
  const reportFileFailure = (id: string) => {
    const action = Symbol();
    fileAction.current = action;
    setFileError(null);
    return (message: string) => {
      if (action === fileAction.current) setFileError({ id, message });
    };
  };
  const showOriginal = (id: string) => {
    const fail = reportFileFailure(id);
    return withOriginal(id, captureChatOwnership(), revealItemInDir, () =>
      fail(t("files.originalUnavailable")),
    );
  };
  const historyFileKeys = allFiles
    .map((m) => m.file?.fileConv)
    .filter((fileConv) => fileConv && !savedPaths[fileConv])
    .filter(Boolean)
    .join("|");
  useEffect(() => {
    if (!open) return;
    const stop = historyFileKeys
      .split("|")
      .filter(Boolean)
      .map(watchFileAvailability);
    return () => stop.forEach((unwatch) => unwatch());
  }, [open, historyFileKeys]);

  // Search every category without resubscribing to file status on each keystroke.
  const matches = (message: ChatMessage) => matchesQuery(message, query, packs);
  const media = query.trim() ? allMedia.filter(matches) : allMedia;
  const files = query.trim() ? allFiles.filter(matches) : allFiles;
  const links = query.trim() ? allLinks.filter(matches) : allLinks;
  const allFiltered = useMemo(
    () => all.filter((m) => matchesQuery(m, query, packs)),
    [all, query, packs],
  );

  const saveFile = async (file: NonNullable<ChatMessage["file"]>) => {
    const lease = captureChatOwnership();
    if (
      !lease.current() ||
      !useFileAvailability.getState().statuses[file.fileConv]?.ready
    )
      return;
    const fail = reportFileFailure(file.fileConv);
    try {
      await saveAttachment(file, lease, {
        mode: isDirectoryAttachment(file.mime) ? "default" : "as",
      });
    } catch (e) {
      if (lease.current() && markUnavailableFileError(file.fileConv, e)) return;
      if (lease.current()) fail(errorMessage(e));
    }
  };

  const revealFile = (file: NonNullable<ChatMessage["file"]>) => {
    const fail = reportFileFailure(file.fileConv);
    return revealSavedAttachment(file, captureChatOwnership(), (error) =>
      fail(errorMessage(error)),
    );
  };

  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          data-testid="conversation-history-trigger"
          title={t("history.trigger")}
          aria-label={t("history.trigger")}
          disabled={!ready}
        >
          <History className="h-4 w-4" />
        </Button>
      </DialogTrigger>
      <DialogContent frame="browser" data-testid="conversation-history-dialog">
        <DialogHeader>
          <div className="flex items-start justify-between gap-3 pr-6">
            <div className="min-w-0">
              <DialogTitle>{t("history.title")}</DialogTitle>
              <DialogDescription>
                {t("history.description", { name: conversation.name })}{" "}
                {t("history.localScope", { count: FULL_HISTORY_LIMIT })}
              </DialogDescription>
            </div>
            {/* Clearing wipes this conversation's local history; close this dialog after. */}
            <ClearHistoryButton
              withLabel
              onCleared={() => {
                setHistory(null);
                setOpen(false);
              }}
            />
          </div>
        </DialogHeader>

        {conversation.kind !== "account" && remote && (
          <div className="flex items-center gap-2 text-xs text-muted-foreground">
            <span role="status">
              {!ready && (remote.busy || remote.interrupted)
                ? t("history.remotePaused")
                : remote.busy
                  ? t("common.loading")
                  : t(
                      `history.remote_${remote.hasGaps && remote.status === "page" ? "blocked" : remote.status}`,
                    )}
            </span>
            {remote.status !== "loading" &&
              remote.status !== "unsupported" &&
              (remote.cursor !== null ||
                remote.status !== "page" ||
                remote.hasGaps) && (
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={!ready || remote.busy}
                  onClick={() => requestRemote.current?.(remote.cursor)}
                >
                  {t(
                    remote.cursor !== null &&
                      (remote.status === "page" || remote.status === "blocked")
                      ? "history.loadOlder"
                      : remote.hasGaps && remote.cursor === null
                        ? "history.retryRecent"
                        : "history.retryRemote",
                  )}
                </Button>
              )}
          </div>
        )}
        {conversation.kind !== "account" &&
          remote?.status === "unsupported" && (
            <CompatibilityNotice
              testId="history-compatibility-notice"
              message={t("history.remote_unsupported")}
              help={t("createChannel.compatibilityHelp")}
              refreshLabel={t("history.retryRemote")}
              chooseLabel={t("createChannel.checkForUpdate")}
              onRefresh={() => requestRemote.current?.(null)}
              onChoose={() =>
                window.dispatchEvent(new Event("mesh-talk:open-about"))
              }
            />
          )}
        {error && (
          <div role="alert" className="text-xs text-destructive break-words">
            {error}{" "}
            <Button
              variant="outline"
              size="sm"
              disabled={!ready || loading}
              onClick={() => setRefresh((n) => n + 1)}
            >
              {t("common.retry")}
            </Button>
          </div>
        )}

        <Tabs defaultValue="all" className="w-full">
          <TabsList className="grid w-full grid-cols-4">
            <TabsTrigger value="all" data-testid="history-tab-all">
              {t("history.tabAll")}
              <Badge className="ml-1.5 bg-muted text-muted-foreground">
                {allFiltered.length}
              </Badge>
            </TabsTrigger>
            <TabsTrigger value="media" data-testid="history-tab-media">
              {t("history.tabMedia")}
              <Badge className="ml-1.5 bg-muted text-muted-foreground">
                {media.length}
              </Badge>
            </TabsTrigger>
            <TabsTrigger value="files" data-testid="history-tab-files">
              {t("history.tabFiles")}
              <Badge className="ml-1.5 bg-muted text-muted-foreground">
                {files.length}
              </Badge>
            </TabsTrigger>
            <TabsTrigger value="links" data-testid="history-tab-links">
              {t("history.tabLinks")}
              <Badge className="ml-1.5 bg-muted text-muted-foreground">
                {links.length}
              </Badge>
            </TabsTrigger>
          </TabsList>

          {(loading || !ready) && (
            <p
              role="status"
              className="py-8 text-center text-sm text-muted-foreground"
            >
              {t(ready ? "common.loading" : "history.localPaused")}
            </p>
          )}

          <div className="sticky top-0 z-10 mb-2 bg-popover py-1">
            <Search className="pointer-events-none absolute left-3 top-1/2 h-4 w-4 -translate-y-1/2 text-muted-foreground" />
            <Input
              data-testid="history-search-input"
              placeholder={t("history.searchPlaceholder")}
              type="search"
              autoComplete="off"
              spellCheck={false}
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              className="pl-9"
              aria-label={t("history.searchPlaceholder")}
            />
          </div>
          <div
            aria-busy={loading}
            className="mt-2 max-h-[60vh] overflow-y-auto overscroll-contain scroll-pt-12 pr-0.5"
          >
            {/* All — searchable chronological list */}
            <TabsContent value="all" className="space-y-1">
              {(loading || error) && !all.length ? null : all.length === 0 ? (
                <EmptyTab
                  icon={<History className="h-7 w-7" />}
                  label={t("history.emptyAll")}
                />
              ) : allFiltered.length === 0 ? (
                <EmptyTab
                  icon={<SearchX className="h-7 w-7" />}
                  label={t("history.noMatches")}
                />
              ) : (
                allFiltered.map((m, i) => (
                  <div
                    key={m.id ?? i}
                    data-testid="history-row"
                    className="rounded-lg px-2.5 py-2 hover:bg-accent/50"
                  >
                    <RowMeta m={m} />
                    <div className="break-words text-sm text-foreground/90">
                      {m.file && categorize(m) === "media" ? (
                        // Images/videos render like the chat (no filename), but read-only.
                        <div className="mt-1 max-w-[16rem]">
                          <HistoryMedia message={m} />
                          {messageSticker(m, packs) && (
                            <p className="mt-2 text-xs text-muted-foreground">
                              {messageSummary(m, t, packs)}
                            </p>
                          )}
                        </div>
                      ) : m.file ? (
                        <span className="inline-flex items-center gap-1.5">
                          {fileGlyph(m.file.name, m.file.mime)}
                          <HighlightedText
                            text={attachmentLabel(
                              m.file.name,
                              m.file.mime,
                              m.file,
                              t("message.sticker"),
                            )}
                            term={query}
                          />
                        </span>
                      ) : (
                        <HighlightedText
                          text={messageSummary(m, t, packs)}
                          term={query}
                        />
                      )}
                    </div>
                  </div>
                ))
              )}
            </TabsContent>

            {/* Media — grid of image/video thumbnails (lazy bytes via MediaPreview) */}
            <TabsContent value="media">
              {(loading || error) && !media.length ? null : media.length ===
                0 ? (
                <EmptyTab
                  icon={<ImageIcon className="h-7 w-7" />}
                  label={t(
                    query.trim() ? "history.noMatches" : "history.emptyMedia",
                  )}
                />
              ) : (
                <div className="grid grid-cols-3 gap-2 sm:grid-cols-4">
                  {media.map(
                    (m, i) =>
                      m.file && (
                        <div
                          key={m.id ?? i}
                          data-testid="history-media-item"
                          className={
                            messageSticker(m, packs)
                              ? "flex aspect-square items-center justify-center overflow-hidden rounded-lg bg-muted/20 p-2 [&_img]:max-h-full [&_img]:object-contain"
                              : "aspect-square overflow-hidden rounded-lg border bg-muted/40 [&_img]:h-full [&_img]:rounded-none [&_img]:object-cover [&_video]:h-full"
                          }
                          title={attachmentLabel(
                            m.file.name,
                            m.file.mime,
                            m.file,
                            t("message.sticker"),
                          )}
                        >
                          <HistoryMedia message={m} />
                        </div>
                      ),
                  )}
                </div>
              )}
            </TabsContent>

            {/* Files — non-media file list with a Save action */}
            <TabsContent value="files" className="space-y-1">
              {(loading || error) && !files.length ? null : files.length ===
                0 ? (
                <EmptyTab
                  icon={<FileX className="h-7 w-7" />}
                  label={t(
                    query.trim() ? "history.noMatches" : "history.emptyFiles",
                  )}
                />
              ) : (
                files.map(
                  (m, i) =>
                    m.file && (
                      <div
                        key={m.id ?? i}
                        data-testid="history-file-item"
                        className="flex items-center gap-2 rounded-lg px-2.5 py-2 hover:bg-accent/50"
                      >
                        {fileGlyph(m.file.name, m.file.mime)}
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-sm">
                            {attachmentLabel(
                              m.file.name,
                              m.file.mime,
                              m.file,
                              t("message.sticker"),
                            )}
                          </div>
                          <div className="flex items-center gap-2 text-xs text-muted-foreground">
                            <span className="font-mono">
                              {humanSize(m.file.size)}
                            </span>
                            <span aria-hidden>·</span>
                            <span>{formatDay(m.wallClock)}</span>
                          </div>
                          {fileError?.id === m.file.fileConv && (
                            <div
                              role="alert"
                              className="break-words text-xs text-destructive"
                            >
                              {fileError.message}
                            </div>
                          )}
                          <AttachmentTransferModeLabel
                            mode={
                              m.file.transferMode ??
                              statuses[m.file.fileConv]?.transfer_mode
                            }
                          />
                          {!savedPaths[m.file.fileConv] &&
                            !statuses[m.file.fileConv]?.ready && (
                              <PostOfficeCustodyDeadline
                                status={statuses[m.file.fileConv]}
                              />
                            )}
                          {!savedPaths[m.file.fileConv] && (
                            <ReceiveProgress
                              status={statuses[m.file.fileConv]}
                            />
                          )}
                        </div>
                        <Button
                          size="sm"
                          variant="secondary"
                          className="h-7"
                          disabled={
                            !hasOriginal(m) &&
                            !savedPaths[m.file.fileConv] &&
                            !statuses[m.file.fileConv]?.ready
                          }
                          onClick={() =>
                            void (hasOriginal(m)
                              ? showOriginal(m.file!.fileConv)
                              : savedPaths[m.file!.fileConv]
                                ? revealFile(m.file!)
                                : saveFile(m.file!))
                          }
                        >
                          {hasOriginal(m)
                            ? t(originalLocationLabel())
                            : savedPaths[m.file.fileConv]
                              ? t("files.reveal")
                              : t("common.save")}
                        </Button>
                      </div>
                    ),
                )
              )}
            </TabsContent>

            {/* Links — messages containing URLs, linkified (opened in the OS browser) */}
            <TabsContent value="links" className="space-y-1">
              {(loading || error) && !links.length ? null : links.length ===
                0 ? (
                <EmptyTab
                  icon={<LinkIcon className="h-7 w-7" />}
                  label={t(
                    query.trim() ? "history.noMatches" : "history.emptyLinks",
                  )}
                />
              ) : (
                links.map((m, i) => (
                  <div
                    key={m.id ?? i}
                    data-testid="history-link-item"
                    className="rounded-lg px-2.5 py-2 hover:bg-accent/50"
                  >
                    <RowMeta m={m} />
                    <p className="break-words text-sm text-foreground/90">
                      {renderWithMentions(m.text)}
                    </p>
                  </div>
                ))
              )}
            </TabsContent>
          </div>
        </Tabs>
      </DialogContent>
    </Dialog>
  );
}
