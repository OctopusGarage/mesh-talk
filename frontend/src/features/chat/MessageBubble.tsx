import { stickerPackId } from "@/lib/stickerPacks";
import { StickerPackDialog } from "./StickerPackDialog";
import { useSettings } from "@/store/settings";
import { profile, profileLabel } from "./translationSession";
import { CompareDialog, ComparisonResults } from "./TranslationComparison";
import { languageName, translationRestricted } from "./translationQueue";
import {
  useComparison,
  useMessageTranslation,
} from "./useConversationTranslation";
import { isGroupOperationComplete } from "@/store/accountGroupOperations";
import { PersonalDownload } from "./PersonalTransfer";
import { visibleRelayNotice } from "./attachmentCustody";
import { ForwardDialog, ReactionSummaryDialog } from "./chatViews";
import { MessageStickerActions } from "./PersonalStickerActions";
import { decodeCodeBlock } from "@/lib/codeBlock";
import {
  DEFAULT_CHAT_LAYOUT,
  chatTextClass,
  type ChatLayout,
} from "@/lib/chatLayout";
import { CodeBlockView } from "./CodeBlockView";
import { canForward } from "./forwarding/selection";
import { ForwardedRecordPreview } from "./forwarding/ForwardedRecordPreview";
import { isForwardedRecord } from "@/lib/forwardedRecord";
import { invoke } from "@tauri-apps/api/core";
import { HardDrive } from "lucide-react";
import { canCollect, selectionSource } from "./favorites/selection";
import { ProtectedMessage } from "./ProtectedMessage";
import {
  retryAutomaticDownload,
  useAutomaticDownloads,
} from "@/lib/automaticDownloads";
import { createAttachmentDecision } from "./attachments/attachmentDecision";
import { useConcealed, setConcealed } from "@/store/messageConcealment";
import { useAuth } from "@/store/auth";
import { convKey } from "@/store/chat";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  UsersRound,
  Monitor,
  Film,
  Info,
  Lock,
  LockOpen,
  Star,
  Link2,
  ListChecks,
  Copy,
  CornerUpLeft,
  Download,
  FolderOpen,
  Save,
  RotateCw,
  Smile,
  Ellipsis,
  Trash2,
  Undo2,
  MessagesSquare,
  ChevronRight,
} from "lucide-react";
import { motion, useAnimationControls } from "framer-motion";
import { useTranslation } from "react-i18next";
import { IdentityGlyph } from "@/components/identity";
import {
  Popover,
  PopoverContent,
  PopoverAnchor,
} from "@/components/ui/popover";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
  ContextMenuSeparator,
} from "@/components/ui/context-menu";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import { chat } from "@/lib/api";
import { revealSavedAttachment, saveAttachment } from "@/lib/attachmentSave";
import {
  attachmentLabel,
  isDirectoryAttachment,
} from "@/lib/directoryAttachment";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import {
  useSavedDownloadPath,
  manualRecovery,
  useOriginals,
  withOriginal,
  originalLocationLabel,
} from "@/lib/savedDownloads";
import { errorMessage } from "@/lib/error";
import { useCopyFeedback } from "./useCopyFeedback";
import { copySensitiveText } from "@/lib/sensitiveClipboard";
import { formatTime, humanSize, shortId } from "@/lib/format";
import { animateIndicator, fadeSlideUp, useMotionOK } from "@/lib/motion";
import { EMOJIS, renderWithMentions } from "@/lib/mentions";
import { useStickerAsset } from "@/lib/usePack";
import { usePacks } from "@/store/packs";
import { startTrackedRead } from "@/lib/readDeadline";
import { startRecoveryRefresh } from "@/lib/recoveryRefresh";
import type { GroupAttachmentReceiptPage, ReactionInfo } from "@/lib/types";
import {
  useChat,
  captureChatOwnership,
  reactionFromMe,
  type ChatMessage,
} from "@/store/chat";
import {
  useFileStatus,
  useFileAvailability,
  refreshFileAvailability,
  markUnavailableFileError,
} from "@/store/fileAvailability";
import { stickerSummary } from "@/lib/stickerMedia";
import { messageSticker, messageSummary } from "@/lib/messagePresentation";
import { MediaSticker, StickerStage } from "./MediaSticker";
import { ReplyPreview } from "./ReplyPreview";
import { ProgressiveMedia } from "./ProgressiveMedia";
import { MediaPreview } from "./MediaPreview";
import { DeliveryFooter } from "./DeliveryFooter";
import { VoiceMessage } from "./VoiceMessage";
import { voiceMessage } from "@/lib/voiceMessage";
import { isVideo } from "@/lib/mediaTypes";
import { fileGlyph, withinInlineCap } from "./mediaFile";
import {
  AttachmentTransferModeLabel,
  PostOfficeCustodyDeadline,
  ReceiveProgress,
} from "./ReceiveProgress";
import { TransferBar } from "./TransferBar";
import {
  useOutgoingMediaPreview,
  type OutgoingMediaPreview,
} from "@/store/outgoingMediaPreviews";

const detailIconClass =
  "inline-flex size-6 cursor-pointer list-none items-center justify-center rounded-md opacity-75 hover:bg-foreground/10 hover:opacity-100 focus-visible:ring-2 focus-visible:ring-ring group-open/panel:bg-foreground/10 group-open/panel:opacity-100 [&::-webkit-details-marker]:hidden";

type ReceiptProps = {
  fileConv: string;
  manifest: string;
  direct: boolean;
  panelGroup?: string;
};

function OwnedAttachmentReceipts(props: ReceiptProps) {
  const generation = useAuth((state) => state.generation);
  const runEpoch = useChat((state) => state.runEpoch);
  return (
    <AttachmentReceipts
      key={JSON.stringify([
        generation,
        runEpoch,
        props.fileConv,
        props.manifest,
        props.direct,
      ])}
      {...props}
    />
  );
}

type RevealDeadline = { wall: number; monotonic: number };
function revealRemaining(deadline: RevealDeadline) {
  return Math.max(
    0,
    Math.min(
      deadline.wall - Date.now(),
      deadline.monotonic - performance.now(),
    ),
  );
}
function ConcealCountdown({
  deadline,
  close,
}: {
  deadline: RevealDeadline;
  close: () => void;
}) {
  const { t } = useTranslation();
  const [remaining, tick] = useState(() => revealRemaining(deadline));
  useEffect(() => {
    let timer: number;
    const update = () => {
      const time = revealRemaining(deadline);
      if (time <= 0) {
        close();
        return;
      }
      tick(time);
      if (time > 0) timer = window.setTimeout(update, Math.min(1000, time));
    };
    update();
    return () => window.clearTimeout(timer);
  }, [deadline, close]);
  return (
    <span className="text-xs tabular-nums text-muted-foreground">
      {t("protectedMessage.remaining", { count: Math.ceil(remaining / 1000) })}
    </span>
  );
}
function AttachmentReceipts({
  direct,
  fileConv,
  manifest,
  panelGroup,
}: ReceiptProps) {
  const { t, i18n } = useTranslation();
  const [page, setPage] = useState<GroupAttachmentReceiptPage>();
  const [checkedAt, setCheckedAt] = useState<Date>();
  const [open, setOpen] = useState(false);
  const [loading, setLoading] = useState(false);
  const [stale, setStale] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [failed, setFailed] = useState(false);
  const pending = useRef(false);
  const laterPage = useRef(false);
  const restart = useRef(false);
  const panel = useRef<HTMLDetailsElement>(null);
  const retryCursor = useRef<string | null>(null);
  const visibleCursor = useRef<string | null>(null);

  const load = useCallback(
    async function read(
      cursor: string | null,
      background = false,
    ): Promise<void> {
      const lease = captureChatOwnership();
      const owner = lease.owner;
      if (!owner || !lease.current() || pending.current) return;
      pending.current = true;
      laterPage.current = cursor !== null || background;
      restart.current = false;
      if (background) {
        setRefreshing(true);
      } else {
        retryCursor.current = cursor;
        if (cursor === null) {
          setPage(undefined);
          setCheckedAt(undefined);
          setFailed(false);
          setStale(false);
        }
        setLoading(true);
      }
      const { result, settled } = startTrackedRead(() =>
        chat.groupAttachmentReceipts(owner, fileConv, manifest, cursor, direct),
      );
      try {
        const receipts = await result;
        if (lease.current() && !restart.current) {
          visibleCursor.current = cursor;
          setFailed(false);
          setStale(false);
          setPage(receipts);
          setCheckedAt(new Date());
        }
      } catch {
        if (lease.current() && !restart.current) {
          retryCursor.current = cursor;
          if (background) setStale(true);
          else setFailed(true);
        }
      } finally {
        await settled;
        pending.current = false;
        if (lease.current()) {
          if (background) setRefreshing(false);
          else setLoading(false);
          if (restart.current && panel.current?.open) void read(null);
        }
      }
    },
    [fileConv, manifest, direct],
  );

  let refreshInterval: number | undefined;
  if (open && page && !failed) {
    if (!direct && !page.entries.length) refreshInterval = 10_000;
    for (const receipt of page.entries) {
      if (
        receipt.state === "pending" ||
        (receipt.state === "accepted" && receipt.progress)
      ) {
        refreshInterval = 3_000;
        break;
      }
      if (receipt.state === "accepted") {
        refreshInterval = 10_000;
      }
    }
  }
  useEffect(() => {
    if (!refreshInterval) return;
    return startRecoveryRefresh(() => void load(visibleCursor.current, true), {
      background: false,
      intervalMs: () => refreshInterval,
    });
  }, [load, refreshInterval]);

  const labels = {
    pending: "files.receiptPending",
    declined: "files.receiptDeclined",
    accepted: "files.receiptAccepted",
    completed: "files.receiptCompleted",
  } as const;

  const label = t(direct ? "files.recipientDevices" : "files.groupReceipts");
  const Icon = direct ? Monitor : UsersRound;
  return (
    <details
      ref={panel}
      name={panelGroup}
      className={cn(
        "group/panel max-w-full break-words text-xs",
        !panelGroup && "mt-1 text-muted-foreground",
      )}
      onToggle={(event) => {
        setOpen(event.currentTarget.open);
        if (event.currentTarget.open) {
          if (pending.current && laterPage.current) {
            restart.current = true;
            setPage(undefined);
            setFailed(false);
            setStale(false);
            setLoading(true);
          } else void load(null);
        }
      }}
    >
      <summary
        title={label}
        aria-label={label}
        className={cn(
          detailIconClass,
          panelGroup ? "absolute right-0 top-0" : "ml-auto flex",
        )}
      >
        <Icon aria-hidden="true" className="size-4" />
      </summary>
      <p className="py-1 font-medium">{label}</p>
      {loading && !failed && <p role="status">{t("common.loading")}</p>}
      {(failed || stale) && (
        <p role="alert">
          {t("files.groupReceiptsFailed")}{" "}
          <button
            type="button"
            className="underline"
            disabled={loading || refreshing}
            onClick={() => void load(retryCursor.current, stale)}
          >
            {t("common.retry")}
          </button>
        </p>
      )}
      {page && !failed && !stale && (
        <>
          {page.entries.length ? (
            <ul className="divide-y divide-current/10 border-y border-current/10">
              {page.entries.map((receipt) => {
                const name = useChat
                  .getState()
                  .peers.find(
                    (peer) => peer.user_id === receipt.device_id,
                  )?.name;
                return (
                  <li
                    key={receipt.device_id}
                    className="flex items-center justify-between gap-2 py-1.5"
                  >
                    <span className="truncate" title={receipt.device_id}>
                      {name && name !== receipt.device_id
                        ? `${name} (${shortId(receipt.device_id, 8)})`
                        : shortId(receipt.device_id, 12)}
                    </span>
                    <span
                      className={cn(
                        "shrink-0 font-medium",
                        receipt.state === "completed" && "text-signal",
                        receipt.state === "declined" && "text-foreground",
                      )}
                    >
                      {t(labels[receipt.state])}
                    </span>
                    {receipt.state === "accepted" &&
                      receipt.progress &&
                      receipt.progress.total > 0 && (
                        <span className="shrink-0 tabular-nums">
                          {new Intl.NumberFormat(i18n.language, {
                            style: "percent",
                          }).format(
                            receipt.progress.done < receipt.progress.total
                              ? Math.min(
                                  0.99,
                                  receipt.progress.done /
                                    receipt.progress.total,
                                )
                              : 1,
                          )}
                        </span>
                      )}
                  </li>
                );
              })}
            </ul>
          ) : (
            !loading && <p>{t("files.groupReceiptsEmpty")}</p>
          )}
          {checkedAt && page.entries.length > 0 && (
            <p className="mt-1 text-xs tabular-nums">
              {t("files.receiptsChecked", {
                time: checkedAt.toLocaleTimeString(i18n.language, {
                  hour: "2-digit",
                  minute: "2-digit",
                  second: "2-digit",
                }),
              })}
            </p>
          )}
          {page.next_cursor && (
            <button
              type="button"
              className="underline"
              disabled={loading || refreshing}
              onClick={() => void load(page.next_cursor)}
            >
              {t("files.groupReceiptsNext")}
            </button>
          )}
        </>
      )}
    </details>
  );
}

