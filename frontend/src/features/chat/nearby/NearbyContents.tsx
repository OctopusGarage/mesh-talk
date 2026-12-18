import type { ForumPageProps } from "./NearbyDialog";
import { prefetchCandidate, restoreDraft } from "./forumWorkspace";
import { FeatureStage } from "../FeatureStage";
import { useEffect, useRef, useState, useMemo } from "react";
import {
  ArrowLeft,
  CircleAlert,
  WifiOff,
  CircleCheck,
  X,
  Bookmark,
  Globe2,
  PenLine,
  Radio,
  RefreshCw,
  SlidersHorizontal,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Avatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import { nearbyApi, type NearbyBoard, type NearbyPost } from "@/lib/api/nearby";
import { displayIdentity } from "@/lib/displayIdentity";
import { shortId } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import type { PeerInfo } from "@/lib/types";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";
import { NearbySavedPanel } from "./NearbySavedPanel";
import { NearbyConflictEditor } from "./NearbyConflictEditor";
import { createNearbyReader } from "./nearbyReader";

import { ForumAuthorHeader, ForumPostList } from "./ForumPostList";
import {
  titledText,
  splitPostTitle,
  unavailableAuthor,
} from "./postPresentation";
import { ForumBody } from "./ForumBody";
import { ForumEditor, type ForumDraft } from "./ForumEditor";
import { packForumBody, unpackForumBody } from "./forumContent";

function authorName(post: NearbyPost) {
  const { user } = useAuth.getState();
  if (post.owned && user) return user.display_name || user.username;
  const { accounts, peers, favorites } = useChat.getState();
  return displayIdentity({
    accountId: post.author,
    deviceId: post.device,
    accounts,
    peers,
    favorites,
  }).name;
}

const PAGE_SIZE = 128;
function rosterRoutes(peers: PeerInfo[]) {
  return new Map(
    peers
      .filter((p) => !p.post_office && p.online !== false)
      .map((p) => [
        p.user_id,
        JSON.stringify([
          p.account_id,
          p.addr,
          p.discovered_on_lan,
          p.directly_reachable,
        ]),
      ]),
  );
}

export default function NearbyContents({
  onRetry,
  onClose,
  parked,
  setParked,
}: ForumPageProps & {
  onRetry: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [board, setBoard] = useState<NearbyBoard | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [refreshing, setRefreshing] = useState(false);
  const [offset, setOffset] = useState(0);
  const [pages, setPages] = useState<Record<string, number | null>>({});
  const [selected, setSelected] = useState<{
    post: NearbyPost;
    body: string;
    images?: string[];
    markdown?: boolean;
    revision: number;
  } | null>(null);
  const [draft, setDraft] = useState<ForumDraft | null>(null);

  const lastDraft = useRef<string | null>(null);
  const [resumed, setResumed] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const [history, setHistory] = useState(false);
  const [prefetch, setPrefetch] = useState(false);
  const attempts = useRef(new Set<string>());
  const [fetching, setFetching] = useState(false);
  const browsing = useRef<{ recent: boolean; author: string | null }>({
    recent: false,
    author: null,
  });
  const [recent, setRecent] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [savedOpen, setSavedOpen] = useState(false);
  const [notice, setNotice] = useState("");
  const [cacheBytes, setCacheBytes] = useState<number | null>(null);
  const clearConfirm = cacheBytes !== null;
  const [withdraw, setWithdraw] = useState(false);
  const view = useRef<{
    api: ReturnType<typeof nearbyApi>;
    current: () => boolean;
    snapshot: (
      offset?: number,
      seek?: (page: NearbyPost[]) => boolean,
      direction?: number,
    ) => Promise<string[]>;
    refresh: (all: boolean) => Promise<void>;
    page: (device: string, before: number) => Promise<void>;
  } | null>(null);
  const running = useRef(false);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!lease.owner) return;
    const api = nearbyApi(lease.owner, crypto.randomUUID());
    let active = true;
    let version = 0;
    let watching = false;
    const current = () => active && lease.current();
    let pageOffset = 0;
    const snapshot = async (
      nextOffset = pageOffset,
      seek?: (page: NearbyPost[]) => boolean,
      direction = 1,
    ) => {
      const request = ++version;
      const query = browsing.current;
      const load = (open: boolean, offset: number) =>
        api.board(
          open,
          offset,
          query.author || query.recent ? query : undefined,
        );
      let data = await load(request === 1, nextOffset);
      if (current() && data.workspace) {
        const { draft, seen, history } = data.workspace;
        lastDraft.current = draft;
        setHistory(history);
        setRead(new Map(seen.map(([a, id, rev]) => [a + ":" + id, rev])));
        try {
          setParked(draft ? restoreDraft(draft) : null);
        } catch (e) {
          setError(errorMessage(e));
        }
        data = { ...data, workspace: undefined };
      }
      // Scan only on explicit navigation. Never keep bodies or intermediate pages.
      for (
        let scanned = 1;
        seek && scanned < 8 && !seek(data.posts);
        scanned++
      ) {
        if (!current() || request !== version) return [];
        if (direction > 0 ? !data.more : nextOffset === 0) break;
        nextOffset += direction * PAGE_SIZE;
        data = await load(false, nextOffset);
      }
      if (
        current() &&
        request === version &&
        nextOffset > 0 &&
        !data.more &&
        !data.posts.length
      ) {
        nextOffset = 0;

        data = await load(false, 0);
      }
      if (current() && request === version) {
        if (!watching && data.scope !== undefined) {
          watching = true;
          void api
            .watch((device) => {
              if (!current()) return;
              if (device) reader.forget(device);
              void refresh(device === null);
            })
            .catch((e) => {
              if (current()) setError(errorMessage(e));
            });
        }
        pageOffset = nextOffset;
        setOffset(nextOffset);
        setBoard(data);
        setPages((previous) =>
          Object.fromEntries(
            Object.entries(previous).filter(([key]) =>
              data.peers.includes(key),
            ),
          ),
        );
        setSelected((previous) => {
          if (!previous) return null;
          return data.posts.some(
            (post) =>
              post.id === previous.post.id &&
              post.author === previous.post.author,
          )
            ? previous
            : null;
        });
      }
      return data.peers;
    };
    const page = async (device: string, before: number | null = null) => {
      const { next } = await api.refresh(device, before);
      if (current()) setPages((previous) => ({ ...previous, [device]: next }));
    };
    const reader = createNearbyReader(snapshot, page, current, (e) =>
      setError(errorMessage(e)),
    );
    const refresh = async (all: boolean) => {
      if (!current()) return;
      setRefreshing(true);
      await reader.run(all);
      if (current()) setRefreshing(false);
    };
    view.current = { api, current, snapshot, refresh, page };
    void refresh(true);
    const unsubscribe = useChat.subscribe((state, previous) => {
      if (state.peers === previous.peers) return;
      const before = rosterRoutes(previous.peers);
      const after = rosterRoutes(state.peers);
      let changed = before.size !== after.size;
      for (const [device, route] of after) {
        if (before.get(device) !== route) {
          reader.forget(device);
          changed = true;
        }
      }
      if (changed) void refresh(false);
    });
    const cancelPolicy = useContactPolicy.subscribe((state, previous) => {
      if (state.contacts !== previous.contacts) void refresh(false);
    });
    const cancelPrivacy = usePrivacy.subscribe((state, previous) => {
      if (state.snapshot?.invisible !== previous.snapshot?.invisible)
        void refresh(false);
    });
    return () => {
      active = false;
      cancelPolicy();
      cancelPrivacy();
      unsubscribe();
      view.current = null;
      void api.close().catch(() => {});
    };
  }, [setParked]);
  const act = async (
    work: (context: NonNullable<typeof view.current>) => Promise<void>,
  ) => {
    const context = view.current;
    if (!context?.current() || running.current) return;
    running.current = true;
    setBusy(true);
    setError("");
    try {
      await work(context);
    } catch (e) {
      if (context.current()) setError(errorMessage(e));
    } finally {
      running.current = false;
      if (context.current()) setBusy(false);
    }
  };
  const browse = (author: string | null, recent: boolean) =>
    act(async (context) => {
      const previous = browsing.current;
      browsing.current = { author, recent };
      try {
        await context.snapshot(0);
      } catch (e) {
        browsing.current = previous;
        throw e;
      }
      if (!context.current()) return;
      setRecent(recent);
      setAuthor(author);
      setSelected(null);
      if (list.current) list.current.scrollTop = 0;
    });
  const storeDraft = (next: ForumDraft | null) =>
    act(async (context) => {
      const raw = next ? JSON.stringify(next) : null;
      await context.api.replaceDraft(lastDraft.current, raw);
      if (!context.current()) return;
      lastDraft.current = raw;
      setDeleting(false);
      setParked(next);
      setResumed(false);
      setDraft(null);
      setSelected(null);
    });
  const openPost = (post: NearbyPost) =>
    act(async (context) => {
      const result = await context.api.read(post.device, post.id, post.author);
      if (!context.current()) return;
      setRead((previous) => {
        const next = new Map(previous);
        const id = post.author + ":" + post.id;
        next.delete(id);
        next.set(id, result.revision);
        if (next.size > 2048) next.delete(next.keys().next().value!);
        return next;
      });
      setSelected({ post, ...result });
      setWithdraw(false);
      await context.api.markRead(post.author, post.id, result.revision);
      if (context.current()) await context.snapshot();
    });
  const save = (body: string | null) =>
    act(async (context) => {
      const id = body === null ? selected?.post.id : draft?.id;
      const revision = body === null ? selected?.revision : draft?.revision;
      if (!id || revision == null) return;
      await context.api.write(
        id,
        revision,
        body,
        body ? packed?.data : undefined,
        !!body && packed?.markdown,
      );
      if (!context.current()) return;
      if (body && resumed && id === parked?.id) {
        try {
          await context.api.replaceDraft(lastDraft.current, null);
          if (!context.current()) return;
          lastDraft.current = null;
          setParked(null);
        } catch (e) {
          if (!context.current()) return;
          setError(errorMessage(e));
        }
      }
      if (body && !revision) {
        browsing.current = { recent, author: null };
        setQuery("");
        setFilter("all");
        setAuthor(null);
      }
      if (body && !revision && scope === "off")
        setNotice(t("nearby.localPublish"));
      setResumed(false);
      setDraft(null);
      setSelected(null);
      setWithdraw(false);
      await context.snapshot(0);
    });
  const post =
    selected &&
    board?.posts.find(
      (p) => p.id === selected.post.id && p.author === selected.post.author,
    );
  const packed =
    draft &&
    packForumBody(
      titledText(draft.text, draft.title, draft.markdown),
      draft.markdown,
      draft.images,
    );
  const byteCount = packed ? new TextEncoder().encode(packed.body).length : 0;
  const scope = board?.scope ?? (board?.sharing ? "lan" : "off");
  const scopeLabel = t(
    scope === "all_eligible"
      ? "nearby.scopeAll"
      : scope === "lan"
        ? "nearby.scopeLan"
        : "nearby.scopeOff",
  );
  const screen = savedOpen
    ? "saved"
    : draft
      ? "editor"
      : selected && post
        ? "reader"
        : "board";
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<"all" | "own" | "offline" | "unread">(
    "all",
  );
  const [read, setRead] = useState(new Map<string, number>());
  const [author, setAuthor] = useState<string | null>(null);
  const normalized = query.trim().toLocaleLowerCase();
  const matches = (p: NearbyPost) =>
    (!author || p.author === author) &&
    (filter === "all" ||
      (filter === "own" && p.owned) ||
      (filter === "offline" && (p.owned || p.cached)) ||
      (filter === "unread" &&
        read.get(p.author + ":" + p.id) !== p.revision)) &&
    (!normalized ||
      (p.preview + " " + authorName(p))
        .toLocaleLowerCase()
        .includes(normalized));
  const visible = board?.posts.filter(matches) ?? [];
  const seek =
    normalized || author || filter !== "all"
      ? (posts: NearbyPost[]) => posts.some(matches)
      : undefined;
  const navigate = (direction: 1 | -1) =>
    act(async (c) => {
      await c.snapshot(
        Math.max(0, offset + direction * PAGE_SIZE),
        seek,
        direction,
      );
      if (c.current() && list.current) list.current.scrollTop = 0;
    });
  if (recent) visible.sort((a, b) => b.updated - a.updated);
  const candidate =
    prefetch && !refreshing && !busy && !fetching && screen === "board" && board
      ? prefetchCandidate(visible, board.peers, attempts.current)
      : undefined;
  useEffect(() => {
    const c = view.current;
    if (!candidate || !c?.current() || running.current) return;
    const key = candidate.author + ":" + candidate.id;
    if (attempts.current.has(key) || attempts.current.size >= 2) return;
    attempts.current.add(key);
    setFetching(true);
    void c.api
      .read(candidate.device, candidate.id, candidate.author)
      .then(() => (c.current() ? c.snapshot() : undefined))
      .catch((e) => {
        if (c.current()) setError(errorMessage(e));
      })
      .finally(() => {
        if (c.current()) setFetching(false);
      });
  }, [candidate]);
  const date = useMemo(
    () =>
      new Intl.DateTimeFormat(i18n.resolvedLanguage, {
        dateStyle: "medium",
        timeStyle: "short",
      }),
    [i18n.resolvedLanguage],
  );
  const list = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const focusKey =
    screen === "reader"
      ? selected?.post.author + ":" + selected?.post.id
      : screen;
  const previousScreen = useRef<string>("");
  const returnTarget = useRef("");
  useEffect(() => {
    if (previousScreen.current === focusKey) return;
    previousScreen.current = focusKey;
    if (screen === "editor") return;
    const target =
      screen === "board" && returnTarget.current
        ? list.current?.querySelector<HTMLElement>(
            `[data-forum-focus="${CSS.escape(returnTarget.current)}"]:not(:disabled)`,
          )
        : null;
    (target ?? (screen === "board" ? list.current : panel.current))?.focus({
      preventScroll: true,
    });
  }, [screen, focusKey]);
  return (
    <section
      className="flex min-h-0 flex-1 flex-col"
      onKeyDown={(e) => {
        if (
          e.key !== "Escape" ||
          e.defaultPrevented ||
          busy ||
          draft ||
          savedOpen
        )
          return;
        e.preventDefault();
        if (selected) {
          setSelected(null);
          setWithdraw(false);
        } else if (query) setQuery("");
        else onClose();
      }}
    >
      <header className="grid grid-cols-[1fr_auto_1fr] items-center gap-3 border-b px-4 py-3">
        <Button
          autoFocus
          className="justify-self-start"
          variant="ghost"
          disabled={!!draft || savedOpen}
          onClick={onClose}
        >
          <ArrowLeft />
          {t("common.back")}
        </Button>
        <h2 className="flex items-center gap-2 text-base font-semibold">
          {t(
            savedOpen
              ? "nearby.saved"
              : draft
                ? draft.revision
                  ? "nearby.edit"
                  : "nearby.compose"
                : "earlyAccess.forumAlias",
          )}
          {!savedOpen && !draft && <FeatureStage feature="forum" />}
        </h2>
      </header>
      {notice && !error && (
        <p
          role="status"
          className="flex items-center gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-sm"
        >
          <CircleCheck size={16} className="shrink-0 text-primary" />
          {notice}
        </p>
      )}
      {error && (
        <div
          role="alert"
          className="flex items-start gap-3 rounded-lg border bg-muted/40 px-3 py-2.5 text-sm"
        >
          {unavailableAuthor(error) ? (
            <WifiOff
              size={17}
              className="mt-0.5 shrink-0 text-muted-foreground"
            />
          ) : (
            <CircleAlert
              size={17}
              className="mt-0.5 shrink-0 text-destructive"
            />
          )}
          <div className="min-w-0 flex-1">
            <strong>
              {t(
                unavailableAuthor(error)
                  ? "nearby.unavailable"
                  : "nearby.actionFailed",
              )}
            </strong>
            <p className="mt-0.5 break-words text-muted-foreground">
              {unavailableAuthor(error) ? t("nearby.unavailableHint") : error}
            </p>
          </div>
          <Button
            variant="ghost"
            size="icon"
            className="size-7 shrink-0"
            aria-label={t("common.dismiss")}
            onClick={() => setError("")}
          >
            <X />
          </Button>
        </div>
      )}
      <div className="flex min-h-0 flex-1">
        <div
          ref={panel}
          tabIndex={-1}
          key={focusKey}
          className={
            board && screen === "board"
              ? "contents"
              : "mx-auto grid min-w-0 max-w-3xl flex-1 grid-cols-[minmax(0,1fr)] content-start gap-5 overflow-y-auto overscroll-contain p-5 outline-none sm:p-8"
          }
        >
          {!board && (
            <Button disabled={refreshing} onClick={onRetry}>
              {t("nearby.refresh")}
            </Button>
          )}
          {board && (
            <>
              {savedOpen && view.current ? (
                <NearbySavedPanel
                  api={view.current.api}
                  onClose={() => setSavedOpen(false)}
                />
              ) : draft !== null ? (
                <form
                  className="grid gap-3"
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (
                      !preparing &&
                      packed &&
                      draft.text.trim() &&
                      byteCount <= 8192
                    )
                      void save(packed.body);
                  }}
                >
                  <ForumEditor
                    api={view.current!.api}
                    draft={draft}
                    disabled={busy || preparing}
                    onChange={setDraft}
                    onBusy={setPreparing}
                    onError={setError}
                  />
                  <p className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                    <span className="inline-flex items-center gap-1.5">
                      <Globe2 size={14} />
                      {scopeLabel}
                    </span>
                    <span
                      className={
                        byteCount > 8192 ? "text-destructive" : undefined
                      }
                    >
                      {byteCount} / 8192 B
                    </span>
                  </p>
                  {scope === "off" && !draft.revision && (
                    <p className="text-sm text-muted-foreground">
                      {t("nearby.audience")}
                    </p>
                  )}
                  <div className="flex flex-wrap justify-end gap-2">
                    {(!parked || resumed) && (
                      <Button
                        variant="outline"
                        type="button"
                        disabled={busy || preparing}
                        onClick={() => void storeDraft(draft)}
                      >
                        {t("nearby.keep")}
                      </Button>
                    )}
                    <Button
                      type="button"
                      variant="ghost"
                      disabled={busy || preparing}
                      onClick={() => {
                        setResumed(false);
                        setDraft(null);
                      }}
                    >
                      {t("common.cancel")}
                    </Button>
                    <Button
                      type="submit"
                      disabled={
                        busy ||
                        preparing ||
                        !draft.text.trim() ||
                        byteCount > 8192
                      }
                    >
                      {draft.revision ? t("common.save") : t("nearby.publish")}
                    </Button>
                  </div>
                </form>
              ) : selected && post ? (
                <>
                  <Button
                    disabled={busy}
                    variant="ghost"
                    className="justify-self-start"
                    onClick={() => {
                      setSelected(null);
                      setWithdraw(false);
                    }}
                  >
                    <ArrowLeft size={16} />
                    {t("nearby.back")}
                  </Button>
                  <p
                    dir="auto"
                    className="flex items-center gap-2 break-all text-sm font-semibold"
                  >
                    <Avatar
                      id={post.author}
                      name={authorName(post)}
                      size={28}
                    />
                    <button
                      className="hover:underline"
                      onClick={() => {
                        void browse(post.author, true);
                        setFilter("all");
                        setQuery("");
                      }}
                    >
                      {authorName(post)}
                    </button>
                    {post.updated > 0 &&
                      Number.isFinite(new Date(post.updated).valueOf()) && (
                        <span className="text-xs font-normal text-muted-foreground">
                          {date.format(post.updated)}
                        </span>
                      )}
                  </p>
                  <article className="min-w-0 [overflow-wrap:anywhere] [&>div]:gap-3 [&>div]:text-base [&>div]:leading-8 [&_h2]:text-2xl [&_pre]:p-4">
                    <ForumBody
                      body={selected.body}
                      images={selected.images}
                      markdown={selected.markdown}
                    />
                  </article>
                  {selected.revision !== post.revision && (
                    <p role="status" className="text-sm text-muted-foreground">
                      {t("nearby.stale")}
                    </p>
                  )}
                  <div className="flex flex-wrap gap-2">
                    <Button
                      variant="outline"
                      disabled={busy}
                      onClick={() =>
                        void act(async (c) => {
                          await c.api.bookmark(post.device, post.id);
                          if (c.current()) setNotice(t("nearby.bookmarked"));
                        })
                      }
                    >
                      {t("nearby.bookmark")}
                    </Button>
                    {post.owned && view.current && (
                      <NearbyConflictEditor
                        api={view.current.api}
                        id={post.id}
                        onResolved={() => {
                          setSelected(null);
                          void view.current?.snapshot();
                        }}
                      />
                    )}
                    {post.owned &&
                      (withdraw ? (
                        <>
                          <Button
                            variant="ghost"
                            disabled={busy}
                            onClick={() => setWithdraw(false)}
                          >
                            {t("common.cancel")}
                          </Button>
                          <Button
                            variant="destructive"
                            disabled={busy}
                            onClick={() => void save(null)}
                          >
                            {t("nearby.confirm")}
                          </Button>
                        </>
                      ) : (
                        <>
                          <Button
                            variant="outline"
                            disabled={busy}
                            onClick={() => {
                              const doc = unpackForumBody(
                                selected.body,
                                selected.images,
                                selected.markdown,
                              );
                              setDraft({
                                ...doc,
                                ...splitPostTitle(doc.text, doc.markdown),
                                id: selected.post.id,
                                revision: selected.revision,
                              });
                            }}
                          >
                            {t("nearby.edit")}
                          </Button>
                          <Button
                            variant="ghost"
                            disabled={busy}
                            onClick={() => setWithdraw(true)}
                          >
                            {t("nearby.withdraw")}
                          </Button>
                        </>
                      ))}
                  </div>
                </>
              ) : null}
            </>
          )}
        </div>
        {board && (
          <div
            ref={list}
            tabIndex={-1}
            className={
              screen === "board"
                ? "mx-auto grid min-w-0 w-full max-w-4xl grid-cols-[minmax(0,1fr)] content-start gap-4 overflow-y-auto p-5 outline-none"
                : screen === "reader"
                  ? "order-first hidden w-[36%] min-w-80 max-w-md grid-cols-[minmax(0,1fr)] shrink-0 content-start gap-4 overflow-y-auto border-e p-4 outline-none lg:grid"
                  : "hidden"
            }
          >
            {author && (
              <ForumAuthorHeader
                author={author}
                posts={board.posts}
                authorName={authorName}
                onBack={() => void browse(null, recent)}
                busy={busy}
              />
            )}
            <div className="flex flex-wrap gap-2">
              {parked && (
                <Button
                  variant="ghost"
                  disabled={busy}
                  onClick={() =>
                    deleting ? void storeDraft(null) : setDeleting(true)
                  }
                >
                  {t(deleting ? "nearby.confirmDraft" : "nearby.deleteDraft")}
                </Button>
              )}
              {parked && (
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setDeleting(false);
                    setResumed(true);
                    setDraft(parked);
                    setSelected(null);
                  }}
                >
                  {t("nearby.resume")}
                </Button>
              )}
              <Button
                data-forum-focus="compose"
                onFocus={() => {
                  returnTarget.current = "compose";
                }}
                disabled={busy}
                onClick={() =>
                  setDraft({
                    title: "",
                    text: "",
                    markdown: true,
                    images: [],
                    id: crypto.randomUUID().replace(/-/g, ""),
                    revision: 0,
                  })
                }
              >
                <PenLine size={16} />
                {t("nearby.compose")}
              </Button>
              <Button
                variant="ghost"
                title={t("nearby.refresh")}
                size="icon"
                disabled={refreshing || busy}
                onClick={() => {
                  setError("");
                  void view.current?.refresh(true);
                }}
              >
                <RefreshCw size={16} />
                <span className="sr-only">{t("nearby.refresh")}</span>
              </Button>

              <Button
                data-forum-focus="saved"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setNotice("");
                  returnTarget.current = "saved";
                  setSavedOpen(true);
                }}
              >
                <Bookmark size={16} />
                {t("nearby.saved")}
              </Button>
              <details
                key={screen}
                className="group w-full rounded-lg border bg-muted/20"
              >
                <summary className="flex cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-2 text-sm text-muted-foreground hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
                  <Globe2 size={15} />
                  <span className="min-w-0 flex-1">{scopeLabel}</span>
                  <SlidersHorizontal size={15} />
                  <span className="sr-only">{t("nearby.scope")}</span>
                </summary>
                <div className="grid gap-3 border-t p-3">
                  <label className="flex items-start gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={prefetch}
                      disabled={fetching}
                      onChange={(e) => setPrefetch(e.target.checked)}
                    />
                    {t("nearby.prefetch")}
                  </label>
                  <label className="flex items-start gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={board.hosting === true}
                      disabled={busy}
                      onChange={(e) => {
                        const enabled = e.target.checked;
                        void act(async (c) => {
                          await c.api.hosting(scope, enabled);
                          if (c.current()) await c.snapshot();
                        });
                      }}
                    />
                    {t("nearby.hosting")}
                  </label>
                  {board.hosting && (
                    <p className="text-sm text-muted-foreground">
                      {t(scope === "off" ? "nearby.hostOff" : "nearby.hostOn")}
                    </p>
                  )}
                  {!history && (
                    <p className="text-xs text-muted-foreground">
                      {t("nearby.hostHistory")}
                    </p>
                  )}
                  <label className="grid gap-1.5 text-sm font-medium">
                    {t("nearby.scope")}
                    <select
                      className="w-full rounded-md border bg-background px-3 py-2 text-foreground"
                      disabled={busy}
                      value={scope}
                      onChange={(e) => {
                        const scope = e.target.value as
                          "off" | "lan" | "all_eligible";
                        void act(async (c) => {
                          await c.api.scope(scope);
                          if (c.current()) await c.snapshot();
                        });
                      }}
                    >
                      <option value="off">{t("nearby.scopeOff")}</option>
                      <option value="lan">{t("nearby.scopeLan")}</option>
                      <option value="all_eligible">
                        {t("nearby.scopeAll")}
                      </option>
                    </select>
                  </label>
                  <p className="text-xs leading-5 text-muted-foreground">
                    {t("nearby.audience")}
                  </p>
                  <div className="flex flex-wrap items-center gap-2">
                    {" "}
                    <Button
                      variant="ghost"
                      disabled={busy || refreshing || fetching}
                      onClick={() => {
                        if (!clearConfirm) {
                          void act(async (c) => {
                            const bytes = await c.api.cacheBytes();
                            if (c.current()) setCacheBytes(bytes);
                          });
                          return;
                        }
                        void act(async (c) => {
                          await c.api.clearCache();
                          if (c.current()) {
                            setCacheBytes(null);
                            await c.snapshot(0);
                          }
                        });
                      }}
                    >
                      {t(clearConfirm ? "nearby.clearConfirm" : "nearby.clear")}
                    </Button>
                    {typeof cacheBytes === "number" && (
                      <span className="self-center text-sm text-muted-foreground">
                        {new Intl.NumberFormat(undefined, {
                          style: "unit",
                          unit: "byte",
                          unitDisplay: "short",
                        }).format(cacheBytes)}
                      </span>
                    )}
                    {clearConfirm && (
                      <Button
                        variant="ghost"
                        onClick={() => setCacheBytes(null)}
                      >
                        {t("common.cancel")}
                      </Button>
                    )}
                  </div>
                </div>
              </details>
            </div>
            <div className="grid gap-2">
              <input
                type="search"
                className="w-full rounded-lg border bg-background px-3 py-2 text-sm"
                value={query}
                aria-label={t("nearby.search")}
                placeholder={t("nearby.search")}
                disabled={busy}
                onKeyDown={(e) => {
                  if (
                    e.key === "Enter" &&
                    !e.nativeEvent.isComposing &&
                    normalized &&
                    !refreshing
                  )
                    void act(async (c) => {
                      await c.snapshot(0, seek);
                    });
                }}
                onChange={(e) => setQuery(e.target.value)}
              />
              <div className="flex flex-wrap gap-1">
                {(["all", "own", "offline", "unread"] as const).map((key) => (
                  <Button
                    size="sm"
                    variant={filter === key ? "secondary" : "ghost"}
                    aria-pressed={filter === key}
                    key={key}
                    onClick={() => {
                      setFilter(key);
                      if (author) void browse(null, recent);
                    }}
                  >
                    {t("nearby." + key)}
                  </Button>
                ))}
                <Button
                  size="sm"
                  variant={recent ? "secondary" : "ghost"}
                  aria-pressed={recent}
                  disabled={busy || refreshing}
                  onClick={() => void browse(author, !recent)}
                >
                  {t("nearby.recent")}
                </Button>
              </div>
            </div>
            {!visible.length && (
              <p className="grid justify-items-center gap-3 py-10 text-center text-sm text-muted-foreground">
                <Radio
                  aria-hidden="true"
                  size={28}
                  className="text-muted-foreground"
                />
                {t(
                  query || filter !== "all" || author
                    ? "nearby.noMatches"
                    : "nearby.empty",
                )}
              </p>
            )}
            {(screen === "board" || screen === "reader") && (
              <ForumPostList
                posts={visible}
                selected={selected?.post}
                busy={busy}
                date={date}
                authorName={authorName}
                onRead={(p) => {
                  returnTarget.current = p.author + ":" + p.id;
                  void openPost(p);
                }}
                onTag={(tag) => {
                  setFilter("all");
                  if (author) void browse(null, recent);
                  setQuery(tag);
                  setSelected(null);
                  if (list.current) list.current.scrollTop = 0;
                }}
                onSave={(p) =>
                  void act(async (c) => {
                    await c.api.bookmark(p.device, p.id);
                    if (c.current()) setNotice(t("nearby.bookmarked"));
                  })
                }
              />
            )}
            {(offset > 0 || board.more) && (
              <div className="flex gap-2">
                {offset > 0 && (
                  <Button
                    variant="outline"
                    disabled={busy || refreshing}
                    onClick={() => void navigate(-1)}
                  >
                    {t("nearby.previous")}
                  </Button>
                )}
                {board.more && (
                  <Button
                    variant="outline"
                    disabled={busy || refreshing}
                    onClick={() => void navigate(1)}
                  >
                    {t("nearby.next")}
                  </Button>
                )}
              </div>
            )}
            {Object.values(pages).some((v) => v != null) && (
              <details className="border-t py-3">
                <summary className="cursor-pointer text-sm text-muted-foreground">
                  {t("nearby.history")}
                </summary>
                <div className="grid gap-2 pt-3">
                  {Object.entries(pages)
                    .filter(([, cursor]) => cursor != null)
                    .map(([device, before]) => (
                      <Button
                        key={device}
                        variant="outline"
                        disabled={busy || refreshing}
                        onClick={() =>
                          void act(async (context) => {
                            await context.page(device, before!);
                            if (context.current()) await context.snapshot();
                          })
                        }
                      >
                        {t("nearby.older", {
                          author: (() => {
                            const author = board.posts.find(
                              (p) => p.device === device,
                            );
                            return author
                              ? authorName(author)
                              : shortId(device);
                          })(),
                        })}
                      </Button>
                    ))}
                </div>
              </details>
            )}
          </div>
        )}
      </div>
    </section>
  );
}
