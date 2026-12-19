import { useRef, useState } from "react";
import { Check, GripVertical } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { selectionOverlayPermission } from "@/lib/api/selectionOverlayPermission";
import { useSelectionOverlayPermission } from "@/lib/selectionOverlayPermission";

export function SelectionOverlayPermissionHelp() {
  const { t } = useTranslation();
  const { permission, checking, requesting, refresh } =
    useSelectionOverlayPermission();
  const [state, setState] = useState<"opening" | "failed">();
  const pending = useRef(false);
  if (permission?.status === "granted")
    return (
      <span
        role="status"
        className="inline-flex items-center gap-1 text-emerald-700 dark:text-emerald-400"
      >
        <Check aria-hidden className="size-3.5" />
        {t("smartAssistant.permissionReady")}
      </span>
    );
  async function open() {
    if (pending.current) return;
    pending.current = true;
    setState("opening");
    try {
      await selectionOverlayPermission.openSettings();
      setState(undefined);
    } catch {
      setState("failed");
    } finally {
      pending.current = false;
    }
  }
  const canOpen = permission?.can_open_settings;
  const guided = canOpen && permission?.can_drag;
  return (
    <div className="space-y-1">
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
            variant={guided ? "default" : "outline"}
            size="sm"
            disabled={checking || requesting || state === "opening"}
            onClick={() => void (canOpen ? open() : refresh())}
          >
            {guided && <GripVertical aria-hidden className="size-4" />}
            {t(
              guided
                ? "permissions.dragGuide"
                : canOpen
                  ? "notificationPermission.openSettings"
                  : "notificationPermission.checkAgain",
            )}
          </Button>
        )}
      </div>
      {state === "failed" && (
        <p role="alert" className="text-destructive">
          {t("smartAssistant.openSettingsFailed")}
        </p>
      )}
    </div>
  );
}
