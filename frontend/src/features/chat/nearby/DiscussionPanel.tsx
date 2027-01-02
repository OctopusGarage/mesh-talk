import { useRef, useState } from "react";
import { MessageCircle, RefreshCw, Reply } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AppSelect } from "@/components/ui/app-select";
import { Avatar } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import type { DiscussionScope, ForumScope } from "@/lib/api/nearby";
import { displayIdentity } from "@/lib/displayIdentity";
import { shortId } from "@/lib/format";
import { useChat } from "@/store/chat";
import { CommentRetention } from "./CommentRetention";
import { useDiscussion, type DiscussionReader } from "./useDiscussion";

export function DiscussionPermission({
  scope,
  onChange,
  disabled,
}: {
  scope?: DiscussionScope;
  onChange: (scope?: DiscussionScope) => void;
  disabled: boolean;
}) {
  const { t } = useTranslation();
  return (
    <div className="grid gap-2 text-sm">
      <label className="flex items-start gap-2">
        <input
          type="checkbox"
          className="mt-1"
          checked={!!scope}
          disabled={disabled}
          onChange={(e) => onChange(e.target.checked ? "lan" : undefined)}
        />
        <span>
          {t("discussion.allow")}
          <small className="block text-muted-foreground">
            {t("discussion.warning")}
          </small>
        </span>
      </label>
      {scope && (
        <label className="flex flex-wrap items-center gap-2 pl-5">
          {t("discussion.scope")}
          <AppSelect
            className="min-w-0 rounded-md border bg-background px-2 py-1"
            disabled={disabled}
            value={scope}
            onChange={(e) => onChange(e.target.value as DiscussionScope)}
          >
            <option value="lan">{t("nearby.scopeLan")}</option>
            <option value="all_eligible">{t("nearby.scopeAll")}</option>
          </AppSelect>
        </label>
      )}
    </div>
  );
}

function actorName(accountId: string) {
  const { accounts, peers, favorites } = useChat.getState();
  return displayIdentity({ accountId, accounts, peers, favorites }).name;
}

function sourceName(deviceId: string) {
  const { accounts, peers, favorites } = useChat.getState();
  const { name } = displayIdentity({ deviceId, accounts, peers, favorites });
  return name === shortId(deviceId) ? name : name + " · " + shortId(deviceId);
}

