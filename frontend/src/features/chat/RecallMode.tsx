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
  onOpenChange,
}: Props) {
  const { t } = useTranslation();
  const [policy, setPolicy] = useState<RecallPolicy>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [failed, setFailed] = useState(false);
  const lifetime = useRef<{ refresh: () => void } | null>(null);
  useEffect(() => {
    const scope = { owner, expectedAccount, convId, isChannel };
    let live = true,
      reading = false,
      dirty = false;
    const refresh = async () => {
      dirty = true;
      if (reading) return;
      reading = true;
      let continuations = 0;
      try {
        do {
          dirty = false;
          const next = await chat.recallPolicy(scope);
          if (!live) return;
          if (!next) throw new Error("Missing recall policy");
          if (next.loading && continuations++ < 3) dirty = true;
          setFailed(false);
          setPolicy((old) =>
            next.loading && old?.enabled ? { ...old, loading: true } : next,
          );
        } while (dirty);
      } catch {
        if (live) setFailed(true);
      } finally {
        reading = false;
      }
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
      unsubscribe();
    };
  }, [owner, expectedAccount, convId, isChannel]);
  const decide = async (decision: RecallDecision) => {
    const current = lifetime.current;
    if (!policy || busy || !current || policy.loading || failed) return;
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
        current.refresh();
        setBusy(false);
      }
    }
  };
  const label = policy?.enabled
    ? t(isChannel ? "recallMode.groupWarning" : "recallMode.privateWarning")
    : failed
      ? t("recallMode.failed")
      : policy?.loading
        ? t("recallMode.syncing")
        : policy?.pending
          ? t(policy.incoming ? "recallMode.incoming" : "recallMode.pending")
          : null;
  const actions: RecallDecision[] = !policy?.can_manage
    ? []
    : policy.enabled
      ? ["stop"]
      : isChannel
        ? ["enable"]
        : policy.incoming
          ? ["decline", "accept"]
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
            {policy?.enabled || failed ? (
              <TriangleAlert className="size-4 shrink-0" />
            ) : (
              <Hourglass className="size-4 shrink-0" />
            )}
            {label}
            <Info className="size-3.5 shrink-0" />
          </button>
        </div>
      )}
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{t("recallMode.title")}</DialogTitle>
            <DialogDescription>
              {label ?? t("recallMode.standard")}
            </DialogDescription>
          </DialogHeader>
          <p className="text-sm">
            {t(isChannel ? "recallMode.group" : "recallMode.private")}
          </p>
          <p className="text-sm text-muted-foreground">
            {t("recallMode.details")}
          </p>
          {!!policy?.changes?.length && (
            <section>
              <h3 className="mb-1 text-sm font-medium">
                {t("recallMode.history")}
              </h3>
              <ol className="max-h-32 overflow-y-auto text-xs text-muted-foreground">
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
            <Button variant="outline" onClick={() => onOpenChange(false)}>
              {t("common.close")}
            </Button>
            {failed || policy?.loading ? (
              <Button onClick={() => lifetime.current?.refresh()}>
                {t("common.retry")}
              </Button>
            ) : (
              actions.map((action) => (
                <Button
                  key={action}
                  data-testid={`recall-mode-${action}`}
                  disabled={busy}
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
