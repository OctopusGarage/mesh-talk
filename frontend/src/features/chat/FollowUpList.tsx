import { useShallow } from "zustand/react/shallow";
import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  ArrowLeft,
  Check,
  ChevronLeft,
  ChevronRight,
  Flag,
  Paperclip,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { chat } from "@/lib/api";
import {
  followUps,
  type FollowUp,
  type FollowUpPreview,
} from "@/lib/api/followUps";
import { displayIdentity } from "@/lib/displayIdentity";
import { formatDay, formatTime } from "@/lib/format";
import { readWithDeadline, startTrackedRead } from "@/lib/readDeadline";
import { isRefreshVisible, startRecoveryRefresh } from "@/lib/recoveryRefresh";
import { useChat, type Conversation } from "@/store/chat";
import { visibleUntil } from "@/store/chatExpiry";
import {
  fromHistoryItem,
  sameSearchReference,
} from "@/store/conversationState";
import {
  concealmentKey,
  useConcealmentLookup,
} from "@/store/messageConcealment";
import { captureRuntimeOwner } from "@/store/ownership";
import { useSettings } from "@/store/settings";
import { useFavoriteClock } from "./favorites/useFavoriteClock";
import { markerKey, useFollowUps } from "./useFollowUps";

const PAGE = 20;
const sourceKey = (r: FollowUp) => r.kind + ":" + r.target;
const button =
  "inline-flex shrink-0 items-center justify-center rounded-md p-2 text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring disabled:opacity-40";

function usePreviews(owner: string, page: FollowUp[]) {
  type Rows = Map<string, FollowUpPreview | null>;
  const [result, setResult] = useState<{
    page: FollowUp[];
    rows: Rows | null;
  }>();
  // Completing one item must not turn the other nineteen into loading placeholders.
  // Retain only still-visible rows, even if a new read never settles.
  if (result && result.page !== page) {
    const rows: Rows = new Map();
    for (const reference of page) {
      const key = markerKey(reference);
      const row = result.rows?.get(key);
      if (row !== undefined) rows.set(key, row);
    }
    setResult({ page, rows });
  }
  const [attempt, retry] = useState(0);
  useEffect(() => {
    if (!page.length) return;
    const lease = captureRuntimeOwner();
    let active = true,
      busy = false,
      dirty = false;
    const current = () => active && lease.current() && owner === lease.owner;
    const read = async () => {
      if (!current() || !isRefreshVisible()) return;
      if (busy) {
        dirty = true;
        return;
      }
      busy = true;
      dirty = false;
      const request = startTrackedRead(() => followUps.previews(owner, page));
      try {
        const rows = await request.result;
        if (current() && !dirty)
          setResult({
            page,
            rows: new Map(page.map((r, i) => [markerKey(r), rows[i]])),
          });
      } catch {
        if (current()) setResult({ page, rows: null });
      } finally {
        await request.settled;
        busy = false;
        if (dirty) void read();
      }
    };
    const stop = startRecoveryRefresh(() => void read(), {
      background: false,
      intervalMs: null,
    });
    const unsubscribe = useChat.subscribe((now, before) => {
      if (now.historyRevision !== before.historyRevision) void read();
    });
    void read();
    return () => {
      active = false;
      stop();
      unsubscribe();
    };
  }, [owner, page, attempt]);
  return {
    rows: result?.rows,
    retry: () => retry((n) => n + 1),
  };
}

