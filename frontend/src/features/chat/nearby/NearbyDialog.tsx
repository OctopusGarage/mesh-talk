import { stageDescription } from "../featureStages";
import { FeatureStage } from "../FeatureStage";
import { useEffect, useRef, useState } from "react";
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
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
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

import { PostSummary } from "./PostSummary";
import {
  titledText,
  splitPostTitle,
  unavailableAuthor,
} from "./postPresentation";
import { ForumBody } from "./ForumBody";
import { ForumEditor, type ForumDraft } from "./ForumEditor";
import { packForumBody, unpackForumBody } from "./forumContent";

export function NearbyDialog({ ready }: { ready: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [attempt, retry] = useState(0);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          disabled={!ready}
          className="h-auto min-h-8 w-full min-w-0 justify-start gap-2.5 whitespace-normal px-2 py-1.5 text-start text-[13px] leading-5"
          {...stageDescription("forum", t)}
        >
          <Radio className="h-4 w-4" aria-hidden="true" />
          <span>{t("nearby.title")}</span>
          <FeatureStage feature="forum" compact />
        </Button>
      </DialogTrigger>
      {open && ready && (
        <NearbyContents
          key={attempt}
          onRetry={() => retry((value) => value + 1)}
        />
      )}
    </Dialog>
  );
}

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

