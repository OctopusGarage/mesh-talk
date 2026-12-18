import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";

interface Props {
  owner: string;
  entry: { id: string; revision: number; name: string };
  onChange: () => void;
  onRetired?: () => void;
  onClose: () => void;
  working: (busy: boolean) => void;
}
type Version = { id: string; size: number; modified: number; revision: number };
type Operation =
  | { op: "restoreVersion" | "deleteVersion"; old: string; revision: number }
  | { op: "replace" };

export function DriveVersions({
  owner,
  entry,
  onChange,
  onRetired,
  onClose,
  working,
}: Props) {
  const { t } = useTranslation();
  const { id, revision } = entry;
  const visit = useRef(Symbol());
  const [attempt, retry] = useState(0);
  const [error, fail] = useState("");
  const [versions, setVersions] = useState<Version[]>();
  const [pending, setPending] = useState<Operation>();
  useEffect(() => {
    let active = true;
    setPending(undefined);
    setVersions(undefined);
    fail("");
    invoke<{ entries: Version[] }>("owner_drive", {
      owner,
      action: { op: "versions", id, revision },
    })
      .then((result) => {
        if (active) setVersions(result.entries);
      })
      .catch((e) => {
        if (active) fail(errorMessage(e));
      });
    return () => {
      active = false;
      visit.current = Symbol();
    };
  }, [attempt, owner, id, revision]);
  async function execute(action: Operation) {
    const started = visit.current;
    working(true);
    fail("");
    try {
      const path =
        action.op === "replace"
          ? await open({ multiple: false, directory: false })
          : null;
      if (started !== visit.current || (action.op === "replace" && !path))
        return;
      await invoke("owner_drive", {
        owner,
        action: {
          op: action.op,
          id,
          revision,
          ...(action.op === "replace" ? { path } : { old: action.old }),
        },
      });
      if (started === visit.current) onChange();
      else onRetired?.();
    } catch (e) {
      if (started === visit.current) fail(errorMessage(e));
    } finally {
      if (started === visit.current) working(false);
    }
  }
  return (
    <section
      className="grid gap-2 text-sm"
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          e.preventDefault();
          if (pending) setPending(undefined);
          else onClose();
        }
      }}
    >
      <strong className="break-all">
        {entry.name} · {t("meshDrive.versions")}
      </strong>
      {pending ? (
        <div className="grid gap-2">
          <p>
            {pending.op === "deleteVersion"
              ? t("meshDrive.confirm")
              : t("meshDrive.versionWarning")}{" "}
            {"old" in pending && " · #" + pending.revision}
          </p>
          <div className="flex gap-2">
            <Button
              size="sm"
              variant={
                pending.op === "deleteVersion" ? "destructive" : "default"
              }
              onClick={() => void execute(pending)}
            >
              {t("meshDrive." + pending.op)}
            </Button>
            <Button
              size="sm"
              variant="ghost"
              autoFocus
              onClick={() => setPending(undefined)}
            >
              {t("meshDrive.cancel")}
            </Button>
          </div>
        </div>
      ) : (
        <>
          <div className="max-h-36 overflow-auto">
            {versions?.map((old) => (
              <div
                key={old.id}
                className="flex flex-wrap items-center gap-2 py-1"
              >
                <span className="flex-1">
                  #{old.revision} · {new Date(old.modified).toLocaleString()} ·{" "}
                  {humanSize(old.size)}
                </span>
                {(["restoreVersion", "deleteVersion"] as const).map((op) => (
                  <Button
                    key={op}
                    size="sm"
                    variant="outline"
                    onClick={() =>
                      setPending({ op, old: old.id, revision: old.revision })
                    }
                  >
                    {t("meshDrive." + op)}
                  </Button>
                ))}
              </div>
            ))}
            {!error &&
              !versions?.length &&
              t(versions ? "meshDrive.empty" : "meshDrive.loading")}
          </div>
          <div className="flex gap-2">
            <Button size="sm" onClick={() => setPending({ op: "replace" })}>
              {t("meshDrive.replace")}
            </Button>
            <Button size="sm" variant="ghost" onClick={onClose}>
              {t("meshDrive.cancel")}
            </Button>
          </div>
        </>
      )}
      {error && (
        <p role="alert">
          {error}
          <Button onClick={() => retry((n) => n + 1)}>
            {t("common.retry")}
          </Button>
        </p>
      )}
    </section>
  );
}
