import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { isRefreshVisible } from "@/lib/recoveryRefresh";
import { readWithDeadline } from "@/lib/readDeadline";
import { resumeWorkspaceRow, visibleInPane } from "@/lib/chatLayout";
import type { ForumPageProps } from "./NearbyDialog";
import { authorName, prefetchCandidate, restoreDraft } from "./forumWorkspace";
import { FeatureStage } from "../FeatureStage";
import {
  Activity,
  useLayoutEffect,
  useEffectEvent,
  useEffect,
  useRef,
  useState,
  useMemo,
} from "react";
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
import { shortId } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "@/store/ownership";
import { useChat } from "@/store/chat";
import type { PeerInfo } from "@/lib/types";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";
import { NearbySavedPanel } from "./NearbySavedPanel";
import { NearbyConflictEditor } from "./NearbyConflictEditor";
import {
  createNearbyReader,
  sameForumBoard,
  subscribeForumRefresh,
} from "./nearbyReader";

import { ForumAuthorHeader, ForumPostList } from "./ForumPostList";
import {
  titledText,
  splitPostTitle,
  unavailableAuthor,
  unavailablePost,
} from "./postPresentation";
import { ForumBody } from "./ForumBody";
import { DiscussionPanel, DiscussionPermission } from "./DiscussionPanel";
import { RelayManager } from "./RelayManager";
import type { DiscussionScope } from "@/lib/api/nearby";
import {
  ForumEditor,
  type ForumDraft,
  type ForumSelection,
} from "./ForumEditor";
import { packForumBody, unpackForumBody } from "./forumContent";

const PAGE_SIZE = 128;
function sameIds(a: string[], b: string[]) {
  if (a.length !== b.length) return false;
  const ids = new Set(a);
  return b.every((id) => ids.has(id));
}
function sameRoute(a: PeerInfo | undefined, b: PeerInfo) {
  return (
    a &&
    a.account_id === b.account_id &&
    a.addr === b.addr &&
    a.discovered_on_lan === b.discovered_on_lan &&
    a.directly_reachable === b.directly_reachable
  );
}
function rosterRoutes(peers: PeerInfo[]) {
  const routes = new Map<string, PeerInfo>();
  for (const p of peers)
    if (!p.post_office && p.online !== false) routes.set(p.user_id, p);
  return routes;
}

