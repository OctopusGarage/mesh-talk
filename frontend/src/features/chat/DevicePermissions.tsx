import { invoke } from "@tauri-apps/api/core";
import {
  Camera,
  Check,
  Mic,
  Monitor,
  MousePointer2,
  Speech,
} from "lucide-react";
import { useEffect, useState } from "react";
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
  input: MousePointer2,
  microphone: Mic,
  camera: Camera,
  speech: Speech,
};
type Device = keyof typeof devices;

function usePermissions() {
  const [allowed, setAllowed] = useState<Device[] | null>();
  const [revision, refresh] = useState(0);
  useEffect(() => {
    let generation = 0;
    const read = () => {
      const visit = ++generation;
      void invoke<Device[]>("device_permissions").then(
        (result) => {
          if (visit === generation)
            setAllowed(Array.isArray(result) ? result : null);
        },
        () => {
          if (visit === generation) setAllowed(null);
        },
      );
    };
    read();
    window.addEventListener("focus", read);
    return () => {
      generation++;
      window.removeEventListener("focus", read);
    };
  }, [revision]);
  return { allowed, recheck: () => refresh((n) => n + 1) };
}

export function PermissionLink({
  target,
  compact = false,
  "aria-describedby": description,
}: {
  target: Device;
  compact?: boolean;
  "aria-describedby"?: string;
}) {
  const { t, i18n } = useTranslation();
  const [state, setState] = useState<"busy" | "failed">();
  const mac = isMacOverlay();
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
    setState("busy");
    try {
      if (mac && (target === "speech" || target === "microphone"))
        await invoke("open_speech_settings", { target });
      else
        await invoke("open_device_permission", {
          target,
          zh: /^(zh|yue)/i.test(i18n.language),
        });
      setState(undefined);
    } catch {
      setState("failed");
    }
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-2">
      <Button
        type="button"
        size="sm"
        variant="outline"
        aria-describedby={description}
        aria-label={
          t("notificationPermission.openSettings") +
          " · " +
          t("permissions." + target)
        }
        disabled={state === "busy"}
        onClick={open}
      >
        {compact
          ? t("notificationPermission.openSettings")
          : t("permissions." + target)}{" "}
        <span aria-hidden="true">↗</span>
      </Button>
      {state === "failed" && (
        <span role="alert">{t("notificationPermission.openFailed")}</span>
      )}
    </span>
  );
}

function PermissionList({ remoteControl }: { remoteControl: boolean }) {
  const { t } = useTranslation();
  const { allowed, recheck } = usePermissions();
  return (
    <div className="pt-6">
      <SettingsSection title={t("permissions.title")}>
        {(Object.keys(devices) as Device[]).map((target) => {
          if (
            target === "input" &&
            !remoteControl &&
            !allowed?.includes("input")
          )
            return null;
          const Icon = devices[target];
          return (
            <SettingsRow
              key={target}
              icon={<Icon className="size-4" />}
              title={t("permissions." + target)}
              desc={
                <span role="status">
                  {allowed?.includes(target) ? (
                    <span className="inline-flex items-center gap-1 text-primary">
                      <Check className="size-3" />
                      {t("notificationPermission.granted")}
                    </span>
                  ) : allowed ? (
                    t("permissions.off")
                  ) : (
                    t(
                      allowed === null
                        ? "notificationPermission.unknown"
                        : "notificationPermission.checking",
                    )
                  )}
                </span>
              }
              control={<PermissionLink target={target} compact />}
            />
          );
        })}
        <Button type="button" size="sm" variant="ghost" onClick={recheck}>
          {t("notificationPermission.checkAgain")}
        </Button>
      </SettingsSection>
    </div>
  );
}

export function DevicePermissions({
  remoteControl = false,
}: {
  remoteControl?: boolean;
}) {
  return isMacOverlay() ? (
    <PermissionList remoteControl={remoteControl} />
  ) : null;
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
  const ready = allowed?.includes("screen");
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
