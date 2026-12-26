import { useRef, useEffect, useState, useCallback } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  messageFavorites,
  type FavoriteStorage,
} from "@/lib/api/messageFavorites";
import { recovery } from "@/lib/api/recovery";
import {
  captureRuntimeOwner,
  currentRuntimeAccountId,
} from "@/store/ownership";
import { humanSize } from "@/lib/format";
import { errorMessage } from "@/lib/error";
import { readWithDeadline } from "@/lib/readDeadline";
import { RECOVERY_REFRESH_MS } from "@/lib/recoveryRefresh";
import {
  notifySyncInvalidation,
  isDocumentInvalidation,
  subscribeSyncInvalidation,
} from "@/lib/syncInvalidation";
import { useSerialPoll } from "../useSerialPoll";
import { useFavoriteClock } from "./useFavoriteClock";

const MiB = 1024 ** 2;
const PAGE = 20;

export function FavoriteStoragePanel({
  onBack,
  initialDraft,
  remember,
}: {
  initialDraft?: string;
  remember?: (value: string | undefined) => void;
  onBack: (name?: string) => void;
}) {
  const { t } = useTranslation();
  const lease = useRef(captureRuntimeOwner()).current;
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const [storage, setStorage] = useState<FavoriteStorage>();
  const [covered, setCovered] = useState(new Set<string>());
  const [offset, setOffset] = useState(0);
  const pageWake = useRef<(() => void) | null>(null);
  const subscribe = useCallback(
    async (wake: () => void) => {
      pageWake.current = wake;
      return subscribeSyncInvalidation((change) => {
        if (
          change.owner === lease.owner &&
          (change.kind === "files" || isDocumentInvalidation(change))
        )
          wake();
      });
    },
    [lease],
  );
  const [draft, updateDraft] = useState(initialDraft);
  function setDraft(value?: string) {
    updateDraft(value);
    remember?.(value);
  }
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const current = () => active.current && lease.current();
  useSerialPoll(
    lease.current(),
    RECOVERY_REFRESH_MS,
    async () => {
      if (!current()) return;
      const storage = await messageFavorites.storage(lease.owner!, offset);
      if (!current()) return;
      return {
        ...storage,
        files: [...storage.files].sort((a, b) => b.size - a.size),
      };
    },
    (result) => {
      if (current() && result) {
        setStorage(result);
        setError(null);
      }
    },
    (e) => {
      if (current()) {
        setStorage(undefined);
        setCovered(new Set());
        setError(errorMessage(e));
      }
    },
    subscribe,
  );
  const previousOffset = useRef(offset);
  useEffect(() => {
    if (previousOffset.current !== offset && lease.current()) {
      previousOffset.current = offset;
      pageWake.current?.();
    }
  }, [offset, lease]);
  const now = useFavoriteClock(
    storage?.files.map((file) => file.expires_at_ms) ?? [],
    false,
    lease.current,
  );
  const files =
    storage?.files.filter(
      (file) => file.expires_at_ms == null || file.expires_at_ms > now,
    ) ?? [];
  const page = storage?.offset === offset ? files : [];
  // Read backup evidence for this page only. Missing or stale evidence never
  // counts as a confirmed copy, even when the local file is intact.
  const pageIds = page.map((file) => file.file_conv).join(",");
  useEffect(() => {
    let valid = true;
    setCovered(new Set());
    if (pageIds && lease.current()) {
      void readWithDeadline(() => recovery.status(pageIds.split(","))).then(
        (backup) => {
          if (
            valid &&
            lease.current() &&
            backup &&
            backup.preview.account_id === currentRuntimeAccountId()
          ) {
            setCovered(new Set(backup.covered_favorite_files));
          }
        },
        () => {},
      );
    }
    return () => {
      valid = false;
    };
  }, [lease, pageIds, storage]);

  const refresh = () =>
    notifySyncInvalidation({ owner: lease.owner!, kind: "files" });
  const update = async (move: boolean) => {
    if (busy || !current()) return;
    setBusy(true);
    setActionError(null);
    try {
      if (move) {
        if (!(await messageFavorites.moveStorage(lease.owner!))) return;
      } else {
        if (draft === undefined) return;
        await messageFavorites.setBudget(
          lease.owner!,
          draft === "" ? null : Number(draft) * MiB,
        );
        if (current()) setDraft(undefined);
      }
      if (lease.current()) refresh();
    } catch (e) {
      if (current()) setActionError(errorMessage(e));
    } finally {
      if (current()) setBusy(false);
    }
  };
  const budget =
    draft ??
    (storage?.budget_bytes == null ? "" : String(storage.budget_bytes / MiB));
  return (
    <div className="min-h-0 space-y-3 overflow-y-auto text-sm">
      <Button
        size="sm"
        variant="ghost"
        disabled={busy}
        onClick={() => onBack()}
      >
        {t("common.back")}
      </Button>
      <h3 className="font-semibold">{t("messageFavorites.storage")}</h3>
      {error && (
        <div role="alert">
          {error}{" "}
          <Button size="sm" onClick={refresh}>
            {t("common.retry")}
          </Button>
        </div>
      )}
      {!storage && !error && <p>{t("common.loading")}</p>}
      {storage && (
        <>
          <p>
            {t("messageFavorites.usage", {
              used: humanSize(storage.bytes),
              retained: storage.retained,
              total: storage.total,
            })}
          </p>
          <div className="flex flex-wrap items-center gap-2">
            <span className="min-w-0 flex-1 break-all">{storage.path}</span>
            <Button
              size="sm"
              variant="outline"
              disabled={busy || !storage.online}
              onClick={() => void update(true)}
            >
              {t("messageFavorites.move")}
            </Button>
          </div>
          {!storage.online ? (
            <p role="alert">{t("messageFavorites.offline")}</p>
          ) : (
            storage.available_bytes != null && (
              <p
                className={
                  storage.available_bytes < 1024 * MiB ? "text-destructive" : ""
                }
              >
                {storage.available_bytes < 1024 * MiB && (
                  <strong role="alert">
                    {t("messageFavorites.lowDisk")} ·{" "}
                  </strong>
                )}
                {t("messageFavorites.free", {
                  free: humanSize(storage.available_bytes),
                })}
              </p>
            )
          )}
          <form
            className="flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              void update(false);
            }}
          >
            <label className="flex-1">
              {t("messageFavorites.budget")}
              <Input
                type="number"
                min={1}
                step={1}
                max={Math.floor(Number.MAX_SAFE_INTEGER / MiB)}
                value={budget}
                disabled={busy}
                onChange={(e) => setDraft(e.target.value)}
              />
            </label>
            <Button type="submit" disabled={busy || draft === undefined}>
              {t("common.save")}
            </Button>
          </form>
          {busy && <p role="status">{t("common.loading")}</p>}
          {actionError && (
            <p role="alert" className="break-words text-destructive">
              {actionError}
            </p>
          )}
          <p className="text-xs text-muted-foreground">
            {t("messageFavorites.attachmentBackupHint")}
          </p>
          <h4 className="font-medium">{t("messageFavorites.largest")}</h4>
          <ul className="divide-y">
            {page.map((file) => (
              <li key={file.file_conv} className="flex items-center gap-2 py-2">
                <div className="min-w-0 flex-1 break-all">
                  <p>
                    {file.name} · {humanSize(file.size)}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {t(
                      file.retained
                        ? "messageFavorites.status.retained"
                        : "messageFavorites.status.card_only",
                    )}{" "}
                    ·{" "}
                    {t(
                      covered.has(file.file_conv)
                        ? "messageFavorites.covered"
                        : "messageFavorites.unconfirmed",
                    )}{" "}
                    ·{" "}
                    {t("messageFavorites.replicas", {
                      count: file.observed_replicas,
                    })}
                  </p>
                </div>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy}
                  onClick={() => onBack(file.name)}
                >
                  {t("messageFavorites.searchByName")}
                </Button>
              </li>
            ))}
          </ul>
          {offset > 0 && (
            <Button variant="ghost" onClick={() => setOffset(offset - PAGE)}>
              {t("nearby.previous")}
            </Button>
          )}
          {offset + PAGE < storage.total && (
            <Button variant="ghost" onClick={() => setOffset(offset + PAGE)}>
              {t("nearby.next")}
            </Button>
          )}
        </>
      )}
    </div>
  );
}