export function FollowUpList({
  owner,
  conversations,
  back,
}: {
  owner: string;
  conversations: Map<string, Conversation>;
  back: () => void;
}) {
  const { t } = useTranslation();
  const session = useFollowUps()!;
  const { items } = session;
  const [page, setPage] = useState(0);
  const maxPage = Math.max(0, Math.ceil((items?.length ?? 0) / PAGE) - 1);
  const index = Math.min(page, maxPage);
  if (index !== page) setPage(index);
  const hidden = useConcealmentLookup();
  const peers = useChat((s) => s.peers);
  const accounts = useChat((s) => s.accounts);
  const favorites = useChat((s) => s.favorites);
  const selected = useChat((s) => s.searchTarget);
  const policy = useSettings((s) => s.local);
  const slice = useMemo(
    () => items?.slice(index * PAGE, (index + 1) * PAGE) ?? [],
    [items, index],
  );
  // A new roster object or unrelated history edit must not restart a pending jump.
  const allowed = useChat(
    useShallow((state) =>
      slice.filter(
        (r) =>
          conversations.has(sourceKey(r)) &&
          !hidden(concealmentKey(owner, sourceKey(r), r.message_id)) &&
          !state.deleted[sourceKey(r)]?.includes(r.message_id),
      ),
    ),
  );
  const recalled = useChat(
    useShallow((state) =>
      allowed.filter((r) =>
        state.messages[sourceKey(r)]?.some(
          (m) => m.recalled && m.id === r.message_id,
        ),
      ),
    ),
  );
  const { rows, retry } = usePreviews(owner, allowed);
  const deadlines = slice.map((r) => {
    const row = rows?.get(markerKey(r));
    return row
      ? visibleUntil(
          { wallClock: row.wall_clock, expiresAtMs: row.expires_at_ms },
          policy,
        )
      : Infinity;
  });
  const [runtime] = useState(captureRuntimeOwner);
  const now = useFavoriteClock(deadlines, false, runtime.current);
  const [error, setError] = useState<string>();
  const [opening, setOpening] = useState<string>();
  const navigation = useRef({ version: 0 });
  const list = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    setOpening(undefined);
    setError(undefined);
    const visits = navigation.current;
    return () => {
      visits.version++;
    };
  }, [allowed, recalled]);
  useLayoutEffect(() => {
    if (list.current) list.current.scrollTop = 0;
  }, [index]);
  const navigate = async (reference: FollowUp, conversation: Conversation) => {
    const lease = captureRuntimeOwner();
    const request = ++navigation.current.version;
    const { activeRequest } = useChat.getState();
    const current = () =>
      lease.current() && request === navigation.current.version;
    setOpening(markerKey(reference));
    setError(undefined);
    try {
      const result = await readWithDeadline(() =>
        chat.searchContext(owner, reference),
      );
      if (!current()) return;
      const state = useChat.getState();
      if (activeRequest !== state.activeRequest || !isRefreshVisible()) return;
      const source = result.messages.find((m) => m.id === reference.message_id);
      if (
        result.status !== "found" ||
        !sameSearchReference(result.reference, reference) ||
        !source ||
        source.recalled ||
        source.protection ||
        visibleUntil(
          { wallClock: source.wall_clock, expiresAtMs: source.expires_at_ms },
          useSettings.getState().local,
        ) <= Math.max(now, Date.now()) ||
        state.deleted[sourceKey(reference)]?.includes(reference.message_id) ||
        state.messages[sourceKey(reference)]?.some(
          (m) => m.id === reference.message_id && m.recalled,
        ) ||
        hidden(
          concealmentKey(owner, sourceKey(reference), reference.message_id),
        )
      ) {
        setError(markerKey(reference));
        retry();
        return;
      }
      void state.open(conversation, {
        reference,
        followUp: true,
        context: result.messages.map(fromHistoryItem),
      });
    } catch {
      if (current()) setError(markerKey(reference));
    } finally {
      if (current()) setOpening(undefined);
    }
  };
  const failure = session.failed || rows === null;
  return (
    <section
      data-testid="follow-up-list"
      aria-label={t("followUps.title")}
      className="flex min-h-0 flex-1 flex-col px-2 pb-2"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          back();
        }
      }}
    >
      <div className="flex items-center justify-between py-1 text-xs">
        <button type="button" className={button + " gap-1"} onClick={back}>
          <ArrowLeft size={14} />
          {t("common.back")}
        </button>
        {maxPage > 0 && (
          <div className="flex items-center gap-1 tabular-nums">
            <button
              className={button}
              disabled={!index}
              aria-label={t("followUps.previous")}
              onClick={() => setPage(index - 1)}
            >
              <ChevronLeft size={16} />
            </button>
            {index + 1} / {maxPage + 1}
            <button
              className={button}
              disabled={index === maxPage}
              aria-label={t("followUps.next")}
              onClick={() => setPage(index + 1)}
            >
              <ChevronRight size={16} />
            </button>
          </div>
        )}
      </div>
      {failure && (
        <div role="alert" className="px-2 text-sm">
          {t("common.loadFailed")}{" "}
          <button
            className={button}
            onClick={session.failed ? session.retry : retry}
          >
            {t("common.retry")}
          </button>
        </div>
      )}
      {!items && !failure && (
        <p role="status" className="px-2 text-sm">
          {t("common.loading")}
        </p>
      )}
      {items?.length === 0 && (
        <div className="mx-auto my-8 space-y-3 px-4 text-center text-sm text-muted-foreground">
          <Flag className="mx-auto size-6" />
          <p>{t("followUps.empty")}</p>
        </div>
      )}
      <div
        ref={list}
        className="min-h-0 flex-1 space-y-1 overflow-y-auto overscroll-contain"
      >
        {slice.map((r, i) => {
          const key = markerKey(r);
          const row = rows?.get(key);
          const conv = conversations.get(sourceKey(r));
          const loading = allowed.includes(r) && !failure && row === undefined;
          const retired = row?.recalled || recalled.includes(r);
          const live = !!row && !retired && deadlines[i] > now;
          const active =
            selected &&
            "reference" in selected &&
            sameSearchReference(selected.reference, r);
          const author =
            live &&
            (row.from_me
              ? t("common.you")
              : r.kind === "channel"
                ? displayIdentity({
                    deviceId: row.who,
                    accounts,
                    peers,
                    favorites,
                  }).name
                : null);
          const label = conv?.name ?? t("followUps.unavailable");
          return (
            <div
              key={key}
              className={
                "flex items-center rounded-lg p-1 " +
                (active ? "bg-signal/10" : "hover:bg-accent/60")
              }
            >
              <button
                type="button"
                data-testid="follow-up-open"
                disabled={
                  !conv ||
                  !allowed.includes(r) ||
                  retired ||
                  deadlines[i] <= now
                }
                onClick={() => conv && void navigate(r, conv)}
                aria-current={active ? "true" : undefined}
                aria-busy={opening === key}
                className="min-w-0 flex-1 rounded-md px-1.5 py-2 text-left focus-visible:ring-2 focus-visible:ring-ring"
              >
                <span className="flex items-center justify-between gap-2 text-xs">
                  <bdi className="truncate font-medium">{label}</bdi>
                  {live && (
                    <time
                      className="shrink-0 text-[11px] text-muted-foreground"
                      title={
                        formatDay(row.wall_clock) +
                        " " +
                        formatTime(row.wall_clock)
                      }
                    >
                      {formatDay(row.wall_clock) === formatDay(now)
                        ? formatTime(row.wall_clock)
                        : formatDay(row.wall_clock)}
                    </time>
                  )}
                </span>
                <span className="mt-1 line-clamp-2 break-words text-[13px] leading-5 text-muted-foreground">
                  {loading ? (
                    t("common.loading")
                  ) : retired ? (
                    t("followUps.recalled")
                  ) : !live ? (
                    t("followUps.unavailable")
                  ) : (
                    <>
                      {author && <>{author} · </>}
                      {row.attachment && (
                        <Paperclip className="inline size-3.5" />
                      )}{" "}
                      {row.text || t("composer.message")}
                    </>
                  )}
                </span>
                {error === key && (
                  <span role="status" className="text-xs text-destructive">
                    {t("followUps.unavailable")}
                  </span>
                )}
              </button>
              <button
                type="button"
                data-testid="follow-up-done"
                disabled={session.busy}
                className={button + " group/done"}
                onClick={() => session.change(r, false, live)}
                title={t("followUps.done")}
                aria-label={t("followUps.done") + " · " + label}
              >
                <span className="flex size-4 items-center justify-center rounded-full border border-muted-foreground/70 group-hover/done:border-signal group-focus-visible/done:border-signal">
                  <Check className="size-3 text-signal opacity-0 group-hover/done:opacity-100 group-focus-visible/done:opacity-100" />
                </span>
              </button>
            </div>
          );
        })}
      </div>
      <p className="px-2 pt-2 text-xs text-muted-foreground">
        {t("followUps.local")}
      </p>
    </section>
  );
}
