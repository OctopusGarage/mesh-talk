import { isMacOverlay } from "@/lib/platform";
import { useEffect, useRef, useState } from "react";
import { Play } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogTitle,
} from "@/components/ui/dialog";
import { Switch } from "@/components/ui/switch";
import {
  isExternalSelectionEnabled,
  useSelectionMonitor,
  setExternalSelectionEnabled,
  watchExternalSelectionEnabled,
} from "@/lib/externalSelection";
import { watchSelectionOverlayPermission } from "@/lib/selectionOverlayPermission";
import { SettingsRow } from "./primitives";
import { SelectionOverlayPermissionHelp } from "../SelectionOverlayPermissionHelp";

export function SmartAssistantSettings({ saving }: { saving: boolean }) {
  const { t } = useTranslation();
  const [selectionEnabled, setSelectionEnabled] = useState(
    isExternalSelectionEnabled(),
  );

  const switchRef = useRef<HTMLButtonElement>(null);
  const cancelButton = useRef<HTMLButtonElement>(null);
  const [confirmDisable, setConfirmDisable] = useState(false);
  const monitorFailed = useSelectionMonitor((s) => s.failed);
  const showPermission = selectionEnabled && isMacOverlay();
  useEffect(() => watchExternalSelectionEnabled(setSelectionEnabled), []);
  useEffect(() => {
    if (!showPermission) return;
    return watchSelectionOverlayPermission();
  }, [showPermission]);

  return (
    <>
      <SettingsRow
        id="setting-external-selection-tool"
        icon={<Play className="h-4 w-4" />}
        title={t("smartAssistant.title")}
        desc={
          <div className="space-y-2">
            <p>{t("smartAssistant.description")}</p>
            {monitorFailed && isMacOverlay() && (
              <div role="alert" className="text-destructive">
                {t("smartAssistant.syncFailed")}{" "}
                <button
                  type="button"
                  className="underline"
                  onClick={() =>
                    useSelectionMonitor.setState((s) => ({
                      retry: s.retry + 1,
                    }))
                  }
                >
                  {t("common.retry")}
                </button>
              </div>
            )}
            {showPermission && (
              <>
                <SelectionOverlayPermissionHelp />
                <p>{t("smartAssistant.disableHint")}</p>
              </>
            )}
          </div>
        }
        control={
          <Switch
            ref={switchRef}
            id="setting-external-selection-tool"
            checked={selectionEnabled}
            disabled={saving}
            onCheckedChange={(on) => {
              if (!on && showPermission) {
                setConfirmDisable(true);
                return;
              }
              setExternalSelectionEnabled(on);
              setSelectionEnabled(on);
            }}
          />
        }
        controlAlignment="start"
      />
      <Dialog
        open={confirmDisable && selectionEnabled}
        onOpenChange={setConfirmDisable}
      >
        <DialogContent
          onCloseAutoFocus={(event) => {
            const control = switchRef.current;
            if (
              control?.isConnected &&
              !control.disabled &&
              document.activeElement === document.body
            ) {
              control.focus({ preventScroll: true });
              if (document.activeElement === control) event.preventDefault();
            }
          }}
          onOpenAutoFocus={(event) => {
            if (cancelButton.current) {
              event.preventDefault();
              cancelButton.current.focus({ preventScroll: true });
            }
          }}
        >
          <DialogTitle>{t("smartAssistant.title")}</DialogTitle>
          <DialogDescription>
            {t("smartAssistant.disableHint")}
          </DialogDescription>
          <div className="flex flex-wrap justify-end gap-2">
            <Button
              ref={cancelButton}
              className="h-auto min-h-9 max-w-full whitespace-normal py-2 leading-snug [overflow-wrap:anywhere]"
              variant="outline"
              onClick={() => setConfirmDisable(false)}
            >
              {t("common.cancel")}
            </Button>
            <Button
              className="h-auto min-h-9 max-w-full whitespace-normal py-2 leading-snug [overflow-wrap:anywhere]"
              variant="destructive"
              disabled={saving}
              onClick={() => {
                setConfirmDisable(false);
                setExternalSelectionEnabled(false);
                setSelectionEnabled(false);
              }}
            >
              {t("smartAssistant.disable")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    </>
  );
}
