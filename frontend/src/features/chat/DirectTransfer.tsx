import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { ArrowDownLeft, ArrowUpRight, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import {
  useDirectDevices,
  directDevices,
  directFileCommand,
} from "./useDirectDevices";
import { humanSize } from "@/lib/format";

interface Transfer {
  id: string;
  device: string;
  account: string;
  peer: string;
  name: string;
  incoming: boolean;
  size: number;
  done: number;
  protection: "encrypted" | "plaintext";
  checksum: boolean;
  phase:
    | "offer"
    | "offline"
    | "connecting"
    | "waiting"
    | "transferring"
    | "declined"
    | "cancelled"
    | "sent"
    | "saved"
    | "failed";
}
export function DirectSend({
  owner,
  account,
  name,
  close,
}: {
  owner: string;
  account: string;
  name: string;
  close: () => void;
}) {
  const { t } = useTranslation();
  const { devices, refresh } = useDirectDevices(owner, account);
  const [chosen, select] = useState<string>();
  const device = chosen ?? (devices?.length === 1 ? devices[0].id : "");
  const unavailable =
    !!devices &&
    (!devices.length || (!!chosen && !devices.some((d) => d.id === chosen)));
  const [encrypted, encrypt] = useState(true);
  const [checksum, verify] = useState(false);
  const [error, fail] = useState(false);
  const [busy, working] = useState(false);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  async function currentDevice() {
    const rows = await directDevices(owner, account);
    if (!mounted.current) return false;
    if (rows.some((row) => row.id === device)) return true;
    select(device);
    refresh();
    fail(true);
    return false;
  }
  async function choose() {
    working(true);
    fail(false);
    try {
      select(device);
      if (!(await currentDevice())) return;
      const path = await open({ multiple: false, directory: false });
      if (!mounted.current || typeof path !== "string") return;
      if (!(await currentDevice())) return;
      await directFileCommand(owner, {
        kind: "send",
        account,
        device,
        path,
        protection: encrypted ? "encrypted" : "plaintext",
        checksum,
      });
      if (mounted.current) close();
    } catch {
      if (mounted.current) {
        fail(true);
        refresh();
      }
    } finally {
      if (mounted.current) working(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(v) => {
        if (!v) close();
      }}
    >
      <DialogContent className="max-w-md">
        <DialogHeader>
          <DialogTitle>
            {t("direct.title")} · {name}
          </DialogTitle>
          <DialogDescription>{t("direct.hint")}</DialogDescription>
        </DialogHeader>
        {!devices ? (
          <p>{t("common.loading")}</p>
        ) : unavailable ? (
          <div className="space-y-3">
            <p role="alert" className="text-sm">
              {t("direct.offline")}
            </p>
            <Button
              variant="outline"
              onClick={() => {
                select(undefined);
                fail(false);
                refresh();
              }}
            >
              {t("common.retry")}
            </Button>
          </div>
        ) : (
          <>
            <fieldset disabled={busy}>
              <legend className="mb-1 text-sm font-medium">
                {t("direct.device")}
              </legend>
              {devices.map((d) => (
                <label
                  key={d.id}
                  className="flex cursor-pointer items-center gap-3 rounded-md py-2 text-sm hover:bg-accent/50"
                >
                  <input
                    type="radio"
                    className="accent-signal"
                    name="direct-device"
                    checked={device === d.id}
                    onChange={() => select(d.id)}
                  />
                  <span className="min-w-0 truncate">
                    <bdi>{d.name}</bdi> ·{" "}
                    <span className="font-mono text-xs text-muted-foreground">
                      {d.id.slice(0, 10)}
                    </span>
                  </span>
                </label>
              ))}
            </fieldset>
            <label className="flex cursor-pointer items-center gap-3 text-sm">
              <input
                type="checkbox"
                className="accent-signal"
                disabled={busy}
                checked={encrypted}
                onChange={(e) => encrypt(e.currentTarget.checked)}
              />
              {t("files.encryptedMode")}
            </label>
            {!encrypted && (
              <p role="alert" className="text-xs text-destructive">
                {t("direct.plainWarning")}
              </p>
            )}
            <label className="flex cursor-pointer items-center gap-3 text-sm">
              <input
                type="checkbox"
                disabled={busy}
                className="accent-signal"
                checked={checksum}
                onChange={(e) => verify(e.currentTarget.checked)}
              />
              {t("direct.check")}
            </label>
            {!encrypted && !checksum && (
              <p className="text-xs text-muted-foreground">
                {t("direct.unchecked")}
              </p>
            )}
            {error && (
              <p role="alert" className="text-sm text-destructive">
                {t("direct.failed")}
              </p>
            )}
            <Button disabled={!device || busy} onClick={() => void choose()}>
              {t("direct.pick")}
            </Button>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}

// Events invalidate an owner-scoped snapshot. Coalesce progress while a read
// is outstanding and ignore stale responses after a session change.
export function DirectTransfers({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const [rows, setRows] = useState<Transfer[]>([]);
  const [busy, setBusy] = useState("");
  const [error, fail] = useState("");
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    let active = true,
      reading = false,
      dirty = false;
    async function refresh() {
      if (!active) return;
      dirty = true;
      if (reading) return;
      reading = true;
      try {
        while (active && dirty) {
          dirty = false;
          const next = await directFileCommand<Transfer[]>(owner, {
            kind: "list",
          });
          if (active) setRows(Array.isArray(next) ? next : []);
        }
      } catch {
        if (active) setRows([]);
      } finally {
        reading = false;
      }
    }
    const subscription = Promise.resolve().then(() =>
      listen("direct-file-changed", () => void refresh()),
    );
    void subscription.then(refresh).catch(() => {});
    return () => {
      active = false;
      mounted.current = false;
      void subscription.then((stop) => stop?.()).catch(() => {});
    };
  }, [owner]);
  async function act(row: Transfer, action: "save" | "decline" | "cancel") {
    setBusy(row.id);
    fail("");
    try {
      if (action === "cancel") {
        await directFileCommand(owner, { kind: "cancel", id: row.id });
        return;
      }
      const path =
        action === "save" ? await save({ defaultPath: row.name }) : null;
      if (!mounted.current || (action === "save" && !path)) return;
      await directFileCommand(owner, { kind: "answer", id: row.id, path });
    } catch {
      if (mounted.current) fail(row.id);
    } finally {
      if (mounted.current) setBusy("");
    }
  }
  if (!rows.length) return null;
  return (
    <aside
      className="absolute bottom-4 right-4 z-40 max-h-[60%] w-80 max-w-[90%] space-y-2 overflow-y-auto rounded-xl border bg-popover p-3 shadow-elevation"
      aria-label={t("direct.title")}
    >
      {[...rows].reverse().map((row) => {
        const Direction = row.incoming ? ArrowDownLeft : ArrowUpRight;
        const active = ["connecting", "waiting", "transferring"].includes(
          row.phase,
        );
        return (
          <section
            key={row.id}
            className="space-y-1 border-b pb-2 text-sm last:border-0 last:pb-0"
          >
            <div className="flex items-center gap-2">
              <Direction className="size-4 shrink-0 text-signal" />
              <bdi
                className="min-w-0 flex-1 truncate font-medium"
                title={row.name}
              >
                {row.name}
              </bdi>
              <span className="text-xs tabular-nums">
                {humanSize(row.size)}
              </span>
              {row.phase !== "offer" && (
                <Button
                  size="icon"
                  variant="ghost"
                  className="size-6"
                  disabled={!!busy}
                  title={t(active ? "common.cancel" : "common.dismiss")}
                  aria-label={t(active ? "common.cancel" : "common.dismiss")}
                  onClick={() => void act(row, "cancel")}
                >
                  <X />
                </Button>
              )}
            </div>
            <p
              className="truncate text-xs text-muted-foreground"
              title={row.account}
            >
              <bdi>{row.peer}</bdi> · {row.device.slice(0, 10)}
            </p>
            <p className="text-xs">
              {t(
                row.protection === "encrypted"
                  ? "files.encryptedMode"
                  : "files.plaintextMode",
              )}{" "}
              · {row.checksum ? "SHA-256" : t("direct.noHash")}
            </p>
            <p className="text-xs" role="status">
              {error === row.id
                ? t("direct.failed")
                : row.phase === "offer" && row.protection === "encrypted"
                  ? t("direct.encryptedOffer")
                  : t(`direct.${row.phase}`)}
            </p>
            {row.phase === "transferring" && (
              <div className="flex items-center gap-2 text-xs">
                <progress
                  className="h-1.5 flex-1 accent-signal"
                  max={row.size || 1}
                  value={row.done}
                />
                {Math.floor((100 * row.done) / (row.size || 1))}%
              </div>
            )}
            {row.phase === "offer" && (
              <div className="flex gap-2 pt-1">
                <Button
                  size="sm"
                  disabled={!!busy}
                  onClick={() => void act(row, "save")}
                >
                  {t("files.saveAs")}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!!busy}
                  onClick={() => void act(row, "decline")}
                >
                  {t("files.decline")}
                </Button>
              </div>
            )}
          </section>
        );
      })}
    </aside>
  );
}