export function DiscussionPanel(
  props: DiscussionReader & {
    sharing: ForumScope;
    disabled: boolean;
    peers?: string[];
    currentBody?: boolean;
  },
) {
  const { post, sharing, peers = [] } = props;
  const [source, setSource] = useState("");
  const device = peers.includes(source)
    ? source
    : (peers.find((id) => id === (post.carrier || post.device)) ?? peers[0]);
  const { t } = useTranslation();
  const { page, failed, feedback, busy, cursor, move, perform, write, pull } =
    useDiscussion(props);
  const [text, setText] = useState("");
  const [reply, setReply] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);
  const input = useRef<HTMLTextAreaElement>(null);
  const disabled = busy || props.disabled;
  const bytes = new TextEncoder().encode(text).length;
  const target =
    page?.status === "active" &&
    page.comments.find((row) => row.id === reply && !row.deleted);
  const invalid = bytes > 4096 || !text.trim() || !!(reply && !target);
  async function submit() {
    if (disabled || invalid) return;
    if (await write({ kind: "comment", text, reply_to: reply })) {
      setText("");
      setReply(null);
    }
  }

  return (
    <section
      aria-label={t("discussion.title")}
      className="mt-6 grid min-w-0 max-w-[72ch] gap-3 border-t pt-5 text-sm [overflow-wrap:anywhere]"
    >
      <h3 className="flex items-center gap-2 text-base font-semibold">
        <MessageCircle className="size-4" aria-hidden />
        {t("discussion.title")}
      </h3>
      {!page &&
        (failed ? (
          <div role="alert">
            {t("common.loadFailed")}{" "}
            <Button size="sm" variant="outline" onClick={() => move(cursor)}>
              {t("common.retry")}
            </Button>
          </div>
        ) : (
          <p role="status">{t("common.loading")}</p>
        ))}
      {page?.status === "absent" &&
        (post.owned ? (
          <p>{t("discussion.absent")}</p>
        ) : (
          <div className="flex flex-wrap items-center gap-2">
            <Button
              size="sm"
              variant="outline"
              disabled={disabled}
              onClick={() =>
                void perform({
                  kind: "join",
                  device: post.carrier || post.device,
                })
              }
            >
              {t("discussion.join")}
            </Button>
            <span className="text-xs text-muted-foreground">
              {t("discussion.disclosure")}
            </span>
          </div>
        ))}
      {page?.status === "closed" && (
        <p role="status">{t("discussion.closed")}</p>
      )}
      {page?.status === "conflict" && (
        <p role="alert">{t("discussion.conflict")}</p>
      )}
      {page?.status === "active" && !page.grant && (
        <p>{t("discussion.legacy")}</p>
      )}
      {page?.status === "active" && page.grant && (
        <>
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-xs text-muted-foreground">
              {t("discussion.scope")} ·{" "}
              {t(page.scope === "lan" ? "nearby.scopeLan" : "nearby.scopeAll")}
              {" · "}
              <code title={page.grant}>{page.grant.slice(0, 12)}</code>
            </span>
            {sharing !== "off" && page.automatic && (
              <Button
                size="sm"
                variant="ghost"
                disabled={disabled}
                onClick={() => void perform({ kind: "refresh" })}
              >
                <RefreshCw />
                {t("discussion.sync")}
              </Button>
            )}
          </div>
          <fieldset
            disabled={disabled}
            className="grid min-w-0 gap-2 rounded-md border px-3 py-2"
          >
            <legend className="px-1 text-xs font-medium">
              {t("discussion.device")}
            </legend>
            {(["participate", "advertise"] as const).map((key) => (
              <label key={key} className="flex items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-1"
                  checked={page.choices[key]}
                  disabled={page.paused && !page.choices[key]}
                  onChange={(e) =>
                    void perform({
                      kind: "choices",
                      generation: page.generation,
                      choices: { ...page.choices, [key]: e.target.checked },
                    })
                  }
                />
                <span>
                  {t(`discussion.${key}`)}
                  <small className="block leading-4 text-muted-foreground">
                    {t(`discussion.${key}Hint`)}
                  </small>
                </span>
              </label>
            ))}
          </fieldset>
          {sharing === "off" && (
            <p role="status" className="text-muted-foreground">
              {t("discussion.paused")}
            </p>
          )}
          {page.paused && <p role="status">{t("discussion.suspended")}</p>}
          {!page.paused && device && (
            <>
              <div className="flex flex-wrap items-center gap-2">
                <AppSelect
                  aria-label={t("discussion.source")}
                  className="max-w-full min-w-0 truncate rounded-md border bg-background px-2 py-1 text-xs"
                  value={device}
                  disabled={disabled}
                  onChange={(e) => setSource(e.target.value)}
                >
                  {peers.map((id) => (
                    <option key={id} value={id} title={id}>
                      {sourceName(id)}
                    </option>
                  ))}
                </AppSelect>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={disabled}
                  onClick={() =>
                    void perform({
                      kind: "pull",
                      device,
                      after: pull?.device === device ? (pull.next ?? 0) : 0,
                    })
                  }
                >
                  {t(
                    pull?.device === device && pull.next != null
                      ? "discussion.pullMore"
                      : "discussion.pull",
                  )}
                </Button>
              </div>
              <p className="text-xs text-muted-foreground">
                {t("discussion.pullHint")}
              </p>
              {pull?.device === device && (
                <p role="status">
                  {t(
                    pull.matched ? "discussion.received" : "discussion.noOffer",
                    { total: pull.received },
                  )}
                </p>
              )}
            </>
          )}
        </>
      )}
      {feedback && (
        <p role="status" className="text-xs text-muted-foreground">
          {t(`discussion.${feedback}`)}
        </p>
      )}
      {page?.status === "active" && (
        <>
          {page.grant && page.choices.participate && !page.paused && (
            <div className="grid min-w-0 gap-2">
              {reply && (
                <div className="flex items-center gap-2">
                  <span className="min-w-0 truncate">
                    {target
                      ? t("discussion.replying", {
                          name: target.mine
                            ? t("common.you")
                            : actorName(target.actor),
                        })
                      : t("discussion.missing")}
                  </span>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={disabled}
                    onClick={() => setReply(null)}
                  >
                    {t("composer.cancelReply")}
                  </Button>
                </div>
              )}
              <textarea
                ref={input}
                rows={3}
                dir="auto"
                disabled={disabled}
                className="w-full min-w-0 resize-y rounded-md border bg-background p-2"
                aria-label={t("discussion.comment")}
                placeholder={t("discussion.comment")}
                value={text}
                onChange={(e) => setText(e.target.value)}
                aria-invalid={bytes > 4096}
              />
              <div className="flex items-center justify-end gap-2">
                <span
                  className={
                    bytes > 4096
                      ? "text-destructive"
                      : "text-xs text-muted-foreground"
                  }
                >
                  {t("discussion.bytes", { bytes })}
                </span>
                <Button
                  size="sm"
                  disabled={disabled || invalid}
                  onClick={() => void submit()}
                >
                  {t("composer.send")}
                </Button>
              </div>
            </div>
          )}
          {!page.comments.length && (
            <p className="text-muted-foreground">{t("discussion.empty")}</p>
          )}
          <ol className="min-w-0 divide-y">
            {page.comments.map((row) => {
              const name = row.mine ? t("common.you") : actorName(row.actor);
              return (
                <li key={row.id} className="flex min-w-0 gap-2 py-3">
                  <Avatar id={row.actor} name={name} size={28} />
                  <div className="grid min-w-0 flex-1 gap-1">
                    <bdi className="font-medium" title={row.actor}>
                      {name}
                    </bdi>
                    {row.deleted ? (
                      <p className="text-muted-foreground">
                        {t("discussion.deleted")}
                      </p>
                    ) : (
                      <>
                        {row.reply_to && (
                          <blockquote className="border-l-2 pl-2 text-xs text-muted-foreground">
                            {!row.parent ? (
                              t("discussion.missing")
                            ) : row.parent.deleted ? (
                              t("discussion.deleted")
                            ) : (
                              <>
                                <bdi>{actorName(row.parent.actor)}</bdi> ·{" "}
                                <bdi>
                                  {row.parent.excerpt ??
                                    t("discussion.missing")}
                                </bdi>
                              </>
                            )}
                          </blockquote>
                        )}
                        <p dir="auto" className="whitespace-pre-wrap leading-6">
                          {row.text ?? t("discussion.pending")}
                        </p>
                        {page.grant && page.choices.participate && (
                          <div className="flex flex-wrap items-center gap-1">
                            <Button
                              size="sm"
                              variant="ghost"
                              disabled={disabled || page.paused}
                              onClick={() => {
                                setReply(row.id);
                                input.current?.focus();
                              }}
                            >
                              <Reply />
                              {t("message.reply")}
                            </Button>
                            {row.mine &&
                              (deleting === row.id ? (
                                <>
                                  <span>{t("discussion.confirm")}</span>
                                  <Button
                                    size="sm"
                                    variant="destructive"
                                    disabled={disabled}
                                    onClick={async () => {
                                      if (
                                        await write({
                                          kind: "delete",
                                          target: row.id,
                                        })
                                      )
                                        setDeleting(null);
                                    }}
                                  >
                                    {t("discussion.delete")}
                                  </Button>
                                  <Button
                                    size="sm"
                                    variant="ghost"
                                    disabled={disabled}
                                    onClick={() => setDeleting(null)}
                                  >
                                    {t("common.cancel")}
                                  </Button>
                                </>
                              ) : (
                                <Button
                                  size="sm"
                                  variant="ghost"
                                  disabled={disabled}
                                  onClick={() => setDeleting(row.id)}
                                >
                                  {t("discussion.delete")}
                                </Button>
                              ))}
                          </div>
                        )}
                      </>
                    )}
                    {page.grant &&
                      !row.mine &&
                      (row.retention === "relay" ||
                        (!row.deleted && row.text !== null)) && (
                        <CommentRetention
                          key={JSON.stringify([
                            page.grant,
                            page.generation,
                            page.paused,
                            row.retention,
                            post.device,
                            post.revision,
                            post.carry_ticket,
                            post.carry,
                            props.currentBody,
                          ])}
                          {...props}
                          currentBody={!!props.currentBody}
                          row={row}
                          grant={page.grant}
                          generation={page.generation}
                          sharingOff={sharing === "off"}
                          paused={page.paused}
                          disabled={disabled}
                          write={write}
                        />
                      )}
                  </div>
                </li>
              );
            })}
          </ol>
          {(cursor || page.next) && (
            <div className="flex flex-wrap gap-2">
              {cursor && (
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={disabled}
                  onClick={() => move(null)}
                >
                  {t("discussion.first")}
                </Button>
              )}
              {page.next && (
                <Button
                  size="sm"
                  variant="outline"
                  disabled={disabled}
                  onClick={() => move(page.next)}
                >
                  {t("nearby.next")}
                </Button>
              )}
            </div>
          )}
        </>
      )}
    </section>
  );
}
