import { ControlHint } from "@/components/ui/control-hint";
import { FeatureStage, useStageHint } from "../FeatureStage";
import { earlyAccessTargets } from "./model";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { isMacOverlay } from "@/lib/platform";
import { useSpeechReadiness } from "../useSpeechReadiness";
import { SpeechOptions, SpeechSetup } from "../SpeechSetup";
import { Mic, Languages, MinusSquare, Rocket } from "lucide-react";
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
  const language = s?.speech_language || "system";
  const readiness = useSpeechReadiness(!!s && isMacOverlay(), language);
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
          {isMacOverlay() && (
            <>
              <SettingsRow
                id="setting-speech-auto"
                icon={<Mic className="size-4" />}
                title={t("voiceCapture.auto")}
                desc={t("voiceCapture.notice")}
                control={
                  <Switch
                    id="setting-speech-auto"
                    disabled={c.saving}
                    checked={s.speech_auto_transcribe ?? !!s.speech_language}
                    onCheckedChange={(on) =>
                      void c.update({ speech_auto_transcribe: on }, "general")
                    }
                  />
                }
              />
              <SettingsRow
                id="setting-speech-language"
                icon={<Languages className="size-4" />}
                title={t("voiceCapture.language")}
                desc={t("voiceCapture.languageHint")}
                control={
                  <select
                    id="setting-speech-language"
                    className="max-w-40 rounded-md border bg-background px-2 py-1 text-sm"
                    disabled={c.saving}
                    value={s.speech_language || "system"}
                    onChange={(e) =>
                      void c.update(
                        {
                          speech_language: e.target.value,
                          speech_auto_transcribe:
                            s.speech_auto_transcribe ?? !!s.speech_language,
                        },
                        "general",
                      )
                    }
                  >
                    <SpeechOptions report={readiness.report} />
                  </select>
                }
              />
              <SpeechSetup
                key={language}
                settings
                readiness={readiness}
                language={language}
              />
            </>
          )}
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
            <ul className="divide-y">
              {earlyAccessTargets.map((target) => (
                <EarlyAccessRow key={target.feature} {...target} />
              ))}
            </ul>
          </section>
        </>
      )}
    </>
  );
}

function EarlyAccessRow({
  feature,
  id,
  entry,
}: (typeof earlyAccessTargets)[number]) {
  const { t } = useTranslation();
  const { label, hint, content } = useStageHint(feature);
  return (
    <ControlHint content={content}>
      <li
        id={id}
        tabIndex={0}
        aria-description={label + " · " + hint}
        className="group scroll-mt-3 py-3"
      >
        <div className="flex items-center gap-2 text-sm font-medium">
          <FeatureStage feature={feature} />
          {t(entry.title)}
        </div>
        <p className="ms-[1.375rem] mt-1 text-xs leading-relaxed text-muted-foreground">
          {t("earlyAccess." + entry.availability)} · {t(entry.detail)}
          <span className="hidden [@media(hover:none)]:block">
            {label} · {hint}
          </span>
        </p>
      </li>
    </ControlHint>
  );
}
