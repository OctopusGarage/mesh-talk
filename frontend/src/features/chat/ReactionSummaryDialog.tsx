import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  preserveNewerFocusOnClose,
  restorePageFocus,
} from "@/components/ui/focus-restoration";
import { Button } from "@/components/ui/button";
import type { ReactionInfo, ReactionSummaryPage } from "@/lib/types";
import { errorMessage } from "@/lib/error";
import { useChat, type Conversation } from "@/store/chat";
import { captureChatOwner } from "@/store/ownership";
import { GroupControlStatus } from "./GroupControlStatus";
import { useGroupControlOperation } from "./useGroupControlOperation";
import { readReactionPage } from "@/store/conversationReactions";

/** Replaces each page; inspecting an unusually busy message never accumulates
 * its entire reaction list or author identities in the renderer. */
export function ReactionSummaryDialog(
  props: Parameters<typeof ReactionPage>[0],
) {
  return (
    <ReactionPage
      key={JSON.stringify([
        props.conversation.kind,
        props.conversation.id,
        props.target,
      ])}
      {...props}
    />
  );
}
function ReactionPage({
  conversation,
  target,
  readOnly,
  trigger,
  projection,
  close,
}: {
  conversation: Conversation;
  target: string;
  readOnly: boolean;
  trigger?: HTMLElement | null;
  projection: ReactionInfo[];
  close: () => void;
}) {
  const { t } = useTranslation();
  const [request, setRequest] = useState<{
    cursor: string | null;
    revision: number;
  }>({ cursor: null, revision: 0 });
  const [page, setPage] = useState<ReactionSummaryPage | null>(null);
  const operation = useGroupControlOperation(
    !readOnly && conversation.kind === "channel" ? conversation.id : null,
    { observeLeave: false },
  );
  const [loading, setBusy] = useState(true);
  const busy = loading || operation.busy;
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    const lease = captureChatOwner(useChat.getState);
    let cancelled = false;
    const current = () => !cancelled && lease.current();
    setBusy(true);
    setError(null);
    setPage(null);
    void (async () => {
      try {
        let cursor = request.cursor;
        while (current()) {
          const next = await readReactionPage(
            lease.owner!,
            conversation,
            [target],
            cursor,
            true,
          );
          if (!current()) return;
          if (next.pending) {
            cursor = next.next;
            await new Promise<void>((resolve) => setTimeout(resolve, 0));
          } else {
            setPage(next);
            return;
          }
        }
      } catch (failure) {
        if (current()) setError(errorMessage(failure));
      } finally {
        if (current()) setBusy(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [conversation, target, request, projection]);
  const restart = () =>
    setRequest((old) => ({ cursor: null, revision: old.revision + 1 }));
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent
        frame="compact"
        data-testid="reaction-summary-dialog"
        onCloseAutoFocus={(event) => {
          preserveNewerFocusOnClose(event);
          if (event.defaultPrevented) return;
          const destination = trigger?.isConnected
            ? trigger
            : document.querySelector<HTMLElement>('[role="log"]');
          if (!destination) return;
          event.preventDefault();
          restorePageFocus(destination);
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("message.reactionsTitle")}</DialogTitle>
          <DialogDescription>
            {t("message.reactionsPrivacy")}{" "}
            {!readOnly && t("message.reactionsDescription")}
          </DialogDescription>
        </DialogHeader>
        {busy && <p role="status">{t("common.loading")}</p>}
        {error && (
          <p role="alert" className="break-words text-destructive">
            {error}
          </p>
        )}
        {!busy && !error && page?.items.length === 0 && (
          <p>{t("message.reactionsEmpty")}</p>
        )}
        {!readOnly && operation.outcome && (
          <GroupControlStatus
            outcome={operation.outcome}
            cancelRequested={operation.cancelRequested}
          />
        )}
        <div
          role="region"
          aria-label={t("message.reactionsTitle")}
          tabIndex={readOnly ? 0 : undefined}
          className="flex max-h-72 flex-wrap gap-2 overflow-y-auto"
        >
          {page?.items
            .filter((row) => row.target === target)
            .map((row) => (
              <button
                key={row.emoji}
                type="button"
                disabled={readOnly || busy}
                aria-pressed={row.from_me}
                aria-description={String(row.count)}
                aria-label={
                  readOnly
                    ? t(
                        row.from_me
                          ? "message.reactionMine"
                          : "message.reactionTotal",
                        { emoji: row.emoji, count: row.count },
                      )
                    : t(
                        row.from_me
                          ? "message.reactionRemove"
                          : "message.reactionAdd",
                        { emoji: row.emoji },
                      )
                }
                className="max-w-full break-all rounded-full border border-border px-3 py-1 text-sm"
                onClick={async () => {
                  setError(null);
                  try {
                    const state = useChat.getState();
                    if (
                      state.active?.kind !== conversation.kind ||
                      state.active.id !== conversation.id
                    ) {
                      close();
                      return;
                    }
                    if (conversation.kind === "channel") {
                      await operation.run(async () => {
                        const outcome = await state.toggleReaction(
                          target,
                          row.emoji,
                          row.from_me,
                        );
                        if (typeof outcome === "string")
                          throw new Error(outcome);
                        return outcome ?? { kind: "stale" };
                      }, restart);
                      return;
                    }
                    setBusy(true);
                    const failure = await state.toggleReaction(
                      target,
                      row.emoji,
                      row.from_me,
                    );
                    if (typeof failure === "string") {
                      setBusy(false);
                      setError(failure);
                      return;
                    }
                    restart();
                  } catch (cause) {
                    setBusy(false);
                    setError(errorMessage(cause));
                  }
                }}
              >
                {row.emoji} {row.from_me && "✓"}{" "}
                <span className="font-mono tabular-nums">{row.count}</span>
              </button>
            ))}
        </div>
        <div className="flex justify-end gap-2">
          {error && !page && (
            <Button
              variant="outline"
              disabled={busy}
              onClick={() =>
                setRequest((old) => ({ ...old, revision: old.revision + 1 }))
              }
            >
              {t("message.retry")}
            </Button>
          )}
          {request.cursor && (
            <Button variant="outline" disabled={busy} onClick={restart}>
              {t("message.reactionsStart")}
            </Button>
          )}
          {page?.next && (
            <Button
              disabled={busy}
              onClick={() =>
                setRequest((old) => ({
                  cursor: page.next,
                  revision: old.revision + 1,
                }))
              }
            >
              {t("message.reactionsNext")}
            </Button>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
