import { RemoteViewStage } from "@/features/chat/FeatureStage";
import { SettingsDialog } from "./SettingsDialog";
import { LinkedViewDialog } from "./LinkedViewDialog";
import { useSettings } from "@/store/settings";
import { isTauri } from "@tauri-apps/api/core";
import { lacksSystemWindowPicker } from "@/lib/platform";
import { deviceTitle, deviceSummary, deviceIdHints } from "./personalDevice";
import {
  DeviceDetails,
  PersonalDeviceRow,
  type PersonalDevice,
} from "./PersonalDeviceRow";
import { DeviceName } from "./DeviceName";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronDown, ChevronLeft, Monitor } from "lucide-react";
import { useTranslation } from "react-i18next";
import { SafetyNumber } from "@/components/identity";
import type { SafetyNumber as SafetyNumberInfo } from "@/lib/types";
import { Button } from "@/components/ui/button";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover";
import {
  chat,
  type DeviceDirectory,
  type DeviceSyncStatus,
} from "@/lib/api/chat";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { DEVICE_OFFLINE_SECONDS } from "@/lib/contactLastSeen";
import {
  ensureDeviceHistory,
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
  const callsEnabled = useSettings((s) =>
    s.owner === owner ? s.callsEnabled : undefined,
  );
  const remote = useSettings((s) => s.local.features.remoteControl);
  const enabled = remote && callsEnabled === true;

  const trigger = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const [settingsTarget, setSettingsTarget] = useState<string | null>(null);
  const webRTC = typeof RTCPeerConnection !== "undefined";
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
  const [directory, setDirectory] = useState<DeviceDirectory>();
  const hostnames = directory?.names ?? {};
  const [directoryFailed, setDirectoryFailed] = useState(false);
  const unavailable = usePresence((s) => s.unavailable);
  const [detailId, showDetails] = useState<string>();
  const [order, setOrder] = useState<string[]>([]);
  const list = useRef<HTMLUListElement>(null);
  const back = useRef<HTMLButtonElement>(null);
  const returnTo = useRef<{ id: string; top: number } | null>(null);
  useSerialPoll(
    true,
    5_000,
    () => chat.getDeviceDirectory(owner, accountId),
    (next) => {
      setDirectory(next);
      setDirectoryFailed(false);
    },
    () => {
      setDirectory(undefined);
      setDirectoryFailed(true);
    },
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
    () => {
      setStatuses(null);
      setFailed(true);
    },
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
  const phones = new Set(directory?.phones);
  const revoked = new Set(directory?.revoked);
  // Sync status cannot classify a device as a computer or prove that its
  // grant is still current. Wait for the directory on initial load and retry.
  const linked = directory
    ? [
        ...new Set([...(statuses ?? []).map((s) => s.device_id), ...phones]),
      ].filter((id) => id !== deviceId && !revoked.has(id))
    : [];
  const siblings = linked.filter(
    (id) => online.has(id) || (seen?.get(id) ?? Infinity) > cutoff,
  );
  const rank = new Map(order.map((id, i) => [id, i]));
  siblings.sort(
    (a, b) =>
      (rank.get(a) ?? Infinity) - (rank.get(b) ?? Infinity) ||
      Number(online.has(b)) - Number(online.has(a)) ||
      a.localeCompare(b),
  );
  // Only freeze presentation order. Membership and liveness remain live.
  if (
    open &&
    (siblings.length !== order.length || siblings.some((id) => !rank.has(id)))
  )
    setOrder(siblings);
  const onlineCount = 1 + siblings.filter((id) => online.has(id)).length;
  const siblingPeer = (id: string) =>
    peers.find(
      (p) => p.user_id === id && p.account_id === accountId && !p.post_office,
    );
  const showAccess =
    !failed &&
    !!directory &&
    linked.some((id) => !phones.has(id)) &&
    callsEnabled !== undefined &&
    isTauri();
  const devices: PersonalDevice[] = (open ? [deviceId, ...siblings] : []).map(
    (id) => {
      const own = id === deviceId;
      const phone = phones.has(id);
      const info = directory?.info[id];
      const observed = seen?.get(id);
      const title = deviceTitle(
        hostnames[id] ||
          (!own && !phone && !info ? siblingPeer(id)?.name : undefined),
        info,
        phone,
        t(own ? "personal.thisDevice" : "personal.linkedDevice"),
      );
      return {
        id,
        title,
        own,
        phone,
        info,
        online: own || (!unavailable && online.has(id)),
        age: observed === undefined ? null : Math.max(0, now - observed),
        // The native history seeds every certified device, even an unused phone.
        // That baseline controls hiding only and is not a phone observation.
        unknown: unavailable || (phone && !online.has(id)),
      };
    },
  );
  const counts = new Map<string, number>();
  for (const d of devices) counts.set(d.title, (counts.get(d.title) ?? 0) + 1);
  const hints = deviceIdHints(devices.map((d) => d.id));
  for (const d of devices)
    if ((counts.get(d.title) ?? 0) > 1) d.idHint = hints.get(d.id);
  const detail = devices.find((d) => d.id === detailId);
  if (detailId && !detail) showDetails(undefined);
  function toggle(next: boolean) {
    if (!next) {
      showDetails(undefined);
      setOrder([]);
      returnTo.current = null;
    }
    setOpen(next);
  }
  useLayoutEffect(() => {
    if (!open) return;
    if (detailId) {
      back.current?.focus({ preventScroll: true });
      return;
    }
    const target = returnTo.current;
    if (!target || !list.current) return;
    list.current.scrollTop = target.top;
    const buttons = list.current.querySelectorAll<HTMLButtonElement>(
      "button[data-device-id]",
    );
    const item = Array.from(buttons).find(
      (el) => el.dataset.deviceId === target.id,
    );
    if (item) item.focus({ preventScroll: true });
    else buttons[0]?.focus();
    returnTo.current = null;
  }, [detailId, open]);
  const peer = detail && siblingPeer(detail.id);
  const targetName =
    detail &&
    deviceSummary(detail.title, detail.info) + " · " + hints.get(detail.id);
  // A live route can outlast presence. Hosts without route flags retain the old online gate.
  const canAttempt =
    peer?.directly_reachable === true ||
    peer?.relay_call_available === true ||
    (peer !== undefined &&
      peer.directly_reachable === undefined &&
      peer.relay_call_available === undefined &&
      detail?.online);
  const returnFromVisit = useRef(false);
  useLayoutEffect(() => {
    if (!selection && returnFromVisit.current) {
      returnFromVisit.current = false;
      trigger.current?.focus({ preventScroll: true });
    }
  }, [selection]);
  if (selection && !remote) setSelection(null);
  if (remote && selection) {
    const accessIssue = !enabled
      ? "linkedView.callsOff"
      : failed || !directory
        ? "linkedView.devicesFailed"
        : !linked.includes(selection.peer) || phones.has(selection.peer)
          ? "linkDevice.deviceUnavailable"
          : undefined;
    return (
      <LinkedViewDialog
        {...selection}
        name={deviceSummary(
          hostnames[selection.peer] ||
            siblingPeer(selection.peer)?.name ||
            t("personal.linkedDevice"),
          directory?.info[selection.peer],
        )}
        owner={owner}
        allowed={!accessIssue}
        unavailable={accessIssue}
        dismiss={() => {
          returnFromVisit.current = true;
          toggle(false);
          setSelection(null);
        }}
      />
    );
  }
  return (
    <Popover open={open} onOpenChange={toggle}>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          className="shrink-0 gap-1.5 text-xs text-muted-foreground"
          ref={trigger}
          data-testid="personal-devices-trigger"
        >
          <Monitor className="h-3.5 w-3.5" aria-hidden="true" />
          {t("personal.devices")}
          {statuses !== null && !failed && !unavailable && directory && (
            <span className="tabular-nums">
              · {t("personal.onlineCount", { count: onlineCount })}
            </span>
          )}
          <ChevronDown className="h-3 w-3" aria-hidden="true" />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="start"
        onCloseAutoFocus={(event) => {
          if (settingsTarget) event.preventDefault();
        }}
        className="w-96 max-w-[calc(100vw-1rem)] overflow-x-hidden p-2"
        onEscapeKeyDown={(event) => {
          if (detail) {
            event.preventDefault();
            showDetails(undefined);
          }
        }}
        data-testid="personal-devices"
        aria-label={t("personal.devices")}
      >
        {detail ? (
          <div
            key={detail.id}
            data-device-id={detail.id}
            data-testid="device-details"
            className="max-h-[calc(var(--radix-popover-content-available-height)-1rem)] overflow-y-auto overscroll-contain px-2 pb-2 motion-safe:animate-in motion-safe:fade-in motion-safe:slide-in-from-right-1 motion-safe:duration-[140ms]"
          >
            <Button
              variant="ghost"
              size="sm"
              ref={back}
              className="-ml-2 gap-1 px-2 text-signal"
              onClick={() => showDetails(undefined)}
            >
              <ChevronLeft className="size-4" aria-hidden="true" />
              {t("personal.myDevices")}
            </Button>
            <DeviceDetails device={detail} />
            {detail.phone && !detail.own && (
              <LinkDeviceDialog menuItem phoneGrant={detail.id} />
            )}
            {detail.own ? (
              <div className="mt-3">
                <DeviceName
                  device={deviceId}
                  compact
                  owner={owner}
                  saved={(label) =>
                    setDirectory(
                      (prev) =>
                        prev && {
                          ...prev,
                          names: { ...prev.names, [deviceId]: label },
                        },
                    )
                  }
                />
                <OwnSafetyNumber deviceId={deviceId} />
              </div>
            ) : (
              !detail.phone &&
              directory && (
                <>
                  {enabled && webRTC && (
                    <p className="mt-2 text-xs text-muted-foreground">
                      {t("linkedView.routeHint")}
                    </p>
                  )}
                  {enabled && !failed && webRTC && !canAttempt && (
                    <p className="mt-1 text-xs text-muted-foreground">
                      {t("linkedView.noRoute")}
                    </p>
                  )}
                  {enabled && !failed && canAttempt && webRTC && (
                    <div className="mt-2 flex flex-wrap items-center gap-2">
                      <div className="flex w-full items-center gap-2 text-xs">
                        {t("linkedView.access")} <RemoteViewStage />
                      </div>
                      <Button
                        aria-label={t("linkedView.view") + " · " + targetName}
                        size="sm"
                        variant="outline"
                        onClick={() =>
                          setSelection({ peer: detail.id, host: false })
                        }
                      >
                        {t("linkedView.view")}
                      </Button>
                      {isTauri() && (
                        <Button
                          aria-label={
                            t("linkedView.control") + " · " + targetName
                          }
                          size="sm"
                          variant="outline"
                          onClick={() =>
                            setSelection({
                              peer: detail.id,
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
                        "function" ? (
                        <Button
                          aria-label={t("linkedView.host") + " · " + targetName}
                          size="sm"
                          variant="outline"
                          onClick={() =>
                            setSelection({
                              peer: detail.id,
                              host: true,
                            })
                          }
                        >
                          {t("linkedView.host")}
                        </Button>
                      ) : (
                        <p className="text-sm text-muted-foreground">
                          {t("linkedView.unsupported")}
                        </p>
                      )}
                    </div>
                  )}
                  {showAccess && (
                    <div className="mt-3 space-y-1.5 border-t pt-2">
                      {!remote || !enabled || !webRTC ? (
                        <p className="text-xs text-muted-foreground">
                          {t(
                            !remote
                              ? "linkedView.featureOff"
                              : !enabled
                                ? "linkedView.callsOff"
                                : "call.runtimeHint",
                          )}
                        </p>
                      ) : null}
                      <div className="flex flex-wrap items-center gap-2">
                        <Button
                          size="sm"
                          variant="outline"
                          onClick={() => {
                            toggle(false);
                            setSettingsTarget(
                              !remote
                                ? "setting-early-access-remoteControl"
                                : enabled
                                  ? "setting-remote-view"
                                  : "setting-calls",
                            );
                          }}
                        >
                          {t("linkedView.openSettings")}
                        </Button>
                        <RemoteViewStage />
                      </div>
                    </div>
                  )}
                  <details className="mt-3 border-t pt-2 text-sm">
                    <DisclosureSummary className="cursor-pointer py-1">
                      {t("linkDevice.lostDevice")}
                    </DisclosureSummary>
                    <p className="my-2">{t("linkDevice.rekeyScope")}</p>
                    <p className="text-xs text-muted-foreground">
                      {t("personal.myDevices")} → {t("linkDevice.trigger")} →{" "}
                      {t("linkDevice.syncPane")} → {t("linkDevice.rekey")}
                    </p>
                  </details>
                </>
              )
            )}
          </div>
        ) : (
          <div className="motion-safe:animate-in motion-safe:fade-in motion-safe:slide-in-from-left-1 motion-safe:duration-[140ms]">
            <h2 className="px-2 py-1.5 font-display text-[15px] font-semibold">
              {t("personal.myDevices")}
            </h2>
            <ul
              ref={list}
              className="max-h-[clamp(7.5rem,calc(var(--radix-popover-content-available-height)-10rem),20rem)] overflow-y-auto overscroll-contain"
              aria-label={t("personal.myDevices")}
              onKeyDown={(event) => {
                if (event.altKey || event.ctrlKey || event.metaKey) return;
                const { key } = event;
                if (!["ArrowDown", "ArrowUp", "Home", "End"].includes(key))
                  return;
                const rows = Array.from(
                  event.currentTarget.querySelectorAll<HTMLButtonElement>(
                    "button[data-device-id]",
                  ),
                );
                const current = rows.findIndex((row) => row === event.target);
                if (current < 0) return;
                event.preventDefault();
                const next =
                  key === "Home"
                    ? 0
                    : key === "End"
                      ? rows.length - 1
                      : current + (key === "ArrowDown" ? 1 : -1);
                rows[next]?.focus();
              }}
            >
              {devices.map((device) => (
                <li key={device.id}>
                  <button
                    type="button"
                    data-device-id={device.id}
                    onClick={() => {
                      returnTo.current = {
                        id: device.id,
                        top: list.current?.scrollTop ?? 0,
                      };
                      showDetails(device.id);
                    }}
                    className="flex min-h-[60px] w-full items-center gap-2.5 rounded-md px-2 py-2 text-left text-sm transition-colors hover:bg-muted focus-visible:bg-muted focus-visible:outline-none motion-reduce:transition-none"
                  >
                    <PersonalDeviceRow device={device} />
                  </button>
                </li>
              ))}
            </ul>
            <p
              role="status"
              className={
                "mx-2 my-2 text-xs " +
                (failed || directoryFailed
                  ? "text-destructive"
                  : "text-muted-foreground")
              }
            >
              {failed || directoryFailed
                ? t("personal.devicesFailed")
                : statuses === null || !directory
                  ? t("personal.devicesLoading")
                  : linked.length === 0
                    ? t("personal.noOtherDevices")
                    : siblings.length < linked.length
                      ? t("personal.inactiveDevices")
                      : t("personal.devicesDescription")}
            </p>
            <div className="border-t pt-1.5">
              <LinkDeviceDialog menuItem />
            </div>
          </div>
        )}
      </PopoverContent>
      {settingsTarget && (
        <SettingsDialog
          open
          initialTarget={{
            category:
              settingsTarget === "setting-early-access-remoteControl"
                ? "general"
                : "notifications",
            controlId: settingsTarget,
          }}
          onOpenChange={(next) => {
            if (!next) setSettingsTarget(null);
          }}
          onCloseAutoFocus={(event) => {
            if (!trigger.current?.isConnected) return;
            event.preventDefault();
            trigger.current.focus({ preventScroll: true });
          }}
        />
      )}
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
