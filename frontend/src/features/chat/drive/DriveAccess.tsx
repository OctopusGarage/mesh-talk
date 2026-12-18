import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { invoke } from "@tauri-apps/api/core";
import { Button } from "@/components/ui/button";
import { errorMessage } from "@/lib/error";
import { useChat } from "@/store/chat";

interface Props {
  owner: string;
  entry: { id: string; revision: number };
  trash: boolean;
  targets: { id: string; label: string }[];
  onChange: () => void;
  onClose: () => void;
  working: (busy: boolean) => void;
}
interface AccessPage {
  access?: [string, number | null][];
  more: boolean;
}

export function DriveAccess({
  owner,
  entry,
  trash,
  targets,
  onChange,
  onClose,
  working,
}: Props) {
  const { t } = useTranslation();
  const peers = useChat((s) => s.peers);
  const [offset, setOffset] = useState(0);
  const [page, setPage] = useState<AccessPage>();
  const visit = useRef(Symbol());
  const [attempt, retry] = useState(0);
  const [error, fail] = useState("");
  const trigger = useRef<HTMLButtonElement>(null);
  const [forget, confirm] = useState("");
  const { id, revision } = entry;
  useEffect(() => {
    let active = true;
    setPage(undefined);
    confirm("");
    fail("");
    invoke<AccessPage>("owner_drive", {
      owner,
      action: { op: "access", id, revision, offset },
    })
      .then((result) => {
        if (active) setPage(result);
      })
      .catch((e) => {
        if (active) fail(errorMessage(e));
      });
    return () => {
      active = false;
      visit.current = Symbol();
    };
  }, [attempt, owner, id, revision, offset]);
  function go(next: number) {
    setPage(undefined);
    fail("");
    confirm("");
    setOffset(next);
  }
  async function remove(account: string, expires: number | null) {
    fail("");
    if (forget !== account) {
      confirm(account);
      return;
    }
    fail("");
    const started = visit.current;
    working(true);
    try {
      const action =
        expires === null
          ? { op: "forgetReplica", id, revision, office: account }
          : { op: "removeGrant", id, revision, account, expires };
      await invoke("owner_drive", { owner, action });
      if (started === visit.current) onChange();
    } catch (e) {
      if (started === visit.current) {
        confirm("");
        fail(errorMessage(e));
      }
    } finally {
      if (started === visit.current) working(false);
    }
  }
  return (
    <section className="grid gap-2 text-sm">
      <div className="max-h-[45dvh] divide-y overflow-auto rounded-lg border px-3">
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
              <span className="min-w-0 flex-1 break-words" title={recipient}>
                {office ? "📮 " : ""}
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
              {(!office || trash) && (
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
                  aria-disabled={!!forget}
                  onClick={(e) => {
                    if (forget) return;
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
          <p role="alert">
            {t(
              page?.access?.some(([r, e]) => r === forget && e === null)
                ? "meshDrive.forgetWarning"
                : "meshDrive.remove",
            )}{" "}
            · {forget}
            <Button
              autoFocus
              variant="ghost"
              onClick={() => {
                confirm("");
                trigger.current?.focus();
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              onClick={() => {
                const grant = page?.access?.find(([r]) => r === forget);
                if (grant) void remove(...grant);
              }}
            >
              {t("common.remove")}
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
            <Button onClick={() => retry((n) => n + 1)}>
              {t("common.retry")}
            </Button>
          </p>
        )}
      </div>
      <div className="flex gap-2">
        {offset > 0 && (
          <Button size="sm" onClick={() => go(offset - 50)}>
            {t("meshDrive.back")}
          </Button>
        )}
        {page?.more && (
          <Button size="sm" onClick={() => go(offset + 50)}>
            {t("meshDrive.next")}
          </Button>
        )}
        <Button size="sm" variant="ghost" onClick={onClose}>
          {t("common.done")}
        </Button>
      </div>
    </section>
  );
}