export default function NearbyContents({
  onRetry,
  embedded,
  onClose,
  parked,
  setParked,
}: ForumPageProps & {
  onRetry: () => void;
}) {
  const { t, i18n } = useTranslation();
  const [connected, setConnected] = useState(false);
  const [board, setBoard] = useState<NearbyBoard | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [partialRefresh, setPartialRefresh] = useState(false);
  const [failedRead, setFailedRead] = useState<string | null>(null);
  const [refreshing, setRefreshing] = useState(false);
  const resumeOffset = useRef(0);
  const [offset, setOffset] = useState(0);
  const [pages, setPages] = useState<Record<string, number | null>>({});
  const [selected, setSelected] = useState<{
    post: NearbyPost;
    signed_revision?: string;
    digest?: string | null;
    body: string;
    images?: string[];
    markdown?: boolean;
    revision: number;
  } | null>(null);
  const [reviewing, review] = useState(false);
  const [dirty, setDirty] = useState(false);
  const [discard, setDiscard] = useState(false);
  const discardTrigger = useRef<HTMLButtonElement>(null);
  function cancelDiscard() {
    setDiscard(false);
    discardTrigger.current?.focus({ preventScroll: true });
  }
  const [draft, setDraft] = useState<ForumDraft | null>(null);

  const activeDraft = useRef(draft);
  useLayoutEffect(() => {
    activeDraft.current = draft;
  }, [draft]);
  // Only membership affects the workspace guard. Keep text and images in the
  // existing editor map and avoid rerendering the board on each keystroke.
  const [mergeCount, setMergeCount] = useState(0);
  const [merges] = useState(
    () =>
      new Map<
        string,
        {
          text: string;
          markdown: boolean;
          images: import("./forumContent").ForumImage[];
        }
      >(),
  );
  const lastDraft = useRef<string | null>(null);
  const [allowId, allow] = useState("");
  const [discussion, setDiscussion] = useState<{
    id: string;
    scope: DiscussionScope;
  } | null>(null);
  const [resumed, setResumed] = useState(false);
  const [deletionTarget, setDeleting] = useState<{
    draft: string;
    visit: symbol;
  } | null>(null);
  const deletionVisit = useRef(Symbol());
  const deleteTrigger = useRef<HTMLButtonElement>(null);
  function cancelDelete() {
    setDeleting(null);
    deleteTrigger.current?.focus({ preventScroll: true });
  }
  useLayoutEffect(() => {
    // Activity retains state across visits. Recheck visibility before showing cached text.
    review(false);
    setConnected(false);
    setPrefetch(false);
    setBoard(null);
    setFailedRead(null);
    setPartialRefresh(false);
    setRetained(undefined);
    setDeleting(null);
    setDiscard(false);
    setWithdraw(false);
    setCacheBytes(null);
    return () => {
      deletionVisit.current = Symbol();
    };
  }, []);
  const deleting =
    deletionTarget !== null &&
    deletionTarget.visit === deletionVisit.current &&
    deletionTarget.draft === lastDraft.current;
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
  const [failedEdit, setFailedEdit] = useState("");
  const [notice, setNotice] = useState("");
  const sharingPanel = useRef<HTMLDetailsElement>(null);
  const [sharingOpen, setSharingOpen] = useState(false);
  const clearTrigger = useRef<HTMLButtonElement>(null);
  const [cacheBytes, setCacheBytes] = useState<number | null>(null);
  const clearConfirm = cacheBytes !== null;
  const returningFromClear = useRef(false);
  useLayoutEffect(() => {
    if (
      returningFromClear.current &&
      !clearConfirm &&
      !clearTrigger.current?.disabled
    ) {
      returningFromClear.current = false;
      clearTrigger.current?.focus();
    }
  });
  const [withdraw, setWithdraw] = useState(false);
  const withdrawTrigger = useRef<HTMLButtonElement>(null);
  const restoreWithdraw = useRef(false);
  useLayoutEffect(() => {
    if (!withdraw && restoreWithdraw.current) {
      restoreWithdraw.current = false;
      withdrawTrigger.current?.focus({ preventScroll: true });
    }
  }, [withdraw]);
  const view = useRef<{
    api: ReturnType<typeof nearbyApi>;
    current: () => boolean;
    snapshot: (
      offset?: number,
      seek?: (page: NearbyPost[]) => boolean,
      direction?: number,
      transition?: { query: typeof browsing.current; commit: () => void },
    ) => Promise<string[]>;
    refresh: (all: boolean, manual?: boolean) => Promise<void>;
    page: (device: string, before: number) => Promise<void>;
  } | null>(null);
  const running = useRef(false);
  const writing = useRef(false);
  const draftRevision = useRef(0);
  const [retained, setRetained] = useState<NearbyPost>();
  const readingPost = useEffectEvent(() => selected?.post);
  const currentFilter = useEffectEvent(() => ({ author, recent }));
  const editing = useEffectEvent(() => draft !== null);
  // Preserve the editor's compare-and-swap base. A concurrent saved copy
  // becomes resumable only after the local edit has been dismissed.
  const savedDuringEdit = useRef<string | null | undefined>(undefined);
  useLayoutEffect(() => {
    if (draft || savedDuringEdit.current === undefined) return;
    const saved = savedDuringEdit.current;
    savedDuringEdit.current = undefined;
    try {
      setParked(saved ? restoreDraft(saved) : null);
      lastDraft.current = saved;
    } catch (e) {
      setParked(null);
      lastDraft.current = null;
      setError(errorMessage(e));
    }
  }, [draft, setParked]);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!lease.owner) return;
    setBusy(writing.current);
    attempts.current.clear();
    setFetching(false);
    setPreparing(false);
    running.current = writing.current;
    setDeleting(null);
    browsing.current = currentFilter();
    const api = nearbyApi(lease.owner, crypto.randomUUID());
    let active = true;
    let version = 0;
    let watching = false;
    let opened = false;
    const current = () => active && lease.current();
    let pageOffset = resumeOffset.current;
    const snapshot = async (
      nextOffset = pageOffset,
      seek?: (page: NearbyPost[]) => boolean,
      direction = 1,
      transition?: { query: typeof browsing.current; commit: () => void },
    ) => {
      const request = ++version;
      const query = transition?.query ?? browsing.current;
      const load = (open: boolean, offset: number) =>
        api.board(
          open,
          offset,
          query.author || query.recent ? query : undefined,
        );
      const beforeDraft = draftRevision.current;
      let data = await load(!opened, nextOffset);
      opened = true;
      if (current() && request === version && data.workspace) {
        const { draft, seen, history } = data.workspace;
        // A reconnected editor still owns its original compare-and-swap value.
        const fresh = !writing.current && beforeDraft === draftRevision.current;
        const reconcile = fresh && !editing();
        if (fresh)
          savedDuringEdit.current =
            reconcile || draft === lastDraft.current ? undefined : draft;
        if (reconcile) {
          if (lastDraft.current !== draft) setDeleting(null);
          lastDraft.current = draft;
        }
        setHistory(history);
        setRead(new Map(seen.map(([a, id, rev]) => [a + ":" + id, rev])));
        try {
          if (reconcile) setParked(draft ? restoreDraft(draft) : null);
        } catch (e) {
          setParked(null);
          lastDraft.current = null;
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
      let retainedPost: NearbyPost | undefined;
      // Local index churn can displace an open post. Follow it one page in
      // either direction without fetching bodies or changing explicit navigation.
      const anchor =
        !transition && !seek && nextOffset === pageOffset && readingPost();
      if (anchor && current() && request === version) {
        const matches = (p: NearbyPost) =>
          p.id === anchor.id && p.author === anchor.author;
        if (!data.posts.some(matches)) {
          for (const offset of [
            data.more ? nextOffset + PAGE_SIZE : -1,
            nextOffset - PAGE_SIZE,
          ]) {
            if (
              offset < 0 ||
              !current() ||
              request !== version ||
              readingPost() !== anchor
            )
              continue;
            const adjacent = await load(false, offset);
            if (readingPost() === anchor && adjacent.posts.some(matches)) {
              data = adjacent;
              nextOffset = offset;
              break;
            }
          }
          if (
            !data.posts.some(matches) &&
            current() &&
            request === version &&
            readingPost() === anchor &&
            (!query.author || query.author === anchor.author)
          ) {
            // One indexed metadata lookup rechecks visibility beyond adjacent pages.
            const exact = await api.board(false, 0, {
              recent: query.recent,
              author: anchor.author,
              post: anchor.id,
            });
            if (readingPost() === anchor)
              retainedPost = exact.posts.find(matches);
          }
        }
      }
      if (current() && request === version) {
        setRetained(retainedPost);
        if (!watching && data.scope !== undefined) {
          watching = true;
          void api
            .watch((device) => {
              if (!current()) return;
              if (device) reader.forget(device);
              events.queue(device === null);
            })
            .catch((e) => {
              watching = false;
              if (current()) setError(errorMessage(e));
            });
        }
        if (transition) {
          browsing.current = query;
          transition.commit();
        }
        pageOffset = nextOffset;
        resumeOffset.current = nextOffset;
        setOffset(nextOffset);
        setBoard((previous) =>
          sameForumBoard(previous, data) ? previous : data,
        );
        if ((data.scope ?? (data.sharing ? "lan" : "off")) !== "off")
          setNotice((previous) =>
            previous === "nearby.localPublish" ? "" : previous,
          );
        setPages((previous) => {
          const eligible = new Set(data.peers);
          if (Object.keys(previous).every((key) => eligible.has(key)))
            return previous;
          return Object.fromEntries(
            Object.entries(previous).filter(([key]) => eligible.has(key)),
          );
        });
        setSelected((previous) => {
          if (!previous) return null;
          if (
            retainedPost?.id === previous.post.id &&
            retainedPost.author === previous.post.author
          )
            return previous;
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
      if (current())
        setPages((previous) =>
          previous[device] === next
            ? previous
            : { ...previous, [device]: next },
        );
    };
    let missedSource = false;
    const events = subscribeForumRefresh((all) => {
      if (current()) void reader.run(all);
    });
    // An automatic projection must not supersede an explicit page or sort
    // transition. Let it commit its offset before refreshing the local index.
    let navigating: Promise<string[]> | undefined;
    const project = (...args: Parameters<typeof snapshot>) => {
      if (args[0] === undefined) return snapshot(...args);
      const request = snapshot(...args).finally(() => {
        if (navigating === request) navigating = undefined;
      });
      navigating = request;
      return request;
    };
    const reader = createNearbyReader(
      async () => {
        if (navigating) await navigating.catch(() => undefined);
        return current() ? snapshot() : [];
      },
      page,
      current,
      (e) => setError(errorMessage(e)),
      (e) => {
        const message = errorMessage(e);
        if (unavailableAuthor(message)) missedSource = true;
        else setError(message);
      },
      events,
    );
    // Only opening and explicit refresh own progress UI. A burst of hints
    // shares one reader promise and cannot clear a manual failure indication.
    const refresh = async (all: boolean, manual = false) => {
      if (!current()) return;
      events.clear();
      if (manual) setFailedRead(null);
      missedSource = false;
      setPartialRefresh(false);
      setRefreshing(true);
      await reader.run(all);
      if (!current()) return;
      if (manual) setPartialRefresh(missedSource);
      setRefreshing(false);
    };
    view.current = { api, current, snapshot: project, refresh, page };
    setConnected(true);
    void refresh(true);
    let routes = rosterRoutes(useChat.getState().peers);
    const unsubscribe = useChat.subscribe((state, previous) => {
      if (state.peers === previous.peers || !current()) return;
      const after = rosterRoutes(state.peers);
      let changed = routes.size !== after.size;
      for (const [device, route] of after) {
        if (!sameRoute(routes.get(device), route)) {
          reader.forget(device);
          changed = true;
        }
      }
      routes = after;
      if (changed) events.queue();
    });
    // Permission changes bypass batching, including changes while invisible.
    const cancelPolicy = useContactPolicy.subscribe((state, previous) => {
      if (state.contacts === previous.contacts) return;
      const keys = Object.keys(state.contacts);
      if (
        keys.length !== Object.keys(previous.contacts).length ||
        keys.some(
          (id) => !Object.prototype.hasOwnProperty.call(previous.contacts, id),
        )
      ) {
        api.invalidateDiscussion(true);
        void reader.run(false);
      }
    });
    const cancelPrivacy = usePrivacy.subscribe((state, previous) => {
      const a = state.snapshot,
        b = previous.snapshot;
      if (a === b) return;
      if (
        a?.invisible !== b?.invisible ||
        a?.contacts_only !== b?.contacts_only ||
        !sameIds(a?.blocked_accounts ?? [], b?.blocked_accounts ?? []) ||
        !sameIds(
          a?.allowed_accounts.map((row) => row.id) ?? [],
          b?.allowed_accounts.map((row) => row.id) ?? [],
        )
      ) {
        api.invalidateDiscussion(true);
        void reader.run(false);
      }
    });
    return () => {
      active = false;
      events.dispose();
      cancelPolicy();
      cancelPrivacy();
      unsubscribe();
      // Activity renders retained children before reconnecting this effect.
      // The old context stays renderable but current() rejects any further work.
      void api.close().catch(() => {});
    };
  }, [setParked]);
  const act = async (
    work: (context: NonNullable<typeof view.current>) => Promise<void>,
  ) => {
    const context = view.current;
    if (!context?.current() || running.current) return;
    running.current = true;
    setNotice("");
    setBusy(true);
    setError("");
    try {
      await work(context);
    } catch (e) {
      if (context.current()) setError(errorMessage(e));
    } finally {
      if (context.current()) {
        running.current = false;
        setBusy(false);
      }
    }
  };
  const receiptVersion = useRef(0);
  const bookmark = (p: NearbyPost) =>
    act(async (c) => {
      const version = receiptVersion.current;
      const valid = () => c.current() && version === receiptVersion.current;
      await c.api.bookmark(p.device, p.id);
      if (!valid()) return;
      setNotice("nearby.savedPending");
      // The bookmark record may exist before its offline body is available.
      const saved = await readWithDeadline(() =>
        c.api.favorite(p.author, p.id),
      ).catch(() => undefined);
      if (!valid()) return;
      if (saved === null) return setNotice("nearby.savedGone");
      if (!saved || saved.post.id !== p.id || saved.post.author !== p.author)
        return setNotice("nearby.receiptFailed");
      setNotice(
        saved.withdrawn
          ? "nearby.removedByAuthor"
          : saved.saved_revision == null || saved.body == null
            ? "nearby.savedPending"
            : saved.current === false ||
                saved.saved_revision !== saved.post.revision
              ? "nearby.olderCopy"
              : "nearby.savedComplete",
      );
    });
  const browse = (
    author: string | null,
    recent: boolean,
    commit?: () => void,
    start = 0,
  ) =>
    act(async (context) => {
      await context.snapshot(start, undefined, 1, {
        query: { author, recent },
        commit: () => {
          commit?.();
          setRecent(recent);
          setAuthor(author);
          setSelected(null);
          if (list.current) list.current.scrollTop = 0;
        },
      });
    });
  const storeDraft = (next: ForumDraft | null) =>
    act(async (context) => {
      const raw = next ? JSON.stringify(next) : null;
      // An acknowledged save still belongs to the same runtime after switching tabs.
      const owner = captureRuntimeOwner();
      writing.current = true;
      try {
        await context.api.replaceDraft(lastDraft.current, raw);
      } catch (e) {
        if (owner.current()) setError(errorMessage(e));
        return;
      } finally {
        writing.current = false;
        if (owner.current()) {
          running.current = false;
          setBusy(false);
        }
      }
      if (!owner.current()) return;
      draftRevision.current++;
      savedDuringEdit.current = undefined;
      lastDraft.current = raw;
      setDeleting(null);
      setParked(next);
      setResumed(false);
      setDraft(null);
      setDirty(false);
      setDiscard(false);
      setSelected(null);
    });
  const openPost = (post: NearbyPost) =>
    act(async (context) => {
      setFailedRead(null);
      const result = await context.api
        .read(post.device, post.id, post.author)
        .catch((e: unknown) => {
          if (context.current())
            focusAfterRead.current = post.author + ":" + post.id;
          if (!unavailablePost(errorMessage(e))) throw e;
          if (context.current()) setFailedRead(post.author + ":" + post.id);
          return null;
        });
      if (!result || !context.current()) return;
      setRead((previous) => {
        const next = new Map(previous);
        const id = post.author + ":" + post.id;
        next.delete(id);
        next.set(id, result.revision);
        if (next.size > 2048) next.delete(next.keys().next().value!);
        return next;
      });
      returnTarget.current = post.author + ":" + post.id;
      position.current.panel = 0;
      position.current.key = returnTarget.current;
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
      const owner = captureRuntimeOwner();
      writing.current = true;
      try {
        await context.api.write(
          id,
          revision,
          body,
          body ? packed?.data : undefined,
          !!body && packed?.markdown,
          board?.discussions && body && revision === 0 && discussion?.id === id
            ? discussion.scope
            : undefined,
        );
        if (!owner.current()) return;
        if (!body && merges.delete(id)) setMergeCount(merges.size);
        if (body && revision === 0) setDiscussion(null);
        // The write belongs to the runtime. A hidden reader cannot start new
        // operations, but its editor must still reflect the accepted write.
        if (body && !revision && allowId === id) {
          if (context.current()) {
            try {
              await context.api.carry(
                useChat.getState().myId ?? "",
                id,
                1,
                true,
              );
            } catch (e) {
              if (owner.current())
                setError(t("workspace.partial") + " " + errorMessage(e));
            }
          } else setError(t("workspace.partial"));
          if (!owner.current()) return;
          allow("");
        }
        const addFailure = (message: string) =>
          setError((current) => [current, message].filter(Boolean).join(" "));
        if (body && resumed && id === parked?.id) {
          if (context.current()) {
            try {
              await context.api.replaceDraft(lastDraft.current, null);
              if (!owner.current()) return;
              lastDraft.current = null;
              setParked(null);
            } catch (e) {
              if (owner.current()) addFailure(errorMessage(e));
            }
          } else addFailure(t("nearby.savedDraftRemains"));
        }
        if (!owner.current()) return;
        if (body && !revision) {
          browsing.current = { recent, author: null };
          setQuery("");
          setFilter("all");
          setAuthor(null);
        }
        if (body && !revision)
          setNotice(
            scope === "off" ? "nearby.localPublish" : "nearby.published",
          );
        setResumed(false);
        setDraft(null);
        setDirty(false);
        setDiscard(false);
        setSelected(null);
        setWithdraw(false);
        const latest = view.current;
        if (latest?.current())
          await latest.snapshot(0).catch(() => {
            if (latest.current()) addFailure(t("common.loadFailed"));
          });
      } catch (e) {
        if (owner.current()) {
          if (body && revision)
            setFailedEdit(
              /resolve concurrent nearby edits|revision changed|nearby conflict changed|post was withdrawn or changed/i.test(
                errorMessage(e),
              )
                ? id
                : "",
            );
          setError(errorMessage(e));
        }
      } finally {
        writing.current = false;
        if (owner.current()) {
          running.current = false;
          setBusy(false);
        }
      }
    });
  const post =
    selected &&
    (board?.posts.find(
      (p) => p.id === selected.post.id && p.author === selected.post.author,
    ) ??
      (retained?.id === selected.post.id &&
      retained.author === selected.post.author
        ? retained
        : undefined));
  const currentBody =
    selected &&
    post &&
    !post.stale &&
    selected.revision === post.revision &&
    selected.signed_revision === post.signed_revision &&
    selected.digest === post.digest;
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
  // A bookmark receipt belongs to the current read and board snapshot.
  useLayoutEffect(() => {
    receiptVersion.current++;
    setNotice((old) =>
      [
        "nearby.savedGone",
        "nearby.receiptFailed",
        "nearby.savedPending",
        "nearby.savedComplete",
        "nearby.olderCopy",
        "nearby.removedByAuthor",
      ].includes(old)
        ? ""
        : old,
    );
  }, [board, screen, selected?.post.id]);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<
    "all" | "own" | "offline" | "unread" | "redistribution"
  >("all");
  const [read, setRead] = useState(new Map<string, number>());
  const [author, setAuthor] = useState<string | null>(null);
  const beforeAuthor = useRef<{
    filter: typeof filter;
    query: string;
    offset: number;
    recent: boolean;
  } | null>(null);
  const normalized = query.trim().normalize("NFKC").toLocaleLowerCase();
  const terms = normalized.split(/\s+/);
  const matchesText = (post: NearbyPost) => {
    const text = (post.preview + " " + authorName(post))
      .normalize("NFKC")
      .toLocaleLowerCase();
    return terms.every((term) => text.includes(term));
  };
  const matches = (p: NearbyPost) =>
    (!author || p.author === author) &&
    (filter === "all" ||
      (filter === "own" && p.owned) ||
      (filter === "redistribution" && p.carry === true) ||
      (filter === "offline" && (p.owned || p.cached)) ||
      (filter === "unread" &&
        read.get(p.author + ":" + p.id) !== p.revision)) &&
    (!normalized || matchesText(p));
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
      ? prefetchCandidate(
          visible,
          board.peers,
          attempts.current,
          useChat.getState().peers,
        )
      : undefined;
  useEffect(() => {
    const c = view.current;
    if (!candidate || !c?.current() || running.current || !isRefreshVisible())
      return;
    const key = candidate.author + ":" + candidate.id;
    if (attempts.current.has(key) || attempts.current.size >= 2) return;
    attempts.current.add(key);
    setFetching(true);
    void c.api
      .read(candidate.device, candidate.id, candidate.author)
      .then(
        () => (c.current() ? c.snapshot() : undefined),
        (e) => {
          if (!unavailablePost(errorMessage(e))) throw e;
        },
      )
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
  const backButton = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const focusKey =
    screen === "reader"
      ? selected?.post.author + ":" + selected?.post.id
      : screen;
  const position = useRef({ list: 0, panel: 0, key: "", anchor: "", inset: 0 });
  const restorePosition = useRef(false);
  const restoreList = useRef(false);
  const beforeSaved = useRef<typeof position.current | null>(null);
  useLayoutEffect(() => {
    if (!board) {
      restoreList.current = true;
      restorePosition.current = true;
      return;
    }
    if (restoreList.current && list.current?.clientHeight) {
      const pane = list.current;
      const row =
        position.current.anchor &&
        Array.from(
          pane.querySelectorAll<HTMLElement>("[data-forum-focus]"),
        ).find((el) => el.dataset.forumFocus === position.current.anchor);
      pane.scrollTop = row
        ? pane.scrollTop +
          row.getBoundingClientRect().top -
          pane.getBoundingClientRect().top -
          position.current.inset
        : position.current.list;
      // The loading panel becomes display:contents when the list arrives.
      // Transfer fallback focus before Chromium drops it onto document.body.
      if (
        screen === "board" &&
        (document.activeElement === panel.current ||
          document.activeElement === document.body)
      )
        list.current.focus({ preventScroll: true });
      resumeWorkspaceRow(list.current);
      restoreList.current = false;
    }
    if (!restorePosition.current) return;
    restorePosition.current = false;
    if (panel.current && position.current.key === focusKey)
      panel.current.scrollTop = position.current.panel;
  }, [board, focusKey, screen]);
  const [interruptedImage, setInterruptedImage] = useState("");
  const editorPreview = useRef(false);
  const editorSelection = useRef<ForumSelection | null>(null);
  useLayoutEffect(() => {
    if (!draft) {
      setFailedEdit("");
      setInterruptedImage("");
      editorPreview.current = false;
      editorSelection.current = null;
    }
  }, [draft]);
  const focusAfterRead = useRef("");
  useLayoutEffect(() => {
    if (busy || !focusAfterRead.current) return;
    const key = focusAfterRead.current;
    focusAfterRead.current = "";
    if (document.activeElement !== document.body || !list.current) return;
    const row = Array.from(
      list.current.querySelectorAll<HTMLElement>("[data-forum-focus]"),
    ).find((el) => el.dataset.forumFocus === key);
    (row ?? list.current).focus({ preventScroll: true });
  }, [busy, failedRead]);
  const previousScreen = useRef<string>("");
  const returnTarget = useRef("");
  useEffect(() => {
    if (!board && screen === "board" && previousScreen.current !== "saved")
      return;
    if (previousScreen.current === focusKey) return;
    previousScreen.current = focusKey;
    if (
      screen === "editor" ||
      screen === "saved" ||
      (document.activeElement !== document.body &&
        !document.activeElement?.closest(
          "[data-forum-surface],[data-workspace=forum]",
        ))
    )
      return;
    const target =
      screen === "board" && returnTarget.current
        ? (list.current ?? panel.current)?.querySelector<HTMLElement>(
            `[data-forum-focus="${CSS.escape(returnTarget.current)}"]:not(:disabled)`,
          )
        : null;
    if (target && list.current && !visibleInPane(target, list.current))
      target.scrollIntoView?.({ block: "nearest", inline: "nearest" });
    (
      target ??
      (screen === "board" ? (list.current ?? panel.current) : panel.current)
    )?.focus({
      preventScroll: true,
    });
  }, [board, screen, focusKey]);
  const savedButton = (
    <Button
      data-forum-focus="saved"
      variant="ghost"
      disabled={busy}
      onClick={() => {
        setNotice("");
        if (!selected) returnTarget.current = "saved";
        beforeSaved.current = { ...position.current };
        setSavedOpen(true);
      }}
    >
      <Bookmark size={16} />
      {t("nearby.saved")}
    </Button>
  );
  return (
    <section
      data-forum-surface
      data-unsaved-workspace={
        dirty || preparing || interruptedImage || mergeCount
          ? "forum"
          : undefined
      }
      tabIndex={-1}
      className="flex min-h-0 flex-1 flex-col"
      onKeyDown={(e) => {
        if (
          e.key !== "Escape" ||
          (e.target instanceof HTMLSelectElement &&
            CSS.supports("selector(:open)") &&
            e.target.matches(":open")) ||
          e.nativeEvent.isComposing ||
          e.nativeEvent.keyCode === 229 ||
          !e.currentTarget.contains(e.target as Node) ||
          (e.defaultPrevented &&
            e.target !== e.currentTarget &&
            e.target !== backButton.current &&
            e.target !== list.current &&
            e.target !== panel.current) ||
          busy ||
          (draft && !discard) ||
          (!discard &&
            !clearConfirm &&
            !sharingPanel.current?.open &&
            !deleting &&
            !withdraw &&
            e.currentTarget
              .closest('[data-testid="chat-shell"]')
              ?.querySelector('[data-list="overlay"]')) ||
          savedOpen
        )
          return;
        e.preventDefault();
        if (discard) {
          cancelDiscard();
          return;
        }
        if (clearConfirm) {
          returningFromClear.current = true;
          setCacheBytes(null);
          return;
        }
        if (
          sharingPanel.current?.open &&
          sharingPanel.current.contains(e.target as Node)
        ) {
          sharingPanel.current.open = false;
          sharingPanel.current.querySelector("summary")?.focus();
          return;
        }
        if (deleting) {
          cancelDelete();
          return;
        }
        if (withdraw) {
          restoreWithdraw.current = true;
          setWithdraw(false);
          return;
        }
        if (sharingPanel.current?.open) {
          sharingPanel.current.open = false;
          sharingPanel.current.querySelector("summary")?.focus();
          return;
        }
        if (selected) {
          if (!board) return;
          setSelected(null);
        } else if (query) setQuery("");
        else onClose();
      }}
    >
      <header
        data-forum-heading=""
        data-tauri-drag-region={embedded ? "" : undefined}
        className={
          embedded
            ? "flex min-h-12 shrink-0 items-center justify-center border-b px-4 py-2"
            : "grid grid-cols-[1fr_auto_1fr] items-center gap-3 border-b px-4 py-3"
        }
      >
        {!embedded && (
          <Button
            ref={backButton}
            autoFocus
            className="justify-self-start"
            variant="ghost"
            disabled={!!draft || savedOpen}
            onClick={onClose}
          >
            <ArrowLeft />
            {t("workspace.chat")}
          </Button>
        )}
        <h2
          data-tauri-drag-region={embedded ? "" : undefined}
          className="flex items-center gap-2 text-base font-semibold"
        >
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
      {notice &&
        (!error ||
          notice === "nearby.published" ||
          notice === "nearby.localPublish") &&
        (notice !== "nearby.localPublish" || (board && scope === "off")) && (
          <p
            role="status"
            className="flex items-center gap-2 rounded-lg border bg-muted/40 px-3 py-2 text-sm"
          >
            <CircleCheck size={16} className="shrink-0 text-primary" />
            {t(notice)}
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
                  : notice === "nearby.published" ||
                      notice === "nearby.localPublish"
                    ? "common.loadFailed"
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
            disabled={reviewing}
            onClick={() => setError("")}
          >
            <X />
          </Button>
        </div>
      )}
      <div className="flex min-h-0 flex-1">
        <div
          ref={panel}
          onScroll={(event) => {
            if (board) {
              position.current.panel = event.currentTarget.scrollTop;
              position.current.key = focusKey;
            }
          }}
          tabIndex={-1}
          key={focusKey}
          className={
            board && screen === "board"
              ? "contents"
              : "mx-auto grid min-w-0 max-w-3xl flex-1 grid-cols-[minmax(0,1fr)] content-start gap-5 overflow-y-auto overscroll-contain p-5 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring sm:p-8"
          }
        >
          {!board && selected && !draft && !savedOpen && (
            <Button
              variant="ghost"
              className="justify-self-start"
              onClick={() => setSelected(null)}
            >
              <ArrowLeft size={16} />
              {t("nearby.back")}
            </Button>
          )}
          {!board && !savedOpen && !draft && connected && savedButton}
          {!board && !savedOpen && (
            <Button
              disabled={refreshing}
              onClick={() => {
                setError("");
                if (view.current?.current())
                  void view.current.refresh(true, true);
                else onRetry();
              }}
            >
              {t("nearby.refresh")}
            </Button>
          )}
          {savedOpen && view.current && (
            <Activity mode={connected ? "visible" : "hidden"}>
              <NearbySavedPanel
                returnToReader={!!(selected && post)}
                posts={board?.posts}
                onStopped={({ author, id }) => {
                  const stop = (p: NearbyPost) =>
                    p.author === author && p.id === id
                      ? { ...p, carry: false }
                      : p;
                  setBoard(
                    (current) =>
                      current && { ...current, posts: current.posts.map(stop) },
                  );
                  setRetained((p) => p && stop(p));
                  setSelected(
                    (item) => item && { ...item, post: stop(item.post) },
                  );
                  const current = view.current;
                  if (current?.current())
                    void current.snapshot().catch(() => {
                      if (current.current()) setError(t("common.loadFailed"));
                    });
                }}
                api={view.current.api}
                onClose={() => {
                  if (beforeSaved.current) {
                    position.current = beforeSaved.current;
                    restorePosition.current = true;
                    restoreList.current = true;
                    beforeSaved.current = null;
                  }
                  setSavedOpen(false);
                }}
              />
            </Activity>
          )}
          {(board || (draft && connected && view.current)) && !savedOpen && (
            <>
              {draft !== null ? (
                <form
                  className="grid gap-3"
                  onSubmit={(e) => {
                    e.preventDefault();
                    if (
                      board &&
                      !busy &&
                      !reviewing &&
                      !preparing &&
                      !interruptedImage &&
                      packed &&
                      draft.text.trim() &&
                      byteCount <= 8192
                    )
                      void save(packed.body);
                  }}
                >
                  {board &&
                    draft.revision > 0 &&
                    failedEdit === draft.id &&
                    view.current && (
                      <NearbyConflictEditor
                        key={draft.id}
                        onReview={review}
                        onRebase={(revision) => {
                          setDraft((current) =>
                            current === draft
                              ? { ...draft, revision }
                              : current,
                          );
                          setFailedEdit("");
                          setError("");
                          setDirty(true);
                          review(false);
                        }}
                        device={
                          selected?.post.device ?? useChat.getState().myId ?? ""
                        }
                        baseRevision={draft.revision}
                        disabled={preparing || busy}
                        drafts={merges}
                        onDraftCountChange={setMergeCount}
                        id={draft.id}
                        initial={
                          packed && {
                            text: titledText(
                              draft.text,
                              draft.title,
                              draft.markdown,
                            ),
                            markdown: draft.markdown,
                            images: draft.images,
                          }
                        }
                        onResolved={() => {
                          if (activeDraft.current !== draft) return;
                          review(false);
                          setError("");
                          setNotice("common.done");
                          if (resumed && draft.id === parked?.id) {
                            const ctx = view.current;
                            const old = lastDraft.current;
                            void ctx?.api
                              .replaceDraft(old, null)
                              .then(() => {
                                if (
                                  ctx.current() &&
                                  lastDraft.current === old
                                ) {
                                  lastDraft.current = null;
                                  setParked(null);
                                }
                              })
                              .catch((e) => {
                                if (ctx.current()) setError(errorMessage(e));
                              });
                          }
                          setResumed(false);
                          setDraft(null);
                          setDirty(false);
                          setSelected(null);
                          const source = view.current;
                          void source?.snapshot().catch(() => {
                            if (source.current())
                              setError(t("common.loadFailed"));
                          });
                        }}
                        api={view.current.api}
                      />
                    )}
                  <fieldset
                    hidden={reviewing}
                    disabled={reviewing}
                    className="min-w-0 grid grid-cols-[minmax(0,1fr)] gap-3"
                  >
                    <ForumEditor
                      interruption={[interruptedImage, setInterruptedImage]}
                      reviewing={reviewing}
                      previewState={editorPreview}
                      selection={editorSelection}
                      api={view.current!.api}
                      draft={draft}
                      disabled={reviewing || busy || preparing}
                      onChange={(v) => {
                        setDirty(true);
                        setDiscard(false);
                        setDraft(v);
                      }}
                      onBusy={setPreparing}
                      onError={setError}
                    />
                    <p className="flex flex-wrap items-center justify-between gap-2 text-xs text-muted-foreground">
                      <span className="inline-flex items-center gap-1.5">
                        <Globe2 size={14} />
                        {board
                          ? scopeLabel
                          : t(error ? "common.loadFailed" : "common.loading")}
                      </span>
                      <span
                        className={
                          byteCount > 8192 ? "text-destructive" : undefined
                        }
                      >
                        {byteCount} / 8192 B
                      </span>
                    </p>
                    {!draft.revision && (
                      <label className="flex items-start gap-2 text-sm">
                        <input
                          className="mt-1"
                          type="checkbox"
                          checked={allowId === draft.id}
                          disabled={busy}
                          onChange={(e) =>
                            allow(e.target.checked ? draft.id : "")
                          }
                        />
                        <span>
                          {t("workspace.permission")}
                          <small className="block text-muted-foreground">
                            {t("workspace.warning")}
                          </small>
                        </span>
                      </label>
                    )}
                    {!draft.revision && board?.discussions && (
                      <DiscussionPermission
                        disabled={busy || preparing || reviewing}
                        scope={
                          discussion?.id === draft.id
                            ? discussion.scope
                            : undefined
                        }
                        onChange={(scope) =>
                          setDiscussion(scope ? { id: draft.id, scope } : null)
                        }
                      />
                    )}
                    {board && scope === "off" && !draft.revision && (
                      <p className="text-sm text-muted-foreground">
                        {t("nearby.audience")}
                      </p>
                    )}
                    <div className="sticky -bottom-5 sm:-bottom-8 z-10 flex flex-wrap justify-end gap-2 border-t bg-background py-2">
                      {discard && (
                        <div className="flex w-full justify-start">
                          <Button
                            type="button"
                            variant="destructive"
                            disabled={busy || preparing}
                            onClick={() => {
                              setDirty(false);
                              setDiscard(false);
                              setResumed(false);
                              setDraft(null);
                            }}
                          >
                            {t("workspace.discard")}
                          </Button>
                        </div>
                      )}
                      {(!parked || resumed) && (
                        <Button
                          variant="outline"
                          type="button"
                          disabled={!board || busy || preparing}
                          onClick={() => void storeDraft(draft)}
                        >
                          {t("nearby.keep")}
                        </Button>
                      )}
                      <Button
                        type="button"
                        variant="ghost"
                        data-skip-restore=""
                        ref={discardTrigger}
                        disabled={busy || preparing}
                        onClick={() => {
                          if (discard) {
                            cancelDiscard();
                            return;
                          }
                          if (dirty) {
                            setDiscard(true);
                            return;
                          }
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
                          !board ||
                          !!interruptedImage ||
                          !draft.text.trim() ||
                          byteCount > 8192
                        }
                      >
                        {draft.revision
                          ? t("common.save")
                          : t("nearby.publish")}
                      </Button>
                    </div>
                  </fieldset>
                </form>
              ) : selected && post ? (
                <>
                  <div className="sticky -top-5 z-10 flex flex-wrap items-center justify-between gap-2 border-b bg-background py-2 sm:-top-8">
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
                    <Button
                      variant="outline"
                      disabled={busy || !currentBody}
                      onClick={() => void bookmark(post)}
                    >
                      <Bookmark size={16} />
                      {t("nearby.bookmark")}
                    </Button>
                  </div>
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
                        void browse(post.author, true, () => {
                          if (!author)
                            beforeAuthor.current = {
                              filter,
                              query,
                              offset,
                              recent,
                            };
                          setFilter("all");
                          setQuery("");
                        });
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
                  {!currentBody && (
                    <div className="flex flex-wrap items-center gap-2 text-sm text-muted-foreground">
                      <span role="status">
                        {t("nearby.stale")}
                        {failedRead === post.author + ":" + post.id &&
                          " · " + t("nearby.postUnavailable")}
                      </span>
                      <Button
                        size="sm"
                        variant="outline"
                        disabled={busy}
                        onClick={() => void openPost(post)}
                      >
                        {t("nearby.fetchLatest")}
                      </Button>
                    </div>
                  )}
                  <article className="min-w-0 max-w-[72ch] [overflow-wrap:anywhere] [&>p]:text-base [&>p]:leading-8 [&>h2]:mb-3 [&>div]:gap-3 [&>div]:text-base [&>div]:leading-8 [&_h2]:text-2xl [&_pre]:p-4">
                    <ForumBody
                      body={selected.body}
                      images={selected.images}
                      markdown={selected.markdown}
                    />
                  </article>

                  <div className="flex flex-wrap gap-2">
                    {!post.owned &&
                      (post.stale || !currentBody) &&
                      post.carry != null && (
                        <p role="status" className="text-xs">
                          {t("discussion.reviewRevision")}
                        </p>
                      )}
                    {post.carry != null && currentBody && (
                      <div className="basis-full border-t pt-3">
                        <label className="flex items-start gap-2 text-sm">
                          <input
                            className="mt-1"
                            type="checkbox"
                            disabled={busy}
                            checked={post.carry}
                            onChange={(e) => {
                              const enabled = e.target.checked;
                              void act(async (c) => {
                                await c.api.carry(
                                  post.device,
                                  post.id,
                                  post.revision,
                                  enabled,
                                  post.carry_ticket,
                                );
                                if (c.current()) {
                                  c.api.invalidateDiscussion();
                                  await c.snapshot();
                                }
                              });
                            }}
                          />
                          <span>
                            {t(
                              post.owned
                                ? "workspace.permission"
                                : post.carry
                                  ? "workspace.stop"
                                  : "workspace.assist",
                            )}
                            <small className="block text-muted-foreground">
                              {t("workspace.warning")}
                              {!post.owned && board?.discussions && (
                                <> {t("discussion.grantHint")}</>
                              )}
                            </small>
                            {!post.owned && post.carry && (
                              <small className="block">
                                {t(
                                  scope === "off"
                                    ? "discussion.suspended"
                                    : "discussion.relaying",
                                )}
                              </small>
                            )}
                            {scope === "off" && (
                              <small className="block">{scopeLabel}</small>
                            )}
                          </span>
                        </label>
                      </div>
                    )}
                    {post.owned && view.current && (
                      <NearbyConflictEditor
                        key={post.id}
                        disabled={busy}
                        drafts={merges}
                        onDraftCountChange={setMergeCount}
                        api={view.current.api}
                        id={post.id}
                        onResolved={() => {
                          setSelected((current) =>
                            current?.post === selected.post ? null : current,
                          );
                          const source = view.current;
                          void source?.snapshot().catch(() => {
                            if (source.current())
                              setError(t("common.loadFailed"));
                          });
                        }}
                      />
                    )}
                    {post.owned &&
                      (withdraw ? (
                        <>
                          <Button
                            variant="ghost"
                            disabled={busy}
                            key="cancel-withdraw"
                            autoFocus
                            onClick={() => {
                              restoreWithdraw.current = true;
                              setWithdraw(false);
                            }}
                          >
                            {t("common.cancel")}
                          </Button>
                          <Button
                            variant="destructive"
                            disabled={busy}
                            data-skip-restore=""
                            key="confirm-withdraw"
                            onClick={() => void save(null)}
                          >
                            {t("nearby.confirm")}
                          </Button>
                        </>
                      ) : (
                        <>
                          <Button
                            variant="outline"
                            disabled={busy || !currentBody}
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
                            key="start-withdraw"
                            ref={withdrawTrigger}
                            onClick={() => setWithdraw(true)}
                          >
                            {t("nearby.withdraw")}
                          </Button>
                        </>
                      ))}
                  </div>
                  {connected &&
                    board?.discussions &&
                    post.author_key &&
                    view.current && (
                      <DiscussionPanel
                        key={
                          view.current.api.view +
                          ":" +
                          post.author_key +
                          ":" +
                          post.id
                        }
                        post={post}
                        currentBody={!!currentBody}
                        peers={board.peers}
                        onPostChange={view.current.snapshot}
                        api={view.current.api}
                        current={view.current.current}
                        sharing={scope}
                        disabled={busy || withdraw}
                      />
                    )}
                </>
              ) : null}
            </>
          )}
        </div>
        {board && (
          <div
            ref={list}
            onScroll={(event) => {
              const pane = event.currentTarget;
              if (!pane.clientHeight) return;
              position.current.list = pane.scrollTop;
              const bounds = pane.getBoundingClientRect();
              const row = Array.from(
                pane.querySelectorAll<HTMLElement>("[data-forum-focus]"),
              ).find((el) => {
                const rect = el.getBoundingClientRect();
                return rect.bottom > bounds.top && rect.top < bounds.bottom;
              });
              position.current.anchor = row?.dataset.forumFocus ?? "";
              position.current.inset = row
                ? row.getBoundingClientRect().top - bounds.top
                : 0;
            }}
            tabIndex={-1}
            className={
              screen === "board"
                ? "mx-auto grid min-w-0 w-full max-w-4xl grid-cols-[minmax(0,1fr)] content-start gap-3 overflow-y-auto p-5 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
                : screen === "reader"
                  ? "order-first hidden w-[36%] min-w-80 max-w-md grid-cols-[minmax(0,1fr)] shrink-0 content-start gap-4 overflow-y-auto border-e p-4 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring @min-[850px]:grid"
                  : "hidden"
            }
          >
            {author && (
              <ForumAuthorHeader
                author={author}
                posts={board.posts}
                authorName={authorName}
                onBack={() => {
                  const saved = beforeAuthor.current;
                  void browse(
                    null,
                    saved?.recent ?? recent,
                    () => {
                      if (saved) {
                        setFilter(saved.filter);
                        setQuery(saved.query);
                      }
                      beforeAuthor.current = null;
                    },
                    saved?.offset,
                  );
                }}
                busy={busy}
              />
            )}
            <div className="flex flex-wrap gap-2">
              {parked && (
                <>
                  <Button
                    ref={deleteTrigger}
                    aria-expanded={deleting}
                    variant="ghost"
                    data-skip-restore=""
                    disabled={busy}
                    onClick={() => {
                      if (lastDraft.current)
                        setDeleting({
                          draft: lastDraft.current,
                          visit: deletionVisit.current,
                        });
                    }}
                  >
                    {t("nearby.deleteDraft")}
                  </Button>
                  {deleting && (
                    <>
                      <Button
                        autoFocus
                        data-skip-restore=""
                        disabled={busy}
                        onClick={cancelDelete}
                      >
                        {t("common.cancel")}
                      </Button>
                      <Button
                        variant="destructive"
                        data-skip-restore=""
                        disabled={busy}
                        onClick={() => {
                          if (
                            deletionTarget?.visit === deletionVisit.current &&
                            deletionTarget.draft === lastDraft.current
                          )
                            void storeDraft(null);
                        }}
                      >
                        {t("nearby.confirmDraft")}
                      </Button>
                    </>
                  )}
                </>
              )}
              {parked && (
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setDeleting(null);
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
                disabled={busy}
                onClick={() => {
                  returnTarget.current = "compose";
                  setNotice("");
                  setDraft({
                    title: "",
                    text: "",
                    markdown: true,
                    images: [],
                    id: crypto.randomUUID().replace(/-/g, ""),
                    revision: 0,
                  });
                }}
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
                  void view.current?.refresh(true, true);
                }}
              >
                <RefreshCw size={16} />
                <span className="sr-only">{t("nearby.refresh")}</span>
              </Button>

              {savedButton}
              {(partialRefresh ||
                (refreshing && visible.length > 0) ||
                (!refreshing && !!board.peers.length)) && (
                <span
                  role="status"
                  className="order-last self-center text-xs text-muted-foreground [overflow-wrap:anywhere]"
                >
                  {refreshing
                    ? t("workspace.sync")
                    : partialRefresh
                      ? t("nearby.partialRefresh")
                      : board?.peers.length
                        ? t("workspace.sources", { count: board.peers.length })
                        : t("workspace.wait")}
                </span>
              )}
              <details
                ref={sharingPanel}
                onToggle={(event) => setSharingOpen(event.currentTarget.open)}
                key={screen}
                className="group min-w-0 max-w-full rounded-lg open:w-full open:border open:bg-muted/20"
              >
                <summary className="flex cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-2 text-sm text-muted-foreground hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
                  <Globe2 size={15} />
                  <span className="min-w-0 flex-1">{scopeLabel}</span>
                  <SlidersHorizontal size={15} />
                  <span className="sr-only">{t("nearby.scope")}</span>
                </summary>
                <div className="grid gap-3 border-t p-3">
                  <h3 className="text-sm font-semibold">
                    {t("nearby.offline")}
                  </h3>
                  <label className="flex items-start gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={prefetch}
                      disabled={fetching}
                      onChange={(e) => setPrefetch(e.target.checked)}
                    />
                    {t("nearby.prefetch")}
                  </label>
                  <h3 className="border-t pt-3 text-sm font-semibold">
                    {t("nearby.redistribution")}
                  </h3>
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
                    <AppSelect
                      className="w-full rounded-md border bg-background px-3 py-2 text-foreground"
                      disabled={busy}
                      value={scope}
                      onChange={(e) => {
                        const scope = e.target.value as
                          "off" | "lan" | "all_eligible";
                        void act(async (c) => {
                          await c.api.scope(scope);
                          if (c.current()) {
                            c.api.invalidateDiscussion();
                            await c.snapshot();
                          }
                        });
                      }}
                    >
                      <option value="off">{t("nearby.scopeOff")}</option>
                      <option value="lan">{t("nearby.scopeLan")}</option>
                      <option value="all_eligible">
                        {t("nearby.scopeAll")}
                      </option>
                    </AppSelect>
                  </label>
                  <p className="text-xs leading-5 text-muted-foreground">
                    {t("nearby.audience")}
                  </p>
                  {sharingOpen &&
                    connected &&
                    board.discussions &&
                    view.current && (
                      <RelayManager
                        key={view.current.api.view}
                        api={view.current.api}
                        current={view.current.current}
                        sharingOff={scope === "off"}
                        disabled={busy}
                      />
                    )}
                  <div className="flex flex-wrap items-center gap-2">
                    {" "}
                    <Button
                      variant="ghost"
                      data-skip-restore=""
                      key={clearConfirm ? "confirm" : "check"}
                      ref={clearTrigger}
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
                        autoFocus
                        variant="ghost"
                        onClick={() => {
                          returningFromClear.current = true;
                          setCacheBytes(null);
                        }}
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
                data-workspace-row="forum-search"
                type="search"
                className="w-full rounded-lg border bg-background px-3 py-2 text-sm"
                maxLength={256}
                value={query}
                aria-label={t("nearby.search")}
                placeholder={t("nearby.search")}
                disabled={busy}
                onKeyDown={(e) => {
                  if (
                    e.key === "Escape" &&
                    query &&
                    !e.defaultPrevented &&
                    !e.nativeEvent.isComposing &&
                    e.nativeEvent.keyCode !== 229
                  ) {
                    e.preventDefault();
                    e.stopPropagation();
                    setQuery("");
                    return;
                  }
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
                {(
                  ["all", "own", "offline", "unread", "redistribution"] as const
                ).map((key) => (
                  <Button
                    size="sm"
                    variant={filter === key ? "secondary" : "ghost"}
                    aria-pressed={filter === key}
                    key={key}
                    onClick={() => {
                      if (author)
                        void browse(null, recent, () => setFilter(key));
                      else setFilter(key);
                    }}
                  >
                    {t("nearby." + key)}
                  </Button>
                ))}
                <Button
                  size="sm"
                  className="ms-auto border-s ps-3"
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
                    : refreshing
                      ? "workspace.sync"
                      : !board?.peers.length
                        ? "workspace.wait"
                        : "nearby.empty",
                )}
                {!query && filter === "all" && !author && !refreshing && (
                  <span className="max-w-sm">{t("nearby.start")}</span>
                )}
              </p>
            )}
            {(screen === "board" || screen === "reader") && (
              <ForumPostList
                posts={visible}
                selected={selected?.post}
                failedRead={failedRead}
                busy={busy}
                date={date}
                authorName={authorName}
                onRead={(p) => {
                  void openPost(p);
                }}
                onTag={(tag) => {
                  const filterTag = () => {
                    setFilter("all");
                    setQuery(tag);
                  };
                  if (author) void browse(null, recent, filterTag);
                  else filterTag();
                  setSelected(null);
                  if (list.current) list.current.scrollTop = 0;
                }}
                onSave={(p) => void bookmark(p)}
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
              <details
                className="border-t py-3"
                onKeyDown={(e) => {
                  if (
                    e.key === "Escape" &&
                    !e.defaultPrevented &&
                    !e.nativeEvent.isComposing &&
                    e.nativeEvent.keyCode !== 229 &&
                    e.currentTarget.open
                  ) {
                    e.preventDefault();
                    e.stopPropagation();
                    e.currentTarget.open = false;
                    e.currentTarget.querySelector("summary")?.focus();
                  }
                }}
              >
                <DisclosureSummary className="cursor-pointer text-sm text-muted-foreground">
                  {t("nearby.history")}
                </DisclosureSummary>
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