function PendingGroupFileAction({ clientId }: { clientId: string }) {
  const { t } = useTranslation();
  const ticket = useChat((state) => {
    const id = state.intents?.[clientId]?.operationId;
    return id ? state.groupOperations?.[id] : undefined;
  });
  const cancel = useChat((state) => state.cancelGroupOperation);
  if (
    !ticket ||
    ticket.kind !== "file" ||
    ticket.admissionFailure ||
    isGroupOperationComplete(ticket.status)
  )
    return null;
  const cancelling =
    ticket.cancelRequested ||
    ticket.status?.phase.kind === "cancellation_requested";
  return (
    <button
      type="button"
      disabled={cancelling}
      className="min-h-6 px-1 text-xs text-muted-foreground hover:underline disabled:opacity-60"
      onClick={() => void cancel(ticket.id)}
    >
      {t(cancelling ? "groupOperation.cancelling" : "common.cancel")}
    </button>
  );
}

/** A file/media message body: inline media for images/small videos, else a file card with
 * a Save action. Reuses the shared MediaPreview (lazy bytes + revoked blob URLs). */
function FileBubble({
  original,
  file,
  mine,
  onRight,
  metadataPending,
  failed,
  failReason,
  sendKey,
  messageId,
  isChannel,
  isPersonal,
  readOnly,
  temporaryReveal,
  localPreview,
}: {
  original?: () => void;
  file: NonNullable<ChatMessage["file"]>;
  mine: boolean;
  onRight: boolean;
  metadataPending?: boolean;
  failed?: boolean;
  failReason?: ChatMessage["failReason"];
  sendKey?: string;
  messageId?: string | null;
  isChannel: boolean;
  isPersonal: boolean;
  readOnly: boolean;
  temporaryReveal: boolean;
  localPreview?: OutgoingMediaPreview;
}) {
  const { t } = useTranslation();
  const setError = useChat((s) => s.setError);
  const savedPath = useSavedDownloadPath(file.fileConv);
  const status = useFileStatus(
    savedPath && !file.media ? undefined : file.fileConv || undefined,
  );
  const available = !!savedPath || !!status?.ready;
  const personalDownload =
    isPersonal &&
    !original &&
    !readOnly &&
    !metadataPending &&
    !available &&
    !failed &&
    !!file.fileConv;
  const transferMode = file.transferMode ?? status?.transfer_mode;
  const detailsId = useId();

  const [saving, setSaving] = useState(false);
  const autoFailure = useAutomaticDownloads((s) =>
    savedPath ? undefined : s.failures[file.fileConv],
  );
  const automatic =
    useChat(
      (s) =>
        !mine &&
        !file.media &&
        s.incomingFiles.some((entry) => entry.fileConv === file.fileConv),
    ) && !manualRecovery(file.fileConv);
  const directory = isDirectoryAttachment(file.mime);
  const approvalNeeded =
    !mine && (status?.consent === "pending" || status?.consent === "declined");
  const uploadKey =
    mine && !readOnly && !metadataPending && !isChannel && !isPersonal
      ? messageId || undefined
      : undefined;

  const actionLabel = original
    ? t(originalLocationLabel())
    : metadataPending
      ? t("transfer.sending")
      : savedPath
        ? t("files.reveal")
        : !available
          ? t(readOnly ? "recovery.mediaUnavailable" : "transfer.waiting")
          : automatic
            ? t(autoFailure ? "contactVisibility.retry" : "common.loading")
            : t(mine ? "files.saveSentCopy" : "common.save");
  const saveAs = async () => {
    const lease = captureChatOwnership();
    if (
      !lease.current() ||
      metadataPending ||
      !file.fileConv ||
      !available ||
      saving
    )
      return;
    try {
      setSaving(true);
      await saveAttachment(file, lease, {
        mode: directory && !mine ? "default" : "as",
      });
    } catch (e) {
      if (lease.current() && markUnavailableFileError(file.fileConv, e)) return;
      if (lease.current())
        setError(t("files.couldntSave", { error: errorMessage(e) }));
    } finally {
      setSaving(false);
    }
  };

  const reveal = () =>
    revealSavedAttachment(file, captureChatOwnership(), (error) =>
      setError(t("files.couldntOpen", { error: errorMessage(error) })),
    );

  const decideAttachment = createAttachmentDecision({
    captureOwnership: captureChatOwnership,
    decideAttachment: chat.decideAttachment,
    refreshAvailability: refreshFileAvailability,
    getStatus: (id) => useFileAvailability.getState().statuses[id],
    reportError: (error) =>
      setError(t("files.approvalFailed", { error: errorMessage(error) })),
  });
  const decide = (accept: boolean) => decideAttachment(file.fileConv, accept);

  const video = isVideo(file.name);
  const inline = file.media && withinInlineCap(file.name, file.size);
  const largeVideo = video && file.media && !inline;
  const [playingFile, setPlayingFile] = useState<string>();
  const progressive =
    !readOnly &&
    !metadataPending &&
    (mine
      ? largeVideo && !failed && status?.ready
      : status?.consent === "accepted") &&
    !status?.unavailable &&
    transferMode === "encrypted" &&
    (video
      ? !available || !inline || playingFile === file.fileConv
      : !available &&
        file.size <= 32 * 1024 * 1024 &&
        /\.(png|jpe?g)$/i.test(file.name));

  const receiptProps =
    mine &&
    (isChannel || !file.media) &&
    !isPersonal &&
    !readOnly &&
    !metadataPending &&
    !failed &&
    messageId
      ? { direct: !isChannel, fileConv: file.fileConv, manifest: messageId }
      : undefined;

  const voice = voiceMessage(file);
  if (voice && !approvalNeeded && transferMode !== "plainTcp") {
    if (
      !available &&
      status?.consent === "accepted" &&
      (status.receive_space_shortfall ?? 0) > 0
    )
      return <ReceiveProgress status={status} />;
    return (
      <VoiceMessage
        key={file.fileConv}
        {...voice}
        size={file.size}
        incoming={!mine && !readOnly}
        fileConv={file.fileConv}
        onRight={onRight}
        waiting={!available && !failed && !status?.unavailable && !readOnly}
        unavailable={
          !!failed || (!available && (!!status?.unavailable || readOnly))
        }
      />
    );
  }

  // Media (image/video, sent via the media button) that is small enough to render inline:
  // Keep the filename, size and download in the lightbox. Media that is too large to preview inline falls through to the file card
  // below, so it stays visible and savable instead of rendering an empty bubble.
  if (!approvalNeeded && inline) {
    const preview = (
      <MediaPreview
        temporaryReveal={temporaryReveal}
        requestThumbnail={!video && progressive}
        imageDimensions={file.imageDimensions}
        fileConv={file.fileConv}
        name={file.name}
        size={file.size}
        mime={file.mime}
        readOnly={readOnly}
        localPreview={localPreview}
        preparing={!!metadataPending && mine && !failed}
        failed={mine && failed}
        outgoing={mine && !readOnly}
      />
    );
    return (
      <>
        <div data-inline-media="" className="relative max-w-xs">
          {progressive && video ? (
            <ProgressiveMedia
              key={file.fileConv}
              fileConv={file.fileConv}
              video={video}
              onPlaying={(playing) =>
                setPlayingFile(playing ? file.fileConv : undefined)
              }
            >
              {preview}
            </ProgressiveMedia>
          ) : (
            preview
          )}
          {mine &&
            !readOnly &&
            !failed &&
            (metadataPending ? sendKey : uploadKey) && (
              <TransferBar
                variant="media"
                transferKey={metadataPending ? sendKey : uploadKey}
              />
            )}
        </div>
        {receiptProps && <OwnedAttachmentReceipts {...receiptProps} />}
      </>
    );
  }

  const custody = !readOnly && (mine || !available) ? status : undefined;
  const activeCustody =
    mine && !custody?.short_custody_elapsed ? custody : undefined;
  const confirmed = activeCustody?.custody_confirmed;
  const pending = isChannel && activeCustody?.group_custody_pending;
  const hasDetails =
    !!transferMode ||
    custody?.short_custody_deadline_ms !== undefined ||
    !!visibleRelayNotice(custody) ||
    confirmed ||
    pending;
  const plaintext = transferMode === "plainTcp";
  const ModeIcon = !transferMode ? Info : plaintext ? LockOpen : Lock;
  const detailsLabel = transferMode
    ? [
        t("files.transferDetails"),
        t(plaintext ? "files.plaintextMode" : "files.encryptedMode"),
      ].join(" · ")
    : t("files.transferDetails");

  const videoFrame = largeVideo ? (
    <div
      data-testid="large-video-frame"
      className="mb-2 flex aspect-video w-72 max-w-full items-center justify-center rounded-md bg-muted text-muted-foreground"
    >
      <Film aria-hidden className="size-9" />
    </div>
  ) : null;
  // Preserve the ordinary file actions below large videos and explicit attachments.
  return (
    <div className="min-w-[12rem] max-w-xs">
      {progressive ? (
        <ProgressiveMedia
          key={file.fileConv}
          fileConv={file.fileConv}
          video={video}
        >
          {videoFrame}
        </ProgressiveMedia>
      ) : (
        videoFrame
      )}
      {!readOnly &&
        !metadataPending &&
        !approvalNeeded &&
        available &&
        isForwardedRecord(file.name, file.mime) && (
          <ForwardedRecordPreview
            fileConv={file.fileConv}
            name={file.name}
            size={file.size}
            mime={file.mime}
          />
        )}
      {!isForwardedRecord(file.name, file.mime) && (
        <div className="flex items-center gap-2">
          {fileGlyph(file.name, file.mime)}
          <div className="min-w-0 flex-1">
            {original ? (
              <button
                type="button"
                className="block max-w-full truncate text-left hover:underline"
                onClick={() => original()}
                title={file.name}
              >
                {attachmentLabel(
                  file.name,
                  file.mime,
                  file,
                  t("message.sticker"),
                )}
              </button>
            ) : (
              <div className="truncate">
                {attachmentLabel(
                  file.name,
                  file.mime,
                  file,
                  t("message.sticker"),
                )}
              </div>
            )}
          </div>
          {!personalDownload && (
            <button
              type="button"
              onClick={() => {
                if (original) original();
                else if (savedPath) void reveal();
                else if (automatic) retryAutomaticDownload(file.fileConv);
                else void saveAs();
              }}
              disabled={
                metadataPending ||
                !file.fileConv ||
                (!original &&
                  !savedPath &&
                  (!available || saving || (automatic && !autoFailure)))
              }
              title={
                !original && savedPath
                  ? t("files.savedTo", { path: savedPath })
                  : actionLabel
              }
              aria-label={
                original || savedPath
                  ? actionLabel
                  : automatic
                    ? t(
                        autoFailure
                          ? "contactVisibility.retry"
                          : "common.loading",
                      )
                    : t("common.save")
              }
              data-download-error={autoFailure || undefined}
              className={cn(
                "rounded-md p-1 transition-colors disabled:cursor-not-allowed disabled:opacity-40",
                mine
                  ? "text-foreground/80 hover:bg-foreground/10"
                  : "text-muted-foreground hover:bg-accent hover:text-foreground",
              )}
            >
              {original || savedPath ? (
                <FolderOpen className="h-4 w-4" />
              ) : mine && available ? (
                <Save className="h-4 w-4" />
              ) : (
                <Download className="h-4 w-4" />
              )}
            </button>
          )}
        </div>
      )}
      {personalDownload && (
        <PersonalDownload key={file.fileConv} file={file.fileConv} />
      )}
      <div className="relative">
        <div
          className={cn(
            "min-h-6 pl-6 pt-0.5",
            hasDetails && receiptProps
              ? "pr-14"
              : (hasDetails || receiptProps) && "pr-7",
          )}
        >
          {mine && !failed && !readOnly ? (
            <TransferBar
              variant="compact"
              transferKey={metadataPending ? sendKey : uploadKey}
              waitingDirection={uploadKey && sendKey ? "send" : undefined}
              idleLabel={
                metadataPending ? t("message.sending") : humanSize(file.size)
              }
            />
          ) : (
            <div className="font-mono text-xs tabular-nums opacity-70">
              {failed && metadataPending
                ? t(
                    failReason === "file-too-large"
                      ? "message.fail.file-too-large"
                      : "message.fail.unknown",
                  )
                : readOnly && !available
                  ? t("recovery.mediaUnavailable")
                  : humanSize(file.size)}
            </div>
          )}
        </div>
        {hasDetails && (
          <details name={detailsId} className="group/panel">
            <summary
              aria-label={detailsLabel}
              title={detailsLabel}
              className={cn(
                detailIconClass,
                "absolute top-0",
                receiptProps ? "right-7" : "right-0",
              )}
            >
              <ModeIcon
                aria-hidden="true"
                className={cn("size-3.5", plaintext && "text-destructive")}
              />
            </summary>
            <div className="border-t border-current/10 pt-1">
              <AttachmentTransferModeLabel mode={transferMode} />
              <PostOfficeCustodyDeadline status={custody} />
              {confirmed && (
                <p
                  className="mt-1 text-xs opacity-80"
                  data-testid="file-custody-confirmed"
                >
                  {t("files.custodyConfirmed")}
                </p>
              )}
              {pending && (
                <p
                  className="mt-1 text-xs opacity-80"
                  data-testid="group-file-custody-pending"
                >
                  {t("files.groupCustodyPending")}
                </p>
              )}
            </div>
          </details>
        )}
        {receiptProps && (
          <OwnedAttachmentReceipts {...receiptProps} panelGroup={detailsId} />
        )}
      </div>
      {autoFailure && (
        <div role="alert" className="mt-1 text-xs text-destructive">
          {t("files.couldntSave", { error: autoFailure })}
        </div>
      )}
      {!readOnly && !mine && !metadataPending && !savedPath && (
        <ReceiveProgress status={status} />
      )}
      {!readOnly && approvalNeeded && !savedPath && (
        <div className="mt-2 flex gap-2">
          <button
            data-testid="receive-file"
            type="button"
            onClick={() => void decide(true)}
            className="rounded-md bg-primary px-2.5 py-1 text-xs text-primary-foreground"
            aria-label={t("files.approve")}
          >
            {t("files.approve")}
          </button>
          {status?.consent === "pending" && (
            <button
              type="button"
              onClick={() => void decide(false)}
              className="rounded-md border px-2.5 py-1 text-xs"
              aria-label={t("files.decline")}
            >
              {t("files.decline")}
            </button>
          )}
        </div>
      )}
      {savedPath && (
        <div className="mt-1 truncate text-xs opacity-70" title={savedPath}>
          {t("files.savedTo", { path: savedPath })}
        </div>
      )}
    </div>
  );
}

