import type { SettingsPageProps } from "./settings/loadSettingsPage";
import { watchDevicePermissions } from "@/lib/events";
import { NotificationPermissionHelp } from "./NotificationPermissionHelp";
import {
  useNotificationPermission,
  watchNotificationPermission,
} from "@/lib/notify";
import { invoke } from "@tauri-apps/api/core";
import {
  Camera,
  Images,
  Check,
  Mic,
  Monitor,
  MousePointer2,
  Network,
  Speech,
} from "lucide-react";
import { readWithDeadline } from "@/lib/readDeadline";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { isMacOverlay, isTauri } from "@/lib/platform";
import {
  LaunchAtLogin,
  SettingsRow,
  SettingsSection,
} from "./settings/primitives";

const deviceLabel = (key: string) =>
  "permissions." +
  (key === "accessibility" ? "input" : key === "input" ? "remoteInput" : key);
const devices = {
  screen: Monitor,
  accessibility: MousePointer2,
  microphone: Mic,
  camera: Camera,
  speech: Speech,
  photos: Images,
};
type Device = keyof typeof devices | "input" | "network";
type Status =
  | "granted"
  | "prompt"
  | "denied"
  | "restricted"
  | "limited"
  | "unknown"
  | "unconfirmed";
type Snapshot = Partial<Record<Device, Status>>;

// One observation for all visible recovery controls, including camera + mic
// in the same call. Discard the snapshot when the last consumer leaves.
const readers = new Set<() => void>();
let snapshot: Snapshot | null | undefined;
let generation = 0;
let stopWatching: (() => void) | undefined;
function recheck() {
  if (!readers.size) return;
  const visit = ++generation;
  const publish = (value: Snapshot | null) => {
    if (visit !== generation) return;
    snapshot = value ?? null;
    readers.forEach((refresh) => refresh());
  };
  void readWithDeadline(() => invoke<Snapshot>("device_permissions")).then(
    publish,
    () => publish(null),
  );
}
function subscribe(refresh: () => void) {
  readers.add(refresh);
  if (readers.size === 1) {
    stopWatching = watchDevicePermissions(recheck);
    window.addEventListener("focus", recheck);
    window.addEventListener("visibilitychange", recheck);
    recheck();
  }
  return () => {
    readers.delete(refresh);
    if (readers.size) return;
    generation++;
    snapshot = undefined;
    stopWatching?.();
    stopWatching = undefined;
    window.removeEventListener("focus", recheck);
    window.removeEventListener("visibilitychange", recheck);
  };
}
const inactive = () => () => {};
const readSnapshot = () => snapshot;
const noSnapshot = () => undefined;
function usePermissions(enabled = true) {
  const allowed = useSyncExternalStore(
    enabled ? subscribe : inactive,
    enabled ? readSnapshot : noSnapshot,
    noSnapshot,
  );
  return { allowed, recheck };
}

