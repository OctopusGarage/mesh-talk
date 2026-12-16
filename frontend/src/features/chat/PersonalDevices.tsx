import { RemoteViewStage } from "@/features/chat/FeatureStage";
import { LinkedViewDialog } from "./LinkedViewDialog";
import { useSettings } from "@/store/settings";
import { isTauri } from "@tauri-apps/api/core";
import { lacksSystemWindowPicker } from "@/lib/platform";
import { DeviceName } from "./DeviceName";
import { useEffect, useState } from "react";
import { ChevronDown, Monitor } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SafetyNumber } from "@/components/identity";
import type { SafetyNumber as SafetyNumberInfo } from "@/lib/types";
import { Button } from "@/components/ui/button";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import { chat, type DeviceSyncStatus } from "@/lib/api/chat";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { DEVICE_OFFLINE_SECONDS } from "@/lib/contactLastSeen";
import {
  ensureDeviceHistory,
  presenceLabel,
  usePresence,
  usePresenceFor,
} from "@/store/presence";
import { LinkDeviceDialog } from "./LinkDeviceDialog";
import { useSerialPoll } from "./useSerialPoll";
import {
  isDeviceSyncInvalidation,
  isDocumentInvalidation,
} from "@/lib/syncInvalidation";

/** Retire both the disclosure and pending reads when its account/runtime changes. */
export function PersonalDevices() {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const accountId = useChat((s) => s.myAccountId);
  const deviceId = useChat((s) => s.myId);
  const runtime = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  if (!owner || !accountId || !deviceId) return null;
  return (
    <AccountDevices
      key={`${owner}:${generation}:${accountId}:${deviceId}:${runtime}`}
      owner={owner}
      accountId={accountId}
      deviceId={deviceId}
    />
  );
}

