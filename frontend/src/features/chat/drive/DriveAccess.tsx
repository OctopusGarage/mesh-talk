import { useEffect, useState } from "react";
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
  const [error, fail] = useState("");
  const [forget, confirm] = useState("");
  const { id, revision } = entry;
  useEffect(() => {
    let active = true;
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
    };
  }, [owner, id, revision, offset]);
  function go(next: number) {
    setPage(undefined);
    fail("");
    confirm("");
    setOffset(next);
  }
  async function remove(account: string, expires: number | null) {
    if (expires === null && forget !== account) {
      confirm(account);
      return;
    }
    working(true);
    try {
      const action =
        expires === null
          ? { op: "forgetReplica", id, revision, office: account }
          : { op: "removeGrant", id, revision, account, expires };
      await invoke("owner_drive", { owner, action });
      onChange();
    } catch (e) {
      fail(errorMessage(e));
    } finally {
      working(false);
    }
  }
  return (
    <section className="grid gap-2 text-sm">
      <div className="max-h-44 overflow-auto">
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
              className="flex items-center gap-2 py-1"
              key={(office ? "office" : "grant") + recipient}
            >
              <span className="min-w-0 flex-1 break-all" title={recipient}>
                {office ? "📮 " : ""}
                {kind === "public"
                  ? label
                  : label
                    ? label + " · " + recipient.slice(-6)
                    : recipient}{" "}
                {expires === Number.MAX_SAFE_INTEGER
                  ? t("meshDrive.untilRevoked")
                  : expires !== null && new Date(expires).toLocaleString()}
              </span>
              {(!office || trash) && (
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() => void remove(recipient, expires)}
                >
                  {t(office ? "meshDrive.forget" : "meshDrive.remove")}
                </Button>
              )}
            </div>
          );
        })}
        {forget && (
          <p role="alert">
            {t("meshDrive.forgetWarning")} · {forget.slice(-6)}
          </p>
        )}
        {!error &&
          !page?.access?.length &&
          t(page ? "meshDrive.empty" : "meshDrive.loading")}
        {error && <p role="alert">{error}</p>}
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
          {t("meshDrive.cancel")}
        </Button>
      </div>
    </section>
  );
}