function ReactionCount({ count, mine }: { count: number; mine: boolean }) {
  const ref = useRef<HTMLSpanElement>(null);
  const previous = useRef({ count, mine });
  useLayoutEffect(() => {
    const before = previous.current;
    previous.current = { count, mine };
    if (before.count === count && before.mine === mine) return;
    const node = ref.current;
    if (!node) return;
    return animateIndicator(
      node,
      [
        {
          transform: `translateY(${count > before.count ? 3 : -3}px)`,
          opacity: 0.55,
        },
        { transform: "none", opacity: 1 },
      ],
      { duration: 150, easing: "cubic-bezier(0.22,1,0.36,1)" },
    );
  }, [count, mine]);
  return (
    <span ref={ref} className="font-mono text-xs tabular-nums">
      {count}
    </span>
  );
}

function translationHost(endpoint?: string) {
  try {
    return endpoint ? new URL(endpoint).host : "";
  } catch {
    return "";
  }
}

export function MessageBubble({
  readHistory,
  layout = DEFAULT_CHAT_LAYOUT,
  m,
  parent,
  onNavigateToParent,
  parentAuthorName,
  parentNavigationPending = false,
  showAuthor,
  grouped,
  showTime,
  isChannel,
  isPersonal = false,
  readOnly = false,
  authorAvatarId,
  authorName,
  onViewAuthor,
  fresh,
  mentioned,
  mentionRoster,
  reactions,
  onMoreReactions,
  selfReactionId,
  myName: _myName,
  onReply,
  onReact,
  onRetry,
  onDelete,
  onRecall,
  onReEdit,
  onCollect,
  onLanReview,
  onForward,
  onSelectMessages,
  collected = false,
}: {
  layout?: ChatLayout;
  onLanReview?: (m: ChatMessage) => void;
  onCollect?: (m: ChatMessage) => void;
  onForward?: (m: ChatMessage) => void;
  onSelectMessages?: (m: ChatMessage) => void;
  collected?: boolean;
  readHistory?: import("./translationQueue").HistoryReader;
  m: ChatMessage;
  parent: ChatMessage | null;
  onNavigateToParent?: (id: string) => void;
  parentAuthorName?: string;
  parentNavigationPending?: boolean;
  showAuthor: boolean;
  /** Adjacent message from the same person within a short interval. */
  grouped?: boolean;
  /** The final message in a group carries the visible time. */
  showTime?: boolean;
  /** Channel conversations show per-message author avatar + name; DMs don't. */
  isChannel: boolean;
  isPersonal?: boolean;
  /** Recovered channel history has no sender keys on this device. */
  readOnly?: boolean;
  /** The author's ACCOUNT id (resolved from the roster) for avatar lookup; defaults to
   *  the device id (m.who) when unknown. Only used for the channel author glyph. */
  authorAvatarId?: string;
  /** The author's display NAME (resolved from the roster/members); falls back to the raw
   *  user-id when unknown. Only used for the channel author label. */
  authorName?: string;
  /** Opens the author's member card from a channel avatar or name. */
  onViewAuthor?: () => void;
  /** True only for a genuinely newly-arriving/sent message → plays an entrance. */
  fresh?: boolean;
  /** True when this channel message mentions the current user. */
  mentioned?: boolean;
  mentionRoster?: Map<string, string[]>;
  reactions: ReactionInfo[];
  onMoreReactions?: (trigger: HTMLElement | null) => void;
  // Kept with the presentation identity; ownership comes from the native summary.
  selfReactionId: string;
  myName: string;
  onReply: (m: ChatMessage) => void;
  onReact: (target: string, emoji: string) => void;
  onRetry: (clientId: string) => void;
  onDelete: (m: ChatMessage) => void;
  onRecall: (m: ChatMessage) => void;
  onReEdit: (text: string) => void;
}) {
  const motionOK = useMotionOK();
  const driveEnabled = useSettings((s) => s.local.features.drive);
  const arrivalAnimation = useAnimationControls();
  useLayoutEffect(() => {
    if (motionOK) void arrivalAnimation.start("visible");
    else {
      arrivalAnimation.stop();
      arrivalAnimation.set({ opacity: 1, y: 0 });
    }
    return () => arrivalAnimation.stop();
  }, [motionOK, arrivalAnimation]);
  const { t, i18n } = useTranslation();
  const setError = useChat((s) => s.setError);
  const installedPacks = usePacks((s) => s.packs);
  const conversation = useChat((s) => s.active);
  const generation = useAuth((s) => s.generation);
  const { hidden, key } = useConcealed(
    conversation ? convKey(conversation) : undefined,
    m.id,
  );
  const revealKey = JSON.stringify([key, generation]);
  const [revealDeadline, setRevealDeadline] = useState<RevealDeadline>({
    wall: 0,
    monotonic: 0,
  });
  const [revealed, setRevealed] = useState("");
  const concealControl = useRef<HTMLButtonElement>(null);
  const returnConcealFocus = useRef(false);
  const concealExpired = useChat(
    (s) =>
      m.expiresAtMs != null &&
      Math.max(Date.now(), s.expiryNow) >= m.expiresAtMs,
  );
  const showing = hidden && !concealExpired && revealed === revealKey;
  useLayoutEffect(() => {
    if (returnConcealFocus.current) {
      returnConcealFocus.current = false;
      concealControl.current?.focus({ preventScroll: true });
    }
  }, [showing]);
  const closeReveal = useCallback(() => {
    if (
      document.activeElement === concealControl.current &&
      document.hasFocus()
    )
      returnConcealFocus.current = true;
    setRevealed("");
  }, []);
  const masked = hidden && !showing && !m.protection;
  useLayoutEffect(() => {
    if (!showing) {
      setRevealed("");
      return;
    }
    const close = closeReveal;
    const visibility = () => {
      if (document.hidden) close();
    };
    const wall = Math.min(revealDeadline.wall, m.expiresAtMs ?? Infinity);
    const remaining = revealRemaining({ ...revealDeadline, wall });
    if (wall < revealDeadline.wall)
      setRevealDeadline({ wall, monotonic: performance.now() + remaining });
    if (remaining <= 0) {
      close();
      return;
    }

    window.addEventListener("blur", close);
    window.addEventListener("protected-message-reveal", close);
    document.addEventListener("visibilitychange", visibility);
    return () => {
      window.removeEventListener("blur", close);
      window.removeEventListener("protected-message-reveal", close);
      document.removeEventListener("visibilitychange", visibility);
    };
  }, [showing, m.expiresAtMs, revealDeadline, closeReveal]);
  const displayedText = m.protection ? t("protectedMessage.label") : m.text;
  const codeBlock = useMemo(
    () => decodeCodeBlock(displayedText),
    [displayedText],
  );
  const mine = m.fromMe;
  const onRight = mine === (layout.chat_message_side === "right");
  const compact = layout.chat_message_spacing === "compact";
  const localPreview = useOutgoingMediaPreview(
    mine && !masked && !readOnly && !m.protection ? m.clientId : undefined,
  );
  // Forwarded collections have their own typed message card. Never render the
  // legacy `.mtchat` file bubble alongside it, otherwise one logical forward
  // appears twice and the file-shaped card steals the interaction surface.
  const isFile = !!m.file && !isForwardedRecord(m.file.name, m.file.mime);
  const [forwardedDialogOpen, setForwardedDialogOpen] = useState(false);
  // Resource-backed expressions use the same compact message frame as text.
  // Keep the selected artwork and its version-skew fallback at the same size.
  const presentation = messageSticker(m, installedPacks);
  function ForwardedCollectionCard({
    collection,
  }: {
    collection: NonNullable<ChatMessage["forwarded"]>;
  }) {
    return (
      <Dialog open={forwardedDialogOpen} onOpenChange={setForwardedDialogOpen}>
        <div className="mb-2 w-[min(22rem,calc(100vw-6rem))] overflow-hidden rounded-2xl border border-primary/15 bg-primary/[0.06] text-left shadow-sm">
          <DialogTrigger asChild>
            <button
              type="button"
              onPointerDown={(event) => event.stopPropagation()}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={(event) => {
                event.stopPropagation();
              }}
              className="flex w-full cursor-pointer items-center gap-3 p-3.5 text-left hover:bg-primary/[0.1]"
            >
              <MessagesSquare className="h-6 w-6 shrink-0 text-primary" />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium text-foreground">
                  {t("messageForwarding.mergedCard")}
                </span>
                <span className="block truncate text-xs text-muted-foreground">
                  {t("messageForwarding.mergedCardHint")} ·{" "}
                  {t("messageForwarding.recordTitle")}
                </span>
              </span>
              <ChevronRight className="h-4 w-4 shrink-0 text-muted-foreground" />
            </button>
          </DialogTrigger>
        </div>
        <DialogContent frame="browser" className="min-w-0 overflow-x-hidden">
          <DialogHeader>
            <DialogTitle>{t("messageForwarding.recordTitle")}</DialogTitle>
            <DialogDescription>
              {t("messageForwarding.recordDescription")}
            </DialogDescription>
          </DialogHeader>
          <div className="max-h-64 space-y-2 overflow-y-auto">
            {collection.messages.map((item, index) => (
              <div
                key={`${item.sender_id}-${index}`}
                className="rounded-lg bg-[#f7f4f1] px-2.5 py-2 text-xs"
              >
                <span className="font-medium text-[#314943]">
                  {item.sender_name}
                </span>
                <span className="ml-1 text-[#687873]">
                  {item.text ||
                    item.sticker ||
                    item.attachment?.name ||
                    "[消息]"}
                </span>
                {item.attachment?.mime.startsWith("image/") && (
                  <img
                    src={`data:${item.attachment.mime};base64,${btoa(String.fromCharCode(...item.attachment.bytes))}`}
                    alt={item.attachment.name}
                    className="mt-1 max-h-32 max-w-full rounded-lg object-contain"
                  />
                )}
                {item.attachment && (
                  <button
                    type="button"
                    className="mt-1 block text-[11px] font-medium text-[#c44b2f] hover:underline"
                    onClick={() => {
                      const blob = new Blob(
                        [new Uint8Array(item.attachment!.bytes)],
                        { type: item.attachment!.mime },
                      );
                      const url = URL.createObjectURL(blob);
                      const link = document.createElement("a");
                      link.href = url;
                      link.download = item.attachment!.name;
                      link.click();
                      URL.revokeObjectURL(url);
                    }}
                  >
                    保存附件 · {item.attachment.name}
                  </button>
                )}
              </div>
            ))}
          </div>
        </DialogContent>
      </Dialog>
    );
  }

  const stickerTrigger = useRef<HTMLButtonElement>(null);
  const [viewing, setViewing] = useState<string>();
  const packId =
    presentation &&
    !masked &&
    !readOnly &&
    m.expiresAtMs == null &&
    canCollect(m)
      ? stickerPackId(presentation.id, installedPacks)
      : undefined;
  const openPack =
    packId && /^[a-z0-9][a-z0-9._-]{2,79}$/.test(packId)
      ? () => setViewing(m.id ?? undefined)
      : undefined;
  const mediaSticker = presentation?.media ? presentation : null;
  const stickerDescription = presentation
    ? stickerSummary(presentation, t("message.sticker"))
    : t("message.sticker");
  const sticker = useStickerAsset(
    !masked && presentation && !mediaSticker
      ? (m.sticker ?? undefined)
      : undefined,
  );
  const isSticker = !!presentation;
  const restricted = translationRestricted(m);
  const translationText =
    hidden ||
    restricted ||
    m.recalled ||
    (mine && (m.pending || m.failed || !m.id)) ||
    isSticker ||
    isFile ||
    codeBlock ||
    readOnly ||
    isPersonal
      ? ""
      : displayedText;
  const translationId = m.clientId || m.id || "";
  const translation = useMessageTranslation(
    translationId,
    translationText,
    mine,
    restricted ? "restricted" : "message",
    undefined,
    readHistory,
  );
  const comparison = useComparison(
    translation,
    translationId,
    translationText,
    mine,
    restricted,
  );
  const translated = translation.result;
  const retryTranslation = (event: React.MouseEvent<HTMLButtonElement>) => {
    event.stopPropagation();
    // The recovery button is removed while pending. Keep keyboard focus on its message.
    if (event.currentTarget === document.activeElement) {
      event.currentTarget
        .closest<HTMLElement>("[data-context-menu]")
        ?.focus({ preventScroll: true });
    }
    translation.request(true);
  };
  const speaking = useRef<SpeechSynthesisUtterance | null>(null);
  useEffect(
    () => () => {
      if (speaking.current) {
        window.speechSynthesis?.cancel();
        speaking.current = null;
      }
    },
    [translated],
  );
  const speak = () => {
    if (!translated?.text) return;
    const synth = window.speechSynthesis;
    const voices = synth
      ?.getVoices()
      .filter((v) => v.localService && v.lang.startsWith("en"));
    const voice =
      voices?.find((v) => v.lang === translation.target) ?? voices?.[0];
    if (!voice) return;
    synth.cancel();
    const utterance = new SpeechSynthesisUtterance(translated.text);
    utterance.voice = voice;
    utterance.lang = voice.lang;
    speaking.current = utterance;
    utterance.onend = utterance.onerror = () => {
      if (speaking.current === utterance) speaking.current = null;
    };
    synth.speak(utterance);
  };

  const originalId =
    mine &&
    !masked &&
    !m.protection &&
    !m.recalled &&
    !m.metadataPending &&
    !isSticker
      ? m.file?.fileConv
      : undefined;
  const originals = useOriginals(!!originalId);
  const original =
    originalId && originals.has(originalId)
      ? (copy = false) =>
          void withOriginal(
            originalId,
            captureChatOwnership(),
            async (path) => {
              if (copy)
                await copySensitiveText(path, t("settings.confirmCopyPrompt"));
              else await revealItemInDir(path);
            },
            () => setError(t("files.originalUnavailable")),
          )
      : undefined;
  const saveSentCopy = async () => {
    if (!m.file) return;
    const lease = captureChatOwnership();
    try {
      await refreshFileAvailability([m.file.fileConv]);
      if (!lease.current()) return;
      if (!useFileAvailability.getState().statuses[m.file.fileConv]?.ready) {
        setError(t("files.unavailable"));
        return;
      }
      await saveAttachment(m.file, lease, { mode: "as" });
    } catch (error) {
      if (lease.current())
        setError(t("files.couldntSave", { error: errorMessage(error) }));
    }
  };
  const [pickerOpen, setPickerOpen] = useState(false);
  const replyAfterClose = useRef(false);
  const messageMenu = useRef<HTMLDivElement>(null);
  const quoteDescription = useId();
  const {
    copy: reportCopy,
    status: copyStatus,
    reset: resetCopy,
  } = useCopyFeedback();
  const [excerpt, setExcerpt] = useState<{
    owner: Element;
    text: string;
    source: string | null;
  }>();

  // A voice caption can supply a selected excerpt even without message text.
  const copyText = (translationText?: string) => {
    const lease = captureChatOwnership();
    return reportCopy(
      async () => {
        if ((!m.text && !translationText) || m.protection) return false;
        const owner = translation.ref.current?.querySelector(
          "[data-selection-source]",
        );
        const copied = await copySensitiveText(
          translationText ?? codeBlock?.code ?? displayedText,
          t("settings.confirmCopyPrompt"),
        );
        if (!copied || !lease.current()) return false;
        if (
          translationText === undefined &&
          owner?.isConnected &&
          owner.textContent === displayedText
        )
          owner.dispatchEvent(
            new Event("mesh-message-copied", { bubbles: true }),
          );
        return true;
      },
      () => {
        if (lease.current()) setError(t("common.copyFailed"));
      },
    );
  };
  // Prefer the author's display name (resolved from the roster/members); fall back to the
  // raw `who` user-id (rendered mono when it's a long identifier) only if no name is known.
  const isIdName = !authorName && m.who.length > 20;
  const authorLabel = authorName || (isIdName ? shortId(m.who, 10) : m.who);

  // Accessible summary of the bubble: who, the text, and the time — folding the transient
  // pending/failed state so a screen reader announces the message's status too.
  const speaker = mine ? t("common.you") : authorLabel;
  const status = m.pending
    ? t("message.sending")
    : m.failed
      ? t(`message.fail.${m.failReason ?? "unknown"}`)
      : "";
  const body = masked
    ? t("protectedMessage.localLabel")
    : m.protection
      ? displayedText
      : isSticker
        ? stickerDescription
        : m.file?.media
          ? messageSummary(m, t, installedPacks)
          : isFile
            ? t("files.sentFile", { name: m.file!.name })
            : displayedText;
  const ariaLabel = `${speaker}: ${body} · ${formatTime(m.wallClock)}${
    status ? ` · ${status}` : ""
  }`;

  // The original message retains its grant when the conversation mode stops
  // (matches the core's check; the command re-validates authoritatively). `menuNow` is
  // refreshed when the context menu opens, so the item disappears once the window has
  // elapsed instead of lingering from a stale render-time snapshot and erroring on click.
  const RECALL_WINDOW_MS = 2 * 60 * 1000;
  const [menuNow, setMenuNow] = useState(() => Date.now());
  const canRecall =
    !readOnly &&
    mine &&
    !!m.id &&
    !m.pending &&
    (m.unlimitedRecall === true || menuNow - m.wallClock <= RECALL_WINDOW_MS);

  const rowHadFocus = useRef(false);
  const expiredNotice = useRef<HTMLParagraphElement>(null);
  useLayoutEffect(() => {
    if (
      concealExpired &&
      rowHadFocus.current &&
      document.hasFocus() &&
      document.activeElement === document.body
    )
      expiredNotice.current?.focus({ preventScroll: true });
  }, [concealExpired]);
  if (concealExpired)
    return (
      <p
        ref={expiredNotice}
        tabIndex={-1}
        role="status"
        className="px-4 py-1 text-center text-xs text-muted-foreground"
      >
        {t("protectedMessage.expired")}
      </p>
    );

  // A recalled message is a centered system line ("X recalled a message") — no bubble,
  // actions or reactions. Deleting it locally is still offered via the context menu.
  if (m.recalled) {
    const notice = mine
      ? t("message.recalledByYou")
      : t("message.recalledBy", { name: authorLabel });
    return (
      <motion.div
        role="article"
        data-testid="message-recalled"
        aria-label={notice}
        initial={motionOK && fresh ? "hidden" : false}
        animate={arrivalAnimation}
        variants={fadeSlideUp}
        className="flex items-center justify-center gap-2 px-4 py-1"
      >
        <ContextMenu>
          <ContextMenuTrigger asChild>
            <span
              data-context-menu=""
              tabIndex={0}
              aria-keyshortcuts="Shift+F10"
              onKeyDown={openMessageMenuFromKeyboard}
              className="rounded-full bg-muted/60 px-3 py-1 text-xs italic text-muted-foreground focus-visible:outline-2 focus-visible:outline-ring"
            >
              {notice}
            </span>
          </ContextMenuTrigger>
          <ContextMenuContent
            data-testid="message-context-menu"
            onCloseAutoFocus={(event) => {
              // Wait for the modal menu to release its focus trap before editing.
              if (!replyAfterClose.current) return;
              replyAfterClose.current = false;
              if (!messageMenu.current?.isConnected) return;
              event.preventDefault();
              onReply(m);
            }}
          >
            <ContextMenuItem
              data-testid="msg-delete"
              disabled={!m.id}
              onSelect={() => onDelete(m)}
            >
              <Trash2 className="h-3.5 w-3.5 opacity-70" />
              {t("message.deleteLocalAction")}
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
        {/* Re-edit: only for our own recalled TEXT messages (WeChat). Drops the original
            text back into the composer. */}
        {mine && m.recalledText && !hidden && !m.protection && !readOnly && (
          <button
            type="button"
            data-testid="msg-reedit"
            onClick={() => onReEdit(m.recalledText!)}
            className="text-xs font-medium text-signal underline-offset-2 hover:underline"
          >
            {t("message.reEdit")}
          </button>
        )}
      </motion.div>
    );
  }

  return (
    <motion.div
      role="article"
      data-testid="message-bubble"
      onFocusCapture={() => {
        rowHadFocus.current = true;
      }}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget))
          rowHadFocus.current = false;
      }}
      data-outgoing-file={
        mine && m.file && m.pending && !m.failed ? "pending" : undefined
      }
      aria-label={ariaLabel}
      initial={motionOK && fresh ? "hidden" : false}
      animate={arrivalAnimation}
      variants={fadeSlideUp}
      className={cn(
        "group flex gap-2.5 px-4",
        grouped
          ? compact
            ? "py-0"
            : "py-0.5"
          : compact
            ? "pt-1 pb-0.5"
            : "pt-2.5 pb-0.5",
        onRight && "flex-row-reverse",
      )}
    >
      {m.forwarded && <ForwardedCollectionCard collection={m.forwarded} />}
      {openPack && packId && presentation && viewing === m.id && (
        <StickerPackDialog
          triggerRef={stickerTrigger}
          key={m.id}
          id={presentation.id}
          packId={packId}
          file={mediaSticker ? m.file : undefined}
          close={() => setViewing(undefined)}
        />
      )}
      {/* Avatar gutter only in channels; DMs align flush with no empty gutter. */}
      {isChannel && (
        <div className="w-8 shrink-0">
          {showAuthor &&
            !mine &&
            (onViewAuthor ? (
              <button
                type="button"
                onClick={onViewAuthor}
                aria-label={t("memberProfile.viewNamed", { name: authorLabel })}
                className="rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
              >
                <IdentityGlyph
                  seed={authorAvatarId ?? m.who}
                  size={32}
                  title={authorLabel}
                />
              </button>
            ) : (
              <IdentityGlyph
                seed={authorAvatarId ?? m.who}
                size={32}
                title={authorLabel}
              />
            ))}
        </div>
      )}

      <div
        className={cn(
          // min-w-0 lets this column shrink below its content's intrinsic width so
          // max-w-[72%] is respected and long/preformatted lines wrap instead of
          // forcing the bubble to full width (and overflowing off-screen).
          "flex min-w-0 max-w-[72%] flex-col",
          onRight ? "items-end" : "items-start",
        )}
      >
        {showAuthor &&
          !mine &&
          (onViewAuthor ? (
            <button
              type="button"
              onClick={onViewAuthor}
              className={cn(
                "mb-1 max-w-full [overflow-wrap:anywhere] rounded px-1 text-left text-[13px] font-medium text-muted-foreground outline-none hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
                isIdName ? "font-mono" : "font-display tracking-tight",
              )}
            >
              {authorLabel}
            </button>
          ) : (
            <span
              className={cn(
                "mb-1 max-w-full [overflow-wrap:anywhere] px-1 text-[13px] font-medium text-muted-foreground",
                isIdName ? "font-mono" : "font-display tracking-tight",
              )}
            >
              {authorLabel}
            </span>
          ))}

        {m.unlimitedRecall && (
          <span
            className="px-1 text-xs text-amber-800 dark:text-amber-300"
            title={t("recallMode.mark")}
            aria-label={t("recallMode.mark")}
            role="img"
          >
            ∞
          </span>
        )}
        {mentioned && !mine && (
          <span className="mb-1 rounded-full bg-signal/10 px-2 py-0.5 text-xs font-medium text-signal">
            {t("message.mentionedYou")}
          </span>
        )}

        <div className="flex min-w-0 items-center gap-1">
          {onRight && !masked && (
            <Actions
              onRight={onRight}
              onMenu={(button) => {
                if (messageMenu.current)
                  openMessageMenu(messageMenu.current, button);
              }}
              onReply={() => onReply(m)}
              pickerOpen={pickerOpen}
              setPickerOpen={setPickerOpen}
              onPick={(e) => m.id && onReact(m.id, e)}
              disabled={!m.id || readOnly}
            />
          )}

          <ContextMenu
            onOpenChange={(open) => {
              if (!open) setExcerpt(undefined);
              if (open) {
                const selection = window.getSelection();
                const owner =
                  selection && !selection.isCollapsed
                    ? Array.from(
                        messageMenu.current?.querySelectorAll(
                          "[data-selection-source], [data-copy-excerpt], [data-testid='message-code-block'] code",
                        ) ?? [],
                      ).find(
                        (node) =>
                          node.contains(selection.anchorNode) &&
                          node.contains(selection.focusNode),
                      )
                    : undefined;
                setExcerpt(
                  owner && !hidden && !restricted && !m.protection && selection
                    ? {
                        owner,
                        text: selection.toString(),
                        source: owner.textContent,
                      }
                    : undefined,
                );
                setMenuNow(Date.now());
                if (onForward && canForward(m)) void ForwardDialog.warm();
                if (onMoreReactions && reactions.length)
                  void ReactionSummaryDialog.warm();
              }
            }}
          >
            <ContextMenuTrigger asChild>
              <div
                // Marks this region so the prod global contextmenu-disable lets our
                // custom menu open here (see main.tsx).
                data-context-menu=""
                ref={messageMenu}
                tabIndex={0}
                aria-keyshortcuts="Shift+F10"
                onKeyDown={openMessageMenuFromKeyboard}
                className={cn(
                  "min-w-0 leading-normal focus-visible:outline-2 focus-visible:outline-ring",
                  chatTextClass[layout.chat_text_size],
                  // Stickers retain their original unframed artwork stage.
                  isSticker
                    ? ""
                    : cn(
                        "rounded-xl px-3.5 py-2.5 [&:has([data-voice-message])]:p-0 [&:has([data-inline-media])]:border-0 [&:has([data-inline-media])]:bg-transparent [&:has([data-inline-media])]:p-0",
                        onRight ? "rounded-br-sm" : "rounded-bl-sm",
                        mine
                          ? "bg-bubble-own text-[hsl(var(--bubble-own-foreground))]"
                          : "border border-border bg-muted text-foreground",
                      ),
                  mentioned && "ring-1 ring-inset ring-signal/65",
                  m.pending && !m.file && "opacity-75",
                )}
              >
                {masked ? (
                  <button
                    ref={concealControl}
                    disabled={concealExpired}
                    className="rounded px-2 py-1 underline"
                    onClick={() => {
                      if (
                        m.expiresAtMs != null &&
                        m.expiresAtMs <= Date.now()
                      ) {
                        setError(t("protectedMessage.expired"));
                        return;
                      }
                      returnConcealFocus.current = true;
                      window.dispatchEvent(
                        new Event("protected-message-reveal"),
                      );
                      setRevealDeadline({
                        wall: Date.now() + 30_000,
                        monotonic: performance.now() + 30_000,
                      });
                      setRevealed(revealKey);
                    }}
                  >
                    {t("protectedMessage.localLabel")} ·{" "}
                    {t("protectedMessage.open")}
                  </button>
                ) : m.protection ? (
                  <ProtectedMessage
                    id={m.id}
                    expiresAtMs={m.expiresAtMs}
                    protection={m.protection}
                    image={!!m.file}
                    mime={m.file?.mime}
                  />
                ) : mediaSticker ? (
                  <MediaSticker
                    key={m.clientId || m.file!.fileConv}
                    fileConv={m.file!.fileConv}
                    mime={m.file!.mime}
                    fallback={mediaSticker.fallback}
                    label={presentation?.label}
                    readOnly={readOnly}
                    localPreview={localPreview}
                    openPack={openPack}
                    triggerRef={stickerTrigger}
                  />
                ) : isSticker ? (
                  <StickerStage
                    description={presentation.label || presentation.fallback}
                    openPack={openPack}
                    triggerRef={stickerTrigger}
                  >
                    {sticker ? (
                      <img
                        src={sticker.url}
                        alt={stickerDescription}
                        title={presentation?.label}
                        data-testid="message-sticker"
                        draggable={false}
                        className="block h-32 w-32 max-w-full select-none object-contain"
                      />
                    ) : (
                      // Version skew preserves the full-size sticker stage.
                      <span
                        data-testid="message-sticker-fallback"
                        role="img"
                        aria-label={stickerDescription}
                        className="inline-flex h-32 w-32 max-w-full items-center justify-center text-6xl"
                      >
                        {displayedText}
                      </span>
                    )}
                  </StickerStage>
                ) : isFile ? (
                  <FileBubble
                    temporaryReveal={showing}
                    original={original}
                    file={m.file!}
                    mine={mine}
                    onRight={onRight}
                    metadataPending={m.metadataPending}
                    failed={m.failed}
                    failReason={m.failReason}
                    sendKey={m.clientId}
                    messageId={m.id}
                    isChannel={isChannel}
                    isPersonal={isPersonal}
                    readOnly={readOnly}
                    localPreview={localPreview}
                  />
                ) : codeBlock ? (
                  <CodeBlockView
                    block={codeBlock}
                    onCopy={() => void copyText()}
                  />
                ) : (
                  <span
                    ref={translation.ref}
                    className="whitespace-pre-wrap [overflow-wrap:anywhere]"
                  >
                    <span
                      className="cursor-text select-text"
                      data-selection-source={
                        !hidden && !restricted && !m.recalled ? "" : undefined
                      }
                    >
                      {renderWithMentions(displayedText, {
                        ownBubble: mine,
                        names: mentionRoster,
                      })}
                    </span>
                    {comparison.dialog && (
                      <CompareDialog
                        message={translation.ref}
                        {...comparison.dialog}
                      />
                    )}
                    {comparison.results ? (
                      <ComparisonResults
                        {...comparison.results}
                        copy={copyText}
                      />
                    ) : translated?.status === 5 ? (
                      <span
                        role="alert"
                        className="mt-2 block border-t border-current/20 pt-2 text-sm"
                      >
                        {t("translation.relayError_rejectedModel")}{" "}
                        <button
                          type="button"
                          className="underline"
                          onClick={(event) => {
                            event.stopPropagation();
                            translation.setupRelay();
                          }}
                        >
                          {t("translation.relaySetup")}
                        </button>
                      </span>
                    ) : (
                      <>
                        {!translation.manual && translation.available && (
                          <span
                            role="status"
                            aria-atomic="true"
                            className="sr-only"
                          >
                            {translated?.status === 2
                              ? t("translation.pack") +
                                " " +
                                t("translation.download")
                              : translated?.status === 3
                                ? t("translation.failed") +
                                  " " +
                                  t("translation.retry")
                                : translated?.status === 4
                                  ? t("translation.unsupported") +
                                    " " +
                                    t("translation.target")
                                  : ""}
                          </span>
                        )}
                        {translation.autoPending && (
                          <span
                            className="ml-1.5 inline-block text-xs opacity-70"
                            title={t("translation.translating")}
                          >
                            <span aria-hidden="true">…</span>
                            <span className="sr-only">
                              {t("translation.translating")}
                            </span>
                          </span>
                        )}
                        {translated &&
                          translated.status > 1 &&
                          translated.status !== 4 &&
                          !translation.manual && (
                            <button
                              type="button"
                              className="ml-2 inline-flex align-middle opacity-75 hover:opacity-100"
                              title={t(
                                translated.status === 2
                                  ? "translation.download"
                                  : "translation.failed",
                              )}
                              aria-label={t(
                                translated.status === 2
                                  ? "translation.download"
                                  : translation.oneTimeHistory
                                    ? "translation.retryWithoutHistory"
                                    : "translation.retry",
                              )}
                              data-language-recovery={
                                translated.status === 2
                                  ? translation.target
                                  : undefined
                              }
                              onClick={retryTranslation}
                            >
                              {translated.status === 2 ? (
                                <Download className="size-3.5" />
                              ) : (
                                <RotateCw className="size-3.5" />
                              )}
                            </button>
                          )}
                        {(translation.manual ||
                          translated?.status === 0 ||
                          (translated?.status === 1 &&
                            !!translation.historyWindow) ||
                          translated?.status === 4) && (
                          <span
                            role={translation.manual ? "status" : undefined}
                            aria-atomic={translation.manual || undefined}
                            dir="auto"
                            lang={
                              translated?.status === 0
                                ? translation.target
                                : undefined
                            }
                            className={cn(
                              "mt-2 block border-t border-current/20 pt-2 text-[0.95em] opacity-90",
                              translated?.status === 0 &&
                                "cursor-text select-text [&_button]:select-none",
                            )}
                          >
                            {!translated ? (
                              t(
                                translation.downloading
                                  ? "translation.download"
                                  : "translation.translating",
                              )
                            ) : translated.status === 0 ? (
                              <span data-copy-excerpt="">
                                {translated.text}
                              </span>
                            ) : translated.status === 1 ? (
                              t("translation.unchanged")
                            ) : translated.status === 2 ? (
                              t("translation.pack")
                            ) : translated.status === 4 ? (
                              t("translation.unsupported")
                            ) : (
                              t("translation.failed")
                            )}
                            {(translated?.status === 0 ||
                              translated?.status === 1) &&
                              !!translation.historyWindow && (
                                <span className="block text-xs opacity-75">
                                  {t("translation.historyUsed", {
                                    n: translation.historyCount,
                                    limit: translation.historyWindow,
                                  })}
                                </span>
                              )}
                          </span>
                        )}
                        {translated?.status === 4 && (
                          <button
                            type="button"
                            className="text-xs underline"
                            onClick={(event) => {
                              event.stopPropagation();
                              translation.changeTarget();
                            }}
                          >
                            {t("translation.target")}
                          </button>
                        )}
                        {translation.manual &&
                          (translated?.status === 2 ||
                            translated?.status === 3) && (
                            <button
                              type="button"
                              className="text-xs underline"
                              data-language-recovery={
                                translated.status === 2
                                  ? translation.target
                                  : undefined
                              }
                              onClick={retryTranslation}
                            >
                              {t(
                                translated.status === 2
                                  ? "translation.download"
                                  : translation.oneTimeHistory
                                    ? "translation.retryWithoutHistory"
                                    : "translation.retry",
                              )}
                            </button>
                          )}
                      </>
                    )}
                  </span>
                )}
              </div>
            </ContextMenuTrigger>
            <ContextMenuContent
              data-testid="message-context-menu"
              onCloseAutoFocus={(event) => {
                // Wait for the modal menu to release its focus trap before editing.
                if (!replyAfterClose.current) return;
                replyAfterClose.current = false;
                if (!messageMenu.current?.isConnected) return;
                event.preventDefault();
                onReply(m);
              }}
            >
              {!masked && (
                <>
                  {excerpt && !hidden && !restricted && !m.protection && (
                    <ContextMenuItem
                      data-testid="msg-copy-selection"
                      onSelect={() => {
                        if (
                          messageMenu.current?.contains(excerpt.owner) &&
                          excerpt.owner.textContent === excerpt.source &&
                          excerpt.source?.includes(excerpt.text)
                        )
                          void copyText(excerpt.text);
                        else {
                          resetCopy();
                          setError(t("common.copyFailed"));
                        }
                      }}
                    >
                      <Copy className="h-3.5 w-3.5 opacity-70" />
                      {t("files.copySelected")}
                    </ContextMenuItem>
                  )}
                  {!originalId && (
                    <ContextMenuItem
                      data-testid="msg-copy"
                      disabled={!m.text || !!m.protection}
                      onSelect={() => void copyText()}
                    >
                      <Copy className="h-3.5 w-3.5 opacity-70" />
                      {t("common.copyMessage")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem
                    data-testid="msg-reply"
                    disabled={!m.id || readOnly}
                    onSelect={() => {
                      replyAfterClose.current = true;
                    }}
                  >
                    <CornerUpLeft className="h-3.5 w-3.5 opacity-70" />
                    {t("message.reply")}
                  </ContextMenuItem>
                  {onForward && canForward(m) && (
                    <ContextMenuItem
                      data-testid="msg-forward"
                      onSelect={() => onForward(m)}
                    >
                      <CornerUpLeft className="h-3.5 w-3.5 opacity-70" />
                      {t("messageForwarding.forward")}
                    </ContextMenuItem>
                  )}
                  {comparison.available && (
                    <ContextMenuItem onSelect={comparison.open}>
                      {t("translation.compare")}
                    </ContextMenuItem>
                  )}
                  {comparison.active && (
                    <ContextMenuItem
                      onSelect={() => {
                        comparison.close();
                        translation.request(false);
                      }}
                    >
                      {t("translation.hide")}
                    </ContextMenuItem>
                  )}
                  {translation.available &&
                    translation.withHistory &&
                    translation.relaySlot &&
                    translation.source && (
                      <ContextMenuItem
                        onSelect={translation.withHistory}
                        className="flex-col items-start"
                      >
                        <span className="break-all text-xs">
                          {profileLabel(
                            translation.source,
                            translation.relaySlot,
                            t,
                          )}{" "}
                          ·{" "}
                          {translationHost(
                            profile(translation.source, translation.relaySlot)
                              ?.endpoint ?? "",
                          )}
                        </span>
                        {t(
                          isChannel
                            ? "translation.groupHistoryOnce"
                            : "translation.historyOnce",
                        )}
                      </ContextMenuItem>
                    )}
                  {translation.available && !comparison.active && (
                    <>
                      {translated?.text && (
                        <ContextMenuItem
                          onSelect={() => void copyText(translated.text)}
                        >
                          {t("translation.copy")}
                        </ContextMenuItem>
                      )}
                      {translated?.text &&
                        translation.target?.startsWith("en") &&
                        window.speechSynthesis
                          ?.getVoices()
                          .some(
                            (v) => v.localService && v.lang.startsWith("en"),
                          ) && (
                          <ContextMenuItem onSelect={speak}>
                            {t("translation.listen")}
                          </ContextMenuItem>
                        )}
                      {translated &&
                        (translated.status !== 1 ||
                          translation.manual ||
                          !!translation.historyWindow) && (
                          <ContextMenuItem
                            onSelect={() => translation.request(false)}
                          >
                            {t("translation.hide")}
                          </ContextMenuItem>
                        )}
                      {translated?.status === 4 && (
                        <ContextMenuItem disabled>
                          {t("translation.unsupported")}
                        </ContextMenuItem>
                      )}
                      {!translated?.text &&
                        translated?.status !== 5 &&
                        translated?.status !== 4 &&
                        (!translation.manual || translated) && (
                          <ContextMenuItem
                            onSelect={() => translation.request(true)}
                          >
                            {translation.online &&
                              (translation.relaySlot && translation.source
                                ? profileLabel(
                                    translation.source,
                                    translation.relaySlot,
                                    t,
                                  ) + " · "
                                : "Google · ")}
                            {translated?.status === 2
                              ? t("translation.download")
                              : translated && translated.status > 1
                                ? t(
                                    translation.oneTimeHistory
                                      ? "translation.retryWithoutHistory"
                                      : "translation.retry",
                                  )
                                : t("translation.translate", {
                                    language: languageName(
                                      translation.target ?? "en",
                                      i18n.language,
                                    ),
                                  })}
                          </ContextMenuItem>
                        )}
                    </>
                  )}
                  {original && (
                    <>
                      <ContextMenuItem onSelect={() => original()}>
                        <FolderOpen className="size-3.5" />
                        {t(originalLocationLabel())}
                      </ContextMenuItem>
                      <ContextMenuItem onSelect={() => original(true)}>
                        <Copy className="size-3.5" />
                        {t("files.copyOriginalPath")}
                      </ContextMenuItem>
                    </>
                  )}
                  {originalId && (
                    <ContextMenuItem onSelect={() => void saveSentCopy()}>
                      <Download className="size-3.5" />
                      {t("files.saveSentCopy")}
                    </ContextMenuItem>
                  )}
                  <ContextMenuItem
                    data-testid="msg-react"
                    disabled={!m.id || readOnly}
                    // Defer so the menu finishes closing before the picker popover opens
                    // (avoids a focus/layer fight between the two radix overlays).
                    onSelect={() => setTimeout(() => setPickerOpen(true), 0)}
                  >
                    <Smile className="h-3.5 w-3.5 opacity-70" />
                    {t("message.react")}
                  </ContextMenuItem>
                  {onMoreReactions && (
                    <ContextMenuItem
                      data-testid="msg-more-reactions"
                      onSelect={() =>
                        setTimeout(
                          () => onMoreReactions(messageMenu.current),
                          0,
                        )
                      }
                    >
                      <Ellipsis className="h-3.5 w-3.5 opacity-70" />
                      {t("message.reactionsMore")}
                    </ContextMenuItem>
                  )}
                  {driveEnabled &&
                    conversation &&
                    !readOnly &&
                    m.file &&
                    !masked &&
                    m.expiresAtMs == null &&
                    canCollect(m) && (
                      <ContextMenuItem
                        data-testid="msg-drive"
                        onSelect={() => {
                          const lease = captureChatOwnership();
                          if (!lease.current() || !lease.owner) return;
                          void invoke("owner_drive", {
                            owner: lease.owner,
                            action: {
                              op: "attachment",
                              source: selectionSource(conversation, [m]),
                            },
                          }).catch((e) => {
                            if (lease.current()) setError(errorMessage(e));
                          });
                        }}
                      >
                        <HardDrive className="h-3.5 w-3.5 opacity-70" />
                        {t("meshDrive.saveIn")}
                      </ContextMenuItem>
                    )}
                  {!readOnly && (
                    <MessageStickerActions
                      key={m.id}
                      message={m}
                      legacy={sticker}
                      open={openPack}
                    />
                  )}
                  {onCollect && canCollect(m) && (
                    <ContextMenuItem
                      data-testid="msg-collect"
                      onSelect={() => onCollect(m)}
                    >
                      <Star className="h-3.5 w-3.5 opacity-70" />
                      {t(
                        collected
                          ? "messageFavorites.saved"
                          : "messageFavorites.add",
                      )}
                    </ContextMenuItem>
                  )}
                  {onSelectMessages && canCollect(m) && (
                    <ContextMenuItem
                      data-testid="msg-select-messages"
                      onSelect={() => onSelectMessages(m)}
                    >
                      <ListChecks className="h-3.5 w-3.5 opacity-70" />
                      {t("messageForwarding.selectMessages")}
                    </ContextMenuItem>
                  )}
                  {onLanReview &&
                    canCollect(m) &&
                    !m.file &&
                    !m.sticker &&
                    !!m.text.trim() && (
                      <ContextMenuItem
                        data-testid="msg-lan-review"
                        onSelect={() => onLanReview(m)}
                      >
                        <Link2 className="h-3.5 w-3.5 opacity-70" />
                        {t("lanReview.title")}
                      </ContextMenuItem>
                    )}
                </>
              )}
              {key && !m.recalled && !m.protection && (
                <ContextMenuItem
                  onSelect={async () => {
                    try {
                      if (
                        m.expiresAtMs != null &&
                        m.expiresAtMs <=
                          Math.max(Date.now(), useChat.getState().expiryNow)
                      )
                        return;
                      await setConcealed(key, !hidden);
                      window.dispatchEvent(
                        new Event("protected-message-reveal"),
                      );
                      setRevealed("");
                    } catch (error) {
                      setError(errorMessage(error));
                    }
                  }}
                >
                  {t(
                    hidden
                      ? "protectedMessage.removeLocal"
                      : "protectedMessage.hideLocal",
                  )}
                </ContextMenuItem>
              )}
              {(!masked || canRecall) && (
                <>
                  <ContextMenuSeparator />
                  {canRecall && (
                    <ContextMenuItem
                      data-testid="msg-recall"
                      onSelect={() => {
                        if (
                          !m.unlimitedRecall &&
                          Date.now() - m.wallClock > RECALL_WINDOW_MS
                        ) {
                          setError(t("recallMode.windowClosed"));
                          return;
                        }
                        onRecall(m);
                      }}
                    >
                      <Undo2 className="h-3.5 w-3.5 opacity-70" />
                      {t("message.recall")}
                    </ContextMenuItem>
                  )}
                  {!masked && (
                    <ContextMenuItem
                      data-testid="msg-delete"
                      className="text-destructive focus:text-destructive"
                      disabled={!m.id && !(m.failed && m.clientId)}
                      onSelect={() => onDelete(m)}
                    >
                      <Trash2 className="h-3.5 w-3.5 opacity-70" />
                      {t("message.deleteLocalAction")}
                    </ContextMenuItem>
                  )}
                </>
              )}
            </ContextMenuContent>
          </ContextMenu>

          {!onRight && !masked && (
            <Actions
              onRight={onRight}
              onMenu={(button) => {
                if (messageMenu.current)
                  openMessageMenu(messageMenu.current, button);
              }}
              onReply={() => onReply(m)}
              pickerOpen={pickerOpen}
              setPickerOpen={setPickerOpen}
              onPick={(e) => m.id && onReact(m.id, e)}
              disabled={!m.id || readOnly}
            />
          )}
        </div>

        {showing && (
          <ConcealCountdown deadline={revealDeadline} close={closeReveal} />
        )}
        {showing && (
          <button
            ref={concealControl}
            onClick={() => {
              returnConcealFocus.current = true;
              setRevealed("");
            }}
          >
            {t("protectedMessage.hide")}
          </button>
        )}
        {!masked && m.replyTo && (
          <button
            type="button"
            data-testid="message-parent-snippet"
            aria-label={t("messageFavorites.viewOriginal")}
            aria-describedby={
              parent && !parentNavigationPending ? quoteDescription : undefined
            }
            title={t("messageFavorites.viewOriginal")}
            aria-busy={parentNavigationPending}
            disabled={!onNavigateToParent || parentNavigationPending}
            onClick={() => m.replyTo && onNavigateToParent?.(m.replyTo)}
            className={cn(
              "mt-1 flex min-h-9 max-w-full items-center gap-2 rounded-md bg-muted px-2.5 py-2 text-left text-muted-foreground transition-colors hover:bg-accent hover:text-accent-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:cursor-default motion-reduce:transition-none",
              layout.chat_text_size === "standard"
                ? "text-xs"
                : chatTextClass[layout.chat_text_size],
            )}
          >
            {parentNavigationPending ? (
              <span role="status">{t("common.loading")}</span>
            ) : parent ? (
              <span id={quoteDescription} className="contents">
                <ReplyPreview message={parent} authorName={parentAuthorName} />
              </span>
            ) : (
              <span>{t("messageFavorites.viewOriginal")}</span>
            )}
          </button>
        )}

        {/* reaction chips */}
        {reactions.length > 0 && (
          <div
            className={cn(
              "mt-1 flex flex-wrap gap-1",
              onRight && "justify-end",
            )}
          >
            {reactions.map((r) => {
              const me = reactionFromMe(r, selfReactionId);
              return (
                <span
                  key={`${r.target}:${r.emoji}`}
                  className="inline-flex max-w-full items-stretch"
                >
                  <button
                    type="button"
                    data-testid="reaction-chip"
                    aria-pressed={me}
                    aria-description={String(r.count)}
                    aria-label={
                      readOnly
                        ? t(
                            me
                              ? "message.reactionMine"
                              : "message.reactionTotal",
                            { emoji: r.emoji, count: r.count },
                          )
                        : t(
                            me
                              ? "message.reactionRemove"
                              : "message.reactionAdd",
                            { emoji: r.emoji },
                          )
                    }
                    onClick={() => m.id && onReact(m.id, r.emoji)}
                    disabled={readOnly}
                    className={cn(
                      "reaction-chip flex items-center gap-1 rounded-full border px-1.5 py-0.5 text-xs transition-colors focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring",
                      onMoreReactions &&
                        "rounded-r-none border-r-0 min-w-6 justify-center",
                      me
                        ? "border-signal bg-signal/15 text-signal"
                        : "border-border bg-muted/50 hover:bg-muted",
                    )}
                  >
                    <span>{r.emoji}</span>
                    {!onMoreReactions && (
                      <ReactionCount count={r.count} mine={me} />
                    )}
                  </button>
                  {onMoreReactions && (
                    <button
                      type="button"
                      data-testid="reaction-count"
                      aria-haspopup="dialog"
                      aria-label={t(
                        me ? "message.reactionMine" : "message.reactionTotal",
                        { emoji: r.emoji, count: r.count },
                      )}
                      onClick={(event) => onMoreReactions(event.currentTarget)}
                      className={cn(
                        "min-h-6 min-w-6 rounded-r-full border px-1.5 text-xs hover:underline focus-visible:ring-2 focus-visible:ring-ring",
                        me
                          ? "border-signal bg-signal/15 text-signal"
                          : "border-border bg-muted/50 hover:bg-muted",
                      )}
                    >
                      <ReactionCount count={r.count} mine={me} />
                    </button>
                  )}
                </span>
              );
            })}
          </div>
        )}

        {copyStatus === "copied" && (
          <span
            role="status"
            className="pointer-events-none relative z-10 h-0 text-xs text-muted-foreground"
          >
            <span
              className="absolute bottom-0 w-max max-w-48 rounded-md bg-popover px-2 py-1 text-popover-foreground shadow-md"
              style={onRight ? { right: 0 } : { left: 0 }}
            >
              {t("common.copied")}
            </span>
          </span>
        )}
        <DeliveryFooter
          message={m}
          onRight={onRight}
          isChannel={isChannel}
          isPersonal={isPersonal}
          showTime={showTime}
        />

        {isChannel &&
          mine &&
          !readOnly &&
          m.pending &&
          !m.failed &&
          m.file &&
          m.clientId && <PendingGroupFileAction clientId={m.clientId} />}
        {m.failed && (
          <span
            className={cn(
              "mt-1 flex max-w-full flex-wrap items-center gap-x-2 gap-y-1 px-1 text-xs text-destructive",
              onRight && "justify-end",
            )}
          >
            {!(m.file && m.metadataPending && !m.file.media) && (
              <span>{t(`message.fail.${m.failReason ?? "unknown"}`)}</span>
            )}
            {m.failReason !== "file-too-large" && (
              <button
                type="button"
                onClick={() => m.clientId && onRetry(m.clientId)}
                disabled={!m.clientId || readOnly}
                aria-label={t("message.retry")}
                className="inline-flex min-h-6 shrink-0 items-center gap-1 rounded px-1.5 font-medium underline underline-offset-2 hover:bg-destructive/10 disabled:opacity-40"
              >
                <RotateCw className="h-2.5 w-2.5" />
                {t("message.retry")}
              </button>
            )}
          </span>
        )}
      </div>
    </motion.div>
  );
}

function openMessageMenuFromKeyboard(event: React.KeyboardEvent<HTMLElement>) {
  if (
    event.defaultPrevented ||
    !(event.target instanceof Element) ||
    !event.currentTarget.contains(event.target) ||
    (event.target !== event.currentTarget &&
      !event.target.closest(
        "[data-voice-message], [data-voice-caption], [data-testid='message-code-block']",
      )) ||
    !(event.key === "ContextMenu" || (event.shiftKey && event.key === "F10"))
  )
    return;
  event.preventDefault();
  openMessageMenu(
    event.currentTarget,
    event.target instanceof HTMLElement ? event.target : event.currentTarget,
  );
}

function openMessageMenu(target: HTMLElement, anchor: HTMLElement) {
  const { left, top } = anchor.getBoundingClientRect();
  target.dispatchEvent(
    new MouseEvent("contextmenu", {
      bubbles: true,
      cancelable: true,
      clientX: left + 12,
      clientY: Math.max(8, top + 12),
    }),
  );
}

function Actions({
  onRight,
  onMenu,
  onReply,
  onPick,
  pickerOpen,
  setPickerOpen,
  disabled,
}: {
  onRight: boolean;
  onMenu: (button: HTMLButtonElement) => void;
  onReply: () => void;
  onPick: (emoji: string) => void;
  pickerOpen: boolean;
  setPickerOpen: (v: boolean) => void;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  const [focused, setFocused] = useState(false);
  const anchor = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    const point = anchor.current;
    if (!pickerOpen || !point) return;

    // The middle of an oversized bubble can be outside the message log.
    // Pin to the visible slice once, then let the anchor scroll with the row.
    const row = point.parentElement?.getBoundingClientRect();
    const log = point.closest('[role="log"]')?.getBoundingClientRect();
    if (row && log) {
      const top = Math.max(row.top, log.top);
      const bottom = Math.min(row.bottom, log.bottom);
      if (bottom <= top) {
        setPickerOpen(false);
        return;
      }
      point.style.top = `${(top + bottom) / 2 - row.top}px`;
    }

    // Virtualized rows can stay mounted after the anchor leaves view.
    if (typeof IntersectionObserver === "undefined") return;
    let active = true;
    const observer = new IntersectionObserver(([entry]) => {
      if (active && !entry.isIntersecting) setPickerOpen(false);
    });
    observer.observe(point);
    return () => {
      active = false;
      observer.disconnect();
    };
  }, [pickerOpen, setPickerOpen]);

  return (
    <div
      onFocusCapture={() => setFocused(true)}
      onBlurCapture={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          setFocused(false);
        }
      }}
      style={focused ? { opacity: 1 } : undefined}
      className="relative flex self-stretch items-center gap-0.5 opacity-0 transition-opacity group-hover:opacity-100 [@media(hover:none)]:opacity-100"
    >
      <button
        onClick={onReply}
        disabled={disabled}
        data-testid="message-reply"
        title={t("message.reply")}
        aria-label={t("message.reply")}
        className="flex h-8 w-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-30 [@media(hover:none)]:h-11 [@media(hover:none)]:w-11"
      >
        <CornerUpLeft className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        aria-haspopup="menu"
        title={t("meshDrive.moreActions")}
        aria-label={t("meshDrive.moreActions")}
        data-testid="message-more"
        className={cn(
          "flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:size-11 [@media(hover:hover)_and_(min-width:900px)]:absolute",
          onRight ? "right-full" : "left-full",
        )}
        onClick={(event) => onMenu(event.currentTarget)}
      >
        <Ellipsis className="size-4" />
      </button>
      <Popover open={pickerOpen} onOpenChange={setPickerOpen}>
        <PopoverAnchor asChild>
          <span
            ref={anchor}
            aria-hidden="true"
            className="pointer-events-none absolute left-1/2 top-1/2 size-1 -translate-y-1/2"
          />
        </PopoverAnchor>
        <PopoverContent className="w-auto" data-testid="reaction-picker">
          <div className="flex gap-1">
            {EMOJIS.map((e) => (
              <button
                key={e}
                data-testid={`reaction-option-${e}`}
                onClick={() => {
                  onPick(e);
                  setPickerOpen(false);
                }}
                className="rounded-md p-1 text-lg hover:bg-accent"
              >
                {e}
              </button>
            ))}
          </div>
        </PopoverContent>
      </Popover>
    </div>
  );
}
