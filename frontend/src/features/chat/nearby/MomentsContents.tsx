import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import type { useMomentDraft } from "./useMomentDraft";
import { useShallow } from "zustand/react/shallow";
import { usePrivacy } from "@/store/privacy";
import { MomentBody } from "./MomentBody";
import {
  momentActivity,
  momentPageReader,
  refreshMoments,
} from "./momentRefresh";
import { isMacOverlay } from "@/lib/platform";
import { resumeWorkspaceRow } from "@/lib/chatLayout";
import { WorkspacePanel } from "../WorkspacePanel";
import { PersonalStatus } from "../PersonalStatus";
import {
  useCallback,
  useLayoutEffect,
  useEffect,
  useRef,
  useState,
} from "react";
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
  recipients: [string, string][];
  audience: string;
  peers: string[];
}
type Filter = { author: string } | null;
function Recipient({ account, device }: { account: string; device: string }) {
  const name = useChat(
    ({ accounts, peers, favorites }) =>
      displayIdentity({
        accountId: account,
        deviceId: device,
        accounts,
        peers,
        favorites,
      }).name,
  );
  return (
    <li className="break-all">
      <bdi>{name}</bdi> · <code>{device}</code>
    </li>
  );
}

export default function MomentsContents({
  editorPosition,
  refreshCursor,
  text,
  images,
  setText,
  setImages,
  request,
  result,
  reviewed,
  review,
  settle,
  consume,
  interruptedImage,
  setInterruptedImage,
  pendingWrite,
  setPendingWrite,
  deleted,
  setDeleted,
  failedDeletes,
  recordDeletion,
}: ReturnType<typeof useMomentDraft>) {
  const { t } = useTranslation();
  const [feed, setFeed] = useState<Feed>();
  const ownName = useAuth(({ user }) => user?.display_name || user?.username);
  const names = useChat(
    useShallow(
      ({ accounts, peers, favorites }) =>
        feed?.posts.map((post) =>
          post.owned && ownName
            ? ownName
            : displayIdentity({
                accountId: post.author,
                deviceId: post.device,
                accounts,
                peers,
                favorites,
              }).name,
        ) ?? [],
    ),
  );
  const [filter, setFilter] = useState<Filter>(null);
  const [offset, setOffset] = useState(0);
  const [draft, setDraft] = useState(false);
  const [audienceReady, setAudienceReady] = useState(false);
  const changed = audienceReady && feed && reviewed !== feed.audience;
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
      notice !== "moments.alreadyPublished" &&
      (document.activeElement === document.body ||
        document.activeElement?.closest("[data-workspace=moments]"))
    )
      compose.current?.focus();
    wasEditing.current = draft;
  }, [draft, notice]);
  const dirty = !!(text || images.length || interruptedImage);
  const converting = useRef<string | null>(null);
  const [processingImage, setProcessingImage] = useState(false);
  const busy = pendingWrite || processingImage;
  const editor = useRef<HTMLTextAreaElement>(null);
  const enteringDraft = useRef(false);
  useLayoutEffect(() => {
    if (draft && enteringDraft.current && editor.current) {
      enteringDraft.current = false;
      editor.current.focus();
      const saved = editorPosition.current;
      if (saved && saved.request === request && request) {
        editor.current.setSelectionRange(
          saved.start,
          saved.end,
          saved.direction,
        );
        editor.current.scrollTop = saved.top;
      }
    }
    const area = editor.current;
    return () => {
      if (draft && area)
        editorPosition.current = {
          request,
          start: area.selectionStart,
          end: area.selectionEnd,
          direction: area.selectionDirection,
          top: area.scrollTop,
        };
    };
  }, [draft, editorPosition, request]);
  const [sync, setSync] = useState(false);
  const [error, setError] = useState("");
  const privacy = usePrivacy((state) => state.snapshot);
  const awaitingLocal = useRef(true);
  useLayoutEffect(() => {
    awaitingLocal.current = true;
    setStatus("moments.noPeers");
    setFeed(undefined);
    setPhoto("");
    setAudienceReady(false);
    setRemove("");
  }, [privacy]);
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
    if (
      retired &&
      (document.activeElement === document.body ||
        panel.current?.contains(document.activeElement))
    )
      heading.current?.focus({ preventScroll: true });
  }, [feed, remove, photo]);

  const [expanded, setExpanded] = useState("");
  const [revision, reload] = useState(0);
  const [localRevision, updateLocal] = useState(0);
  const pageReader = useRef<ReturnType<typeof momentPageReader> | null>(null);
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
  const origin = useRef<{
    offset: number;
    top: number;
    expanded: string;
  } | null>(null);
  const awaitingFeed = useRef(true);
  const anchor = useRef<{ key: string; top: number } | null>(null);
  function rememberPost() {
    const pane = panel.current;
    if (
      !pane ||
      awaitingFeed.current ||
      !pane.querySelector("article[data-post]")
    )
      return;
    anchor.current = null;
    if (!pane.scrollTop) return;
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
  const [sessionAttempt, retrySession] = useState(0);
  useEffect(() => {
    const lease = captureRuntimeOwner();
    if (!lease.owner) return;
    const args = { owner: lease.owner, view: crypto.randomUUID() };
    session.current = args;
    pageReader.current = momentPageReader();
    if (converting.current !== null) {
      converting.current = null;
      setProcessingImage(false);
    }
    return () => {
      session.current = null;
      pageReader.current = null;
      void invoke("nearby_close", args).catch(() => {});
    };
  }, [sessionAttempt]);
  const manualView = useRef("");
  const writing = useRef(false);
  const refreshed = useRef("");
  useEffect(() => {
    const args = session.current;
    const readPage = pageReader.current;
    if (!args || !readPage) {
      setSync(false);
      setLoadFailed(true);
      return;
    }
    let alive = true;
    const key = args.view + ":" + revision;
    const manual = manualView.current === key;
    const open = !refreshed.current.startsWith(args.view);
    const activity = momentActivity();
    const read = (open: boolean, includePeers = false) =>
      readPage(activity, () =>
        invoke<Feed>("moment_feed", {
          ...args,
          open,
          includePeers,
          offset,
          author: filter?.author ?? null,
        }),
      );
    const load = async () => {
      setAudienceReady(false);
      setLoadFailed(false);
      // Once a pass starts, author and page changes only filter local results.
      if (refreshed.current !== key) setStatus("");
      const checkPeers =
        refreshed.current !== key && offset === 0 && filter?.author !== "me";
      setSync(checkPeers || filter?.author === "me");
      const local = await read(open, checkPeers);
      if (!alive) return;
      if (offset && !local.posts.length) {
        setOffset(offset - 8);
        return;
      }
      if (!filter) origin.current = null;
      setReturnPage(undefined);
      awaitingLocal.current = false;
      setFeed(local);
      setAudienceReady(true);
      if (!checkPeers) {
        setSync(false);
        return;
      }
      // Local navigation and write events cannot restart an admitted pass.
      refreshed.current = key;
      setStatus("moments.incomplete");
      // Routes are candidates, not proof of permission. Our own devices
      // cannot serve this account's private originals to each other.
      const { myAccountId, myId, peers } = useChat.getState();
      const own = new Set(
        peers
          .filter((p) => myAccountId && p.account_id === myAccountId)
          .map((p) => p.user_id),
      );
      const status = await refreshMoments(
        args,
        local.peers.filter((id) => id !== myId && !own.has(id)),
        refreshCursor.current,
        () => alive,
        async () => {
          const next = await read(false);
          if (!alive) return;
          if (!awaitingFeed.current) rememberPost();
          setFeed(next);
        },
        () => {
          setStatus("moments.incomplete");
          updateLocal((v) => v + 1);
        },
        manual,
        activity,
      );
      if (alive) {
        setStatus(!manual && status === "moments.updated" ? "" : status);
        setSync(false);
      }
    };
    void load().catch(() => {
      if (alive) {
        setSync(false);
        setAudienceReady(false);
        setLoadFailed(true);
      }
    });
    return () => {
      alive = false;
      activity.dispose();
    };
  }, [
    sessionAttempt,
    refreshCursor,
    filter,
    offset,
    revision,
    localRevision,
    privacy,
  ]);
  const navigate = useCallback(
    (next: Filter, page = 0, focus = true) => {
      anchor.current = null;
      if (!filter && next && feed)
        origin.current = {
          offset,
          top: panel.current?.scrollTop ?? lastScroll.current,
          expanded,
        };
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
      lastScroll.current = 0;
      panel.current?.scrollTo?.(0, 0);
    },
    [feed, filter, offset, expanded],
  );
  const restorePublication = useRef(false);
  // Activity reconnects this effect on return. The parent retains a result
  // until a visible editor has reconciled it, including a remounted dialog.
  useLayoutEffect(() => {
    if (!result) return;
    consume();
    if (result === "published" || result === "alreadyPublished") {
      setError("");
      setDraft(false);
      setInterruptedImage(null);
      navigate(null, 0, false);
      setFeed(undefined);
      setNotice("moments." + result);
      restorePublication.current = true;
      updateLocal((v) => v + 1);
    } else {
      setDraft(true);
      setError("moments." + result);
      if (result === "changed") {
        setAudienceReady(false);
        updateLocal((v) => v + 1);
      }
    }
  }, [result, consume, navigate, setInterruptedImage]);
  useEffect(() => {
    if (
      !restorePublication.current ||
      (notice !== "moments.published" && notice !== "moments.alreadyPublished")
    )
      return;
    restorePublication.current = false;
    const surface = heading.current?.closest(
      '[data-workspace="moments"],[role="dialog"]',
    );
    if (
      document.activeElement === document.body ||
      surface?.contains(document.activeElement) ||
      document.activeElement?.closest('[data-tool="moments"]')
    )
      heading.current?.focus({ preventScroll: true });
  }, [notice]);
  useLayoutEffect(() => {
    if (!deleted) return;
    setDeleted(false);
    setFeed(undefined);
    setRemove("");
    setNotice("moments.deleted");
    updateLocal((v) => v + 1);
  }, [deleted, setDeleted]);
  async function write(id?: string) {
    const args = session.current;
    if (
      !args ||
      busy ||
      writing.current ||
      (!id &&
        (interruptedImage ||
          !audienceReady ||
          changed ||
          !reviewed ||
          !request))
    )
      return;
    writing.current = true;
    setPendingWrite(true);
    setNotice("");
    setError("");
    try {
      const outcome = await invoke<string>("moment_write", {
        request: id ? null : request,
        audience: id ? null : reviewed,
        ...args,
        body: id ? null : { text: text.trim(), images },
        remove: id ?? null,
      });
      if (!id) {
        settle(
          outcome === "changed" ||
            outcome === "full" ||
            outcome === "published" ||
            outcome === "alreadyPublished"
            ? outcome
            : "publishFailed",
        );
        return;
      }
      if (outcome !== "deleted") {
        recordDeletion(id, true);
        return;
      }
      recordDeletion(id, false);
      if (session.current !== args) {
        setDeleted(true);
        return;
      }
      restoreFeed.current = true;
      const ownsFocus =
        document.activeElement === document.body ||
        !!panel.current?.contains(document.activeElement);
      navigate(filter, 0, ownsFocus);
      setFeed(undefined);
      setNotice("moments.deleted");
      updateLocal((v) => v + 1);
    } catch {
      if (!id) settle("publishFailed");
      else recordDeletion(id, true);
    } finally {
      writing.current = false;
      setPendingWrite(false);
    }
  }
  async function add(file: File) {
    const args = session.current;
    if (!args || busy || converting.current) return;
    converting.current = file.name.slice(0, 100) || t("nearby.addImage");
    setInterruptedImage({ name: converting.current, invalid: false });
    setProcessingImage(true);
    setError("");
    try {
      const image = await prepareForumImage(file);
      if (session.current !== args) return;
      setImages([...images, image.data].slice(0, 2));
      setInterruptedImage(null);
    } catch {
      if (session.current === args && converting.current)
        setInterruptedImage({ name: converting.current, invalid: true });
    } finally {
      if (session.current === args) {
        converting.current = null;
        setProcessingImage(false);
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
    if (!session.current) {
      retrySession((v) => v + 1);
      return;
    }
    setSync(true);
    if (filter?.author === "me") {
      if (offset) navigate(filter);
      else updateLocal((v) => v + 1);
      return;
    }
    manualView.current = session.current?.view + ":" + (revision + 1);
    if (offset) navigate(filter);
    else rememberPost();
    reload((v) => v + 1);
  };
  // Match the Forum action order in the Mac feed. Back stays first in author views.
  const composeFirst = isMacOverlay() && !filter;
  // The feed already supplies 1.25rem per side inside the Forum 56rem column.
  const scopeHint = (
    <DialogDescription
      className={composeFirst ? "mx-auto mt-3 max-w-[53.5rem]" : undefined}
    >
      {t("moments.scope")}
    </DialogDescription>
  );
  const filterButton = (
    <Button
      variant="ghost"
      disabled={busy}
      onClick={() => {
        const saved = origin.current;
        if (!filter || !saved) return navigate(filter ? null : mine);
        navigate(null, saved.offset);
        setExpanded(saved.expanded);
        lastScroll.current = saved.top;
      }}
    >
      {filter ? t("common.back") : t("moments.mine")}
    </Button>
  );
  const composeButton = (
    <Button
      ref={compose}
      hidden={draft}
      disabled={busy || (!feed && !dirty)}
      aria-expanded={draft}
      onClick={() => {
        if (!dirty && feed) review(feed.audience);
        enteringDraft.current = !draft;
        setDraft(!draft);
        setError("");
        setNotice("");
      }}
    >
      <PenLine />
      {t(dirty ? "moments.resume" : "moments.compose")}
    </Button>
  );
  return (
    <WorkspacePanel
      frame="reader"
      onEscapeKeyDown={(event) => {
        if (event.isComposing || event.keyCode === 229) {
          event.preventDefault();
          return;
        }
        const disclosure = panel.current?.querySelector("details[open]");
        if (disclosure?.contains(document.activeElement)) {
          event.preventDefault();
          disclosure.removeAttribute("open");
          disclosure.querySelector("summary")?.focus();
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
      <DialogHeader
        data-page-heading=""
        className="shrink-0 border-b px-5 py-4 pr-12"
      >
        <DialogTitle
          ref={heading}
          data-tauri-drag-region=""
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
        {!composeFirst && scopeHint}
      </DialogHeader>
      <div
        ref={panel}
        onScroll={(e) => {
          if (feed) lastScroll.current = e.currentTarget.scrollTop;
        }}
        className="min-h-0 flex-1 overflow-y-auto px-5 pb-6"
      >
        <div
          className={
            composeFirst
              ? "mx-auto flex max-w-[53.5rem] flex-wrap items-center gap-2 pt-5"
              : "flex flex-wrap items-center gap-2 pt-3"
          }
        >
          {composeFirst ? composeButton : filterButton}
          <Button
            variant="ghost"
            size={composeFirst ? "icon" : "default"}
            className={composeFirst ? undefined : "ml-auto"}
            disabled={sync || busy}
            aria-label={t(
              offset ? "workspace.latestMoments" : "nearby.refresh",
            )}
            title={t(offset ? "workspace.latestMoments" : "nearby.refresh")}
            onClick={refresh}
          >
            <RefreshCw className={sync ? "motion-safe:animate-spin" : ""} />
          </Button>
          {composeFirst ? filterButton : composeButton}
        </div>
        {composeFirst && scopeHint}
        {draft && (
          <form
            aria-label={t("moments.compose")}
            className="mx-auto mt-4 min-w-0 max-w-2xl space-y-4"
            onKeyDown={(e) => {
              if (
                e.defaultPrevented ||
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
                onChange={(e) => {
                  setError("");
                  setText(e.target.value);
                }}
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
                      onClick={() => {
                        setError("");
                        setImages(images.filter((_, j) => i !== j));
                      }}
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
            {audienceReady && !!feed?.recipients?.length && (
              <details
                key={feed.audience}
                open={!!changed}
                onKeyDown={(e) => {
                  if (
                    e.defaultPrevented ||
                    e.key !== "Escape" ||
                    !e.currentTarget.open ||
                    e.nativeEvent.isComposing ||
                    e.nativeEvent.keyCode === 229
                  )
                    return;
                  e.preventDefault();
                  e.stopPropagation();
                  e.currentTarget.open = false;
                  e.currentTarget.querySelector("summary")?.focus();
                }}
                className="text-sm"
              >
                <DisclosureSummary className="cursor-pointer">
                  {t("moments.devices")}
                </DisclosureSummary>
                <ul
                  className="max-h-36 overflow-auto space-y-1"
                  tabIndex={0}
                  aria-label={t("moments.devices")}
                >
                  {feed.recipients.map(([account, device]) => (
                    <Recipient
                      key={account + device}
                      account={account}
                      device={device}
                    />
                  ))}
                </ul>
              </details>
            )}
            {changed && (
              <div role="alert" className="space-y-2">
                <p className="text-sm">{t("moments.changed")}</p>
                <Button
                  type="button"
                  variant="outline"
                  disabled={busy}
                  onClick={() => {
                    review(feed.audience);
                    setError("");
                    editor.current?.focus();
                  }}
                >
                  {t("moments.confirmAudience")}
                </Button>
              </div>
            )}
            {interruptedImage && !busy && (
              <p role="alert" className="text-sm [overflow-wrap:anywhere]">
                {t(
                  interruptedImage.invalid
                    ? "nearby.imageError"
                    : "moments.interrupted",
                )}{" "}
                · {interruptedImage.name}{" "}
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
                  onClick={() => setInterruptedImage(null)}
                >
                  {t("common.dismiss")}
                </button>
              </p>
            )}
            {error && !changed && (
              <p role="alert" className="text-sm text-destructive">
                {t(error)}
                {error === "moments.full" && (
                  <button
                    type="button"
                    className="ml-2 underline"
                    onClick={() => {
                      setDraft(false);
                      setError("");
                      navigate(mine);
                    }}
                  >
                    {t("moments.keep")} · {t("moments.mine")}
                  </button>
                )}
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
                  !!changed ||
                  !feed ||
                  busy ||
                  !!interruptedImage ||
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
                : filter?.author !== "me" &&
                  status && (
                    <span
                      className={
                        status === "moments.noPeers" &&
                        !filter &&
                        !feed.posts.length
                          ? "sr-only"
                          : undefined
                      }
                    >
                      {t(status)}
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
              {t("moments.returnView")}
            </Button>
          )}
          {loadFailed && (
            <Button
              variant="outline"
              onClick={() => {
                heading.current?.focus();
                if (!session.current) {
                  retrySession((v) => v + 1);
                  return;
                }
                updateLocal((v) => v + 1);
              }}
            >
              {t("common.retry")}
            </Button>
          )}
        </div>
        {feed && !feed.posts.length && !loadFailed && !sync && (
          <p className="py-16 text-center text-sm text-muted-foreground [overflow-wrap:anywhere]">
            {filter?.author === "me"
              ? t("moments.emptyMine")
              : filter
                ? t("moments.emptyBy", { name: filterName })
                : status && status !== "moments.updated"
                  ? t("moments.emptyLocal")
                  : t("moments.empty")}
          </p>
        )}
        {feed?.posts.map((post, index) => {
          const name = names[index];
          const key = post.device + post.id;
          const date = new Date(post.stamp);

          return (
            <article key={key} data-post={key} className="border-t py-4">
              <div className="flex items-center gap-2">
                <button
                  disabled={busy}
                  data-workspace-row={key}
                  aria-label={t("moments.by", { name })}
                  title={t("moments.by", { name })}
                  className="flex min-w-0 items-center gap-3 text-left underline decoration-dotted underline-offset-4 hover:decoration-solid"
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
                      closeDisabled={busy}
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
                      {!busy && failedDeletes.includes(post.id) && (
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
              {post.owned &&
                failedDeletes.includes(post.id) &&
                remove !== key && (
                  <p role="alert" className="ml-12 text-sm text-destructive">
                    {t("moments.deleteFailed")}{" "}
                    <button
                      className="underline"
                      disabled={busy || draft}
                      onClick={() => {
                        setRemove(key);
                      }}
                    >
                      {t("common.retry")}
                    </button>
                  </p>
                )}
              <MomentBody
                post={post}
                name={name}
                postKey={key}
                expanded={expanded}
                setExpanded={setExpanded}
                photo={photo}
                setPhoto={setPhoto}
              />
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
