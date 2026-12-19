import type { SettingsPageProps } from "./settings/loadSettingsPage";
import { watchDevicePermissions } from "@/lib/events";
import { NotificationPermissionHelp } from "./NotificationPermissionHelp";
import { watchNotificationPermission } from "@/lib/notify";
import { invoke } from "@tauri-apps/api/core";
import {
  Camera,
  Images,
  Check,
  Mic,
  Monitor,
  MousePointer2,
  Speech,
} from "lucide-react";
import { readWithDeadline } from "@/lib/readDeadline";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { isMacOverlay, isTauri } from "@/lib/platform";
import { SettingsRow, SettingsSection } from "./settings/primitives";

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

function usePermissions() {
  const [allowed, setAllowed] = useState<Snapshot | null>();
  const [revision, refresh] = useState(0);
  useEffect(() => {
    let generation = 0;
    const read = () => {
      const visit = ++generation;
      void readWithDeadline(() => invoke<Snapshot>("device_permissions")).then(
        (result) => {
          if (visit === generation) setAllowed(result ?? null);
        },
        () => {
          if (visit === generation) setAllowed(null);
        },
      );
    };
    const stop = watchDevicePermissions(read);
    read();
    window.addEventListener("focus", read);
    return () => {
      stop();
      generation++;
      window.removeEventListener("focus", read);
    };
  }, [revision]);
  return { allowed, recheck: () => refresh((n) => n + 1) };
}

export function PermissionLink({
  target,
  compact = false,
  status,
  "aria-describedby": description,
}: {
  target: Device;
  compact?: boolean;
  status?: Status;
  "aria-describedby"?: string;
}) {
  const { t, i18n } = useTranslation();
  const [state, setState] = useState<"busy" | "failed">();
  const opening = useRef(false);
  const mac = isMacOverlay();
  const label = t(
    "permissions." + (target === "accessibility" ? "input" : target),
  );
  const request = status === "prompt";
  const action =
    request || status === "unconfirmed"
      ? t("permissions.enable")
      : status === "granted" || status === "limited"
        ? t("permissions.manage")
        : t("notificationPermission.openSettings");
  const windows = isTauri() && /Windows NT/i.test(navigator.userAgent);
  if (
    isTauri() &&
    /Linux/i.test(navigator.userAgent) &&
    (target === "camera" || target === "microphone")
  )
    return <span className="block">{t("permissions.linux")}</span>;
  if (!mac && !(windows && (target === "camera" || target === "microphone")))
    return null;
  async function open() {
    if (opening.current) return;
    opening.current = true;
    setState("busy");
    try {
      if (mac && !request && (target === "speech" || target === "microphone"))
        await invoke("open_speech_settings", { target });
      else
        await invoke("open_device_permission", {
          target,
          ...(request ? { request: true } : {}),
          zh: /^(zh|yue)/i.test(i18n.language),
        });
      setState(undefined);
    } catch {
      setState("failed");
    } finally {
      opening.current = false;
    }
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-2">
      <Button
        type="button"
        size="sm"
        id={status ? "permission-" + target : undefined}
        variant={status === "granted" ? "ghost" : "outline"}
        aria-describedby={description}
        aria-label={action + " · " + label}
        disabled={state === "busy" || status === "restricted"}
        onClick={open}
      >
        {compact ? action : label}
        {!request && !status && <span aria-hidden="true">↗</span>}
      </Button>
      {state === "failed" && (
        <span role="alert">{t("notificationPermission.openFailed")}</span>
      )}
    </span>
  );
}

export function DevicePermissions() {
  const { t } = useTranslation();
  const { allowed, recheck } = usePermissions();
  return (
    <SettingsSection title={t("permissions.title")}>
      {(Object.keys(devices) as (keyof typeof devices)[]).map((target) => {
        const Icon = devices[target];
        const status = allowed?.[target];
        const granted = status === "granted";
        return (
          <SettingsRow
            key={target}
            id={"permission-" + target}
            icon={<Icon className="size-4" />}
            title={t(
              "permissions." + (target === "accessibility" ? "input" : target),
            )}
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
                {granted && <Check className="size-3" aria-hidden="true" />}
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
                  target={target}
                  compact
                  status={status ?? "unknown"}
                />
              )
            }
          />
        );
      })}
      <Button type="button" size="sm" variant="ghost" onClick={recheck}>
        {t("notificationPermission.checkAgain")}
      </Button>
    </SettingsSection>
  );
}

export function PermissionsPage({
  controller,
  onPermissionDestination,
}: SettingsPageProps) {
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
              title={t("permissions." + target)}
              desc={t("permissions.off")}
              control={
                <PermissionLink target={target} compact status="unknown" />
              }
            />
          ))}
        </SettingsSection>
      )}
      <SettingsSection title={t("settings.notifications")}>
        <NotificationPermissionHelp standalone />
      </SettingsSection>
      <SettingsSection>
        {isMacOverlay() && (
          <SettingsRow
            title={t("permissions.network")}
            desc={t("permissions.networkHelp")}
            control={
              <PermissionLink target="network" compact status="unknown" />
            }
          />
        )}
        <SettingsRow
          title={t("settings.launchAtLogin")}
          desc={
            controller.autostart.loaded
              ? t(
                  controller.autostart.on
                    ? "permissions.on"
                    : "permissions.disabled",
                )
              : t("common.loading")
          }
          control={
            <Button
              size="sm"
              variant="outline"
              onClick={() =>
                onPermissionDestination?.("setting-launch-at-login")
              }
            >
              {t("permissions.manage")}
            </Button>
          }
        />
      </SettingsSection>
    </>
  );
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
