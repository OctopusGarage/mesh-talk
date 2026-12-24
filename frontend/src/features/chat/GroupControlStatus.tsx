import { useState } from "react";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { errorMessage } from "@/lib/error";
import { useTranslation } from "react-i18next";
import { useChat } from "@/store/chat";
import {
  isGroupHistoryCleanupPending,
  isGroupOperationComplete,
  type GroupOperationOutcome,
} from "@/store/accountGroupOperations";
import { Button } from "@/components/ui/button";

export function GroupControlStatus({
  outcome,
  cancelUnconfirmed = false,
  allowCancel = true,
  cancelRequested = false,
}: {
  outcome?: GroupOperationOutcome;
  allowCancel?: boolean;
  cancelUnconfirmed?: boolean;
  cancelRequested?: boolean;
}) {
  const { t } = useTranslation();
  const cancel = useChat((state) => state.cancelGroupOperation);
  const refresh = useChat((state) => state.refreshGroupOperations);
  const status = outcome && "status" in outcome ? outcome.status : undefined;
  const needsUpgrade = useChat((state) =>
    state.channels?.some(
      (channel) =>
        channel.channel_id === status?.group &&
        channel.account_access?.account_id === state.myAccountId &&
        channel.account_access.execution.kind === "requires_upgrade",
    ),
  );
  if (!outcome || outcome.kind === "stale") return null;
  const cleaning = isGroupHistoryCleanupPending(status);
  const waiting =
    cleaning || outcome.kind === "pending" || outcome.kind === "unconfirmed";
  const phase = status?.phase.kind;
  const key = cleaning
    ? "cleaningHistory"
    : cancelUnconfirmed && waiting
      ? "cancelUnconfirmed"
      : (cancelRequested && waiting) || phase === "cancellation_requested"
        ? "cancelling"
        : outcome.kind === "unconfirmed"
          ? "unconfirmed"
          : outcome.kind === "committed"
            ? "committed"
            : outcome.kind === "cancelled"
              ? "cancelled"
              : waiting && needsUpgrade
                ? "upgrade"
                : phase === "action_required"
                  ? "actionRequired"
                  : phase === "waiting_for_executor"
                    ? "waiting"
                    : waiting
                      ? "pending"
                      : "failed";
  return (
    <div
      role={
        waiting || outcome.kind === "committed" || outcome.kind === "cancelled"
          ? "status"
          : "alert"
      }
      className="space-y-2 text-sm text-muted-foreground"
    >
      <p>{t(`groupOperation.${key}`)}</p>
      {outcome.kind === "not_admitted" && <p>{errorMessage(outcome.error)}</p>}
      {status &&
        "reason" in status.phase &&
        status.phase.reason === "owner_must_transfer" && (
          <p>{t("members.transferBeforeLeave")}</p>
        )}
      {waiting && "id" in outcome && outcome.id && (
        <>
          <details className="text-xs">
            <DisclosureSummary className="cursor-pointer">
              {t("groupOperation.details")}
            </DisclosureSummary>
            <code className="mt-2 block break-all">{outcome.id}</code>
          </details>
          <div className="flex flex-wrap gap-2">
            <Button variant="ghost" size="sm" onClick={() => void refresh()}>
              {t("groupOperation.refresh")}
            </Button>
            {allowCancel && !cleaning && phase !== "committed" && (
              <Button
                variant="ghost"
                size="sm"
                disabled={cancelRequested || phase === "cancellation_requested"}
                onClick={() => void cancel(outcome.id!)}
              >
                {t("groupOperation.cancel")}
              </Button>
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** Recovered controls use the same bounded tickets; no payload or polling belongs here. */
export function PendingGroupControls({
  group,
  excludeId,
  recallTime,
  hideMessageOperations = false,
}: {
  group: string;
  excludeId?: string;
  /** Message interactions own routine feedback; management dialogs retain explicit controls. */
  recallTime?: (id: string) => string | undefined;
  hideMessageOperations?: boolean;
}) {
  const { t } = useTranslation();
  const account = useChat((state) => state.myAccountId);
  const tickets = useChat((state) => state.groupOperations);
  const labels: Partial<
    Record<import("@/lib/types").AccountGroupOperationKind, string>
  > = {
    file: "linkDevice.attachmentsSync",
    reaction: "groupOperation.reaction",
    recall: "groupOperation.recall",
    rename: "sidebar.renameChannelTitle",
    history_policy: "members.historyTitle",
    dissolve: "members.dissolve",
    remove_account: "members.removeMember",
    transfer_ownership: "members.transferOwner",
    invite: "members.addPeer",
    accept_invitation: "conversation.acceptInvite",
    decline_invitation: "conversation.declineInvite",
    leave_account: "members.leave",
  };
  const terminal = (ticket: NonNullable<typeof tickets>[string]) =>
    !!ticket.admissionFailure || isGroupOperationComplete(ticket.status);
  const [limit, setLimit] = useState(8);
  const controls = Object.values(tickets ?? {})
    .filter(
      (ticket) =>
        (!hideMessageOperations ||
          (!["file", "reaction"].includes(ticket.kind) &&
            !(
              ticket.kind === "recall" &&
              ticket.status?.phase.kind === "committed"
            ))) &&
        ticket.id !== excludeId &&
        ticket.account_id === account &&
        ticket.group === group &&
        !["text", "sticker"].includes(ticket.kind) &&
        // The submitting dialog owns success feedback. The updated title persists.
        !(
          ticket.kind === "rename" && ticket.status?.phase.kind === "committed"
        ) &&
        (ticket.kind !== "file" || !terminal(ticket)),
    )
    .sort(
      (left, right) =>
        Number(!!terminal(left)) - Number(!!terminal(right)) ||
        right.observation - left.observation,
    );
  if (!controls.length) return null;
  return (
    <div
      className="space-y-3 border-t pt-3"
      aria-label={t("groupOperation.title")}
    >
      {controls.slice(0, limit).map((ticket) => {
        const phase = ticket.status?.phase.kind;
        const kind = isGroupHistoryCleanupPending(ticket.status)
          ? "pending"
          : phase === "committed" ||
              phase === "cancelled" ||
              phase === "rejected"
            ? phase
            : "pending";
        return (
          <div key={ticket.id} className="space-y-1">
            <p className="text-xs font-medium">
              {t(labels[ticket.kind] ?? "groupOperation.title")}
              {ticket.kind === "recall" && ticket.recallTarget && (
                <span dir="auto">
                  {" "}
                  · {recallTime?.(ticket.recallTarget)} #
                  {ticket.recallTarget.slice(-8)}
                </span>
              )}
              {ticket.kind === "recall" && !ticket.recallTarget && (
                <span>
                  {" "}
                  ·{" "}
                  {t("groupOperation.unknownRecall", {
                    id: ticket.id.slice(-8),
                  })}
                </span>
              )}
            </p>
            <GroupControlStatus
              allowCancel={ticket.kind !== "recall" || !!ticket.recallTarget}
              cancelUnconfirmed={ticket.cancelUnconfirmed}
              cancelRequested={ticket.cancelRequested}
              outcome={
                ticket.admissionFailure
                  ? {
                      kind: "not_admitted",
                      id: ticket.id,
                      error: ticket.admissionFailure.error,
                    }
                  : ticket.status
                    ? { kind, id: ticket.id, status: ticket.status }
                    : { kind: "unconfirmed", id: ticket.id }
              }
            />
          </div>
        );
      })}
      {controls.length > limit && (
        <button
          type="button"
          className="min-h-10 underline"
          onClick={() => setLimit((n) => n + 8)}
        >
          {t("unread.showMore")}
        </button>
      )}
    </div>
  );
}
