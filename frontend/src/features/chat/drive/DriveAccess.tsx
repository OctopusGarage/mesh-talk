import { DriveAvatar } from "./DriveAvatar";
import {
  subscribeRefreshActivation,
  isRefreshVisible,
} from "@/lib/recoveryRefresh";
import { visibleInPane } from "@/lib/chatLayout";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { readWithDeadline } from "@/lib/readDeadline";
import { errorMessage } from "@/lib/error";
import { useChat } from "@/store/chat";

interface Position {
  offset: number;
  recipient: string;
}
interface Props {
  scroll?: { current: Map<number, number> };
  position?: Position;
  remember?: (position: Position) => void;
  blocked?: boolean;
  readOnly?: boolean;
  owner: string;
  entry: { id: string; revision: number; shared?: boolean };
  trash: boolean;
  targets: { id: string; label: string }[];
  onChange: (revision: number) => void;
  onInterruptedFailure?: (message: string) => void;
  onRecheck?: () => void;
  onReady?: (ready: boolean, summary?: string, more?: boolean) => void;
  onClose: () => void;
  working: (busy: boolean) => void;
}
interface AccessPage {
  access?: [string, number | null][];
  more: boolean;
}

export function DriveAccess({
  scroll,
  position,
  remember,
  blocked = false,
  readOnly = false,
  owner,
  entry,
  trash,
  targets,
  onReady,
  onRecheck,
  onChange,
  onInterruptedFailure,
  onClose,
  working,
}: Props) {
  const { t } = useTranslation();
  const peers = useChat((s) => s.peers);
  const [offset, setOffset] = useState(position?.offset ?? 0);
  const resume = useRef(position?.recipient);
  const recipientButton = useRef<HTMLButtonElement>(null);
  const [page, setPage] = useState<AccessPage>();
  const accessList = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (page && scroll && accessList.current)
      accessList.current.scrollTop = scroll.current.get(offset) ?? 0;
  }, [page, scroll, offset]);
  const visit = useRef(Symbol());
  const [attempt, retry] = useState(0);
  const [error, fail] = useState("");
  const removing = useRef(false);
  const [pending, setPending] = useState(false);
  const [removeFailure, setRemoveFailure] = useState("");
  const review = useRef<HTMLElement>(null);
  const returnToReview = useRef(false);
  const done = useRef<HTMLButtonElement>(null);
  const retryButton = useRef<HTMLButtonElement>(null);
  // The local catalog orders public and all active grants before used links or receipts. Keep the first page and the visible page only,
  // so later storage receipts cannot mask access or cancel an expiry deadline.
  const [first, setFirst] = useState<AccessPage>();
  const hasGrant = [...(first?.access ?? []), ...(page?.access ?? [])].some(
    ([who, until]) => until !== null && !who.startsWith("used:"),
  );
  const publicGrant = first?.access?.find(([who]) => who.startsWith("public:"));
  const trigger = useRef<HTMLButtonElement>(null);
  const [audience, setAudience] = useState("");
  const [forget, confirm] = useState<{
    account: string;
    expires: number | null;
  }>();
  const { id, revision } = entry;
  useEffect(
    () =>
      subscribeRefreshActivation(
        () => {
          if (!isRefreshVisible() || removing.current) return;
          returnToReview.current = !!review.current?.contains(
            document.activeElement,
          );
          onReady?.(false);
          setPage(undefined);
          retry((n) => n + 1);
        },
        { background: false },
      ),
    [onReady],
  );
  const reviewed = useRef(false);
  const summaryDeadline = useRef(Number.MAX_SAFE_INTEGER);
  useEffect(() => {
    let active = true;
    if (reviewed.current) onRecheck?.();
    onReady?.(false);
    setFirst(undefined);
    setPage(undefined);
    setPending(false);
    confirm(undefined);
    fail("");
    const load = (start: number) =>
      readWithDeadline(() =>
        invoke<AccessPage>("owner_drive", {
          owner,
          action: { op: "access", id, revision, offset: start },
        }),
      );
    // Grants can change without changing the file revision. Recheck the summary
    // together with the visible page, including when Activity reconnects.
    const summary = load(0);
    Promise.all([summary, offset ? load(offset) : summary])
      .then(([head, result]) => {
        if (!active) return;
        const now = Date.now();
        const current = (data: AccessPage) => ({
          ...data,
          access: data.access?.filter(
            ([, until]) => until === null || until > now,
          ),
        });
        // An expired grant can still be returned by storage. Only visible
        // grants can require a future refresh, even on a repeated response.
        const visibleHead = current(head);
        const visiblePage = offset ? current(result) : visibleHead;
        const nextDeadline = Math.min(
          Number.MAX_SAFE_INTEGER,
          ...(visibleHead.access ?? []).map(
            ([, until]) => until ?? Number.MAX_SAFE_INTEGER,
          ),
        );
        if (offset && Math.min(summaryDeadline.current, nextDeadline) <= now) {
          summaryDeadline.current = Number.MAX_SAFE_INTEGER;
          returnToReview.current = true;
          remember?.({ offset: 0, recipient: "" });
          setOffset(0);
          return;
        }
        summaryDeadline.current = offset
          ? Math.min(summaryDeadline.current, nextDeadline)
          : nextDeadline;
        if (offset && !visiblePage.access?.length) {
          resume.current = undefined;
          remember?.({ offset: 0, recipient: "" });
          setOffset(0);
          return;
        }
        reviewed.current = true;
        setFirst(visibleHead);
        setPage(visiblePage);
        onReady?.(
          true,
          JSON.stringify([visibleHead.access, head.more]),
          head.more,
        );
      })
      .catch((e) => {
        if (active) fail(errorMessage(e));
      });
    return () => {
      active = false;
      onReady?.(false);
      visit.current = Symbol();
    };
  }, [attempt, owner, id, revision, offset, onReady, onRecheck, remember]);
  useEffect(() => {
    if (blocked) return;
    if (error && !forget && document.activeElement === document.body)
      retryButton.current?.focus();
    if (readOnly) {
      if (page && returnToReview.current) {
        returnToReview.current = false;
        if (
          document.activeElement === document.body ||
          review.current?.contains(document.activeElement)
        )
          review.current?.focus();
      }
      return;
    }
    if (page && resume.current) {
      resume.current = undefined;
      if (
        document.activeElement === document.body ||
        document.activeElement ===
          review.current?.closest("[data-workspace-panel]") ||
        review.current?.contains(document.activeElement)
      ) {
        const row = recipientButton.current;
        const pane = accessList.current;
        if (row && pane && !visibleInPane(row, pane)) {
          const delta =
            row.getBoundingClientRect().top - pane.getBoundingClientRect().top;
          pane.scrollTop += delta;
        }
        (row ?? done.current)?.focus({ preventScroll: true });
      }
      return;
    }
    if (
      !pending &&
      error &&
      forget &&
      (document.activeElement === document.body ||
        review.current?.contains(document.activeElement))
    )
      trigger.current
        ?.closest("section")
        ?.querySelector<HTMLButtonElement>('[role="alert"] button')
        ?.focus();
    else if (page && document.activeElement === document.body)
      done.current?.focus();
  }, [page, pending, error, forget, blocked, readOnly]);
  useEffect(() => {
    // A pending revocation owns its busy state until the command settles.
    if (pending || !page) return;
    const expires = Math.min(
      summaryDeadline.current,
      ...(first?.access ?? []).map(
        ([, date]) => date ?? Number.MAX_SAFE_INTEGER,
      ),
      ...(page?.access ?? []).map(
        ([, date]) => date ?? Number.MAX_SAFE_INTEGER,
      ),
    );
    if (!expires || expires === Number.MAX_SAFE_INTEGER) return;
    let timer: number;
    function check() {
      const remaining = expires - Date.now();
      if (remaining <= 0) {
        returnToReview.current = !!review.current?.contains(
          document.activeElement,
        );
        setFirst(undefined);
        onReady?.(false);
        setPage(undefined);
        remember?.({ offset: 0, recipient: "" });
        setOffset(0);
        retry((n) => n + 1);
      } else timer = window.setTimeout(check, Math.min(remaining, 2147483647));
    }
    check();
    return () => window.clearTimeout(timer);
  }, [first, page, onReady, pending, remember]);
  function go(next: number) {
    returnToReview.current = true;
    setPage(undefined);
    fail("");
    confirm(undefined);
    remember?.({ offset: next, recipient: "" });
    setOffset(next);
  }
  async function remove(account: string, expires: number | null) {
    if (removing.current) return;
    fail("");
    if (forget?.account !== account || forget.expires !== expires) {
      confirm({ account, expires });
      return;
    }
    fail("");
    const started = visit.current;
    setRemoveFailure("");
    removing.current = true;
    setPending(true);
    working(true);
    try {
      const action =
        expires === null
          ? { op: "forgetReplica", id, revision, office: account }
          : { op: "removeGrant", id, revision, account, expires };
      await invoke("owner_drive", { owner, action });
      // The enclosing Drive workspace owns the command across Activity visits.
      if (started === visit.current) confirm(undefined);
      onChange(expires === null ? revision : revision + 1);
    } catch (e) {
      if (started === visit.current) {
        setRemoveFailure(errorMessage(e));
        fail(errorMessage(e));
      } else onInterruptedFailure?.(errorMessage(e));
    } finally {
      removing.current = false;
      setPending(false);
      working(false);
    }
  }
  function cancelRemoval() {
    if (error) {
      setPage(undefined);
      returnToReview.current = true;
      retry((n) => n + 1);
    }
    setRemoveFailure("");
    confirm(undefined);
    fail("");
    trigger.current?.focus();
  }
  return (
    <section
      data-drive-confirming={forget ? "" : undefined}
      onKeyDown={(e) => {
        if (
          forget &&
          e.key === "Escape" &&
          !e.nativeEvent.isComposing &&
          e.nativeEvent.keyCode !== 229
        ) {
          e.preventDefault();
          e.stopPropagation();
          if (!pending) cancelRemoval();
        }
      }}
      ref={review}
      tabIndex={-1}
      aria-label={t("meshDrive.access")}
      className="grid gap-2 text-sm [&_button]:h-auto [&_button]:whitespace-normal [&_button]:break-words"
    >
      {removeFailure && !error && (
        <p role="alert">
          {removeFailure}{" "}
          <Button type="button" onClick={() => setRemoveFailure("")}>
            {t("common.dismiss")}
          </Button>
        </p>
      )}
      {readOnly && page && (
        <strong role="status">
          {t(hasGrant ? "meshDrive.shared" : "workspace.private")}
        </strong>
      )}
      {readOnly && page && publicGrant && (
        <strong role="status">
          {t(
            publicGrant[0] === "public:lan"
              ? "meshDrive.publicLan"
              : "meshDrive.publicReachable",
          )}
          {publicGrant[1] !== null &&
            publicGrant[1] !== Number.MAX_SAFE_INTEGER &&
            " · " + new Date(publicGrant[1]).toLocaleString()}
        </strong>
      )}
      {readOnly && (
        <p className="font-medium">{t("meshDrive.existingAccess")}</p>
      )}
      <div
        ref={accessList}
        tabIndex={readOnly ? 0 : undefined}
        role={readOnly ? "group" : undefined}
        aria-label={readOnly ? t("meshDrive.access") : undefined}
        onScroll={(e) => {
          if (page && scroll) {
            const positions = scroll.current;
            positions.delete(offset);
            positions.set(offset, e.currentTarget.scrollTop);
            if (positions.size > 32)
              positions.delete(positions.keys().next().value!);
          }
        }}
        className="max-h-[45dvh] divide-y overflow-auto rounded-lg border px-3"
      >
        {page?.access?.map(([recipient, expires]) => {
          const office = expires === null;
          const [kind, scope] = recipient.split(":");
          const label =
            kind === "public"
              ? t(
                  scope === "lan"
                    ? "meshDrive.publicLan"
                    : "meshDrive.publicReachable",
                )
              : ["link", "once", "used"].includes(kind)
                ? [
                    t("meshDrive.createLink"),
                    scope === "*"
                      ? t("meshDrive.bearer")
                      : (targets.find((x) => x.id === "account/" + scope)
                          ?.label ?? scope),
                    kind === "used"
                      ? t("meshDrive.used")
                      : kind === "once"
                        ? t("meshDrive.once")
                        : "",
                  ]
                    .filter(Boolean)
                    .join(" · ")
                : office
                  ? peers.find((p) => p.post_office && p.user_id === recipient)
                      ?.name
                  : targets.find((x) => x.id.endsWith("/" + recipient))?.label;
          return (
            <div
              className="flex items-center gap-3 py-3"
              key={(office ? "office" : "grant") + recipient}
            >
              <DriveAvatar
                kind={
                  office
                    ? "office"
                    : kind === "public"
                      ? "public"
                      : scope === "*"
                        ? "bearer"
                        : !scope &&
                            (recipient.length === 64 ||
                              targets.some(
                                (t) => t.id === "group/" + recipient,
                              ))
                          ? "group"
                          : "account"
                }
                id={office ? recipient : (scope ?? recipient)}
              />
              <span className="min-w-0 flex-1 break-words" title={recipient}>
                {office ? t("meshDrive.stores") + " · " : ""}
                {kind === "public"
                  ? label
                  : label
                    ? label + " · " + recipient.slice(-6)
                    : recipient}{" "}
                <small className="block text-muted-foreground">
                  {expires === Number.MAX_SAFE_INTEGER
                    ? t("meshDrive.untilRevoked")
                    : expires !== null && new Date(expires).toLocaleString()}
                </small>
              </span>
              {!readOnly && kind !== "used" && (!office || trash) && (
                <Button
                  size="sm"
                  variant="outline"
                  aria-label={[
                    t(office ? "meshDrive.forget" : "meshDrive.remove"),
                    label,
                    recipient.slice(-6),
                  ]
                    .filter(Boolean)
                    .join(" · ")}
                  ref={
                    position?.recipient === recipient
                      ? recipientButton
                      : undefined
                  }
                  onFocus={() => remember?.({ offset, recipient })}
                  disabled={
                    !!forget &&
                    (forget.account !== recipient || forget.expires !== expires)
                  }
                  aria-disabled={!!forget}
                  onClick={(e) => {
                    if (forget) return;
                    setAudience(label ?? "");
                    trigger.current = e.currentTarget;
                    void remove(recipient, expires);
                  }}
                >
                  {t(office ? "meshDrive.forget" : "meshDrive.remove")}
                </Button>
              )}
            </div>
          );
        })}
        {forget && (
          <p
            role="alert"
            className="flex flex-wrap items-center gap-2 [overflow-wrap:anywhere]"
          >
            {t(
              forget.expires === null
                ? "meshDrive.forgetWarning"
                : "meshDrive.remove",
            )}{" "}
            <span className="min-w-0 break-all">
              · {audience} · …{forget.account.slice(-8)}{" "}
              {forget.expires !== null &&
                (forget.expires === Number.MAX_SAFE_INTEGER
                  ? t("meshDrive.untilRevoked")
                  : new Date(forget.expires).toLocaleString())}
            </span>
            <Button
              autoFocus
              disabled={pending}
              variant="ghost"
              onClick={cancelRemoval}
            >
              {t("common.cancel")}
            </Button>
            <Button
              disabled={pending}
              data-skip-restore=""
              variant="destructive"
              onClick={() => {
                const grant = page?.access?.find(
                  ([r, e]) => r === forget.account && e === forget.expires,
                );
                if (error && grant && grant[1] !== null) {
                  setRemoveFailure("");
                  confirm(undefined);
                  remember?.({ offset: 0, recipient: "" });
                  setOffset(0);
                  retry((n) => n + 1);
                } else if (grant) void remove(...grant);
              }}
            >
              {t(
                error
                  ? forget.expires !== null
                    ? "nearby.refresh"
                    : "common.retry"
                  : "common.remove",
              )}
            </Button>
          </p>
        )}
        {!error && !page?.access?.length && (
          <p className="py-4 text-muted-foreground">
            {t(page ? "meshDrive.noAccess" : "meshDrive.loading")}
          </p>
        )}
        {error && (
          <p role="alert">
            {error}
            {!forget && (
              <Button
                ref={retryButton}
                type="button"
                onClick={() => {
                  returnToReview.current = true;
                  retry((n) => n + 1);
                }}
              >
                {t("common.retry")}
              </Button>
            )}
          </p>
        )}
      </div>
      <div className="flex flex-wrap gap-2">
        {offset > 0 && (
          <Button
            type="button"
            disabled={!!forget || pending}
            size="sm"
            onClick={() => go(offset - 50)}
          >
            {t("meshDrive.back")}
          </Button>
        )}
        {page?.more && (
          <Button
            type="button"
            disabled={!!forget || pending}
            size="sm"
            onClick={() => go(offset + 50)}
          >
            {t("meshDrive.next")}
          </Button>
        )}
        {!readOnly && (
          <Button
            ref={done}
            disabled={pending}
            size="sm"
            variant="ghost"
            onClick={onClose}
          >
            {t("common.done")}
          </Button>
        )}
      </div>
    </section>
  );
}
