import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { LockKeyhole, PenLine, RefreshCw, Trash2, X } from "lucide-react";
import { Avatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import {
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { displayIdentity } from "@/lib/displayIdentity";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { FeatureStage } from "../FeatureStage";
import { prepareForumImage } from "./forumContent";

interface Post {
  id: string;
  author: string;
  device: string;
  owned: boolean;
  stamp: number;
  text: string;
  images: string[];
}
interface Feed {
  posts: Post[];
  more: boolean;
  readers: number;
  peers: string[];
}
type Filter = { author: string; name: string } | null;
function nameOf(post: Post) {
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

export default function MomentsContents() {
  const { t } = useTranslation();
  const [feed, setFeed] = useState<Feed>();
  const [filter, setFilter] = useState<Filter>(null);
  const [offset, setOffset] = useState(0);
  const [draft, setDraft] = useState(false);
  const [text, setText] = useState("");
  const [images, setImages] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [sync, setSync] = useState(false);
  const [error, setError] = useState("");
  const [remove, setRemove] = useState("");
  const [zoom, setZoom] = useState("");
  const [expanded, setExpanded] = useState("");
  const [revision, reload] = useState(0);
  const [localRevision, updateLocal] = useState(0);
  const session = useRef<{ owner: string; view: string } | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!lease.owner) return;
    const args = { owner: lease.owner, view: crypto.randomUUID() };
    session.current = args;
    return () => {
      session.current = null;
      void invoke("nearby_close", args).catch(() => {});
    };
  }, []);
  const refreshed = useRef("");
  useEffect(() => {
    const args = session.current;
    if (!args) return;
    let alive = true;
    const key = args.view + ":" + revision;
    const open = !refreshed.current.startsWith(args.view);
    const read = (open: boolean) =>
      invoke<Feed>("moment_feed", {
        ...args,
        open,
        offset,
        author: filter?.author ?? null,
      });
    async function load() {
      setError("");
      setSync(false);
      const local = await read(open);
      if (!alive) return;
      setFeed(local);
      if (refreshed.current === key || offset !== 0) return;
      setSync(true);
      const peers = [...local.peers];
      async function worker() {
        while (alive && peers.length) {
          const device = peers.shift();
          await invoke("moment_refresh", { ...args, device }).catch(() => {});
        }
      }
      await Promise.all([worker(), worker()]);
      if (!alive) return;
      const next = await read(false);
      if (alive) {
        refreshed.current = key;
        setFeed(next);
        setSync(false);
      }
    }
    void load().catch(() => {
      if (alive) {
        setSync(false);
        setError("nearby.actionFailed");
      }
    });
    return () => {
      alive = false;
    };
  }, [filter, offset, revision, localRevision]);
  function navigate(next: Filter, page = 0) {
    if (next !== filter || page !== offset) setFeed(undefined);
    setFilter(next);
    setOffset(page);
    setRemove("");
    setExpanded("");
    setZoom("");
    panel.current?.scrollTo?.(0, 0);
  }
  async function write(id?: string) {
    const args = session.current;
    if (!args || busy) return;
    setBusy(true);
    setError("");
    try {
      await invoke("moment_write", {
        ...args,
        body: id ? null : { text: text.trim(), images },
        remove: id ?? null,
      });
      if (session.current !== args) return;
      setDraft(false);
      setText("");
      setImages([]);
      navigate(id ? filter : null);
      updateLocal((v) => v + 1);
    } catch {
      setError("nearby.actionFailed");
    } finally {
      setBusy(false);
    }
  }
  async function add(file: File) {
    setBusy(true);
    setError("");
    try {
      const image = await prepareForumImage(file);
      setImages((old) => [...old, image.data].slice(0, 2));
    } catch {
      setError("nearby.imageError");
    } finally {
      setBusy(false);
    }
  }
  const mine = { author: "me", name: t("moments.mine") };
  return (
    <DialogContent
      frame="reader"
      className="flex flex-col gap-0 overflow-hidden p-0"
    >
      <DialogHeader className="shrink-0 border-b px-5 py-4 pr-12">
        <DialogTitle className="flex items-center gap-2">
          {t("moments.title")} <FeatureStage feature="moments" />
          {filter && (
            <span className="truncate text-sm text-muted-foreground">
              {filter.name}
            </span>
          )}
        </DialogTitle>
        <DialogDescription>{t("moments.scope")}</DialogDescription>
      </DialogHeader>
      <div ref={panel} className="min-h-0 flex-1 overflow-y-auto px-5 pb-6">
        {error && (
          <p role="alert" className="py-2 text-destructive">
            {t(error)}
          </p>
        )}
        {zoom ? (
          <button
            type="button"
            className="mx-auto block py-4"
            onClick={() => setZoom("")}
            aria-label={t("common.close")}
          >
            <img alt="" className="max-h-[65vh] object-contain" src={zoom} />
          </button>
        ) : draft ? (
          <form
            className="space-y-4 py-4"
            onSubmit={(e) => {
              e.preventDefault();
              void write();
            }}
          >
            <textarea
              className="min-h-36 w-full resize-y rounded-lg border bg-background p-3"
              maxLength={1300}
              placeholder={t("moments.prompt")}
              aria-label={t("moments.prompt")}
              value={text}
              onChange={(e) => setText(e.target.value)}
              disabled={busy}
            />
            <div className="flex gap-2">
              {images.map((data, i) => (
                <button
                  type="button"
                  className="relative"
                  key={i}
                  disabled={busy}
                  aria-label={t("common.remove")}
                  onClick={() => setImages(images.filter((_, j) => i !== j))}
                >
                  <img
                    className="size-24 rounded-lg object-cover"
                    src={"data:image/jpeg;base64," + data}
                    alt=""
                  />
                  <X
                    className="absolute right-1 top-1 rounded-full bg-background"
                    size={18}
                  />
                </button>
              ))}
            </div>
            {images.length < 2 && (
              <label className="block text-sm">
                {t("nearby.addImage")}{" "}
                <input
                  type="file"
                  accept="image/jpeg,image/png,image/webp"
                  disabled={busy}
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    if (file) void add(file);
                  }}
                />
              </label>
            )}
            <p className="text-sm text-muted-foreground">
              <LockKeyhole className="mr-1 inline" size={14} />
              {t("moments.audience", { readers: feed?.readers ?? 0 })}
            </p>
            <div className="flex justify-end gap-2">
              <Button
                type="button"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setDraft(false);
                  setText("");
                  setImages([]);
                  setError("");
                }}
              >
                {t("common.cancel")}
              </Button>
              <Button
                type="submit"
                disabled={busy || (!text.trim() && !images.length)}
              >
                {t("nearby.publish")}
              </Button>
            </div>
          </form>
        ) : (
          <>
            <div className="flex items-center gap-2 py-3">
              <Button
                variant="ghost"
                onClick={() => navigate(filter ? null : mine)}
              >
                {filter ? t("common.back") : mine.name}
              </Button>
              <Button
                variant="ghost"
                className="ml-auto"
                disabled={sync || busy}
                aria-label={t("nearby.refresh")}
                onClick={() => {
                  navigate(filter);
                  reload((v) => v + 1);
                }}
              >
                <RefreshCw className={sync ? "animate-spin" : ""} />
              </Button>
              <Button disabled={!feed || busy} onClick={() => setDraft(true)}>
                <PenLine />
                {t("moments.compose")}
              </Button>
            </div>
            {feed && !feed.posts.length && (
              <p className="py-16 text-center text-sm text-muted-foreground">
                {t("moments.empty")}
              </p>
            )}
            {feed?.posts.map((post) => {
              const name = nameOf(post);
              const key = post.device + post.id;
              return (
                <article key={key} className="border-t py-5">
                  <div className="flex items-center gap-2">
                    <button
                      className="flex min-w-0 items-center gap-3 font-medium hover:underline"
                      onClick={() =>
                        navigate(
                          post.owned ? mine : { author: post.author, name },
                        )
                      }
                    >
                      <Avatar id={post.author} name={name} size={36} />
                      <span className="truncate">{name}</span>
                    </button>
                    <time className="ml-auto shrink-0 text-xs text-muted-foreground">
                      {new Date(post.stamp).toLocaleString()}
                    </time>
                    {post.owned &&
                      (remove === key ? (
                        <>
                          <Button
                            disabled={busy}
                            variant="destructive"
                            onClick={() => void write(post.id)}
                          >
                            {t("moments.delete")}
                          </Button>
                          <Button variant="ghost" onClick={() => setRemove("")}>
                            {t("common.cancel")}
                          </Button>
                        </>
                      ) : (
                        <Button
                          variant="ghost"
                          aria-label={t("moments.delete")}
                          onClick={() => setRemove(key)}
                        >
                          <Trash2 />
                        </Button>
                      ))}
                  </div>
                  <div className="ml-12 space-y-2">
                    <p dir="auto" className="whitespace-pre-wrap break-words">
                      {post.text.length > 320 && expanded !== key
                        ? post.text.slice(0, 320) + "…"
                        : post.text}
                    </p>
                    {post.text.length > 320 && (
                      <button
                        className="text-sm text-primary"
                        onClick={() => setExpanded(expanded === key ? "" : key)}
                      >
                        {t(expanded === key ? "moments.less" : "moments.more")}
                      </button>
                    )}
                    <div className="flex gap-2">
                      {post.images.map((image, i) => {
                        const src = "data:image/jpeg;base64," + image;
                        return (
                          <button
                            key={i}
                            className="max-w-[48%] cursor-zoom-in"
                            onClick={() => setZoom(src)}
                          >
                            <img
                              alt={t("moments.photo", { number: i + 1 })}
                              className="max-h-60 rounded-lg object-contain"
                              src={src}
                            />
                          </button>
                        );
                      })}
                    </div>
                  </div>
                </article>
              );
            })}
            <div className="flex justify-between">
              {offset > 0 && (
                <Button
                  variant="ghost"
                  onClick={() => navigate(filter, offset - 8)}
                >
                  {t("nearby.previous")}
                </Button>
              )}
              {feed?.more && (
                <Button
                  className="ml-auto"
                  variant="ghost"
                  onClick={() => navigate(filter, offset + 8)}
                >
                  {t("nearby.next")}
                </Button>
              )}
            </div>
          </>
        )}
      </div>
    </DialogContent>
  );
}
