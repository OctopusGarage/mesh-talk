import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { TriangleAlert, Info, Hourglass } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  chat,
  type RecallDecision,
  type RecallPolicy,
  type RecallScope,
} from "@/lib/api/chat";
import { subscribeDocumentInvalidation } from "@/lib/syncInvalidation";

type Props = RecallScope & {
  open: boolean;
  onReadyChange?: (ready: boolean) => void;
  onOpenChange: (open: boolean) => void;
};

// Mounted with the account + session + conversation key. Coalesce wakes behind
// one read and never let a late response update a replacement conversation.
export function RecallMode({
  owner,
  expectedAccount,
  convId,
  isChannel,
  open,
  onReadyChange,
  onOpenChange,
}: Props) {
  const { t } = useTranslation();
  const [policy, setPolicy] = useState<RecallPolicy>();
  const [refreshing, setRefreshing] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [failed, setFailed] = useState(false);
  // Background invalidations get one page. Only interactive checks need
  // immediate continuations while the projection catches up.
  const interactive = useRef(open);
  useEffect(() => {
    interactive.current = open || !!onReadyChange;
    if (!open) setError(false);
  }, [open, onReadyChange]);
  const lifetime = useRef<{ refresh: () => Promise<void> } | null>(null);
  useEffect(() => {
    const scope = { owner, expectedAccount, convId, isChannel };
    let live = true,
      dirty = false;
    let reading: Promise<void> | undefined;
    const read = async () => {
      let continuations = 0;
      try {
        do {
          if (!live) return;
          dirty = false;
          let next: RecallPolicy;
          try {
            next = await chat.recallPolicy(scope);
          } catch (error) {
            if (dirty) continue;
            throw error;
          }
          if (!live) return;
          // A notification supersedes both the result and its revision.
          if (dirty) continue;
          if (!next) throw new Error("Missing recall policy");
          if (next.loading && interactive.current && continuations++ < 3)
            dirty = true;
          setFailed(false);
          onReadyChange?.(!next.loading && !dirty);
          setPolicy((old) =>
            next.loading && (old?.enabled || old?.pending || old?.confirming)
              ? { ...old, loading: true }
              : next,
          );
        } while (dirty);
      } catch {
        if (live) {
          setFailed(true);
          onReadyChange?.(false);
        }
      } finally {
        reading = undefined;
        if (live) setRefreshing(false);
      }
    };
    const refresh = () => {
      dirty = true;
      setRefreshing(true);
      onReadyChange?.(false);
      reading ??= Promise.resolve().then(read);
      return reading;
    };
    lifetime.current = { refresh };
    const unsubscribe = subscribeDocumentInvalidation(
      owner,
      () => void refresh(),
    );
    void refresh();
    return () => {
      live = false;
      lifetime.current = null;
      onReadyChange?.(false);
      unsubscribe();
    };
  }, [owner, expectedAccount, convId, isChannel, onReadyChange]);
  const wasOpen = useRef(open);
  useEffect(() => {
    if (open && !wasOpen.current && policy?.loading && !refreshing && !failed)
      void lifetime.current?.refresh();
    wasOpen.current = open;
  }, [open, policy?.loading, refreshing, failed]);
  const decide = async (decision: RecallDecision) => {
    const current = lifetime.current;
    if (!policy || busy || refreshing || !current || policy.loading || failed)
      return;
    setBusy(true);
    setError(false);
    try {
      await chat.changeRecallPolicy(
        { owner, expectedAccount, convId, isChannel },
        decision,
        policy.revision,
      );
      if (current === lifetime.current) onOpenChange(false);
    } catch {
      if (current === lifetime.current) setError(true);
    } finally {
      if (current === lifetime.current) {
        await current.refresh();
        if (current === lifetime.current) setBusy(false);
      }
    }
  };
  const lastNotice = policy?.enabled
    ? t(isChannel ? "recallMode.groupWarning" : "recallMode.privateWarning")
    : policy?.confirming
      ? t("recallMode.confirming")
      : policy?.pending
        ? t(policy.incoming ? "recallMode.incoming" : "recallMode.pending")
        : null;
  const notice =
    (failed || refreshing || policy?.loading) && lastNotice
      ? t("recallMode.lastKnown", { notice: lastNotice })
      : lastNotice;
  const check = failed
    ? t("recallMode.failed")
    : refreshing || !policy || policy.loading
      ? t("recallMode.syncing")
      : null;
  const dialogCheck = failed ? t("recallMode.retryCheck") : check;
  // Only invitations depend on verification to proceed.
  const label = notice ?? (onReadyChange ? check : null);
  const actions: RecallDecision[] = !policy?.can_manage
    ? []
    : policy.enabled
      ? ["stop"]
      : isChannel
        ? ["enable"]
        : policy.incoming
          ? policy.confirming
            ? ["decline"]
            : ["decline", "accept"]
          : policy.pending
            ? ["cancel"]
            : ["request"];
  return (
    <>
      {label && (
        <div
          role="status"
          className="shrink-0 border-b border-amber-500/25 bg-amber-50 text-amber-950 dark:bg-amber-950/50 dark:text-amber-200"
        >
          <button
            type="button"
            data-testid="recall-mode-banner"
            onClick={() => onOpenChange(true)}
            className="flex w-full items-center justify-center gap-2 px-3 py-2 text-left text-xs font-medium focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            {policy?.enabled || (failed && !notice) ? (
              <TriangleAlert className="size-4 shrink-0" />
            ) : (
              <Hourglass className="size-4 shrink-0" />
            )}
            {label}
            {notice && check && (
              <span className="text-xs font-normal">{check}</span>
            )}
            <Info className="size-3.5 shrink-0" />
          </button>
        </div>
      )}
      <Dialog
        open={open}
        onOpenChange={(next) => {
          if (!busy) onOpenChange(next);
        }}
      >
        <DialogContent closeDisabled={busy}>
          <DialogHeader>
            <DialogTitle>{t("recallMode.title")}</DialogTitle>
            <DialogDescription>
              {notice ?? dialogCheck ?? t("recallMode.standard")}
              {notice && dialogCheck && (
                <span className="block">{dialogCheck}</span>
              )}
            </DialogDescription>
          </DialogHeader>
          <p className="text-sm">
            {t(isChannel ? "recallMode.group" : "recallMode.private")}
            {!isChannel && " " + t("recallMode.accounts")}
          </p>
          <p className="text-sm text-muted-foreground">
            {t("recallMode.details")}
          </p>
          {!!policy?.changes?.length && (
            <section>
              <h3 className="mb-1 text-sm font-medium">
                {t("recallMode.history")}
              </h3>
              <ol
                tabIndex={0}
                aria-label={t("recallMode.history")}
                className="max-h-32 overflow-y-auto text-xs text-muted-foreground"
              >
                {policy.changes.map(([wall, enabled], index) => (
                  <li className="flex justify-between gap-3 py-1" key={index}>
                    <span>
                      {t(enabled ? "recallMode.started" : "recallMode.stopped")}
                    </span>
                    <time>{new Date(wall).toLocaleString()}</time>
                  </li>
                ))}
              </ol>
            </section>
          )}
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {t("recallMode.error")}
            </p>
          )}
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => onOpenChange(false)}
            >
              {t("common.close")}
            </Button>
            {failed || policy?.loading ? (
              <Button
                disabled={refreshing || busy}
                onClick={() => {
                  setError(false);
                  void lifetime.current?.refresh();
                }}
              >
                {t("common.retry")}
              </Button>
            ) : (
              actions.map((action) => (
                <Button
                  key={action}
                  data-testid={`recall-mode-${action}`}
                  disabled={busy || refreshing}
                  variant={action === "decline" ? "outline" : "default"}
                  onClick={() => void decide(action)}
                >
                  {t(`recallMode.${action}`)}
                </Button>
              ))
            )}
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
