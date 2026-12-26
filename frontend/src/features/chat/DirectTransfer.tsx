import { Radio } from "@/components/ui/radio";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useId, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { listen } from "@tauri-apps/api/event";
import { open, save } from "@tauri-apps/plugin-dialog";
import { ArrowDownLeft, ArrowUpRight, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  type useDirectDevices,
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
  bytesPerSecond?: number;
  phase:
    | "offer"
    | "offline"
    | "connecting"
    | "waiting"
    | "transferring"
    | "taken"
    | "declined"
    | "cancelled"
    | "sent"
    | "saved"
    | "failed";
}
export function TransferPresets({
  encrypted,
  change,
  live = false,
  checksum = false,
  disabled = false,
}: {
  encrypted: boolean;
  change: (value: boolean) => void;
  live?: boolean;
  checksum?: boolean;
  disabled?: boolean;
}) {
  const { t } = useTranslation();
  const group = useId();
  return (
    <fieldset disabled={disabled} className="min-w-0">
      <legend className="text-xs font-medium text-muted-foreground">
        {t("direct.encryption")}
      </legend>
      <div className="grid grid-cols-2 gap-1">
        {[true, false].map((secure) => (
          <label
            key={String(secure)}
            title={
              !secure && !live ? t("composer.plainSpeedDetail") : undefined
            }
            className="flex cursor-pointer items-center gap-2 rounded-md py-2 text-[13px] font-medium hover:bg-accent/50"
          >
            <Radio
              name={group}
              checked={secure === encrypted}
              onChange={() => change(secure)}
              data-testid={
                secure ? "composer-mode-encrypted" : "composer-mode-plain"
              }
              className="size-3.5 shrink-0 accent-signal focus-visible:outline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring"
            />
            <span className="min-w-0 [overflow-wrap:anywhere]">
              {t(secure ? "direct.encryptedShort" : "direct.plainShort")}
            </span>
          </label>
        ))}
      </div>
      {live && !encrypted && (
        <p
          role="alert"
          className="pb-2 text-xs text-amber-800 dark:text-amber-300"
        >
          {t("direct.plainWarning")} {!checksum && t("direct.unchecked")}
        </p>
      )}
    </fieldset>
  );
}
export function DirectSend({
  owner,
  account,
  name,
  routes,
  close,
}: {
  owner: string;
  account: string;
  name: string;
  routes: ReturnType<typeof useDirectDevices>;
  close: () => void;
}) {
  const { t } = useTranslation();
  const { displayDevices: devices, refresh } = routes;
  const checking = !routes.devices;
  const [labels, setLabels] = useState<Record<string, string>>({});
  useEffect(() => {
    if (!devices || devices.length < 2) return;
    let active = true;
    for (const d of devices.slice(0, 8)) {
      void directFileCommand<string>(owner, {
        kind: "label",
        account,
        device: d.id,
      })
        .then((label) => {
          if (active && typeof label === "string")
            setLabels((prev) => ({ ...prev, [d.id]: label }));
        })
        .catch(() => {});
    }
    return () => {
      active = false;
    };
  }, [devices, owner, account]);
  const [device, select] = useState(
    devices?.length === 1 ? devices[0].id : "*",
  );
  const unavailable =
    !!devices &&
    (!devices.length ||
      (device !== "*" && !devices.some((d) => d.id === device)));
  const retryButton = useRef<HTMLButtonElement>(null);
  const hadSelection = useRef(false);
  useEffect(() => {
    if (
      unavailable &&
      hadSelection.current &&
      !checking &&
      document.activeElement === document.body
    )
      retryButton.current?.focus();
    if (!checking) hadSelection.current = !!devices?.length && !unavailable;
  }, [devices, checking, unavailable]);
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
    if (
      device === "*"
        ? rows.length > 0 && rows.length <= 8
        : rows.some((row) => row.id === device)
    )
      return true;
    refresh();
    fail(true);
    return false;
  }
  async function choose() {
    working(true);
    fail(false);
    try {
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
  const deviceSelector =
    devices?.length && (devices.length > 1 || device === "*" || unavailable) ? (
      <label className="block text-xs text-muted-foreground">
        {t("direct.device")}
        <AppSelect
          className="mt-1 w-full rounded-md border bg-popover p-2 text-sm text-foreground"
          value={unavailable ? "" : device}
          disabled={busy || checking}
          onChange={(e) => {
            fail(false);
            select(e.currentTarget.value);
          }}
        >
          {unavailable && (
            <option disabled value="">
              {t("direct.chooseDevice")}
            </option>
          )}
          <option value="*" disabled={devices.length > 8}>
            {t("direct.auto")}
          </option>
          {devices.map((d) => (
            <option key={d.id} value={d.id} title={d.id}>
              {labels[d.id] ?? d.name}
              {devices.some(
                (other) =>
                  other.id !== d.id &&
                  (labels[other.id] ?? other.name) === (labels[d.id] ?? d.name),
              )
                ? " · " + d.id.slice(-8)
                : ""}
            </option>
          ))}
        </AppSelect>
        {devices.length > 8 && device === "*" && (
          <span role="status">{t("direct.chooseDevice")}</span>
        )}
      </label>
    ) : null;
  return (
    <div className="space-y-3 px-3 py-2" aria-label={name} role="group">
      {!devices ? (
        <p>{t("common.loading")}</p>
      ) : unavailable ? (
        <div className="space-y-3">
          <p role="alert" className="text-sm">
            {t("direct.offline")}
          </p>
          <Button
            ref={retryButton}
            variant="outline"
            disabled={checking}
            onClick={() => {
              fail(false);
              refresh();
            }}
          >
            {t("common.retry")}
          </Button>
          {deviceSelector}
        </div>
      ) : (
        <>
          <TransferPresets
            encrypted={encrypted}
            change={encrypt}
            live
            checksum={checksum}
            disabled={busy}
          />
          {deviceSelector}
          <details className="text-xs text-muted-foreground">
            <DisclosureSummary className="cursor-pointer">
              {t("direct.advanced")}
              {checksum ? " · SHA-256" : ""}
            </DisclosureSummary>
            <label className="mt-2 flex cursor-pointer items-start gap-2">
              <input
                type="checkbox"
                className="mt-0.5 accent-signal"
                disabled={busy}
                checked={checksum}
                onChange={(e) => verify(e.currentTarget.checked)}
              />
              <span>
                {t("direct.wholeFile")}
                <span className="mt-1 block">
                  {t("direct.verifyHint")} · SHA-256
                </span>
              </span>
            </label>
          </details>
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {t("direct.failed")}
            </p>
          )}
          <Button
            className="w-full"
            data-testid="direct-pick"
            disabled={
              checking || (device === "*" && devices.length > 8) || busy
            }
            onClick={() => void choose()}
          >
            {t("direct.pick")}
          </Button>
        </>
      )}
    </div>
  );
}