function AccountDevices({
  owner,
  accountId,
  deviceId,
}: {
  owner: string;
  accountId: string;
  deviceId: string;
}) {
  const { t } = useTranslation();
  const enabled = useSettings((s) => s.callsEnabled && s.owner === owner);
  const [selection, setSelection] = useState<{
    peer: string;
    host: boolean;
    requestInput?: boolean;
  } | null>(null);
  const peers = useChat((s) => s.peers);
  const presence = usePresenceFor(accountId);
  const history = usePresence((s) => s.deviceHistory);
  const seen =
    history?.owner === owner && history.account === accountId
      ? history.entries
      : undefined;
  const [statuses, setStatuses] = useState<DeviceSyncStatus[] | null>(null);
  const [hostnames, setHostnames] = useState<Record<string, string>>({});
  useSerialPoll(
    true,
    5_000,
    () => chat.getDeviceHostnames(owner, accountId),
    setHostnames,
    () => setHostnames({}),
    "state",
    (change) => change.owner === owner && isDocumentInvalidation(change),
  );
  const [failed, setFailed] = useState(false);
  useSerialPoll(
    true,
    5_000,
    () => chat.getDeviceSyncStatus(owner),
    (next) => {
      ensureDeviceHistory(
        owner,
        accountId,
        next.map((s) => s.device_id).filter((id) => id !== deviceId),
      );
      setStatuses(next);
      setFailed(false);
    },
    () => setFailed(true),
    "state",
    (change) => isDeviceSyncInvalidation(change, owner),
  );
  // Inventory comes from the persistent certified roster, never discovery alone.
  // Sync phase describes replication, not whether a device is currently online.
  const online = new Set(
    presence.devices
      ?.filter((device) => device.evidence.some((e) => e.expires_in_secs > 0))
      .map((device) => device.user_id),
  );
  // Reevaluate on the existing inventory refresh, including after wake.
  const now = Math.floor(Date.now() / 1000);
  const cutoff = now - DEVICE_OFFLINE_SECONDS;
  const linked = (statuses ?? []).filter((s) => s.device_id !== deviceId);
  const siblings = linked
    .filter(
      ({ device_id: id }) =>
        online.has(id) || (seen?.get(id) ?? Infinity) > cutoff,
    )
    .sort(
      (a, b) =>
        Number(online.has(b.device_id)) - Number(online.has(a.device_id)) ||
        a.device_id.localeCompare(b.device_id),
    );
  const onlineCount =
    1 + siblings.filter((s) => online.has(s.device_id)).length;
  const siblingPeer = (id: string) =>
    peers.find(
      (p) => p.user_id === id && p.account_id === accountId && !p.post_office,
    );
  if (selection)
    return (
      <LinkedViewDialog
        {...selection}
        name={hostnames[selection.peer] || siblingPeer(selection.peer)?.name}
        owner={owner}
        allowed={
          enabled &&
          !failed &&
          linked.some((d) => d.device_id === selection.peer)
        }
        dismiss={() => setSelection(null)}
      />
    );
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="shrink-0 gap-1.5 text-xs text-muted-foreground"
          data-testid="personal-devices-trigger"
        >
          <Monitor className="h-3.5 w-3.5" aria-hidden="true" />
          {t("personal.devices")}
          {statuses !== null && !failed && (
            <span className="tabular-nums">
              · {t("personal.onlineCount", { count: onlineCount })}
            </span>
          )}
          <ChevronDown className="h-3 w-3" aria-hidden="true" />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        className="w-80 max-w-[calc(100vw-2rem)] p-3"
        data-testid="personal-devices"
        aria-label={t("personal.devices")}
      >
        <h2 className="font-display text-sm font-semibold">
          {t("personal.devices")}
        </h2>
        <p className="mt-1 text-xs text-muted-foreground">
          {t("personal.devicesDescription")}
        </p>
        {enabled &&
          !failed &&
          siblings.length > 0 &&
          typeof RTCPeerConnection !== "undefined" && (
            <p className="mt-1 text-xs text-muted-foreground">
              {t("linkedView.routeHint")}
            </p>
          )}
        <ul
          className="mt-3 max-h-64 space-y-3 overflow-y-auto"
          aria-label={t("personal.devices")}
        >
          <li data-device-id={deviceId}>
            <div className="break-all text-sm font-medium">
              {hostnames[deviceId]
                ? `${hostnames[deviceId]} · ${t("personal.thisDevice")}`
                : t("personal.thisDevice")}
            </div>
            <div className="select-text break-all font-mono text-xs text-muted-foreground">
              {deviceId}
            </div>
            <DeviceName
              device={deviceId}
              compact
              owner={owner}
              saved={(label) =>
                setHostnames((prev) => ({ ...prev, [deviceId]: label }))
              }
            />
            <OwnSafetyNumber deviceId={deviceId} />
          </li>
          {siblings.map((device) => {
            const peer = siblingPeer(device.device_id);
            const observed = seen?.get(device.device_id);
            // Public presence can expire independently of a retained route.
            // Older hosts omitted route flags, so keep their online gate.
            const canAttempt =
              peer?.directly_reachable === true ||
              peer?.relay_call_available === true ||
              (peer?.directly_reachable === undefined &&
                online.has(device.device_id));
            return (
              <li key={device.device_id} data-device-id={device.device_id}>
                <div className="flex items-start justify-between gap-3 text-sm">
                  <span className="min-w-0 break-all font-medium">
                    {hostnames[device.device_id] ||
                      peer?.name ||
                      t("personal.linkedDevice")}
                  </span>
                  <span className="max-w-[55%] text-right text-xs text-muted-foreground">
                    {presenceLabel(
                      {
                        online: online.has(device.device_id),
                        last_seen_secs: observed
                          ? Math.max(0, now - observed)
                          : null,
                      },
                      t,
                    )}
                  </span>
                </div>
                <div className="select-text break-all font-mono text-xs text-muted-foreground">
                  {device.device_id}
                </div>
                {enabled &&
                  !failed &&
                  canAttempt &&
                  typeof RTCPeerConnection !== "undefined" && (
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <div className="flex w-full items-center gap-2 text-xs">
                        {t("linkedView.access")} <RemoteViewStage />
                      </div>
                      <Button
                        size="sm"
                        variant="outline"
                        onClick={() =>
                          setSelection({ peer: device.device_id, host: false })
                        }
                      >
                        {t("linkedView.view")}
                      </Button>
                      {isTauri() && (
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() =>
                            setSelection({
                              peer: device.device_id,
                              host: false,
                              requestInput: true,
                            })
                          }
                        >
                          {t("linkedView.control")}
                        </Button>
                      )}
                      {!lacksSystemWindowPicker() &&
                        typeof navigator.mediaDevices?.getDisplayMedia ===
                          "function" && (
                          <Button
                            size="sm"
                            variant="outline"
                            onClick={() =>
                              setSelection({
                                peer: device.device_id,
                                host: true,
                              })
                            }
                          >
                            {t("linkedView.host")}
                          </Button>
                        )}
                    </div>
                  )}
              </li>
            );
          })}
        </ul>
        {failed ? (
          <p role="status" className="mt-3 text-xs text-destructive">
            {t("personal.devicesFailed")}
          </p>
        ) : statuses === null ? (
          <p role="status" className="mt-3 text-xs text-muted-foreground">
            {t("personal.devicesLoading")}
          </p>
        ) : linked.length === 0 ? (
          <p className="mt-3 text-xs text-muted-foreground">
            {t("personal.noOtherDevices")}
          </p>
        ) : null}
        <div className="mt-3 border-t pt-2">
          <LinkDeviceDialog menuItem />
        </div>
      </PopoverContent>
    </Popover>
  );
}

/** Mounted inside the account/runtime-keyed disclosure; no idle IPC or retained cache. */
function OwnSafetyNumber({ deviceId }: { deviceId: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [value, setValue] = useState<SafetyNumberInfo | null>(null);
  const [failed, setFailed] = useState(false);
  useEffect(() => {
    if (!open) return;
    let active = true;
    setValue(null);
    setFailed(false);
    void chat.safetyNumber(deviceId).then(
      (result) => {
        if (active) setValue(result);
      },
      () => {
        if (active) setFailed(true);
      },
    );
    return () => {
      active = false;
    };
  }, [open, deviceId]);
  return (
    <div className="mt-2 space-y-2">
      <Button
        variant="outline"
        size="sm"
        aria-expanded={open}
        onClick={() => setOpen(!open)}
      >
        {t("personal.ownSafetyNumber")}
      </Button>
      {open && (
        <>
          <p className="text-xs text-muted-foreground">
            {t("personal.ownSafetyHint")}
          </p>
          {value ? (
            <SafetyNumber value={value.grouped} words={value.words} />
          ) : (
            <p role="status">
              {t(failed ? "personal.devicesFailed" : "personal.devicesLoading")}
            </p>
          )}
        </>
      )}
    </div>
  );
}
