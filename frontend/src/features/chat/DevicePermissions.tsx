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
  Mouse,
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
  input: Mouse,
  microphone: Mic,
  camera: Camera,
  speech: Speech,
  photos: Images,
};
type Device = keyof typeof devices | "network";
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
  speechAction,
  status,
  "aria-describedby": description,
}: {
  target: Device | "keyboard";
  speechAction?: { label: string; open: () => void; failed: () => void };
  compact?: boolean;
  status?: Status;
  "aria-describedby"?: string;
}) {
  const { t, i18n } = useTranslation();
  const [state, setState] = useState<"busy" | "failed">();
  const opening = useRef(false);
  const mac = isMacOverlay();
  const label = speechAction?.label ?? t(deviceLabel(target));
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
  if (
    !speechAction &&
    !mac &&
    !(windows && (target === "camera" || target === "microphone"))
  )
    return null;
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
      setState(undefined);
    } catch {
      speechAction?.failed();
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
        aria-label={speechAction?.label ?? action + " · " + label}
        disabled={state === "busy" || status === "restricted"}
        onClick={open}
      >
        {speechAction?.label ?? (compact ? action : label)}
        {!speechAction && !request && !status && (
          <span aria-hidden="true">↗</span>
        )}
      </Button>
      {!speechAction && state === "failed" && status !== "granted" && (
        <span role="alert">{t("notificationPermission.openFailed")}</span>
      )}
    </span>
  );
}

type Key = keyof typeof devices;
const keys = Object.keys(devices) as Key[];
function needsReview(status?: Status) {
  return status === "prompt" || status === "denied" || status === "unconfirmed";
}

export function DevicePermissions() {
  const { t } = useTranslation();
  const { allowed, recheck } = usePermissions();
  const [review, setReview] = useState<Key[]>();
  const remaining = keys.filter((key) => needsReview(allowed?.[key]));
  const current = review?.[0];
  const next = review?.slice(1).filter((key) => remaining.includes(key)) ?? [];
  const reviewed =
    current && ["granted", "limited"].includes(allowed?.[current] ?? "");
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
          const Icon = devices[target];
          const status = allowed?.[target];
          const granted = status === "granted";
          return (
            <div
              key={target}
              className={
                current === target
                  ? "rounded-lg bg-primary/5 px-3"
                  : "border-b last:border-b-0"
              }
            >
              <SettingsRow
                id={"permission-" + target}
                icon={<Icon className="size-4" />}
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
                      {t(deviceLabel(next[0]))}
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
      </div>
      <Button type="button" size="sm" variant="ghost" onClick={recheck}>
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
            id="permission-network"
            title={t("permissions.network")}
            desc={t("permissions.networkHelp")}
            control={
              <PermissionLink target="network" compact status="unknown" />
            }
          />
        )}
        <LaunchAtLogin controller={controller} permissions />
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