export function PermissionLink({
  target,
  compact = false,
  speechAction,
  status: supplied,
  onlyWhenDenied = false,
  "aria-describedby": description,
}: {
  target: Device | "keyboard";
  speechAction?: { label: string; open: () => void; failed: () => void };
  compact?: boolean;
  status?: Status;
  onlyWhenDenied?: boolean;
  "aria-describedby"?: string;
}) {
  const { t, i18n } = useTranslation();
  const [state, setState] = useState<"busy" | "failed">();
  const [screenAttempted, setScreenAttempted] = useState(false);
  const opening = useRef(false);
  const mac = isMacOverlay();
  const inline = mac && !supplied && !speechAction && !compact;
  const { allowed } = usePermissions(inline);
  const status =
    supplied ?? (target === "keyboard" ? undefined : allowed?.[target]);
  // A missing camera track can also mean no camera or a busy device.
  if (onlyWhenDenied && status !== "denied") return null;
  const label = speechAction?.label ?? t(deviceLabel(target));
  // Only the settings list starts a screen request. Capture recovery
  // already tried it, and a boolean preflight cannot identify a prior denial.
  const settings = mac && supplied !== undefined;
  const screenRequest =
    settings &&
    target === "screen" &&
    status === "unconfirmed" &&
    !screenAttempted;
  const checkInput = settings && target === "input" && status === "unconfirmed";
  const request = status === "prompt" || screenRequest || checkInput;
  const managed = status === "granted" || status === "limited";

  const enable =
    request ||
    (settings &&
      (target === "network" ||
        (target === "accessibility" && status === "unconfirmed")));
  const action = managed
    ? t("permissions.manage")
    : enable
      ? t("permissions.enable")
      : t("notificationPermission.openSettings");
  const controlId = supplied
    ? "permission-" + (target === "input" ? "accessibility" : target)
    : undefined;
  const windows = isTauri() && /Windows NT/i.test(navigator.userAgent);
  if (
    isTauri() &&
    /Linux/i.test(navigator.userAgent) &&
    (target === "camera" || target === "microphone")
  )
    return (
      <span
        id={controlId}
        tabIndex={supplied ? -1 : undefined}
        className="block"
      >
        {t("permissions.linux")}
      </span>
    );
  if (
    !speechAction &&
    !mac &&
    !(windows && (target === "camera" || target === "microphone"))
  )
    return null;
  if (
    inline &&
    (status === "granted" || status === "restricted" || status === "limited")
  )
    return (
      <span role="status" className="inline-flex items-center gap-1.5 text-xs">
        {status === "granted" && (
          <Check aria-hidden className="size-4 text-emerald-600" />
        )}
        {label} ·{" "}
        {t(
          status === "granted"
            ? "notificationPermission.granted"
            : "permissions." + status,
        )}
      </span>
    );
  async function open() {
    if (opening.current) return;
    opening.current = true;
    setState("busy");
    try {
      speechAction?.open();
      if (
        speechAction ||
        (mac && !request && (target === "speech" || target === "microphone"))
      )
        await invoke("open_speech_settings", { target });
      else
        await invoke("open_device_permission", {
          target,
          ...(request ? { request: true } : {}),
          zh: /^(zh|yue)/i.test(i18n.language),
        });
      // macOS TCC changes made in System Settings do not consistently emit a
      // native notification, especially for Accessibility. Focus and visibility
      // listeners refresh the shared snapshot when the user returns.
      if (screenRequest || checkInput) recheck();
      setState(undefined);
    } catch {
      speechAction?.failed();
      setState("failed");
    } finally {
      if (screenRequest) setScreenAttempted(true);
      opening.current = false;
    }
  }
  return (
    <span className="inline-flex max-w-full flex-wrap items-center gap-2">
      <Button
        type="button"
        size="sm"
        id={controlId}
        variant={managed ? "ghost" : "outline"}
        className="h-auto min-h-8 max-w-full whitespace-normal py-1.5 leading-snug"
        aria-describedby={description}
        aria-label={speechAction?.label ?? action + " · " + label}
        disabled={
          state === "busy" ||
          status === "restricted" ||
          (inline && allowed === undefined)
        }
        onClick={open}
      >
        {speechAction?.label ?? (compact ? action : label)}
        {!compact && !speechAction && !request && (
          <span aria-hidden="true">↗</span>
        )}
      </Button>
      {!speechAction && state === "failed" && status !== "granted" && (
        <span role="alert">{t("notificationPermission.openFailed")}</span>
      )}
    </span>
  );
}

type Key = keyof typeof devices | "notifications";
const keys: Key[] = [
  ...(Object.keys(devices) as (keyof typeof devices)[]),
  "notifications",
];
function needsReview(status?: Status) {
  return status === "prompt" || status === "denied" || status === "unconfirmed";
}

