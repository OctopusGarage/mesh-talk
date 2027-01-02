import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { followUps, type FollowUp } from "@/lib/api/followUps";
import { readWithDeadline } from "@/lib/readDeadline";
import { scheduleRefreshDeadline } from "@/lib/recoveryRefresh";
import { captureRuntimeOwner } from "@/store/ownership";
import {
  FollowUpContext,
  markerKey,
  type FollowUpSession,
} from "./useFollowUps";

type Change = { reference: FollowUp; flagged: boolean; canUndo: boolean };

/** One instance per installed runtime. Only the native writer publishes membership. */
export function FollowUpProvider({
  owner,
  children,
}: {
  owner?: string;
  children: ReactNode;
}) {
  const { t } = useTranslation();
  const [items, setItems] = useState<FollowUp[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [busy, setBusy] = useState(false);
  const writing = useRef(false);
  const [notice, setNotice] = useState<{ change: Change; error: boolean }>();
  useEffect(() => {
    if (!owner) return;
    let active = true;
    const lease = captureRuntimeOwner();
    void readWithDeadline(() => followUps.load(owner)).then(
      (rows) => {
        if (active && lease.current()) setItems(rows);
      },
      () => {
        if (active && lease.current()) setFailed(true);
      },
    );
    return () => {
      active = false;
    };
  }, [owner, attempt]);
  useEffect(() => {
    if (notice)
      return scheduleRefreshDeadline(5500, () => setNotice(undefined));
  }, [notice]);
  const keys = useMemo(() => new Set(items?.map(markerKey)), [items]);
  const value = useMemo<FollowUpSession>(
    () => ({
      items,
      keys,
      busy,
      failed,
      retry: () => {
        setFailed(false);
        retry((n) => n + 1);
      },
      change(reference, flagged, canUndo = true) {
        const lease = captureRuntimeOwner();
        if (
          !owner ||
          !items ||
          writing.current ||
          owner !== lease.owner ||
          !lease.current()
        )
          return;
        writing.current = true;
        setBusy(true);
        setNotice(undefined);
        const change = { reference, flagged, canUndo };
        void followUps
          .set(owner, reference, flagged)
          .then(
            (rows) => {
              if (!lease.current()) return;
              setItems(rows);
              setNotice({ change, error: false });
            },
            () => {
              if (lease.current()) setNotice({ change, error: true });
            },
          )
          .finally(() => {
            writing.current = false;
            if (lease.current()) setBusy(false);
          });
      },
    }),
    [items, keys, busy, failed, owner],
  );
  const full = notice?.error && notice.change.flagged && items?.length === 1024;
  return (
    <FollowUpContext.Provider value={owner ? value : null}>
      {children}
      {notice && (
        <div
          role={notice.error ? "alert" : "status"}
          className="absolute bottom-20 left-1/2 z-40 flex max-w-[90%] -translate-x-1/2 items-center gap-3 rounded-lg border bg-popover px-3 py-2 text-sm text-popover-foreground shadow-elevation"
        >
          {t(
            full
              ? "followUps.full"
              : notice.error
                ? "followUps.writeFailed"
                : notice.change.flagged
                  ? "followUps.added"
                  : "followUps.completed",
          )}
          {!full && (notice.error || notice.change.canUndo) && (
            <button
              type="button"
              className="shrink-0 font-medium text-signal hover:underline"
              onClick={() => {
                const { reference, flagged, canUndo } = notice.change;
                value.change(
                  reference,
                  notice.error ? flagged : !flagged,
                  canUndo,
                );
              }}
            >
              {t(notice.error ? "common.retry" : "followUps.undo")}
            </button>
          )}
        </div>
      )}
    </FollowUpContext.Provider>
  );
}
