import { readWithDeadline } from "@/lib/readDeadline";
import { resumeWorkspaceRow } from "@/lib/chatLayout";
import { WorkspacePanel } from "../WorkspacePanel";
import { PersonalStatus } from "../PersonalStatus";
import { useLayoutEffect, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import {
  ImagePlus,
  LockKeyhole,
  PenLine,
  RefreshCw,
  Trash2,
  X,
} from "lucide-react";
import { Avatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogTrigger,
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
type Filter = { author: string } | null;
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

interface DraftProps {
  text: string;
  images: string[];
  onPublished?: () => void;
  setText: (text: string) => void;
  setImages: (images: string[]) => void;
}
export default function MomentsContents({
  text,
  images,
  setText,
  setImages,
  onPublished,
}: DraftProps) {
  const { t } = useTranslation();
  const [feed, setFeed] = useState<Feed>();
  const [filter, setFilter] = useState<Filter>(null);
  const [offset, setOffset] = useState(0);
  const [draft, setDraft] = useState(false);
  const [audienceReady, setAudienceReady] = useState(false);
  const [loadFailed, setLoadFailed] = useState(false);
  const [status, setStatus] = useState("");
  const [notice, setNotice] = useState("");
  const compose = useRef<HTMLButtonElement>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [photo, setPhoto] = useState("");
  const restoreFeed = useRef(false);
  function afterWrite(event: Event) {
    if (!restoreFeed.current) return;
    restoreFeed.current = false;
    event.preventDefault();
    heading.current?.focus();
  }
  const wasEditing = useRef(false);
  useEffect(() => {
    if (
      wasEditing.current &&
      !draft &&
      notice !== "moments.published" &&
      (document.activeElement === document.body ||
        document.activeElement?.closest("[data-workspace=moments]"))
    )
      compose.current?.focus();
    wasEditing.current = draft;
  }, [draft, notice]);
  const dirty = !!(text || images.length);
  const converting = useRef<string | null>(null);
  const [interruptedImage, setInterruptedImage] = useState("");
  const [busy, setBusy] = useState(false);
  const editor = useRef<HTMLTextAreaElement>(null);
  const enteringDraft = useRef(false);
  useLayoutEffect(() => {
    if (draft && enteringDraft.current && editor.current) {
      enteringDraft.current = false;
      editor.current.focus();
    }
  }, [draft]);
  const [sync, setSync] = useState(false);
  const [failedDelete, setFailedDelete] = useState("");
  const [error, setError] = useState("");
  const awaitingLocal = useRef(true);
  useLayoutEffect(() => {
    awaitingLocal.current = true;
    setFeed(undefined);
    setPhoto("");
    setAudienceReady(false);
    setRemove("");
  }, []);
  const [remove, setRemove] = useState("");
  useEffect(() => {
    let retired = false;
    if (remove && !feed?.posts.some((p) => p.device + p.id === remove)) {
      setRemove("");
      retired = true;
    }
    if (
      photo &&
      !feed?.posts.some((p) =>
        p.images.some((_, i) => p.device + p.id + ":" + i === photo),
      )
    ) {
      setPhoto("");
      retired = true;
    }
    if (retired) heading.current?.focus({ preventScroll: true });
  }, [feed, remove, photo]);

  const [expanded, setExpanded] = useState("");
  const [revision, reload] = useState(0);
  const [localRevision, updateLocal] = useState(0);
  const session = useRef<{ owner: string; view: string } | null>(null);
  const panel = useRef<HTMLDivElement>(null);
  const lastScroll = useRef(0);
  // Only coordinates survive a failed transition. Revalidate the old page before showing it.
  const [returnPage, setReturnPage] = useState<{
    filter: Filter;
    offset: number;
    top: number;
    expanded: string;
  }>();
  const awaitingFeed = useRef(true);
  const anchor = useRef<{ key: string; top: number } | null>(null);
  function rememberPost() {
    const pane = panel.current;
    anchor.current = null;
    if (!pane || !pane.scrollTop) return;
    const top = pane.getBoundingClientRect().top;
    for (const post of pane.querySelectorAll<HTMLElement>(
      "article[data-post]",
    )) {
      const rect = post.getBoundingClientRect();
      if (rect.bottom <= top) continue;
      if (rect.top < top + pane.clientHeight)
        anchor.current = { key: post.dataset.post!, top: rect.top - top };
      break;
    }
  }
  useLayoutEffect(() => () => rememberPost(), []);
  useLayoutEffect(() => {
    if (!feed || awaitingLocal.current) awaitingFeed.current = true;
    else if (panel.current) {
      const pane = panel.current;
      const saved = anchor.current;
      anchor.current = null;
      const post =
        saved &&
        Array.from(
          pane.querySelectorAll<HTMLElement>("article[data-post]"),
        ).find((node) => node.dataset.post === saved.key);
      if (saved && post)
        pane.scrollTop +=
          post.getBoundingClientRect().top -
          pane.getBoundingClientRect().top -
          saved.top;
      else if (awaitingFeed.current) pane.scrollTop = lastScroll.current;
      if (awaitingFeed.current) resumeWorkspaceRow(pane);
      awaitingFeed.current = false;
    }
  }, [feed]);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!lease.owner) return;
    const args = { owner: lease.owner, view: crypto.randomUUID() };
    session.current = args;
    if (converting.current !== null) {
      setInterruptedImage(converting.current);
      converting.current = null;
      setBusy(false);
    }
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
      readWithDeadline(() =>
        invoke<Feed>("moment_feed", {
          ...args,
          open,
          offset,
          author: filter?.author ?? null,
        }),
      );
    async function load() {
      setAudienceReady(false);
      setLoadFailed(false);
      // Refresh covers every peer for this visit. Author and page changes only filter local results.
      if (refreshed.current !== key) setStatus("");
      const checkPeers = refreshed.current !== key && offset === 0;
      setSync(checkPeers);
      const local = await read(open);
      if (!alive) return;
      if (offset && !local.posts.length) {
        setOffset(offset - 8);
        return;
      }
      setReturnPage(undefined);
      awaitingLocal.current = false;
      setFeed(local);
      setAudienceReady(true);
      if (!checkPeers) return;
      let failed = 0;
      const peers = [...local.peers];
      async function worker() {
        while (alive && peers.length) {
          const device = peers.shift();
          try {
            await readWithDeadline(() =>
              invoke("moment_refresh", { ...args, device }),
            );
          } catch {
            failed++;
          }
        }
      }
      await Promise.all([worker(), worker()]);
      if (!alive) return;
      const next = failed === local.peers.length ? local : await read(false);
      if (alive) {
        setStatus(
          !local.peers.length
            ? "moments.noPeers"
            : failed === local.peers.length
              ? "moments.cached"
              : failed
                ? "moments.partial"
                : "moments.updated",
        );
        refreshed.current = key;
        if (next !== local && !awaitingFeed.current) rememberPost();
        setFeed(next);
        setSync(false);
      }
    }
    void load().catch(() => {
      if (alive) {
        setSync(false);
        setAudienceReady(false);
        setLoadFailed(true);
      }
    });
    return () => {
      alive = false;
    };
  }, [filter, offset, revision, localRevision]);
  function navigate(next: Filter, page = 0, focus = true) {
    anchor.current = null;
    if (next !== filter || page !== offset) {
      if (feed)
        setReturnPage({
          filter,
          offset,
          top: panel.current?.scrollTop ?? lastScroll.current,
          expanded,
        });
      setFeed(undefined);
    }
    setFilter(next);
    setOffset(page);
    setRemove("");
    setExpanded("");
    setNotice("");
    if (focus && !restoreFeed.current) heading.current?.focus();
    setError("");
    lastScroll.current = 0;
    panel.current?.scrollTo?.(0, 0);
  }
  async function write(id?: string) {
    const args = session.current;
    if (!args || busy || (!id && !audienceReady)) return;
    setBusy(true);
    setNotice("");
    setError("");
    try {
      await invoke("moment_write", {
        ...args,
        body: id ? null : { text: text.trim(), images },
        remove: id ?? null,
      });
      // Activity disconnects effects when parked. The parent compares the submitted draft by identity.
      restoreFeed.current = !!id && session.current === args;
      if (!id) {
        setDraft(false);
        setInterruptedImage("");
        if (onPublished) onPublished();
        else {
          setText("");
          setImages([]);
        }
      }
      if (session.current === args) {
        const ownsFocus =
          document.activeElement === document.body ||
          !!panel.current?.contains(document.activeElement);
        navigate(id ? filter : null, 0, ownsFocus);
        setFeed(undefined);
      }
      if (id) {
        setFailedDelete("");
        setFeed(
          (previous) =>
            previous && {
              ...previous,
              posts: previous.posts.filter(
                (post) => !post.owned || post.id !== id,
              ),
            },
        );
      }
      setNotice(id ? "moments.deleted" : "moments.published");
      updateLocal((v) => v + 1);
    } catch {
      if (id) setFailedDelete(id);
      else setError("moments.publishFailed");
    } finally {
      setBusy(false);
    }
  }
  async function add(file: File) {
    const args = session.current;
    if (!args || busy || converting.current) return;
    setInterruptedImage("");
    converting.current = file.name.slice(0, 100) || t("nearby.addImage");
    setBusy(true);
    setError("");
    try {
      const image = await prepareForumImage(file);
      if (session.current !== args) return;
      setImages([...images, image.data].slice(0, 2));
    } catch {
      if (session.current === args) setError("nearby.imageError");
    } finally {
      if (session.current === args) {
        converting.current = null;
        setBusy(false);
      }
    }
  }
  const mine = { author: "me" };
  const filterName = useChat(({ accounts, peers, favorites }) =>
    filter && filter.author !== "me"
      ? displayIdentity({
          accountId: filter.author,
          accounts,
          peers,
          favorites,
        }).name
      : t("moments.mine"),
  );
  const refresh = () => {
    setSync(true);
    navigate(filter);
    reload((v) => v + 1);
  };
  return (
    <WorkspacePanel
      frame="reader"
      onEscapeKeyDown={(event) => {
        if (event.isComposing || event.keyCode === 229) {
          event.preventDefault();
          return;
        }
        // The nested surface can mount before Radix registers its layer.
        if (!draft && !remove && !photo) return;
        event.preventDefault();
        if (!busy) {
          setPhoto("");
          setRemove("");
          setDraft(false);
          setError("");
        }
      }}
      className="flex flex-col gap-0 overflow-hidden p-0"
    >
      <DialogHeader className="shrink-0 border-b px-5 py-4 pr-12">
        <DialogTitle
          ref={heading}
          tabIndex={-1}
          className="flex items-center gap-2"
        >
          {t("moments.title")} <FeatureStage feature="moments" />
          {filter && (
            <span
              className="min-w-0 truncate text-sm text-muted-foreground"
              title={filterName}
            >
              {filterName}
            </span>
          )}
        </DialogTitle>
        {filter && filter.author !== "me" && (
          <PersonalStatus
            key={filter.author}
            accountId={filter.author}
            mode="header"
          />
        )}
        <DialogDescription>{t("moments.scope")}</DialogDescription>
      </DialogHeader>
      <div
        ref={panel}
        onScroll={(e) => {
          if (feed) lastScroll.current = e.currentTarget.scrollTop;
        }}
        className="min-h-0 flex-1 overflow-y-auto px-5 pb-6"
      >
        <div className="flex flex-wrap items-center gap-2 pt-3">
          <Button
            variant="ghost"
            disabled={busy}
            onClick={() => navigate(filter ? null : mine)}
          >
            {filter ? t("common.back") : t("moments.mine")}
          </Button>
          <Button
            variant="ghost"
            className="ml-auto"
            disabled={sync || busy}
            aria-label={t(
              offset ? "workspace.latestMoments" : "nearby.refresh",
            )}
            title={t(offset ? "workspace.latestMoments" : "nearby.refresh")}
            onClick={refresh}
          >
            <RefreshCw className={sync ? "motion-safe:animate-spin" : ""} />
          </Button>
          <Button
            ref={compose}
            hidden={draft}
            disabled={busy || (!feed && !text && !images.length)}
            aria-expanded={draft}
            onClick={() => {
              enteringDraft.current = !draft;
              setDraft(!draft);
              setError("");
              setNotice("");
            }}
          >
            <PenLine />
            {t(dirty ? "moments.resume" : "moments.compose")}
          </Button>
        </div>
        {draft && (
          <form
            aria-label={t("moments.compose")}
            className="mx-auto mt-4 min-w-0 max-w-2xl space-y-4"
            onKeyDown={(e) => {
              if (
                e.key !== "Escape" ||
                e.nativeEvent.isComposing ||
                e.nativeEvent.keyCode === 229
              )
                return;
              e.preventDefault();
              if (!busy) {
                setDraft(false);
                setError("");
              }
            }}
            onSubmit={(e) => {
              e.preventDefault();
              void write();
            }}
          >
            <div className="rounded-lg border bg-background focus-within:border-ring">
              <textarea
                ref={editor}
                autoFocus
                className="block min-h-32 w-full resize-y rounded-lg bg-transparent p-3 outline-none"
                maxLength={1300}
                placeholder={t("moments.prompt")}
                aria-label={t("moments.prompt")}
                value={text}
                onChange={(e) => setText(e.target.value)}
                readOnly={busy}
              />
              {images.length > 0 && (
                <div className="flex gap-2 px-3 pb-2">
                  {images.map((data, i) => (
                    <button
                      type="button"
                      className="relative"
                      key={i}
                      disabled={busy}
                      aria-label={
                        t("common.remove") +
                        " · " +
                        t("moments.photo", { number: i + 1 })
                      }
                      onClick={() =>
                        setImages(images.filter((_, j) => i !== j))
                      }
                    >
                      <img
                        className="size-20 rounded-lg object-cover"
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
              )}
              <div className="flex flex-wrap items-center gap-2 border-t p-2 text-xs text-muted-foreground">
                <input
                  ref={fileInput}
                  type="file"
                  hidden
                  accept="image/jpeg,image/png,image/webp"
                  onChange={(e) => {
                    const file = e.target.files?.[0];
                    e.target.value = "";
                    if (file) void add(file);
                  }}
                />
                <Button
                  type="button"
                  variant="ghost"
                  disabled={busy || images.length >= 2}
                  onClick={() => fileInput.current?.click()}
                >
                  <ImagePlus />
                  {t("nearby.addImage")}
                </Button>
                <span>{images.length}/2</span>
                <span className="ml-auto tabular-nums">{text.length}/1300</span>
              </div>
            </div>
            <p className="flex gap-2 text-sm text-muted-foreground">
              <LockKeyhole className="mt-0.5 shrink-0" size={15} />
              {!feed || !audienceReady
                ? t("moments.scope")
                : feed.readers
                  ? t("moments.audience", { readers: feed.readers })
                  : t("moments.private")}
            </p>
            {interruptedImage && (
              <p role="alert" className="text-sm [overflow-wrap:anywhere]">
                {t("common.loadFailed")} · {interruptedImage}{" "}
                <button
                  type="button"
                  disabled={busy || images.length >= 2}
                  className="underline"
                  onClick={() => fileInput.current?.click()}
                >
                  {t("common.retry")} · {t("nearby.addImage")}
                </button>{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={() => setInterruptedImage("")}
                >
                  {t("common.dismiss")}
                </button>
              </p>
            )}
            {error && (
              <p role="alert" className="text-sm text-destructive">
                {t(error)}
              </p>
            )}
            <div className="flex flex-wrap items-center justify-end gap-2">
              <Button
                type="button"
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  setDraft(false);
                  setError("");
                }}
              >
                {t(dirty ? "moments.keep" : "common.cancel")}
              </Button>
              <Button
                type="submit"
                disabled={
                  !audienceReady ||
                  !feed ||
                  busy ||
                  (!text.trim() && !images.length)
                }
              >
                {t(busy ? "common.loading" : "nearby.publish")}
              </Button>
            </div>
          </form>
        )}
        <div
          role="status"
          className="flex flex-wrap items-center gap-1 py-2 text-xs text-muted-foreground"
        >
          {!remove && !draft && error && <p role="alert">{t(error)}</p>}
          {notice && (
            <span className="font-medium text-foreground">{t(notice)}</span>
          )}
          {loadFailed
            ? t("common.loadFailed")
            : !feed
              ? t("common.loading")
              : sync
                ? t("moments.refreshing")
                : status && (
                    <span>
                      {t("moments.last")} · {t(status)}
                    </span>
                  )}
          {loadFailed && returnPage && (
            <Button
              variant="outline"
              onClick={() => {
                setFilter(returnPage.filter);
                setOffset(returnPage.offset);
                setExpanded(returnPage.expanded);
                lastScroll.current = returnPage.top;
                setReturnPage(undefined);
                heading.current?.focus();
                updateLocal((v) => v + 1);
              }}
            >
              {t("common.back")}
            </Button>
          )}
          {loadFailed && (
            <Button
              variant="outline"
              onClick={() => {
                heading.current?.focus();
                updateLocal((v) => v + 1);
              }}
            >
              {t("common.retry")}
            </Button>
          )}
        </div>
        {feed && !feed.posts.length && !loadFailed && !sync && (
          <p className="py-16 text-center text-sm text-muted-foreground [overflow-wrap:anywhere]">
            {filter
              ? t("moments.emptyBy", { name: filterName })
              : t("moments.empty")}
          </p>
        )}
        {feed?.posts.map((post) => {
          const name = nameOf(post);
          const key = post.device + post.id;
          const date = new Date(post.stamp);
          const chars = Array.from(post.text);
          return (
            <article key={key} data-post={key} className="border-t py-4">
              <div className="flex items-center gap-2">
                <button
                  disabled={busy}
                  data-workspace-row={key}
                  aria-label={t("moments.by", { name })}
                  title={t("moments.by", { name })}
                  className="flex min-w-0 items-center gap-3 text-left hover:underline"
                  onClick={() =>
                    navigate(post.owned ? mine : { author: post.author })
                  }
                >
                  <Avatar id={post.author} name={name} size={36} />
                  <span className="min-w-0">
                    <span className="block truncate font-medium">{name}</span>
                    <time
                      className="block text-xs text-muted-foreground"
                      dateTime={date.toISOString()}
                    >
                      {date.toLocaleString(undefined, {
                        dateStyle: "medium",
                        timeStyle: "short",
                      })}
                    </time>
                  </span>
                </button>
                {post.owned && (
                  <Dialog
                    open={remove === key}
                    onOpenChange={(open) => {
                      if (!busy) {
                        setRemove(open ? key : "");
                        setError("");
                      }
                    }}
                  >
                    <DialogTrigger asChild>
                      <Button
                        className="ml-auto shrink-0 text-muted-foreground"
                        variant="ghost"
                        disabled={busy || draft}
                        aria-label={t("moments.delete")}
                      >
                        <Trash2 />
                      </Button>
                    </DialogTrigger>
                    <DialogContent
                      onCloseAutoFocus={afterWrite}
                      className="max-w-sm"
                    >
                      <DialogHeader className="pr-7">
                        <DialogTitle>{t("moments.delete")}</DialogTitle>
                        <DialogDescription>
                          {t("moments.confirm")}
                        </DialogDescription>
                      </DialogHeader>
                      {post.text && (
                        <p className="line-clamp-3 break-words text-sm">
                          {post.text}
                        </p>
                      )}
                      {post.images[0] && (
                        <img
                          alt={t("moments.photo", { number: 1 })}
                          className="max-h-28 rounded-lg"
                          src={"data:image/jpeg;base64," + post.images[0]}
                        />
                      )}
                      {failedDelete === post.id && (
                        <p role="alert" className="text-sm text-destructive">
                          {t("moments.deleteFailed")}
                        </p>
                      )}
                      <div className="flex flex-wrap justify-end gap-2">
                        <Button
                          autoFocus
                          variant="outline"
                          disabled={busy}
                          onClick={() => {
                            setRemove("");
                            setError("");
                          }}
                        >
                          {t("common.cancel")}
                        </Button>
                        <Button
                          variant="destructive"
                          disabled={busy}
                          onClick={() => void write(post.id)}
                        >
                          {t(busy ? "common.loading" : "moments.delete")}
                        </Button>
                      </div>
                    </DialogContent>
                  </Dialog>
                )}
              </div>
              {post.owned && failedDelete === post.id && remove !== key && (
                <p role="alert" className="ml-12 text-sm text-destructive">
                  {t("moments.deleteFailed")}{" "}
                  <button
                    className="underline"
                    disabled={busy || draft}
                    onClick={() => setRemove(key)}
                  >
                    {t("common.retry")}
                  </button>
                </p>
              )}
              <div className="ml-12 mt-2 space-y-2">
                {post.text && (
                  <p dir="auto" className="whitespace-pre-wrap break-words">
                    {chars.length > 320 && expanded !== key
                      ? chars.slice(0, 320).join("") + "…"
                      : post.text}
                  </p>
                )}
                {chars.length > 320 && (
                  <button
                    data-workspace-row={"expand:" + key}
                    aria-expanded={expanded === key}
                    className="text-sm text-primary"
                    onClick={() => setExpanded(expanded === key ? "" : key)}
                  >
                    {t(expanded === key ? "moments.less" : "moments.more")}
                  </button>
                )}
                {post.images.length > 0 && (
                  <div className="flex gap-2">
                    {post.images.map((image, i) => {
                      const src = "data:image/jpeg;base64," + image;
                      const label = t("moments.photo", { number: i + 1 });
                      return (
                        <Dialog
                          key={i}
                          open={photo === key + ":" + i}
                          onOpenChange={(open) =>
                            setPhoto(open ? key + ":" + i : "")
                          }
                        >
                          <DialogTrigger asChild>
                            <button
                              data-workspace-row={"photo:" + key + ":" + i}
                              className="min-w-0 cursor-zoom-in rounded-lg"
                            >
                              <img
                                alt={label}
                                className="max-h-60 rounded-lg object-contain"
                                src={src}
                              />
                            </button>
                          </DialogTrigger>
                          <DialogContent
                            aria-describedby={undefined}
                            className="max-w-3xl"
                          >
                            <DialogTitle className="break-words pr-8 [overflow-wrap:anywhere]">
                              {name} · {label}
                            </DialogTitle>
                            <img
                              alt={label}
                              className="mx-auto max-h-[65dvh] w-full object-contain"
                              src={src}
                            />
                          </DialogContent>
                        </Dialog>
                      );
                    })}
                  </div>
                )}
              </div>
            </article>
          );
        })}
        <div className="flex flex-wrap justify-between">
          {offset > 0 && (
            <Button
              variant="ghost"
              disabled={busy}
              onClick={() => navigate(filter, offset - 8)}
            >
              {t("nearby.previous")}
            </Button>
          )}
          {feed?.more && (
            <Button
              className="ml-auto"
              variant="ghost"
              disabled={busy}
              onClick={() => navigate(filter, offset + 8)}
            >
              {t("nearby.next")}
            </Button>
          )}
        </div>
      </div>
    </WorkspacePanel>
  );
}
