import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { useState, useRef } from "react";
import { Button } from "@/components/ui/button";
import {
  defaultFeatures,
  readFeatures,
  disabledFeatures,
  type OptionalFeatures,
} from "@/lib/types";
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
  const features = readFeatures(s?.optional_features);
  const initiator = useRef<HTMLElement | null>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const [pending, setPending] = useState<OptionalFeatures>();
  const saveFeatures = async (next: OptionalFeatures) => {
    if (await c.update({ optional_features: next }, "general"))
      setPending(undefined);
  };
  const change = (next: OptionalFeatures) => {
    initiator.current =
      document.activeElement instanceof HTMLElement
        ? document.activeElement
        : null;
    c.clearError("general");
    if (!next.drive) next.driveSharing = false;
    if (
      earlyAccessTargets.some(
        ({ feature }) => features[feature] && !next[feature],
      ) ||
      (!features.driveSharing && next.driveSharing)
    )
      setPending(next);
    else saveFeatures(next);
  };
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
          {c.autostartError && (
            <div
              role="alert"
              className="flex flex-wrap items-center gap-2 text-xs"
            >
              {t("settings.loadFailed", { error: c.autostartError })}
              <Button
                size="sm"
                variant="outline"
                disabled={c.saving}
                onClick={c.reload}
              >
                {t("common.retry")}
              </Button>
            </div>
          )}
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
              ref={heading}
              id="setting-early-access"
              tabIndex={-1}
              className="text-sm font-semibold"
            >
              {t("earlyAccess.title")}
            </h3>
            <p className="text-xs text-muted-foreground">
              {t("earlyAccess.local")}
            </p>
            <ul className="divide-y">
              {earlyAccessTargets.map((target) => (
                <EarlyAccessRow
                  key={target.feature}
                  {...target}
                  features={features}
                  disabled={c.saving}
                  change={change}
                />
              ))}
            </ul>
            {pending && (
              <Dialog
                open
                onOpenChange={(open) => {
                  if (!open && !c.saving) setPending(undefined);
                }}
              >
                <DialogContent
                  closeDisabled={c.saving}
                  aria-busy={c.saving}
                  onCloseAutoFocus={(event) => {
                    if (!heading.current?.isConnected) return;
                    event.preventDefault();
                    const target = initiator.current;
                    (target?.isConnected &&
                    target !== document.body &&
                    !target.matches(":disabled")
                      ? target
                      : heading.current
                    ).focus();
                  }}
                >
                  <DialogTitle>
                    {!features.driveSharing && pending.driveSharing
                      ? t("earlyAccess.sharing")
                      : t("earlyAccess.title")}
                  </DialogTitle>
                  <DialogDescription>
                    {!features.driveSharing && pending.driveSharing
                      ? t("earlyAccess.resume")
                      : t("earlyAccess.warning")}
                  </DialogDescription>
                  {[false, true].map((on) => {
                    const names = earlyAccessTargets
                      .filter(
                        ({ feature }) =>
                          features[feature] !== pending[feature] &&
                          pending[feature] === on,
                      )
                      .map(({ entry }) => t(entry.title));
                    return names.length ? (
                      <p key={String(on)} className="text-sm">
                        <strong>
                          {t(on ? "translation.on" : "translation.off")}
                        </strong>{" "}
                        · {names.join(" · ")}
                      </p>
                    ) : null;
                  })}
                  {c.errors.general?.kind === "save" && (
                    <p role="alert">
                      {t("settings.saveFailed", {
                        error: c.errors.general.detail,
                      })}
                    </p>
                  )}
                  <div className="flex flex-wrap gap-2">
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={c.saving}
                      onClick={() => setPending(undefined)}
                    >
                      {t("common.cancel")}
                    </Button>
                    <Button
                      size="sm"
                      disabled={c.saving}
                      onClick={() => saveFeatures(pending)}
                    >
                      <span role="status">
                        {t(
                          c.saving
                            ? "settings.saving"
                            : !features.driveSharing && pending.driveSharing
                              ? "earlyAccess.sharing"
                              : "common.save",
                        )}
                      </span>
                    </Button>
                  </div>
                </DialogContent>
              </Dialog>
            )}
            <div className="flex flex-wrap gap-2">
              <Button
                size="sm"
                variant="outline"
                disabled={
                  c.saving ||
                  !earlyAccessTargets.some(({ feature }) => features[feature])
                }
                onClick={() => change({ ...disabledFeatures })}
              >
                {t("earlyAccess.off")}
              </Button>
              <Button
                size="sm"
                variant="ghost"
                disabled={
                  c.saving ||
                  earlyAccessTargets.every(
                    ({ feature }) =>
                      features[feature] === defaultFeatures[feature],
                  )
                }
                onClick={() =>
                  change({
                    ...defaultFeatures,
                    driveSharing: features.driveSharing,
                  })
                }
              >
                {t("earlyAccess.reset")}
              </Button>
            </div>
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
  features,
  disabled,
  change,
}: (typeof earlyAccessTargets)[number] & {
  features: OptionalFeatures;
  disabled: boolean;
  change: (next: OptionalFeatures) => void;
}) {
  const { t } = useTranslation();
  const { label, hint, content } = useStageHint(feature);
  return (
    <ControlHint content={content}>
      <li
        id={id}
        tabIndex={-1}
        aria-description={label + " · " + hint}
        className="group scroll-mt-3 py-3"
      >
        <div className="flex items-center gap-2 text-sm font-medium">
          <FeatureStage feature={feature} />
          <span className="min-w-0 break-words" title={t(entry.title)}>
            {t(entry.title)}
          </span>
          <span className="ms-auto" />
          <Switch
            aria-label={t(entry.title)}
            aria-description={[
              label,
              hint,
              t("earlyAccess." + entry.availability),
              t(entry.detail),
            ].join(" · ")}
            checked={features[feature]}
            disabled={disabled}
            onCheckedChange={(on) => change({ ...features, [feature]: on })}
          />
        </div>
        <p className="ms-[1.375rem] mt-1 text-xs leading-relaxed text-muted-foreground">
          {feature === "forum" &&
            t("earlyAccess.forumAlias") !== t(entry.title) &&
            t("earlyAccess.forumAlias") + " · "}
          {t("earlyAccess." + entry.availability)} · {t(entry.detail)}
          <span className="hidden group-focus-within:block [@media(hover:none)]:block">
            {label} · {hint}
          </span>
        </p>
        {feature === "drive" && features.drive && (
          <div className="ms-[1.375rem] mt-2 flex items-center justify-between gap-2 text-xs">
            {t("earlyAccess.sharing")}
            <Switch
              aria-label={t("earlyAccess.sharing")}
              aria-description={
                features.driveSharing ? undefined : t("earlyAccess.resume")
              }
              disabled={disabled}
              checked={features.driveSharing}
              onCheckedChange={(on) =>
                change({ ...features, driveSharing: on })
              }
            />
          </div>
        )}
      </li>
    </ControlHint>
  );
}
