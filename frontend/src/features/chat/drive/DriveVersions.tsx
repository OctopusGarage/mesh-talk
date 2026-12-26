import { useLayoutEffect, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { readWithDeadline } from "@/lib/readDeadline";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";

interface Props {
  owner: string;
  location?: string;
  entry: { id: string; revision: number; name: string };
  onChange: (outcome: string) => void;
  onRefresh?: () => void;
  onRetiredFailure?: (message: string) => void;
  onClose: () => void;
  working: (busy: boolean) => void;
}
type Version = { id: string; size: number; modified: number; revision: number };
type Operation =
  | { op: "restoreVersion" | "deleteVersion"; old: string; revision: number }
  | { op: "replace" };

export function DriveVersions({
  owner,
  location,
  entry,
  onChange,
  onRefresh,
  onRetiredFailure,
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
  const list = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const restore = useRef<{ action: Operation; scroll: number } | null>(null);
  const exit = useRef<HTMLButtonElement>(null);
  const saving = useRef(false);
  function review(action: Operation) {
    restore.current = {
      action,
      scroll: list.current?.scrollTop ?? 0,
    };
    fail("");
    setPending(action);
  }
  function cancel() {
    if (saving.current) return;
    if (error) {
      setVersions(undefined);
      retry((n) => n + 1);
    }
    fail("");
    setPending(undefined);
  }
  useLayoutEffect(() => {
    if (pending || !restore.current || !list.current) return;
    if (!versions) {
      if (error) exit.current?.focus({ preventScroll: true });
      return;
    }
    const { action, scroll } = restore.current;
    restore.current = null;
    list.current.scrollTop = scroll;
    const target =
      action.op === "replace"
        ? trigger.current
        : Array.from(list.current.querySelectorAll("button")).find(
            (el) =>
              el.dataset.version === action.old &&
              el.dataset.operation === action.op,
          );
    (target ?? exit.current)?.focus({ preventScroll: true });
  }, [pending, versions, error]);
  useEffect(() => {
    let active = true;
    setPending(undefined);
    setVersions(undefined);
    fail("");
    readWithDeadline(() =>
      invoke<{ entries: Version[] }>("owner_drive", {
        owner,
        action: { op: "versions", id, revision },
      }),
    )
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
    if (saving.current) return;
    saving.current = true;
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
      onChange(
        [
          t("common.done"),
          t("meshDrive." + action.op),
          [location, entry.name].filter(Boolean).join(" / "),
          "#" + id.slice(-8),
          ...("old" in action ? ["#" + action.revision] : []),
        ].join(" · "),
      );
    } catch (e) {
      if (started === visit.current) fail(errorMessage(e));
      else
        onRetiredFailure?.(
          [entry.name, t("meshDrive." + action.op), errorMessage(e)].join(
            " · ",
          ),
        );
    } finally {
      saving.current = false;
      working(false);
    }
  }
  return (
    <section
      data-drive-versions=""
      className="grid gap-2 text-sm"
      onKeyDown={(e) => {
        if (
          e.key === "Escape" &&
          !e.nativeEvent.isComposing &&
          e.nativeEvent.keyCode !== 229
        ) {
          e.preventDefault();
          e.stopPropagation();
          if (pending) cancel();
          else onClose();
        }
      }}
    >
      <strong className="break-all">
        {location} / {entry.name} · #{id.slice(-8)} · {t("meshDrive.versions")}
      </strong>
      {pending ? (
        <div className="grid gap-2">
          <p>
            {pending.op === "deleteVersion"
              ? t("meshDrive.deleteHistoryWarning", {
                  revision: pending.revision,
                })
              : t("meshDrive.versionWarning")}{" "}
            {pending.op === "restoreVersion" && " · #" + pending.revision}
          </p>
          <div className="flex flex-wrap gap-2">
            <Button
              size="sm"
              variant={
                pending.op === "deleteVersion" ? "destructive" : "default"
              }
              disabled={!!error}
              onClick={() => void execute(pending)}
            >
              {t("meshDrive." + pending.op)}
            </Button>
            <Button size="sm" variant="ghost" autoFocus onClick={cancel}>
              {t("meshDrive.cancel")}
            </Button>
          </div>
        </div>
      ) : (
        <>
          <div ref={list} className="max-h-36 overflow-auto">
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
                    aria-label={t("meshDrive." + op) + " #" + old.revision}
                    data-version={old.id}
                    data-operation={op}
                    onClick={() =>
                      review({ op, old: old.id, revision: old.revision })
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
          <div className="flex flex-wrap gap-2">
            <Button
              disabled={!versions}
              ref={trigger}
              size="sm"
              onClick={() => review({ op: "replace" })}
            >
              {t("meshDrive.replace")}
            </Button>
            <Button
              autoFocus
              ref={exit}
              size="sm"
              variant="ghost"
              onClick={onClose}
            >
              {t("meshDrive.cancel")}
            </Button>
          </div>
        </>
      )}
      {error && (
        <p role="alert">
          {error}
          {pending && onRefresh && (
            <Button
              onClick={() => {
                cancel();
                onRefresh();
              }}
            >
              {t("nearby.refresh")}
            </Button>
          )}
          {!pending && (
            <Button onClick={() => retry((n) => n + 1)}>
              {t("common.retry")}
            </Button>
          )}
        </p>
      )}
    </section>
  );
}
