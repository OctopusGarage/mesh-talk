import { useTranslation } from "react-i18next";
import { Bookmark } from "lucide-react";
import { Avatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import type { NearbyPost } from "@/lib/api/nearby";
import { useChat } from "@/store/chat";
import { shortId } from "@/lib/format";
import { ArrowLeft } from "lucide-react";
import { useAuth } from "@/store/auth";
import { PostSummary } from "./PostSummary";

// Only use tags visible in the signed preview. Never fetch bodies to build a row.
function tags(preview: string) {
  return [
    ...new Set(
      preview.match(/(?<!\S)#[\p{L}\p{N}_-]{1,24}(?![\p{L}\p{N}_-])/gu),
    ),
  ].slice(0, 3);
}
export function ForumPostList({
  posts,
  selected,
  failedRead,
  busy,
  date,
  authorName,
  onRead,
  onSave,
  onTag,
}: {
  posts: NearbyPost[];
  selected?: NearbyPost;
  failedRead: string | null;
  busy: boolean;
  date: Intl.DateTimeFormat;
  authorName: (post: NearbyPost) => string;
  onRead: (post: NearbyPost) => void;
  onSave: (post: NearbyPost) => void;
  onTag: (tag: string) => void;
}) {
  const { t } = useTranslation();
  return (
    <ul className="divide-y">
      {posts.map((p) => {
        const chips = tags(p.preview);
        return (
          <li
            key={p.author + ":" + p.id}
            className="flex flex-wrap items-center gap-1"
          >
            <button
              type="button"
              disabled={busy}
              aria-current={
                selected?.id === p.id && selected.author === p.author
                  ? "true"
                  : undefined
              }
              data-forum-focus={p.author + ":" + p.id}
              onClick={() => {
                onRead(p);
              }}
              className="flex min-w-0 flex-1 items-start gap-3 rounded-md px-2 py-3 text-left aria-[current=true]:bg-accent hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
            >
              <Avatar id={p.author} name={authorName(p)} size={32} />
              <span className="grid min-w-0 gap-1">
                <PostSummary preview={p.preview} chips={chips} />
                <span className="flex min-w-0 flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground [&>*+*]:border-s [&>*+*]:ps-2">
                  <span
                    dir="auto"
                    title={p.author}
                    className="max-w-full truncate"
                  >
                    {p.owned
                      ? useAuth.getState().user?.display_name || t("nearby.own")
                      : authorName(p)}
                  </span>
                  {p.updated > 0 &&
                    Number.isFinite(new Date(p.updated).valueOf()) && (
                      <time dateTime={new Date(p.updated).toISOString()}>
                        {date.format(p.updated)}
                      </time>
                    )}
                  {p.owned && useAuth.getState().user?.display_name && (
                    <span>{t("nearby.own")}</span>
                  )}
                  {!p.owned && (
                    <span>
                      {t(
                        p.stale
                          ? "nearby.olderCopy"
                          : p.cached
                            ? "nearby.available"
                            : "nearby.index",
                      )}
                    </span>
                  )}
                  {p.carry === true && (
                    <span>
                      {t(p.owned ? "nearby.mayRelay" : "nearby.helping")}
                    </span>
                  )}
                </span>
              </span>
            </button>
            {!p.owned &&
              !(selected?.id === p.id && selected.author === p.author) && (
                <Button
                  variant="ghost"
                  size="icon"
                  title={t("nearby.bookmark")}
                  aria-label={t("nearby.bookmark")}
                  aria-description={p.preview}
                  disabled={busy}
                  onClick={() => onSave(p)}
                >
                  <Bookmark />
                </Button>
              )}
            {failedRead === p.author + ":" + p.id && (
              <div className="flex w-full flex-wrap items-center gap-2 pb-2 ps-12 text-sm text-muted-foreground">
                <span role="status">{t("nearby.postUnavailable")}</span>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy}
                  onClick={() => onRead(p)}
                >
                  {t("common.retry")}
                </Button>
              </div>
            )}
            {chips.length > 0 && (
              <div className="flex w-full flex-wrap gap-2 pb-3 ps-12">
                {chips.map((tag) => (
                  <button
                    key={tag}
                    disabled={busy}
                    className="max-w-full rounded bg-muted px-2 py-1 text-xs text-primary [overflow-wrap:anywhere] hover:underline"
                    onClick={() => onTag(tag)}
                  >
                    {tag}
                  </button>
                ))}
              </div>
            )}
          </li>
        );
      })}
    </ul>
  );
}

export function ForumAuthorHeader({
  author,
  posts,
  authorName,
  busy,
  onBack,
}: {
  author: string;
  posts: NearbyPost[];
  authorName: (post: NearbyPost) => string;
  busy: boolean;
  onBack: () => void;
}) {
  const { t } = useTranslation();
  const online = useChat((s) =>
    s.peers.some(
      (p) => p.account_id === author && !p.post_office && p.online !== false,
    ),
  );
  const entries = posts.filter((p) => p.author === author);
  const name = entries.length ? authorName(entries[0]) : shortId(author);
  return (
    <section className="grid gap-3 border-b pb-4">
      <Button
        variant="ghost"
        size="sm"
        className="justify-self-start"
        disabled={busy}
        onClick={onBack}
      >
        <ArrowLeft />
        {t("nearby.all")}
      </Button>
      <div className="flex items-center gap-3">
        <Avatar id={author} name={name} size={48} />
        <div className="min-w-0">
          <h3 className="truncate text-lg font-semibold" dir="auto">
            {name}
          </h3>
          {!entries[0]?.owned && (
            <span
              className="text-xs text-muted-foreground"
              title={t("presence.communicationHint")}
            >
              {t(online ? "presence.online" : "presence.offline")}
            </span>
          )}
        </div>
      </div>
      <p className="select-text break-all text-xs text-muted-foreground">
        {t("profile.accountId")} · {author}
      </p>
      <p className="text-sm">
        {t("nearby.authorPage", {
          count: entries.length,
          offline: entries.filter((p) => p.owned || p.cached).length,
        })}
      </p>
    </section>
  );
}