function NearbyContents({ onRetry }: { onRetry: () => void }) {
  const { t } = useTranslation();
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
  const [preparing, setPreparing] = useState(false);
  const [savedOpen, setSavedOpen] = useState(false);
  const [notice, setNotice] = useState("");
  const [cacheBytes, setCacheBytes] = useState<number | null>(null);
  const clearConfirm = cacheBytes !== null;
  const [withdraw, setWithdraw] = useState(false);
  const view = useRef<{
    api: ReturnType<typeof nearbyApi>;
    current: () => boolean;
    snapshot: (offset?: number) => Promise<string[]>;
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
    const snapshot = async (nextOffset = pageOffset) => {
      pageOffset = nextOffset;
      const request = ++version;
      let data = await api.board(request === 1, nextOffset);
      if (
        current() &&
        request === version &&
        nextOffset > 0 &&
        !data.more &&
        !data.posts.length
      ) {
        nextOffset = 0;
        pageOffset = 0;
        data = await api.board(false, 0);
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
        setOffset(nextOffset);
        setBoard(data);
        setPages((previous) =>
          Object.fromEntries(
            Object.entries(previous).filter(([key]) =>
              data.peers.includes(key),
            ),
          ),
        );
        setDraft((previous) =>
          previous?.revision &&
          !data.posts.some((post) => post.owned && post.id === previous.id)
            ? null
            : previous,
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
  }, []);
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
  const openPost = (post: NearbyPost) =>
    act(async (context) => {
      const result = await context.api.read(post.device, post.id, post.author);
      if (!context.current()) return;
      setSelected({ post, ...result });
      setWithdraw(false);
      await context.snapshot();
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
    : draft && (draft.revision === 0 || post)
      ? "editor"
      : selected && post
        ? "reader"
        : "board";
  const panel = useRef<HTMLDivElement>(null);
  const previousScreen = useRef(screen);
  const returnTarget = useRef("compose");
  useEffect(() => {
    if (previousScreen.current === screen) return;
    previousScreen.current = screen;
    if (screen === "editor") return;
    const target =
      screen === "board"
        ? panel.current?.querySelector<HTMLElement>(
            `[data-forum-focus="${CSS.escape(returnTarget.current)}"]:not(:disabled)`,
          )
        : null;
    (target ?? panel.current)?.focus();
  }, [screen]);
  return (
    <DialogContent
      data-nearby-board=""
      className="flex max-h-[min(88dvh,48rem)] max-w-xl flex-col gap-0 overflow-hidden p-0 [scrollbar-gutter:auto]"
    >
      <DialogHeader className="shrink-0 border-b px-5 py-4 pr-12">
        <DialogTitle className="flex items-center gap-2">
          <Radio size={19} className="text-primary" />
          {t(
            savedOpen
              ? "nearby.saved"
              : draft
                ? selected
                  ? "nearby.edit"
                  : "nearby.compose"
                : "nearby.title",
          )}
        </DialogTitle>
        <DialogDescription className="sr-only">
          {t("nearby.audience")}
        </DialogDescription>
      </DialogHeader>
      <div
        ref={panel}
        tabIndex={-1}
        key={screen}
        className="grid min-h-0 gap-4 overflow-y-auto overscroll-contain p-4 outline-none sm:p-5"
      >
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
            ) : draft !== null && (draft.revision === 0 || post) ? (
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
                <div className="flex justify-end gap-2">
                  <Button
                    type="button"
                    variant="ghost"
                    disabled={busy || preparing}
                    onClick={() => setDraft(null)}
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
                    {selected ? t("common.save") : t("nearby.publish")}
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
                  <Avatar id={post.author} name={authorName(post)} size={28} />
                  {authorName(post)}
                </p>
                <ForumBody
                  body={selected.body}
                  images={selected.images}
                  markdown={selected.markdown}
                />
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
            ) : (
              <>
                <div className="flex flex-wrap gap-2">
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
                  <details className="group w-full rounded-lg border bg-muted/20">
                    <summary className="flex cursor-pointer list-none items-center gap-2 rounded-lg px-3 py-2 text-sm text-muted-foreground hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring">
                      <Globe2 size={15} />
                      <span className="min-w-0 flex-1">{scopeLabel}</span>
                      <SlidersHorizontal size={15} />
                      <span className="sr-only">{t("nearby.scope")}</span>
                    </summary>
                    <div className="grid gap-3 border-t p-3">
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
                          disabled={busy || refreshing}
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
                          {t(
                            clearConfirm
                              ? "nearby.clearConfirm"
                              : "nearby.clear",
                          )}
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
                {!board.posts.length && !board.more && (
                  <p className="grid justify-items-center gap-3 py-10 text-center text-sm text-muted-foreground">
                    <Radio
                      aria-hidden="true"
                      size={28}
                      className="text-muted-foreground"
                    />
                    {t("nearby.empty")}
                  </p>
                )}
                <ul className="divide-y">
                  {board.posts.map((p) => (
                    <li
                      key={p.author + ":" + p.id}
                      className="flex items-center gap-2"
                    >
                      <button
                        type="button"
                        disabled={busy}
                        data-forum-focus={p.author + ":" + p.id}
                        onClick={() => {
                          returnTarget.current = p.author + ":" + p.id;
                          void openPost(p);
                        }}
                        className="flex min-w-0 flex-1 items-start gap-3 rounded-md px-2 py-3 text-left hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
                      >
                        <Avatar id={p.author} name={authorName(p)} size={32} />
                        <span className="grid min-w-0 gap-1">
                          <PostSummary preview={p.preview} />
                          <span className="flex min-w-0 flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
                            <span
                              dir="auto"
                              title={p.author}
                              className="max-w-full truncate"
                            >
                              {p.owned
                                ? useAuth.getState().user?.display_name ||
                                  t("nearby.own")
                                : authorName(p)}
                            </span>
                            {!p.owned && (
                              <span>
                                {t(p.cached ? "nearby.cached" : "nearby.index")}
                              </span>
                            )}
                          </span>
                        </span>
                      </button>
                      {!p.owned && !p.cached && (
                        <Button
                          variant="outline"
                          disabled={busy}
                          onClick={() =>
                            void act(async (c) => {
                              await c.api.bookmark(p.device, p.id);
                              if (c.current())
                                setNotice(t("nearby.bookmarked"));
                            })
                          }
                        >
                          {t("nearby.bookmark")}
                        </Button>
                      )}
                    </li>
                  ))}
                </ul>
                {(offset > 0 || board.more) && (
                  <div className="flex gap-2">
                    {offset > 0 && (
                      <Button
                        variant="outline"
                        disabled={busy || refreshing}
                        onClick={() =>
                          void act(async (c) => {
                            await c.snapshot(Math.max(0, offset - PAGE_SIZE));
                          })
                        }
                      >
                        {t("nearby.previous")}
                      </Button>
                    )}
                    {board.more && (
                      <Button
                        variant="outline"
                        disabled={busy || refreshing}
                        onClick={() =>
                          void act(async (c) => {
                            await c.snapshot(offset + PAGE_SIZE);
                          })
                        }
                      >
                        {t("nearby.next")}
                      </Button>
                    )}
                  </div>
                )}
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
                          return author ? authorName(author) : shortId(device);
                        })(),
                      })}
                    </Button>
                  ))}
              </>
            )}
          </>
        )}
      </div>
    </DialogContent>
  );
}
