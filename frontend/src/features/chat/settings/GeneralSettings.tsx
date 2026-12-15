import { FeatureStage } from "../FeatureStage";
import { earlyAccessTargets } from "./model";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { MinusSquare, Rocket } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { SettingsRow } from "./primitives";
import type { SettingsController } from "./useSettingsController";
export function GeneralSettings({
  controller: c,
}: {
  controller: SettingsController;
}) {
  const { t } = useTranslation();
  const appName = useAppDisplayName();
  const s = c.settings;
  return (
    <>
      {s && (
        <>
          <SettingsRow
            id="setting-launch-at-login"
            icon={<Rocket className="h-4 w-4" />}
            title={t("settings.launchAtLogin")}
            desc={t("settings.launchAtLoginDesc", { appName })}
            control={
              <Switch
                id="setting-launch-at-login"
                checked={c.autostart.on}
                disabled={c.saving || !c.autostart.loaded}
                onCheckedChange={(on) => void c.setAutostartEnabled(on)}
              />
            }
          />
          <SettingsRow
            id="setting-close-to-tray"
            icon={<MinusSquare className="h-4 w-4" />}
            title={t("settings.closeToTray")}
            desc={t("settings.closeToTrayDesc")}
            control={
              <Switch
                id="setting-close-to-tray"
                checked={s.minimize_to_tray}
                disabled={c.saving}
                onCheckedChange={(on) =>
                  void c.update({ minimize_to_tray: on }, "general")
                }
              />
            }
          />
          <section
            className="mt-5 border-t pt-4"
            aria-labelledby="setting-early-access"
          >
            <h3
              id="setting-early-access"
              tabIndex={-1}
              className="text-sm font-semibold"
            >
              {t("earlyAccess.title")}
            </h3>
            <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
              {t("earlyAccess.experimentalHint")} {t("earlyAccess.previewHint")}
            </p>
            <ul className="divide-y">
              {earlyAccessTargets.map(({ feature, id, entry }) => (
                <li
                  key={feature}
                  id={id}
                  tabIndex={-1}
                  className="scroll-mt-3 py-3"
                >
                  <div className="flex flex-wrap items-center gap-2 text-sm font-medium">
                    {t(entry.title)}
                    <FeatureStage feature={feature} />
                  </div>
                  <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
                    {t("earlyAccess." + entry.availability)} · {t(entry.detail)}
                  </p>
                </li>
              ))}
            </ul>
          </section>
        </>
      )}
    </>
  );
}
