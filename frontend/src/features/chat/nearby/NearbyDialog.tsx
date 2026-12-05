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
import { createNearbyReader } from "./nearbyReader";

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
    revision: number;
  } | null>(null);
  const [draft, setDraft] = useState<{
    text: string;
    id: string;
    revision: number;
  } | null>(null);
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
              post.device === previous.post.device,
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
      const result = await context.api.read(post.device, post.id);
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
      await context.api.write(id, revision, body);
      if (!context.current()) return;
      setDraft(null);
      setSelected(null);
      setWithdraw(false);
      await context.snapshot(0);
    });
  const post =
    selected &&
    board?.posts.find(
      (p) => p.id === selected.post.id && p.device === selected.post.device,
    );
  const byteCount =
    draft === null ? 0 : new TextEncoder().encode(draft.text).length;
  return (
    <DialogContent className="max-h-[85dvh] max-w-xl overflow-y-auto">
      <DialogHeader>
        <DialogTitle>{t("nearby.title")}</DialogTitle>
        <DialogDescription>{t("nearby.audience")}</DialogDescription>
      </DialogHeader>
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
            <input
              type="checkbox"
              checked={board.sharing}
              disabled={busy}
              onChange={(e) => {
                const enabled = e.target.checked;
                void act(async (context) => {
                  await context.api.share(enabled);
                  if (context.current()) await context.snapshot();
                });
              }}
            />
            {t("nearby.sharing")}
          </label>
          {draft !== null && (draft.revision === 0 || post) ? (
            <form
              className="grid gap-3"
              onSubmit={(e) => {
                e.preventDefault();
                if (draft.text.trim() && byteCount <= 8192)
                  void save(draft.text);
              }}
            >
              <label className="grid gap-2 text-sm">
                {t("nearby.text")}
                <textarea
                  autoFocus
                  disabled={busy}
                  value={draft.text}
                  onChange={(e) => setDraft({ ...draft, text: e.target.value })}
                  maxLength={8192}
                  rows={7}
                  className="rounded-md border bg-background p-3"
                />
              </label>
              <p className="text-xs text-muted-foreground">
                {byteCount} / 8192 B
              </p>
              <div className="flex justify-end gap-2">
                <Button
                  type="button"
                  variant="ghost"
                  disabled={busy}
                  onClick={() => setDraft(null)}
                >
                  {t("common.cancel")}
                </Button>
                <Button
                  type="submit"
                  disabled={busy || !draft.text.trim() || byteCount > 8192}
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
              <p dir="auto" className="whitespace-pre-wrap break-words">
                {selected.body}
              </p>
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
                            text: selected.body,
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
              {!board.posts.length && !board.more && (
                <p className="py-4 text-sm text-muted-foreground">
                  {t("nearby.empty")}
                </p>
              )}
              <ul className="divide-y">
                {board.posts.map((p) => (
                  <li key={p.device + ":" + p.id}>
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
