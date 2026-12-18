import { useEffect, useRef, useState } from "react";
import { Check, ExternalLink, Languages, Sparkles } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { selectionOverlayPermission } from "@/lib/api/selectionOverlayPermission";
import { useSelectionOverlayPermission } from "@/lib/selectionOverlayPermission";

export function SelectionOverlayPermissionHelp({
  onGranted,
}: {
  onGranted?: () => void;
}) {
  const { t } = useTranslation();
  const active = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const permission = useSelectionOverlayPermission((s) => s.permission);
  const checking = useSelectionOverlayPermission((s) => s.checking);
  const requesting = useSelectionOverlayPermission((s) => s.requesting);
  const refresh = useSelectionOverlayPermission((s) => s.refresh);
  const request = useSelectionOverlayPermission((s) => s.request);
  const [opening, setOpening] = useState(false);
  const [openFailed, setOpenFailed] = useState(false);
  const [opened, setOpened] = useState(false);
  const granted = permission?.status === "granted";
  const busy = checking || requesting || opening;

  useEffect(() => {
    if (granted) onGranted?.();
  }, [granted, onGranted]);

  const stepTitle = granted
    ? t("smartAssistant.permissionReady")
    : t("smartAssistant.permissionGuideTitle");

  return (
    <div className="space-y-2 rounded-lg border bg-muted/25 p-2.5 text-xs">
      <div className="flex items-start gap-2">
        {granted ? (
          <Check className="mt-0.5 h-4 w-4 shrink-0 text-primary" />
        ) : (
          <Languages className="mt-0.5 h-4 w-4 shrink-0 text-muted-foreground" />
        )}
        <div className="min-w-0">
          <p className="font-medium text-foreground">{stepTitle}</p>
          <p className="text-muted-foreground">
            {t("smartAssistant.permissionDescription")}
          </p>
        </div>
      </div>
      {!granted && (
        <div className="space-y-2 pl-6">
          <div className="rounded-md border border-dashed bg-background/70 px-2 py-1.5 text-muted-foreground">
            <p>{t("smartAssistant.permissionStep1")}</p>
            <p>{t("smartAssistant.permissionStep2")}</p>
            <p>{t("smartAssistant.permissionStep3")}</p>
          </div>
          <div className="flex flex-wrap items-center gap-1.5">
            <Button
              type="button"
              size="sm"
              disabled={busy}
              onClick={() => {
                void request(() => active.current);
              }}
            >
              {requesting
                ? t("smartAssistant.requesting")
                : t("smartAssistant.requestNow")}
            </Button>
            {permission?.can_open_settings && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={opening}
                onClick={async () => {
                  setOpening(true);
                  setOpenFailed(false);
                  setOpened(false);
                  try {
                    await selectionOverlayPermission.openSettings();
                    setOpened(true);
                  } catch {
                    setOpenFailed(true);
                  } finally {
                    setOpening(false);
                  }
                }}
              >
                {t("smartAssistant.openSystemSettings")}
                <ExternalLink aria-hidden="true" />
              </Button>
            )}
            <Button
              type="button"
              size="sm"
              variant="ghost"
              disabled={busy}
              onClick={() => void refresh()}
            >
              {checking
                ? t("smartAssistant.checkingNow")
                : t("smartAssistant.checkNow")}
            </Button>
          </div>
          {opened && (
            <p role="status" className="text-muted-foreground">
              <Sparkles className="mr-1 inline h-3.5 w-3.5" />
              {t("smartAssistant.openedSettingsHint")}
            </p>
          )}
          {openFailed && (
            <p role="alert" className="text-destructive">
              {t("smartAssistant.openSettingsFailed")}
            </p>
          )}
        </div>
      )}
    </div>
  );
}