export function DevicePermissions() {
  const { t } = useTranslation();
  const { allowed, recheck } = usePermissions();
  const [review, setReview] = useState<Key[]>();
  const notification = useNotificationPermission((s) => s.permission?.status);
  // Both checks lead to the same system pane. Keep one stable review and
  // search destination even when event posting still needs attention.
  const recoverInput =
    allowed?.accessibility === "granted" && allowed.input === "unconfirmed";
  const statusFor = (key: Key) =>
    key === "notifications"
      ? notification
      : key === "accessibility" && recoverInput
        ? allowed.input
        : allowed?.[key];
  const remaining = keys.filter((key) => needsReview(statusFor(key)));
  const current = review?.[0];
  const next = review?.slice(1).filter((key) => remaining.includes(key)) ?? [];
  const reviewed =
    current && ["granted", "limited"].includes(statusFor(current) ?? "");
  const section = useRef<HTMLDivElement>(null);
  function select(queue?: Key[]) {
    setReview(queue);
    const button = section.current?.querySelector<HTMLButtonElement>(
      queue?.length ? "#permission-" + queue[0] : "#permission-" + current,
    );
    button?.focus();
  }
  return (
    <SettingsSection title={t("permissions.title")}>
      <div ref={section}>
        {!current && remaining.length > 1 && (
          <Button
            type="button"
            size="sm"
            variant="outline"
            data-review=""
            onClick={() => select(remaining)}
          >
            {t("permissions.review")} · {remaining.length}
          </Button>
        )}
        {keys.map((target) => {
          const Icon = target === "notifications" ? null : devices[target];
          const status = statusFor(target);
          const granted = status === "granted";
          const inputIssue = target === "accessibility" && recoverInput;
          return (
            <div
              key={target}
              className={
                current === target
                  ? "rounded-lg bg-primary/5 px-3"
                  : "border-b last:border-b-0"
              }
            >
              {target === "notifications" ? (
                <NotificationPermissionHelp standalone />
              ) : (
                <SettingsRow
                  id={"permission-" + target}
                  icon={Icon && <Icon className="size-4" />}
                  title={t(deviceLabel(target))}
                  desc={
                    <span
                      role="status"
                      aria-live="polite"
                      className={
                        granted
                          ? "inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-400"
                          : ""
                      }
                    >
                      {inputIssue && t("permissions.remoteInput") + " · "}
                      {granted && (
                        <Check className="size-3" aria-hidden="true" />
                      )}
                      {t(
                        allowed === undefined
                          ? "notificationPermission.checking"
                          : granted
                            ? "notificationPermission.granted"
                            : !status || status === "unknown"
                              ? "notificationPermission.unknown"
                              : status === "unconfirmed"
                                ? "permissions.off"
                                : "permissions." + status,
                      )}
                    </span>
                  }
                  control={
                    status === "restricted" ? null : (
                      <PermissionLink
                        target={inputIssue ? "input" : target}
                        compact
                        status={status ?? "unknown"}
                      />
                    )
                  }
                />
              )}
              {current === target && (
                <div className="flex flex-wrap items-center gap-2 pb-3">
                  {next.length > 0 && (
                    <Button
                      type="button"
                      size="sm"
                      variant={reviewed ? "default" : "outline"}
                      onClick={() => select(next)}
                    >
                      {t(reviewed ? "permissions.next" : "permissions.skip")} ·{" "}
                      {t(
                        next[0] === "notifications"
                          ? "settings.notifications"
                          : deviceLabel(next[0]),
                      )}
                    </Button>
                  )}
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => select()}
                  >
                    {t("permissions.finish")}
                  </Button>
                </div>
              )}
            </div>
          );
        })}
        <SettingsRow
          id="permission-network"
          icon={<Network className="size-4" />}
          title={t("permissions.network")}
          desc={t("permissions.networkHelp")}
          control={<PermissionLink target="network" compact status="unknown" />}
        />
      </div>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        onClick={() => {
          recheck();
          void useNotificationPermission.getState().refresh();
        }}
      >
        {t("notificationPermission.checkAgain")}
      </Button>
    </SettingsSection>
  );
}

export function PermissionsPage({ controller }: SettingsPageProps) {
  const { t } = useTranslation();
  useEffect(watchNotificationPermission, []);
  return (
    <>
      {isMacOverlay() ? (
        <DevicePermissions />
      ) : (
        <SettingsSection title={t("permissions.title")}>
          {(["microphone", "camera"] as const).map((target) => (
            <SettingsRow
              key={target}
              id={"permission-" + target}
              title={t("permissions." + target)}
              desc={t("permissions.off")}
              control={
                <PermissionLink target={target} compact status="unknown" />
              }
            />
          ))}
        </SettingsSection>
      )}
      {!isMacOverlay() && (
        <SettingsSection>
          <NotificationPermissionHelp standalone />
        </SettingsSection>
      )}
      <SettingsSection>
        <LaunchAtLogin controller={controller} permissions />
      </SettingsSection>
    </>
  );
}

export function HostPermissionRecovery({ reason }: { reason?: string }) {
  if (reason === "hostControlFailed") return <PermissionLink target="input" />;
  if (reason === "prepareFailed") return <PermissionLink target="screen" />;
  return null;
}

export function ScreenPermissionDialog({
  close,
  retry,
}: {
  close: () => void;
  retry: () => void;
}) {
  const { t } = useTranslation();
  const { allowed, recheck } = usePermissions();
  const ready = allowed?.screen === "granted";
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
    >
      <DialogContent className="max-w-sm">
        <DialogTitle className="flex flex-col items-center gap-3 text-center">
          <span className="grid size-12 place-items-center rounded-2xl bg-primary/10 text-primary">
            {ready ? (
              <Check className="size-6" />
            ) : (
              <Monitor className="size-6" />
            )}
          </span>
          {t("permissions.screen")}
        </DialogTitle>
        <DialogDescription role="status" className="text-center">
          {ready ? t("notificationPermission.granted") : t("permissions.help")}
        </DialogDescription>
        <div className="flex flex-wrap justify-center gap-2">
          {ready ? (
            <>
              <Button variant="ghost" onClick={close}>
                {t("common.close")}
              </Button>
              <Button onClick={retry}>{t("screenshot.now")}</Button>
            </>
          ) : (
            <>
              <Button variant="ghost" size="sm" onClick={recheck}>
                {t("notificationPermission.checkAgain")}
              </Button>
              <PermissionLink target="screen" compact />
            </>
          )}
        </div>
      </DialogContent>
    </Dialog>
  );
}
