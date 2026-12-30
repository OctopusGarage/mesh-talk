import { useCallback, useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { AppSelect } from "@/components/ui/app-select";
import { Button } from "@/components/ui/button";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { chat, type TailscaleAction, type TailscaleView } from "@/lib/api/chat";
import { SELECT_CLASS } from "./primitives";

export function TailscaleSettings({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <details
      className="min-w-0"
      onToggle={(event) => setOpen(event.currentTarget.open)}
    >
      <DisclosureSummary
        id="setting-embedded-tailscale"
        className="cursor-pointer py-2 text-[15px] font-semibold"
      >
        {t("settings.embeddedTailscale.title")}
      </DisclosureSummary>
      {open && <Panel key={owner} owner={owner} />}
    </details>
  );
}

const label = (name: string | undefined, id: string) =>
  name ? `${name} · ${id.slice(0, 10)}` : id;

function Panel({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const text = (key: string) => t("settings.embeddedTailscale." + key);
  const [view, setView] = useState<TailscaleView>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  const [confirm, setConfirm] = useState(false);
  const [peer, setPeer] = useState("");
  const [device, setDevice] = useState("");
  const request = useRef<symbol | null>(null);
  const run = useCallback(
    async (action: TailscaleAction) => {
      if (request.current) return;
      const current = Symbol();
      request.current = current;
      setBusy(true);
      setError(false);
      try {
        const next = await chat.embeddedTailscale(owner, action);
        if (current !== request.current) return;
        setView(next);
        setDevice("");
        setPeer("");
        if (action.kind !== "status") {
          setConfirm(false);
        }
      } catch {
        if (current === request.current) setError(true);
      } finally {
        if (current === request.current) {
          request.current = null;
          setBusy(false);
        }
      }
    },
    [owner],
  );

  useEffect(() => {
    void run({ kind: "status" });
    return () => {
      request.current = null;
    };
  }, [run]);

  const running = view?.state === "Running";
  const waiting = view?.enabled && !running && view.state !== "Error";
  useEffect(() => {
    if (!waiting) return;
    const refresh = () => {
      void run({ kind: "status" });
    };
    window.addEventListener("focus", refresh);
    const timers = [1500, 5000, 12000, 30000].map((delay) =>
      window.setTimeout(refresh, delay),
    );
    return () => {
      window.removeEventListener("focus", refresh);
      timers.forEach((timer) => window.clearTimeout(timer));
    };
  }, [waiting, run]);

  const peers = view?.network?.peers ?? [];
  const available = peers.filter(
    (p) => !view?.bindings.some((b) => b.peer === p.id),
  );
  const contacts =
    view?.contacts.filter(
      (c) => !view.bindings.some((b) => b.device === c.device),
    ) ?? [];
  const selected = contacts.find((c) => c.device === device);
  const chosen = available.find((p) => p.id === peer);
  const status = view?.state ?? "";
  const reconnect = view?.enrolled && (!view.enabled || status === "Error");
  const statusKey = [
    "NeedsLogin",
    "NeedsMachineAuth",
    "Running",
    "Stopped",
    "Unavailable",
    "Error",
  ].includes(status)
    ? status
    : "Starting";
  if (status === "Unavailable")
    return (
      <p className="text-sm text-muted-foreground">{text("Unavailable")}</p>
    );
  return (
    <div className="space-y-3 py-2 text-sm" aria-busy={busy}>
      <p className="text-muted-foreground">{text("intro")}</p>
      <div className="flex flex-wrap items-center gap-2">
        {view && (
          <span
            role="status"
            className="inline-flex items-center gap-2 font-medium"
          >
            <span
              className={`size-2 rounded-full ${running ? "bg-emerald-500" : "bg-muted-foreground"}`}
            />
            {text(statusKey)}
          </span>
        )}
        {view && !running && status !== "NeedsMachineAuth" && (
          <Button
            type="button"
            size="sm"
            disabled={busy}
            onClick={() =>
              void run({
                kind: reconnect ? "connect" : "login",
              })
            }
          >
            {text(reconnect ? "connect" : "login")}
          </Button>
        )}
        <Button
          type="button"
          size="sm"
          variant="outline"
          disabled={busy}
          onClick={() => void run({ kind: "status" })}
        >
          {text("refresh")}
        </Button>
        {view?.enabled && (
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => void run({ kind: "disconnect" })}
          >
            {text("disconnect")}
          </Button>
        )}
        {view?.enrolled && !confirm && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={busy}
            onClick={() => setConfirm(true)}
          >
            {text("logout")}
          </Button>
        )}
      </div>
      {error && (
        <p role="alert" className="text-destructive">
          {text("Error")}
        </p>
      )}
      {confirm && (
        <div className="flex flex-wrap items-center gap-2 rounded-md border p-3">
          <p className="basis-full">{text("confirm")}</p>
          <Button
            type="button"
            size="sm"
            variant="outline"
            disabled={busy}
            onClick={() => setConfirm(false)}
          >
            {t("common.cancel")}
          </Button>
          <Button
            type="button"
            size="sm"
            variant="destructive"
            disabled={busy}
            onClick={() => void run({ kind: "logout" })}
          >
            {text("logout")}
          </Button>
        </div>
      )}
      {running && view?.account && (
        <p className="break-all font-medium">
          <bdi>{view.account}</bdi>
        </p>
      )}
      {running && view?.network && (
        <p className="break-all font-mono text-xs">
          {label(view.network.name, view.network.id)} ·{" "}
          {view.network.ips.join(" · ")}
        </p>
      )}
      {view?.mismatch && <p role="alert">{text("mismatch")}</p>}
      {view?.network?.truncated && <p>{text("truncated")}</p>}
      {view?.bindings.map((b) => (
        <div
          key={b.peer}
          className="flex flex-wrap items-center gap-2 border-t pt-2"
        >
          <div className="min-w-0 flex-1 break-all">
            {label(peers.find((p) => p.id === b.peer)?.name, b.peer)} ↔{" "}
            {label(
              view.contacts.find((c) => c.device === b.device)?.name,
              b.device,
            )}
            <p className="text-xs text-muted-foreground">
              {text(b.active ? "active" : "inactive")}
            </p>
            {running &&
              !view.mismatch &&
              b.active &&
              b.path &&
              !busy &&
              !error && (
                <p role="status" className="text-xs break-normal">
                  {text("probeResult")} · {text("path." + b.path.kind)}
                  {b.path.latency_ms != null && ` · ${b.path.latency_ms} ms`}
                  {b.path.retried && ` · ${text("probeRetried")}`}
                </p>
              )}
          </div>
          {running && !view.mismatch && b.active && (
            <Button
              type="button"
              size="sm"
              disabled={busy}
              variant="outline"
              onClick={() =>
                void run({
                  kind: "probe",
                  scope: view.scope,
                  peer: b.peer,
                  device: b.device,
                })
              }
            >
              {text("probe")}
            </Button>
          )}
          <Button
            type="button"
            size="sm"
            disabled={busy}
            variant="outline"
            onClick={() => void run({ kind: "unbind", peer: b.peer })}
          >
            {text("unbind")}
          </Button>
        </div>
      ))}
      {running && view && !view.mismatch && (
        <>
          <p className="text-muted-foreground">{text("pair")}</p>
          <div className="flex flex-wrap items-end gap-2">
            <AppSelect
              className={`${SELECT_CLASS} flex-1 basis-44`}
              aria-label={text("peer")}
              disabled={busy || !available.length}
              value={chosen?.id ?? ""}
              onChange={(e) => setPeer(e.target.value)}
            >
              <option value="">{text("peer")}</option>
              {available.map((p) => (
                <option key={p.id} value={p.id}>
                  {label(p.name, p.id)} ·{" "}
                  {t(p.online ? "presence.online" : "presence.offline")}
                </option>
              ))}
            </AppSelect>
            <AppSelect
              className={`${SELECT_CLASS} flex-1 basis-44`}
              aria-label={text("device")}
              disabled={busy || !contacts.length}
              value={selected?.device ?? ""}
              onChange={(e) => setDevice(e.target.value)}
            >
              <option value="">{text("device")}</option>
              {contacts.map((c) => (
                <option key={c.device} value={c.device}>
                  {label(c.name, c.device)}
                </option>
              ))}
            </AppSelect>
            <Button
              type="button"
              size="sm"
              disabled={busy || !selected || !chosen}
              onClick={() =>
                selected &&
                chosen &&
                void run({
                  kind: "bind",
                  peer,
                  device,
                  scope: view.scope,
                  fingerprint: selected.fingerprint,
                })
              }
            >
              {text("bind")}
            </Button>
          </div>
        </>
      )}
    </div>
  );
}
