import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { readWithDeadline } from "@/lib/readDeadline";
import type {
  DiscussionComment,
  DiscussionWrite,
  Retention,
  ReviewedPost,
} from "@/lib/api/nearby";
import type { DiscussionReader } from "./useDiscussion";

type Props = DiscussionReader & {
  row: DiscussionComment;
  grant: string;
  generation: string;
  disabled: boolean;
  paused: boolean;
  sharingOff: boolean;
  currentBody: boolean;
  write: (op: DiscussionWrite) => Promise<boolean>;
};

export function CommentRetention({
  api,
  post,
  current,
  row,
  grant,
  generation,
  disabled,
  paused,
  sharingOff,
  currentBody,
  write,
}: Props) {
  const { t } = useTranslation();
  // The parent keys this control by the exact reviewed post and selection version.
  const [review, setReview] = useState<{
    post?: ReviewedPost;
    bytes?: number;
    also: boolean;
    pending?: boolean;
    unavailable?: boolean;
  } | null>(null);
  const request = useRef<symbol | null>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const disclosure = useRef<HTMLParagraphElement>(null);
  const reviewing = !!review;
  const restore = useRef(false);
  useLayoutEffect(() => {
    if (reviewing) disclosure.current?.focus({ preventScroll: true });
    else if (restore.current) {
      restore.current = false;
      trigger.current?.focus({ preventScroll: true });
    }
  }, [reviewing]);
  useLayoutEffect(
    () => () => {
      request.current = null;
    },
    [],
  );
  const relay = row.retention === "relay";
  const saved = row.retention === "saved";

  async function preview() {
    if (!current() || request.current) return;
    if (post.owned || post.carry) {
      setReview({ also: false });
      return;
    }
    if (!currentBody || !post.carry_ticket || post.carry !== false) {
      setReview({ also: false, unavailable: true });
      return;
    }
    const ticket = {
      device: post.device,
      revision: post.revision,
      ticket: post.carry_ticket,
    };
    const token = Symbol();
    request.current = token;
    setReview({ also: false, pending: true });
    try {
      const { bytes } = await readWithDeadline(() =>
        api.reviewRelayPost(post, ticket),
      );
      if (request.current === token && current())
        setReview({ post: ticket, bytes, also: false });
    } catch {
      if (request.current === token && current())
        setReview({ also: false, unavailable: true });
    } finally {
      if (request.current === token) request.current = null;
    }
  }

  async function choose(desired: Retention) {
    if (
      !current() ||
      disabled ||
      (desired === "relay" &&
        (!review || review.pending || (review.also && !review.post)))
    )
      return;
    if (
      await write({
        kind: "retain",
        grant,
        generation,
        target: row.id,
        expected: row.retention,
        desired,
        also_post:
          desired === "relay" && review?.also ? (review.post ?? null) : null,
      })
    )
      setReview(null);
  }
  if (relay)
    return (
      <div className="flex flex-wrap items-center gap-2">
        <span className="text-xs">
          {t(
            paused || sharingOff
              ? "discussion.suspended"
              : "discussion.relaying",
          )}
        </span>
        {row.deleted && (
          <span className="text-xs">{t("discussion.proof")}</span>
        )}
        <Button
          size="sm"
          variant="ghost"
          disabled={disabled}
          onClick={() => void choose(row.deleted ? "cached" : "saved")}
        >
          {t("discussion.stopRelay")}
        </Button>
      </div>
    );

  if (review && !paused)
    return (
      <div className="grid gap-2 rounded-md border p-3 text-xs leading-5">
        <p ref={disclosure} tabIndex={-1}>
          {t("discussion.relayHint")}
        </p>
        {review.pending && <p role="status">{t("common.loading")}</p>}
        {review.unavailable && (
          <p role="status">{t("discussion.postUnavailable")}</p>
        )}
        {review.post && (
          <label className="flex items-start gap-2">
            <input
              type="checkbox"
              className="mt-1"
              checked={review.also}
              disabled={disabled}
              onChange={(e) => setReview({ ...review, also: e.target.checked })}
            />
            <span>
              {t("discussion.alsoPost", {
                revision: review.post.revision,
                bytes: review.bytes,
              })}
              <span className="block text-muted-foreground">
                {t("discussion.grantHint")}
              </span>
            </span>
          </label>
        )}
        <div className="flex flex-wrap gap-2">
          <Button
            size="sm"
            disabled={disabled || review.pending}
            onClick={() => void choose("relay")}
          >
            {t(review.also ? "discussion.both" : "discussion.only")}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            disabled={disabled}
            onClick={() => {
              request.current = null;
              restore.current = true;
              setReview(null);
            }}
          >
            {t("common.cancel")}
          </Button>
        </div>
      </div>
    );
  return (
    <div className="flex flex-wrap items-center gap-1">
      {saved && (
        <span className="text-xs text-muted-foreground">
          {t("discussion.private")}
        </span>
      )}
      {(saved || !paused) && (
        <Button
          size="sm"
          variant="ghost"
          disabled={disabled}
          onClick={() => void choose(saved ? "cached" : "saved")}
        >
          {t(saved ? "discussion.forget" : "discussion.save")}
        </Button>
      )}
      {!paused && (
        <Button
          ref={trigger}
          size="sm"
          variant="outline"
          disabled={disabled}
          onClick={() => void preview()}
        >
          {t("discussion.relay")}
        </Button>
      )}
    </div>
  );
}
