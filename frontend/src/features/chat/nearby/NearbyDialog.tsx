import { useEffect, useRef, useState } from "react";
import { Radio } from "lucide-react";
import { useTranslation } from "react-i18next";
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
import { useChat } from "@/store/chat";
import type { PeerInfo } from "@/lib/types";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";
import { NearbySavedPanel } from "./NearbySavedPanel";
import { NearbyConflictEditor } from "./NearbyConflictEditor";
import { createNearbyReader } from "./nearbyReader";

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
          size="icon"
          className="shrink-0"
          title={t("nearby.title")}
        >
          <Radio className="h-4 w-4" aria-hidden="true" />
          <span className="sr-only">{t("nearby.title")}</span>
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
    draft && packForumBody(draft.text, draft.markdown, draft.images);
  const byteCount = packed ? new TextEncoder().encode(packed.body).length : 0;
  return (
    <DialogContent
      data-nearby-board=""
      className="max-h-[85dvh] max-w-xl overflow-y-auto"
    >
      <DialogHeader>
        <DialogTitle>{t("nearby.title")}</DialogTitle>
        <DialogDescription>{t("nearby.audience")}</DialogDescription>
      </DialogHeader>
      {notice && <p role="status">{notice}</p>}
      {error && (
        <p role="alert" className="break-words text-sm text-destructive">
          {error}
        </p>
      )}
      {!board && (
        <Button disabled={refreshing} onClick={onRetry}>
          {t("nearby.refresh")}
        </Button>
      )}
      {board && (
        <>
          <label className="flex items-center gap-2 text-sm font-medium">
            {t("nearby.scope")}
            <select
              disabled={busy}
              value={board.scope ?? (board.sharing ? "lan" : "off")}
              onChange={(e) => {
                const scope = e.target.value as "off" | "lan" | "all_eligible";
                void act(async (c) => {
                  await c.api.scope(scope);
                  if (c.current()) await c.snapshot();
                });
              }}
            >
              <option value="off">{t("nearby.scopeOff")}</option>
              <option value="lan">{t("nearby.scopeLan")}</option>
              <option value="all_eligible">{t("nearby.scopeAll")}</option>
            </select>
          </label>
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
              <p className="text-xs text-muted-foreground">
                {byteCount} / 8192 B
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
                    busy || preparing || !draft.text.trim() || byteCount > 8192
                  }
                >
                  {selected ? t("common.save") : t("nearby.publish")}
                </Button>
              </div>
            </form>
          ) : selected && post ? (
            <>
              <p dir="auto" className="break-all text-sm font-semibold">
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
                  disabled={busy}
                  variant="ghost"
                  onClick={() => {
                    setSelected(null);
                    setWithdraw(false);
                  }}
                >
                  {t("nearby.back")}
                </Button>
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
                        onClick={() =>
                          setDraft({
                            ...unpackForumBody(
                              selected.body,
                              selected.images,
                              selected.markdown,
                            ),
                            id: selected.post.id,
                            revision: selected.revision,
                          })
                        }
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
                  disabled={busy}
                  onClick={() =>
                    setDraft({
                      text: "",
                      markdown: true,
                      images: [],
                      id: crypto.randomUUID().replace(/-/g, ""),
                      revision: 0,
                    })
                  }
                >
                  {t("nearby.compose")}
                </Button>
                <Button
                  variant="outline"
                  disabled={refreshing || busy}
                  onClick={() => {
                    setError("");
                    void view.current?.refresh(true);
                  }}
                >
                  {t("nearby.refresh")}
                </Button>
              </div>
              <div className="flex flex-wrap gap-2">
                <Button
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    setNotice("");
                    setSavedOpen(true);
                  }}
                >
                  {t("nearby.saved")}
                </Button>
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
                  <Button variant="ghost" onClick={() => setCacheBytes(null)}>
                    {t("common.cancel")}
                  </Button>
                )}
              </div>
              {!board.posts.length && !board.more && (
                <p className="py-4 text-sm text-muted-foreground">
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
                      onClick={() => void openPost(p)}
                      className="grid w-full gap-1 rounded-sm px-2 py-3 text-left hover:bg-accent"
                    >
                      <strong
                        dir="auto"
                        title={p.author}
                        className="truncate text-sm"
                      >
                        {authorName(p)}
                      </strong>
                      <span dir="auto" className="line-clamp-2 break-words">
                        {p.preview}
                      </span>
                      <span className="text-xs text-muted-foreground">
                        {p.owned
                          ? t("nearby.own")
                          : p.cached
                            ? t("nearby.cached")
                            : t("nearby.index")}
                      </span>
                    </button>
                    {!p.owned && !p.cached && (
                      <Button
                        variant="outline"
                        disabled={busy}
                        onClick={() =>
                          void act(async (c) => {
                            await c.api.bookmark(p.device, p.id);
                            if (c.current()) setNotice(t("nearby.bookmarked"));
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
    </DialogContent>
  );
}