// Events invalidate an owner-scoped snapshot. Coalesce progress while a read
// is outstanding and ignore stale responses after a session change.
export function DirectTransfers({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const [rows, setRows] = useState<Transfer[]>([]);
  const [unavailable, setUnavailable] = useState(false);
  const [attempt, retry] = useState(0);
  const [busy, setBusy] = useState("");
  const [error, fail] = useState<Pick<Transfer, "id" | "phase">>();
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    let active = true,
      reading = false,
      dirty = false;
    // Use only progress events. Keep one baseline per active transfer and
    // discard it with the session or the terminal snapshot.
    const samples = new Map<
      string,
      { at: number; done: number; rate?: number }
    >();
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
          if (!active) return;
          setUnavailable(false);
          const rows = Array.isArray(next) ? next : [];
          fail((previous) =>
            previous &&
            rows.some(
              (row) => row.id === previous.id && row.phase === previous.phase,
            )
              ? previous
              : undefined,
          );
          const now = performance.now();
          for (const id of samples.keys()) {
            if (!rows.some((r) => r.id === id && r.phase === "transferring"))
              samples.delete(id);
          }
          setRows(
            rows.map((row) => {
              if (row.phase !== "transferring" || row.done >= row.size)
                return row;
              let sample = samples.get(row.id);
              if (!sample || row.done < sample.done)
                sample = { done: row.done, at: now };
              else if (now - sample.at >= 800)
                sample = {
                  done: row.done,
                  at: now,
                  rate: (1000 * (row.done - sample.done)) / (now - sample.at),
                };
              samples.set(row.id, sample);
              return { ...row, bytesPerSecond: sample.rate };
            }),
          );
        }
      } catch {
        if (active) setUnavailable(true);
      } finally {
        reading = false;
      }
    }
    const subscription = Promise.resolve().then(() =>
      listen("direct-file-changed", () => void refresh()),
    );
    void subscription.then(refresh).catch(() => {
      if (active) setUnavailable(true);
    });
    return () => {
      active = false;
      mounted.current = false;
      void subscription.then((stop) => stop?.()).catch(() => {});
    };
  }, [owner, attempt]);
  async function act(row: Transfer, action: "save" | "decline" | "cancel") {
    setBusy(row.id);
    fail(undefined);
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
      if (mounted.current) fail({ id: row.id, phase: row.phase });
    } finally {
      if (mounted.current) setBusy("");
    }
  }
  if (!rows.length && !unavailable) return null;
  return (
    <aside
      className="absolute bottom-4 right-4 z-40 max-h-[60%] w-80 max-w-[90%] space-y-2 overflow-y-auto rounded-xl border bg-popover p-3 shadow-elevation"
      aria-label={t("direct.title")}
    >
      {unavailable && (
        <div role="alert" className="text-sm">
          {t("direct.refreshFailed")}{" "}
          <Button
            size="sm"
            variant="outline"
            onClick={() => retry((n) => n + 1)}
          >
            {t("common.retry")}
          </Button>
        </div>
      )}
      {[...rows].reverse().map((row) => {
        const eta = row.bytesPerSecond
          ? Math.ceil((row.size - row.done) / row.bytesPerSecond)
          : 0;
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
                  disabled={!!busy || unavailable}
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
              <bdi>{row.peer}</bdi> ·{" "}
              {row.device === "*" ? t("direct.auto") : row.device.slice(0, 10)}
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
              <span className="sr-only">{row.name} </span>
              {row.phase === "offer" && row.protection === "encrypted"
                ? t("direct.encryptedOffer")
                : t(`direct.${row.phase}`)}
            </p>
            {error?.id === row.id && error.phase === row.phase && (
              <p className="text-xs text-destructive" role="alert">
                {t("direct.actionFailed")}
              </p>
            )}
            {row.phase === "transferring" && (
              <div className="flex items-center gap-2 text-xs">
                <progress
                  aria-label={row.name}
                  className="h-1.5 flex-1 accent-signal"
                  max={row.size || 1}
                  value={row.done}
                />
                {Math.floor((100 * row.done) / (row.size || 1))}%
              </div>
            )}
            {row.phase === "transferring" && (
              <div className="flex flex-wrap justify-between gap-1 text-xs tabular-nums text-muted-foreground">
                <span>
                  {humanSize(row.done)} / {humanSize(row.size)}
                </span>
                {row.bytesPerSecond && eta > 0 ? (
                  <span>
                    {t("diagnostics.resources.perSecond", {
                      size: humanSize(row.bytesPerSecond),
                    })}{" "}
                    ·{" "}
                    {eta < 60
                      ? t("transfer.remainingSeconds", { seconds: eta })
                      : t("transfer.remainingMinutes", {
                          minutes: Math.ceil(eta / 60),
                        })}
                  </span>
                ) : null}
              </div>
            )}
            {row.phase === "offer" && (
              <div className="flex gap-2 pt-1">
                <Button
                  size="sm"
                  disabled={!!busy || unavailable}
                  onClick={() => void act(row, "save")}
                >
                  {t("files.saveAs")}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  disabled={!!busy || unavailable}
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
