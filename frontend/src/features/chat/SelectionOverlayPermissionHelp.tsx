import { useLayoutEffect, useRef, useState } from "react";
import { Check } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { selectionOverlayPermission } from "@/lib/api/selectionOverlayPermission";
import { useSelectionOverlayPermission } from "@/lib/selectionOverlayPermission";

export function SelectionOverlayPermissionHelp() {
  const { t } = useTranslation();
  const { permission, checking, requesting, refresh } =
    useSelectionOverlayPermission();
  const [state, setState] = useState<"opening" | "failed" | "opened">();
  const ready = useRef<HTMLSpanElement>(null);
  const recoveryFocused = useRef(false);
  const pending = useRef(false);
  const generation = useRef(0);
  useLayoutEffect(() => {
    if (permission?.status === "granted") {
      if (recoveryFocused.current && document.activeElement === document.body)
        ready.current?.focus({ preventScroll: true });
      recoveryFocused.current = false;
      generation.current++;
      pending.current = false;
      setState(undefined);
    }
  }, [permission?.status]);
  if (permission?.status === "granted")
    return (
      <span
        ref={ready}
        tabIndex={-1}
        role="status"
        className="inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-400"
      >
        <Check aria-hidden className="size-3.5" />
        {t("smartAssistant.permissionReady")}
      </span>
    );
  async function open() {
    if (pending.current) return;
    const ticket = ++generation.current;
    pending.current = true;
    setState("opening");
    try {
      await selectionOverlayPermission.openSettings();
      if (ticket === generation.current) setState("opened");
    } catch {
      if (ticket === generation.current) setState("failed");
    } finally {
      if (ticket === generation.current) pending.current = false;
    }
  }
  const canOpen = permission?.can_open_settings;
  return (
    <div
      className="space-y-1"
      onFocusCapture={() => {
        recoveryFocused.current = true;
      }}
      onBlurCapture={(event) => {
        if (event.relatedTarget) recoveryFocused.current = false;
      }}
    >
      <div className="flex flex-wrap items-center gap-2">
        <span role="status">
          {t("permissions.input")} ·{" "}
          {t(
            !permission
              ? "notificationPermission.checking"
              : permission.status === "unknown"
                ? "notificationPermission.unknown"
                : "permissions.off",
          )}
        </span>
        {permission && (
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={checking || requesting || state === "opening"}
            onClick={() => void (canOpen ? open() : refresh())}
          >
            {t(
              canOpen
                ? "notificationPermission.openSettings"
                : "notificationPermission.checkAgain",
            )}
          </Button>
        )}
        {(state === "failed" || state === "opened") && canOpen && (
          <Button
            type="button"
            size="sm"
            variant="ghost"
            disabled={checking || requesting}
            onClick={() => void refresh()}
          >
            {t(
              state === "opened"
                ? "smartAssistant.checkNow"
                : "notificationPermission.checkAgain",
            )}
          </Button>
        )}
      </div>
      {state === "opened" && (
        <p role="status">{t("smartAssistant.openedSettingsHint")}</p>
      )}
      {state === "failed" && (
        <p role="alert" className="text-destructive">
          {t("smartAssistant.openSettingsFailed")}
        </p>
      )}
    </div>
  );
}
