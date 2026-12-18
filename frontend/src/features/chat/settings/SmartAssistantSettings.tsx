import { useEffect, useState } from "react";
import { Play } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import {
  isExternalSelectionEnabled,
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

  useEffect(() => watchExternalSelectionEnabled(setSelectionEnabled), []);
  useEffect(() => {
    if (!selectionEnabled) return;
    return watchSelectionOverlayPermission();
  }, [selectionEnabled]);

  return (
    <SettingsRow
      id="setting-external-selection-tool"
      icon={<Play className="h-4 w-4" />}
      title={t("smartAssistant.title")}
      desc={
        <div className="space-y-2">
          <p>{t("smartAssistant.description")}</p>
          {selectionEnabled && (
            <SelectionOverlayPermissionHelp
              onGranted={() => {
                if (!isExternalSelectionEnabled())
                  setExternalSelectionEnabled(true);
              }}
            />
          )}
        </div>
      }
      control={
        <Switch
          id="setting-external-selection-tool"
          checked={selectionEnabled}
          disabled={saving}
          onCheckedChange={(on) => {
            setExternalSelectionEnabled(on);
            setSelectionEnabled(on);
          }}
        />
      }
      controlAlignment="start"
    />
  );
}
