import { RemoteViewStage } from "@/features/chat/FeatureStage";
import { useLayoutEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { chat } from "@/lib/api/chat";
import {
  supportsLinkedInputHost,
  lacksSystemWindowPicker,
} from "@/lib/platform";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import {
  pausePreparedInput,
  prepareView,
  revokePreparedView,
  usePreparedView,
} from "@/store/preparedView";
import { SELECT_CLASS } from "./primitives";

function AccessStatus() {
  const { t } = useTranslation();
  const status = usePreparedView((s) => s.status);
  if (!status) return null;
  const permission = t(
    status.control ? "linkedView.readyControl" : "linkedView.ready",
  );
  const activity = status.activeInput
    ? t("linkedView.controlActive")
    : status.phase === "sharing"
      ? t("linkedView.sharing")
      : status.phase === "connecting"
        ? t("call.connecting")
        : undefined;
  return (
    <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
      <div role="status" className="min-w-0 flex-1 basis-52 text-sm">
        <div className="flex flex-wrap items-baseline gap-x-2">
          {status.peerName && (
            <bdi className="truncate font-medium" title={status.peerName}>
              {status.peerName}
            </bdi>
          )}
          <bdi className="truncate font-mono text-xs" title={status.peer}>
            {status.peer}
          </bdi>
        </div>
        {activity && <strong className="mr-2">{activity}</strong>}
        {status.phase === "choosing" ? (
          <span>{t("linkedView.choose")}</span>
        ) : (
          <span>
            {permission} {new Date(status.until).toLocaleTimeString()}
          </span>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {status.control && status.phase !== "choosing" && (
          <Button size="sm" variant="outline" onClick={pausePreparedInput}>
            {t("linkedView.pauseInput")}
          </Button>
        )}
        {status.disconnect && (
          <Button size="sm" variant="outline" onClick={status.disconnect}>
            {t("linkedView.disconnect")}
          </Button>
        )}
        <Button size="sm" variant="outline" onClick={revokePreparedView}>
          {t("linkedView.revoke")}
        </Button>
      </div>
    </div>
  );
}

export function PreparedViewBanner({ owner }: { owner: string }) {
  const enabled = useSettings((s) => s.owner === owner && s.callsEnabled);
  const active = usePreparedView((s) => s.status !== null);
  useLayoutEffect(() => {
    if (!enabled) revokePreparedView();
    window.addEventListener("pagehide", revokePreparedView);
    return () => {
      window.removeEventListener("pagehide", revokePreparedView);
      revokePreparedView();
    };
  }, [owner, enabled]);
  if (!active) return null;
  return (
    <div className="shrink-0 border-b bg-accent px-4 py-2">
      <RemoteViewStage />
      <AccessStatus />
    </div>
  );
}

export function PreparedViewSettings({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const enabled = useSettings((s) => s.owner === owner && s.callsEnabled);
  const account = useChat((s) => s.myAccountId);
  const self = useChat((s) => s.myId);
  const ready = useChat((s) => s.ready);
  const active = usePreparedView((s) => s.status !== null);
  const [devices, setDevices] = useState<Record<string, string> | null>(null);
  const [peer, setPeer] = useState("");
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState(false);
  if (!enabled || !account || !self || !ready) return null;
  const load = async () => {
    setBusy(true);
    setFailed(false);
    try {
      const [rows, names] = await Promise.all([
        chat.getDeviceSyncStatus(owner),
        chat.getDeviceHostnames(owner, account),
      ]);
      setDevices(
        Object.fromEntries(
          rows
            .filter((d) => d.device_id !== self)
            .map((d) => [
              d.device_id,
              names[d.device_id] || t("personal.linkedDevice"),
            ]),
        ),
      );
    } catch {
      setFailed(true);
    } finally {
      setBusy(false);
    }
  };
  return (
    <section className="space-y-2 border-t py-3 text-sm">
      <h3
        id="setting-remote-view"
        tabIndex={-1}
        className="flex flex-wrap items-center gap-2 font-medium"
      >
        {t("linkedView.access")} <RemoteViewStage />
      </h3>
      {active ? (
        <AccessStatus />
      ) : lacksSystemWindowPicker() ||
        typeof navigator.mediaDevices?.getDisplayMedia !== "function" ||
        typeof RTCPeerConnection === "undefined" ? (
        <p>{t("linkedView.unsupported")}</p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">
            {t("linkedView.detail")}
          </p>
          {!devices || Object.keys(devices).length === 0 ? (
            <>
              <Button
                size="sm"
                variant="outline"
                disabled={busy}
                onClick={() => void load()}
              >
                {t("personal.devices")}
              </Button>
              {devices && <p>{t("personal.noOtherDevices")}</p>}
            </>
          ) : (
            <>
              <select
                className={SELECT_CLASS + " w-full"}
                value={peer}
                aria-label={t("personal.devices")}
                onChange={(e) => {
                  setPeer(e.target.value);
                  setFailed(false);
                }}
              >
                <option value="">—</option>
                {Object.entries(devices).map(([id, name]) => (
                  <option key={id} value={id}>
                    {name} · {id}
                  </option>
                ))}
              </select>
              {peer && <p className="break-all font-mono text-xs">{peer}</p>}
              <Button
                size="sm"
                disabled={!peer}
                onClick={() => {
                  setFailed(false);
                  void prepareView(owner, peer, false, devices[peer]).then(
                    (ok) => setFailed(!ok),
                  );
                }}
              >
                {t("linkedView.enable")}
              </Button>
            </>
          )}
          {peer && supportsLinkedInputHost() && (
            <>
              <p className="text-xs">{t("linkedView.inputDetail")}</p>
              <Button
                variant="outline"
                size="sm"
                onClick={() => {
                  setFailed(false);
                  void prepareView(owner, peer, true, devices?.[peer]).then(
                    (ok) => setFailed(!ok),
                  );
                }}
              >
                {t("linkedView.prepareInput")}
              </Button>
            </>
          )}
          {failed && <p role="alert">{t("linkedView.prepareFailed")}</p>}
        </>
      )}
    </section>
  );
}
