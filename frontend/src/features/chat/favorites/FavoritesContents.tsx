import { readWithDeadline } from "@/lib/readDeadline";
import {
  workspacePosition,
  restoreWorkspacePosition,
  resumeWorkspaceRow,
  rememberWorkspaceRow,
} from "@/lib/chatLayout";
import { useSettings } from "@/store/settings";
import { WorkspacePanel } from "../WorkspacePanel";
import { useFavoriteClock } from "./useFavoriteClock";
import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  startRecoveryRefresh,
} from "@/lib/recoveryRefresh";
import { FavoriteMessageText } from "./FavoriteMessageText";
import {
  lazy,
  Suspense,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { nearbyApi } from "@/lib/api/nearby";
import { NearbySavedPanel } from "../nearby/NearbySavedPanel";
import { Star, ChevronLeft, Pencil, Search, Trash2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  messageFavorites,
  type MessageFavorite,
  type FavoriteMessage,
} from "@/lib/api/messageFavorites";
import { chat } from "@/lib/api";
import { formatDay, formatTime } from "@/lib/format";
import {
  fromHistoryItem,
  sameSearchReference,
} from "@/store/conversationState";
import { captureRuntimeOwner } from "@/store/ownership";
import { useMessageFavorites } from "@/store/messageFavorites";
import { useChat } from "@/store/chat";
import { subscribeDocumentInvalidation } from "@/lib/syncInvalidation";
import { errorMessage } from "@/lib/error";
import { FavoriteEditor, type FavoriteDraft } from "./FavoriteEditor";
import { FavoritePages, FILE_PAGE } from "./FavoritePages";
import { FavoriteAttachment } from "./FavoriteAttachment";
import { messageSummary } from "@/lib/messagePresentation";
import { usePacks } from "@/store/packs";

const FavoriteStoragePanel = lazy(async () => ({
  default: (await import("./FavoriteStoragePanel")).FavoriteStoragePanel,
}));

function expired(message: FavoriteMessage, now: number) {
  return message.expires_at_ms != null && message.expires_at_ms <= now;
}
function itemDraft(item: MessageFavorite, now: number): FavoriteDraft {
  return {
    existing: item,
    source: item.source,
    messages: item.messages.map((message) => ({
      id: message.id,
      who: message.sender_name || message.who,
      text: expired(message, now) ? "" : message.text,
      wallClock: message.wall_clock,
      expiresAtMs: message.expires_at_ms,
      sticker: message.sticker,
      file:
        expired(message, now) || !message.file
          ? null
          : { ...message.file, fileConv: message.file.file_conv },
    })),
  };
}

export default function FavoritesContents({
  onClose,
}: {
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const packs = usePacks((s) => s.packs);
  const storedItems = useMessageFavorites((s) => s.items);
  const storedQuery = useMessageFavorites((s) => s.query);
  const [started, setStarted] = useState(false);
  useLayoutEffect(() => {
    setStarted(false);
    setConfirmRemove(false);
  }, []);
  const reading = useMessageFavorites((s) => s.loading);
  const readError = useMessageFavorites((s) => s.error);
  const hasMore = useMessageFavorites((s) => s.hasMore);
  const forumEnabled = useSettings((s) => s.local.features.forum);
  const [posts, setPosts] = useState(false);
  if (posts && !forumEnabled) setPosts(false);
  const [storageDraft, setStorageDraft] = useState<string>();
  const [storage, setStorage] = useState(false);
  const [query, setQuery] = useState("");
  const matching = storedQuery === query;
  const items =
    matching && started && !reading && !readError ? storedItems : [];
  const loading = !started || !matching || reading;
  const error = started && matching ? readError : null;
  const [offset, setOffset] = useState(0);
  const [selected, setSelected] = useState<MessageFavorite | null>(null);
  const results = useRef<HTMLDivElement>(null);
  const retryDetail = useRef<HTMLButtonElement>(null);
  const paginationFocus = useRef<number | string | null>(null);
  useLayoutEffect(
    () =>
      useMessageFavorites.subscribe((state, previous) => {
        if (!state.loading || previous.loading) return;
        const target = document.activeElement;
        const pane = results.current;
        const region = detail.current?.closest<HTMLElement>(
          '[data-active-workspace="true"]',
        );
        if (
          region &&
          target instanceof HTMLElement &&
          detail.current?.contains(target) &&
          target.dataset.workspaceRow
        ) {
          rememberWorkspaceRow(region, target);
          region.focus({ preventScroll: true });
        }
        if (
          target instanceof HTMLElement &&
          pane?.contains(target) &&
          target.dataset.workspaceRow
        ) {
          paginationFocus.current = target.dataset.workspaceRow;
          pane.focus({ preventScroll: true });
        }
      }),
    [],
  );
  const position = useRef<
    ReturnType<typeof workspacePosition> & { query: string }
  >({ query, top: 0 });
  useLayoutEffect(() => {
    const pane = results.current;
    if (!loading && paginationFocus.current !== null) {
      const first = paginationFocus.current;
      paginationFocus.current = null;
      if (pane && pane === document.activeElement) {
        const rows = pane.querySelectorAll<HTMLElement>("[data-workspace-row]");
        const target = error
          ? pane.querySelector<HTMLElement>('[role="alert"] button')
          : typeof first === "string"
            ? (Array.from(rows).find(
                (row) => row.dataset.workspaceRow === first,
              ) ?? rows[0])
            : (rows[first] ?? rows[rows.length - 1]);
        if (target) {
          target.focus();
          target.scrollIntoView?.({ block: "nearest" });
          return;
        }
      }
    }
    if (!loading && !error && results.current) {
      restoreWorkspacePosition(
        results.current,
        position.current.query === query ? position.current : { top: 0 },
      );
      resumeWorkspaceRow(
        results.current.closest<HTMLElement>("[data-workspace-panel]") ??
          results.current,
      );
    }
  }, [loading, error, query, storage, posts, selected]);
  const paginate =
    (selected?.messages.filter((message) => message.file).length ?? 0) >
    FILE_PAGE;
  const [editing, setEditing] = useState<MessageFavorite | null>(null);
  const removeTrigger = useRef<HTMLButtonElement>(null);
  const cancelRemoval = useRef<HTMLButtonElement>(null);
  const failedRemoval = useRef(false);
  const [confirmRemove, setConfirmRemove] = useState(false);
  const [removing, setRemoving] = useState(false);
  const searchAfterRemove = useRef(false);
  const detailBack = useRef<HTMLButtonElement>(null);
  const originRow = useRef<HTMLButtonElement>(null);
  const checkedOverflow = useRef<string | undefined>(undefined);
  const lastItem = useRef<string | null>(null);
  const itemId = selected?.id;
  const detail = useRef<HTMLDivElement>(null);
  const detailScroll = useRef<HTMLDivElement>(null);
  const readingPosition = useRef<{
    position: ReturnType<typeof workspacePosition>;
    id: string;
    offset: number;
  } | null>(null);
  useLayoutEffect(() => {
    if (!selected) {
      readingPosition.current = null;
      return;
    }
    if (
      loading ||
      readError ||
      !storedItems.includes(selected) ||
      !detailScroll.current
    )
      return;
    const saved = readingPosition.current;
    if (saved?.id === selected.id && saved.offset === offset)
      restoreWorkspacePosition(detailScroll.current, saved.position);
    else readingPosition.current = null;
  }, [selected, offset, loading, readError, storedItems]);
  useLayoutEffect(() => {
    const container = detail.current;
    if (
      !selected ||
      !container ||
      loading ||
      readError ||
      removing ||
      editing ||
      !storedItems.includes(selected)
    )
      return;
    const region = container.closest('[data-active-workspace="true"]');
    const active = document.activeElement;
    if (
      region &&
      (region === active ||
        region.querySelector("[data-workspace-panel]") === active)
    ) {
      if (confirmRemove && cancelRemoval.current) {
        cancelRemoval.current.focus({ preventScroll: true });
        return;
      }
      resumeWorkspaceRow(container);
      if (active === document.activeElement)
        detailBack.current?.focus({ preventScroll: true });
    }
  }, [
    loading,
    readError,
    selected,
    storedItems,
    editing,
    removing,
    confirmRemove,
  ]);
  useEffect(() => {
    if (itemId && lastItem.current !== itemId) {
      lastItem.current = itemId;
      detailBack.current?.focus({ preventScroll: true });
    } else if (!itemId && lastItem.current && !loading) {
      const active = document.activeElement;
      const target = error
        ? results.current?.querySelector<HTMLElement>('[role="alert"] button')
        : (originRow.current ??
          results.current?.querySelector<HTMLElement>("[data-workspace-row]") ??
          results.current);
      const region = target?.closest(
        '[data-workspace="favorites"],[role="dialog"]',
      );
      if (
        active === document.body ||
        active === region ||
        active === results.current ||
        (active?.matches("[data-workspace-panel]") && region?.contains(active))
      )
        target?.focus();
      if (!error) lastItem.current = null;
    }
  }, [itemId, loading, error]);
  const [actionError, setActionError] = useState<string | null>(null);
  const [inspecting, setInspecting] = useState(false);
  const [inspectFailed, setInspectFailed] = useState(false);
  const [opening, setOpening] = useState(false);
  const lease = useRef(captureRuntimeOwner()).current;
  const [forum] = useState(() =>
    lease.owner ? nearbyApi(lease.owner, crypto.randomUUID()) : null,
  );
  const messages = [
    ...items.flatMap((item) => item.messages),
    ...(selected?.messages ?? []),
  ];
  const clock = useFavoriteClock(
    messages.map((message) => message.expires_at_ms),
    messages.length > 0,
    lease.current,
  );
  const clockRef = useRef(clock);
  clockRef.current = clock;
  const interactionNow = () => Math.max(clockRef.current, Date.now());
  const [copyErrors, setCopyErrors] = useState(
    () =>
      new Map<
        string,
        { message: string; stopped: boolean; importLocal: boolean }
      >(),
  );
  const reportCopy = (
    fileId: string,
    message: string,
    stopped = false,
    importLocal = false,
  ) =>
    setCopyErrors((current) => {
      if (!message && !current.has(fileId)) return current;
      const next = new Map(current);
      if (message) next.set(fileId, { message, stopped, importLocal });
      else next.delete(fileId);
      return next;
    });
  const [copies, setCopies] = useState(() => new Set<string>());
  function trackCopy(id: string, pending: boolean) {
    setCopies((current) => {
      const next = new Set(current);
      if (pending) next.add(id);
      else next.delete(id);
      return next;
    });
  }
  const actions = useRef(0);
  const removal = useRef(0);
  useEffect(
    () => () => {
      actions.current++;
    },
    [],
  );
  useLayoutEffect(() => {
    if (!failedRemoval.current || removing) return;
    failedRemoval.current = false;
    if (
      confirmRemove &&
      (document.activeElement === document.body ||
        detail.current?.contains(document.activeElement))
    )
      cancelRemoval.current?.focus();
  }, [removing, confirmRemove]);
  const eligible = useRef<() => boolean>(() => false);
  useLayoutEffect(() => {
    let active = true;
    eligible.current = () => active && lease.current() && isRefreshVisible();
    return () => {
      active = false;
    };
  }, [lease, query]);
  // Explicit retry gets a new sequence under the native read budget.
  // Passive refreshes still coalesce behind their existing physical read.
  const refresh = () =>
    void useMessageFavorites
      .getState()
      .load(query, false, true, eligible.current);
  useEffect(() => {
    let active = true;
    setInspecting(false);
    setInspectFailed(false);
    setOpening(false);
    setConfirmRemove(false);
    let initial = true;
    let busy = false;
    let dirty = false;
    const visible = () => active && lease.current() && isRefreshVisible();
    const reconcile = async () => {
      if (!visible()) return;
      if (busy) {
        dirty = true;
        return;
      }
      busy = true;
      try {
        do {
          dirty = false;
          const store = useMessageFavorites.getState();
          if (initial) {
            initial = false;
            setStarted(true);
            await store.load(query, false, store.query === query, visible);
          } else {
            await store.refresh(visible);
          }
        } while (dirty && visible());
      } finally {
        busy = false;
      }
    };
    // A hidden query stays pending. Activation reads it even if its debounce
    // elapsed while the view was parked.
    const cancelQuery = query
      ? scheduleRefreshDeadline(200, () => void reconcile())
      : undefined;
    // Let Strict Mode retire its probe before starting native work.
    if (!query)
      void Promise.resolve().then(() => {
        if (initial) void reconcile();
      });
    const wake = () => {
      if (!visible()) return;
      cancelQuery?.();
      void reconcile();
    };
    const stopDocuments = subscribeDocumentInvalidation(
      lease.owner!,
      (change) => {
        // The store owns its post-mutation list read. Other document changes still need reconciliation.
        if (!initial && change.origin !== "favorites-store") void reconcile();
      },
    );
    const stopRecovery = startRecoveryRefresh(wake, { background: false });
    return () => {
      active = false;
      cancelQuery?.();
      stopDocuments();
      stopRecovery();
    };
  }, [query, lease]);
  useLayoutEffect(() => {
    if (!selected || !matching || reading || removing || editing) return;
    const fresh = storedItems.find((item) => item.id === selected.id);
    if (readError) {
      if (
        document.activeElement ===
        detail.current?.closest("[data-workspace-panel]")
      )
        retryDetail.current?.focus();
      actions.current++;
      setInspecting(false);
      setInspectFailed(false);
      setOpening(false);
      setConfirmRemove(false);
      return;
    }
    if (
      !fresh ||
      fresh.revision !== selected.revision ||
      fresh.device_id !== selected.device_id
    ) {
      actions.current++;
      setInspecting(false);
      setInspectFailed(false);
      setOpening(false);
    }
    if (!fresh) {
      setConfirmRemove(false);
      // A new favorite may shift the open item beyond the loaded range.
      // Check one extra page automatically, then require explicit pagination.
      if (hasMore) {
        if (checkedOverflow.current !== selected.id) {
          checkedOverflow.current = selected.id;
          void useMessageFavorites
            .getState()
            .load(query, true, false, eligible.current);
        }
        return;
      }
      setSelected(null);
    } else if (fresh !== selected) {
      checkedOverflow.current = undefined;
      if (
        fresh.revision !== selected.revision ||
        fresh.device_id !== selected.device_id
      )
        setConfirmRemove(false);
      setOffset((start) =>
        start >= fresh.messages.length ||
        fresh.messages.filter((message) => message.file).length <= FILE_PAGE
          ? 0
          : start,
      );
      setSelected(fresh);
    }
  }, [
    matching,
    storedItems,
    selected,
    reading,
    removing,
    editing,
    readError,
    hasMore,
    query,
    lease,
  ]);
  const retireDetailActions = (keepConfirmation = false) => {
    if (!keepConfirmation) setConfirmRemove(false);
    actions.current++;
    removal.current++;
    setInspecting(false);
    setInspectFailed(false);
    setOpening(false);
    setRemoving(false);
    return actions.current;
  };
  const remove = async () => {
    if (!selected || removing || !lease.current()) return;
    retireDetailActions(true);
    const request = removal.current;
    const current = () => lease.current() && request === removal.current;
    setRemoving(true);
    setActionError(null);
    try {
      await useMessageFavorites.getState().remove(selected);
      if (current()) {
        searchAfterRemove.current = true;
        setSelected(null);
        setConfirmRemove(false);
      }
    } catch (e) {
      if (current()) {
        failedRemoval.current = true;
        setActionError(errorMessage(e));
      }
    } finally {
      if (current()) setRemoving(false);
    }
  };
  const original = async (item: MessageFavorite, message: FavoriteMessage) => {
    if (opening || !lease.current() || expired(message, interactionNow()))
      return;
    const request = retireDetailActions();
    const current = () => lease.current() && request === actions.current;
    const conversation = useChat.getState().active;
    setOpening(true);
    setActionError(null);
    try {
      const reference = {
        kind: item.source.kind,
        target: item.source.target,
        message_id: message.id,
      };
      const result = await readWithDeadline(() =>
        chat.searchContext(lease.owner!, reference),
      );
      if (!current()) return;
      if (useChat.getState().active !== conversation) {
        setActionError(t("search.navigationCancelled"));
        return;
      }
      if (
        result.status !== "found" ||
        !sameSearchReference(result.reference, reference) ||
        !result.messages.some(
          (row) =>
            row.id === message.id &&
            !row.recalled &&
            (row.expires_at_ms == null || row.expires_at_ms > interactionNow()),
        )
      ) {
        setActionError(t("search.contextUnavailable"));
        return;
      }
      const navigation = useChat.getState().open(
        {
          kind: item.source.kind,
          id: item.source.target,
          name: item.source_label || item.source.target,
        },
        { reference, context: result.messages.map(fromHistoryItem) },
      );
      // open() installs the new active request synchronously, before reload.
      const { active, activeRequest } = useChat.getState();
      await navigation;
      const now = useChat.getState();
      if (
        current() &&
        now.active === active &&
        now.activeRequest === activeRequest
      )
        onClose();
      else if (current()) setActionError(t("search.navigationCancelled"));
    } catch {
      if (current())
        setActionError(
          t(
            useChat.getState().active === conversation
              ? "search.contextUnavailable"
              : "search.navigationCancelled",
          ),
        );
    } finally {
      if (current()) setOpening(false);
    }
  };
  return (
    <>
      <WorkspacePanel
        frame="wide"
        className="flex flex-col overflow-clip"
        data-testid="message-favorites"
        onEscapeKeyDown={(event) => {
          if (confirmRemove) {
            event.preventDefault();
            if (!removing) {
              setConfirmRemove(false);
              removeTrigger.current?.focus();
            }
          }
        }}
      >
        <DialogHeader data-page-heading="">
          <DialogTitle data-tauri-drag-region="">
            {t("messageFavorites.title")}
          </DialogTitle>
          <DialogDescription>{t("messageFavorites.hint")}</DialogDescription>
        </DialogHeader>
        {removing && <p role="status">{t("common.loading")}</p>}
        {copyErrors.size > 0 && (
          <div className="max-h-28 overflow-y-auto">
            {Array.from(copyErrors, ([fileId, { message, stopped }]) => (
              <p
                key={fileId}
                role={stopped ? "status" : "alert"}
                className="break-all"
              >
                {message}{" "}
                <Button variant="ghost" onClick={() => reportCopy(fileId, "")}>
                  {t("common.dismiss")}
                </Button>
              </p>
            ))}
          </div>
        )}
        {forumEnabled && posts && forum ? (
          <div className="min-h-0 overflow-y-auto">
            <NearbySavedPanel api={forum} onClose={() => setPosts(false)} />
          </div>
        ) : storage ? (
          <Suspense fallback={<p role="status">{t("common.loading")}</p>}>
            <FavoriteStoragePanel
              initialDraft={storageDraft}
              remember={setStorageDraft}
              onBack={(name) => {
                setStorage(false);
                if (name) setQuery([...name].slice(0, 200).join(""));
              }}
            />
          </Suspense>
        ) : selected ? (
          <>
            {readError && (
              <div role="alert">
                {readError}
                <Button ref={retryDetail} disabled={reading} onClick={refresh}>
                  {t("common.retry")}
                </Button>
                <Button
                  onClick={() => {
                    retireDetailActions();
                    setSelected(null);
                    setActionError(null);
                    setConfirmRemove(false);
                  }}
                >
                  {t("messageFavorites.back")}
                </Button>
              </div>
            )}
            {loading && <p role="status">{t("common.loading")}</p>}
            {!loading &&
              !readError &&
              !editing &&
              !removing &&
              hasMore &&
              !storedItems.some((item) => item.id === selected.id) && (
                <div className="flex flex-wrap gap-2">
                  <Button
                    onClick={() =>
                      void useMessageFavorites
                        .getState()
                        .load(query, true, false, eligible.current)
                    }
                  >
                    {t("messageFavorites.loadMore")}
                  </Button>
                  <Button
                    onClick={() => {
                      retireDetailActions();
                      setSelected(null);
                      setActionError(null);
                      setConfirmRemove(false);
                    }}
                  >
                    {t("messageFavorites.back")}
                  </Button>
                </div>
              )}
            <div
              ref={detail}
              inert={removing || !!readError || loading}
              className={
                loading ||
                readError ||
                (!editing && !removing && !storedItems.includes(selected))
                  ? "hidden"
                  : "contents"
              }
            >
              <div className="flex flex-wrap items-center gap-2 border-b pb-3">
                <Button
                  size="sm"
                  data-workspace-row={"back:" + selected.id}
                  ref={detailBack}
                  variant="ghost"
                  onClick={() => {
                    retireDetailActions();
                    setSelected(null);
                    setActionError(null);
                    setConfirmRemove(false);
                  }}
                >
                  <ChevronLeft className="mr-1 h-4 w-4" aria-hidden="true" />
                  {t("messageFavorites.back")}
                </Button>
                <div className="flex-1" />
                <Button
                  disabled={inspecting}
                  aria-busy={inspecting}
                  data-workspace-row={"edit:" + selected.id}
                  size="sm"
                  variant="outline"
                  onClick={async () => {
                    // Refresh the exact saved item before editing. A removed remote item
                    // must never be silently restored by an editor holding an old copy.
                    if (!lease.current() || inspecting) return;
                    const request = retireDetailActions();
                    setInspecting(true);
                    setActionError(null);
                    try {
                      const result = await readWithDeadline(() =>
                        messageFavorites.inspect(lease.owner!, selected.source),
                      );
                      if (!lease.current() || request !== actions.current)
                        return;
                      if (!result.existing) {
                        setActionError(
                          t("messageFavorites.contentUnavailable"),
                        );
                        return;
                      }
                      setActionError(null);
                      setEditing(result.existing);
                    } catch (e) {
                      if (lease.current() && request === actions.current) {
                        setActionError(errorMessage(e));
                        setInspectFailed(true);
                      }
                    } finally {
                      if (lease.current() && request === actions.current)
                        setInspecting(false);
                    }
                  }}
                >
                  <Pencil className="mr-1 h-4 w-4" aria-hidden="true" />
                  {t(
                    inspecting
                      ? "common.loading"
                      : inspectFailed
                        ? "common.retry"
                        : "messageFavorites.edit",
                  )}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  data-skip-restore=""
                  ref={removeTrigger}
                  onClick={() => {
                    retireDetailActions(true);
                    setConfirmRemove(true);
                  }}
                >
                  <Trash2 className="mr-1 h-4 w-4" aria-hidden="true" />
                  {t("messageFavorites.remove")}
                </Button>
              </div>
              <div
                className="min-h-0 space-y-4 overflow-y-auto overscroll-contain px-1"
                key={offset}
                style={{
                  visibility: readError || loading ? "hidden" : undefined,
                }}
                ref={detailScroll}
                onScroll={(e) => {
                  if (e.currentTarget.clientHeight && !loading && !readError)
                    readingPosition.current = {
                      id: selected.id,
                      offset,
                      position: workspacePosition(e.currentTarget),
                    };
                }}
                data-expiry-clock={clock}
              >
                {selected.metadata.title && (
                  <h3 className="break-words font-display text-lg font-semibold">
                    {selected.metadata.title}
                  </h3>
                )}
                {selected.metadata.description && (
                  <p
                    className="select-text whitespace-pre-wrap [overflow-wrap:anywhere] rounded-md bg-accent/50 p-3 text-sm"
                    data-testid="favorite-detail-description"
                  >
                    {selected.metadata.description}
                  </p>
                )}
                <p className="break-words text-xs text-muted-foreground">
                  {t("messageFavorites.savedCopy")} ·{" "}
                  {selected.source_label || selected.source.target} ·{" "}
                  {formatDay(selected.saved_at_ms)}
                </p>
                <ol className="divide-y">
                  {selected.messages
                    .slice(offset, paginate ? offset + FILE_PAGE : undefined)
                    .map((message, index) => (
                      <li
                        data-reading-row={message.id}
                        key={message.id}
                        className="space-y-2 py-4"
                      >
                        <div className="flex flex-wrap gap-x-2 text-xs text-muted-foreground">
                          <span className="break-all font-medium text-foreground">
                            {message.sender_name || message.who}
                          </span>
                          <time>
                            {formatDay(message.wall_clock)}{" "}
                            {formatTime(message.wall_clock)}
                          </time>
                        </div>
                        {expired(message, clock) ? (
                          <p className="text-sm text-muted-foreground">
                            {t("messageFavorites.contentUnavailable")}
                          </p>
                        ) : (
                          <>
                            {(message.text || message.sticker) && (
                              <FavoriteMessageText
                                text={message.text}
                                sticker={message.sticker}
                                fallback=""
                              />
                            )}
                            {message.file && (
                              <FavoriteAttachment
                                key={message.file.file_conv}
                                file={message.file}
                                copying={copies.has(message.file.file_conv)}
                                trackCopy={trackCopy}
                                reportCopy={reportCopy}
                                copyFailure={copyErrors.get(
                                  message.file.file_conv,
                                )}
                              />
                            )}
                          </>
                        )}
                        {selected.metadata.notes[message.id] && (
                          <div className="rounded-md bg-accent/50 p-3">
                            <p className="mb-1 text-xs font-medium text-muted-foreground">
                              {t("messageFavorites.noteFor", {
                                index: offset + index + 1,
                              })}
                            </p>
                            <p className="whitespace-pre-wrap break-words text-sm">
                              {selected.metadata.notes[message.id]}
                            </p>
                          </div>
                        )}
                        <Button
                          size="sm"
                          variant="link"
                          className="h-auto px-0 text-xs"
                          data-workspace-row={
                            "original:" + selected.id + ":" + message.id
                          }
                          disabled={opening || expired(message, clock)}
                          onClick={() => original(selected, message)}
                        >
                          {t("messageFavorites.viewOriginal")}
                        </Button>
                      </li>
                    ))}
                </ol>
              </div>
              {paginate && (
                <FavoritePages
                  total={selected.messages.length}
                  offset={offset}
                  change={(value) => {
                    retireDetailActions();
                    setOffset(value);
                  }}
                />
              )}
              {confirmRemove && (
                <div className="space-y-2 border-t pt-3">
                  <p className="text-sm">
                    {t("messageFavorites.removeConfirm")}
                  </p>
                  <div className="flex gap-2">
                    <Button
                      size="sm"
                      data-skip-restore=""
                      variant="destructive"
                      disabled={removing}
                      onClick={() => void remove()}
                    >
                      {t("messageFavorites.remove")}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      disabled={removing}
                      data-workspace-row={"cancel-remove:" + selected.id}
                      ref={cancelRemoval}
                      autoFocus
                      onClick={() => {
                        setConfirmRemove(false);
                        removeTrigger.current?.focus();
                      }}
                    >
                      {t("common.cancel")}
                    </Button>
                  </div>
                </div>
              )}
            </div>
          </>
        ) : (
          <>
            <div className="flex flex-wrap items-center gap-2">
              <label className="relative block min-w-40 flex-1">
                <Search
                  className="pointer-events-none absolute left-3 top-2.5 h-4 w-4 text-muted-foreground"
                  aria-hidden="true"
                />
                <span className="sr-only">{t("messageFavorites.search")}</span>
                <Input
                  ref={(input) => {
                    if (input && searchAfterRemove.current) {
                      if (
                        !document.activeElement ||
                        document.activeElement === document.body
                      )
                        input.focus();
                      searchAfterRemove.current = false;
                    }
                  }}
                  data-testid="favorites-search"
                  data-workspace-row="favorites-search"
                  className="pl-9"
                  type="search"
                  autoComplete="off"
                  spellCheck={false}
                  value={query}
                  onKeyDown={(e) => {
                    if (
                      query &&
                      e.key === "Escape" &&
                      !e.defaultPrevented &&
                      !e.nativeEvent.isComposing &&
                      e.nativeEvent.keyCode !== 229
                    ) {
                      e.preventDefault();
                      e.stopPropagation();
                      setQuery("");
                    }
                  }}
                  maxLength={200}
                  onChange={(event) => setQuery(event.target.value)}
                  placeholder={t("messageFavorites.search")}
                />
              </label>
              {forumEnabled && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => setPosts(true)}
                >
                  {t("nearby.saved")}
                </Button>
              )}
              <Button
                variant="outline"
                size="sm"
                onClick={() => setStorage(true)}
              >
                {t("messageFavorites.storage")}
              </Button>
            </div>
            <div
              className="min-h-0 flex-1 overflow-y-auto overscroll-contain"
              ref={results}
              tabIndex={-1}
              onScroll={(e) => {
                if (!loading && !error)
                  position.current = {
                    query,
                    ...workspacePosition(e.currentTarget),
                  };
              }}
              aria-busy={loading}
            >
              {error && (
                <div role="alert" className="space-y-2 py-5 text-sm">
                  <p className="break-words text-destructive">{error}</p>
                  <Button variant="outline" onClick={refresh}>
                    {t("common.retry")}
                  </Button>
                </div>
              )}
              {!loading && !error && items.length === 0 && (
                <div className="grid min-h-full justify-items-center content-center px-4 py-4 text-center">
                  <Star
                    className="mx-auto mb-3 h-6 w-6 text-muted-foreground"
                    aria-hidden="true"
                  />
                  <p className="font-medium">
                    {t(
                      query.trim()
                        ? "messageFavorites.noResults"
                        : "messageFavorites.empty",
                    )}
                  </p>
                  <p className="mx-auto mt-2 max-w-sm text-sm text-muted-foreground">
                    {t(
                      query.trim()
                        ? "messageFavorites.searchHint"
                        : "messageFavorites.emptyHint",
                    )}
                  </p>
                </div>
              )}
              <ul className="divide-y">
                {items.map((item) => (
                  <li key={item.id}>
                    <button
                      type="button"
                      data-testid="favorite-item"
                      data-reading-row={item.id}
                      data-workspace-row={item.id}
                      ref={item.id === lastItem.current ? originRow : null}
                      className="block w-full space-y-1.5 rounded-md px-3 py-4 text-left hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                      onClick={() => {
                        retireDetailActions();
                        setOffset(0);
                        setSelected(item);
                        setActionError(null);
                      }}
                    >
                      <span className="block break-words text-sm font-semibold">
                        {item.metadata.title ||
                          item.source_label ||
                          t("messageFavorites.untitled")}
                      </span>
                      {item.metadata.description && (
                        <span className="line-clamp-2 block whitespace-pre-wrap break-words text-sm">
                          {item.metadata.description}
                        </span>
                      )}
                      <span className="line-clamp-2 block break-words text-xs text-muted-foreground">
                        {item.messages
                          .map((message) =>
                            expired(message, clock)
                              ? t("messageFavorites.contentUnavailable")
                              : messageSummary(message, t, packs, clock),
                          )
                          .filter(Boolean)
                          .join(" · ")}
                      </span>
                      {query.trim() &&
                        Object.entries(item.metadata.notes)
                          .filter(([, note]) =>
                            note
                              .toLocaleLowerCase()
                              .includes(query.trim().toLocaleLowerCase()),
                          )
                          .map(([id, note]) => (
                            <span
                              key={id}
                              className="line-clamp-2 block break-words text-xs text-signal"
                            >
                              {t("messageFavorites.messageNote")}: {note}
                            </span>
                          ))}
                      <span className="block text-xs text-muted-foreground">
                        {t("messageFavorites.messageCount", {
                          count: item.messages.length,
                        })}{" "}
                        · {formatDay(item.saved_at_ms)}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
              {loading && (
                <p
                  role="status"
                  className="py-4 text-center text-sm text-muted-foreground"
                >
                  {t("common.loading")}
                </p>
              )}
              {matching && !readError && hasMore && (
                <Button
                  variant="ghost"
                  className="mt-3 w-full"
                  disabled={loading}
                  onClick={() => {
                    paginationFocus.current = items.length;
                    results.current?.focus({ preventScroll: true });
                    void useMessageFavorites
                      .getState()
                      .load(query, true, false, eligible.current);
                  }}
                >
                  {t("messageFavorites.loadMore")}
                </Button>
              )}
            </div>
          </>
        )}
        {actionError && (
          <p role="alert" className="break-words text-sm text-destructive">
            {actionError}
          </p>
        )}
      </WorkspacePanel>
      {editing && (
        <FavoriteEditor
          key={`${editing.id}:${editing.revision}`}
          draft={itemDraft(editing, interactionNow())}
          onClose={() => {
            retireDetailActions();
            setEditing(null);
            setSelected(null);
          }}
        />
      )}
    </>
  );
}
