import { useId, useState } from "react";
import {
  Check,
  LoaderCircle,
  ChevronDown,
  Grid2X2,
  Upload,
  RotateCcw,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Logo } from "@/components/Logo";
import type { AppIconController } from "./useAppIconSettings";
import { AppIconMarketplace } from "./AppIconMarketplace";
import classic from "@/assets/default-icons/classic.png";
import glacier from "@/assets/default-icons/glacier.png";

import aurora from "@/assets/default-icons/aurora.png";
import graphite from "@/assets/default-icons/graphite.png";
import sorbet from "@/assets/default-icons/sorbet.png";
import pine from "@/assets/default-icons/pine.png";
import pearl from "@/assets/default-icons/pearl.png";

const presets = [
  { preset: "classic", icon: classic, label: "settings.defaultIconClassic" },
  { preset: "glacier", icon: glacier, label: "settings.defaultIconGlacier" },
  { preset: "aurora", icon: aurora, label: "settings.defaultIconAurora" },
  { preset: "graphite", icon: graphite, label: "settings.defaultIconGraphite" },
  { preset: "sorbet", icon: sorbet, label: "settings.defaultIconSorbet" },
  { preset: "pearl", icon: pearl, label: "settings.defaultIconPearl" },
  { preset: "pine", icon: pine, label: "settings.defaultIconPine" },
] as const;

const buttonClass =
  "inline-flex min-h-8 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-45";

function IconFeedback({
  feedback,
}: {
  feedback: AppIconController["feedback"];
}) {
  const { t } = useTranslation();
  if (!feedback) return null;
  return (
    <p
      role={feedback.failed ? "alert" : "status"}
      className={
        feedback.failed
          ? "px-4 pb-3 text-xs text-destructive"
          : "px-4 pb-3 text-xs text-muted-foreground"
      }
    >
      {t(feedback.message)}
    </p>
  );
}

export function AppIconMarketplacePanel({
  controller,
}: {
  controller: AppIconController;
}) {
  return (
    <>
      <AppIconMarketplace
        busy={controller.busy}
        onApply={(theme) => void controller.change(theme, true)}
      />
      {controller.feedback?.marketplace && (
        <IconFeedback feedback={controller.feedback} />
      )}
    </>
  );
}

export function AppIconSettings({
  controller,
  onBrowse,
}: {
  controller: AppIconController;
  onBrowse: () => void;
}) {
  const { t } = useTranslation();
  const {
    surface,
    presentation,
    busy,
    feedback,
    pendingPreset,
    change,
    chooseDefault,
    createShortcut,
  } = controller;
  const [expanded, setExpanded] = useState(false);
  const id = useId();
  if (!surface) return null;
  const icon = presentation?.desktop ?? presentation?.brand;
  const preset = presets.find(
    (item) => item.preset === presentation?.defaultPreset,
  );
  const presetName = preset ? t(preset.label) : undefined;
  const activeName = presentation?.customized
    ? t("settings.appIconCustom")
    : (presetName ?? t("settings.defaultAppIcon"));
  return (
    <section
      id="setting-app-icon"
      tabIndex={-1}
      aria-labelledby={id + "-title"}
      className="border-b py-3"
    >
      <div className="flex items-center gap-3">
        {icon ? (
          <img
            src={`data:image/png;base64,${icon}`}
            alt=""
            width={40}
            height={40}
            className="size-10 shrink-0 object-contain"
          />
        ) : (
          <Logo size={40} tile />
        )}
        <div className="min-w-0 flex-1">
          <h3 id={id + "-title"} className="text-sm font-medium">
            {t("settings.appIcon")}
          </h3>
          {presentation && (
            <p className="mt-0.5 text-xs text-muted-foreground">{activeName}</p>
          )}
        </div>
        <button
          type="button"
          className={buttonClass}
          aria-expanded={expanded}
          aria-controls={id}
          onClick={() => setExpanded(!expanded)}
        >
          {t(expanded ? "common.close" : "settings.appIconChange")}
          <ChevronDown
            aria-hidden="true"
            className={expanded ? "size-3.5 rotate-180" : "size-3.5"}
          />
        </button>
      </div>
      {expanded && (
        <div id={id} className="mt-3 rounded-xl border bg-card pt-3">
          <p className="mx-4 mb-3 text-xs text-muted-foreground">
            {t(
              surface === "tray"
                ? "settings.appIconTrayDesc"
                : surface === "dock"
                  ? "settings.appIconDockDesc"
                  : "settings.appIconShortcutDesc",
            )}
          </p>
          {surface === "dock" && presentation?.defaultPreset && (
            <fieldset className="@container mx-4 mb-4 min-w-0" disabled={busy}>
              <legend className="mb-2 text-xs font-medium">
                {t(
                  presentation.customized
                    ? "settings.appIconFallback"
                    : "settings.defaultAppIcon",
                )}
              </legend>
              <div className="grid grid-cols-2 gap-1.5 @min-[19rem]:grid-cols-4 @min-[34rem]:grid-cols-7">
                {presets.map(({ preset, icon, label }) => (
                  <button
                    key={preset}
                    type="button"
                    aria-pressed={presentation.defaultPreset === preset}
                    aria-busy={pendingPreset === preset}
                    className="group relative flex min-w-0 flex-col items-center gap-1.5 rounded-xl border bg-muted/30 px-1 pb-2 pt-3 [overflow-wrap:anywhere] text-xs font-medium transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-primary aria-pressed:border-primary aria-pressed:bg-accent motion-reduce:transition-none"
                    onClick={() => void chooseDefault(preset)}
                  >
                    <img
                      className="drop-shadow-sm motion-safe:transition-transform motion-safe:duration-200 motion-safe:group-hover:-translate-y-0.5"
                      src={icon}
                      alt=""
                      width={48}
                      height={48}
                    />
                    {pendingPreset === preset && (
                      <LoaderCircle
                        aria-hidden="true"
                        className="absolute right-1 top-1 size-3 text-primary motion-safe:animate-spin"
                      />
                    )}
                    {presentation.defaultPreset === preset && (
                      <Check
                        aria-hidden="true"
                        className="absolute right-1 top-1 size-3 text-primary"
                      />
                    )}
                    {t(label)}
                  </button>
                ))}
              </div>
            </fieldset>
          )}
          <div className="flex flex-wrap items-center gap-1 px-4 pb-4">
            <button
              type="button"
              className="inline-flex min-h-8 items-center gap-2 rounded-md bg-secondary px-3 text-xs font-semibold text-secondary-foreground hover:bg-accent"
              onClick={onBrowse}
            >
              <Grid2X2 className="size-3.5" aria-hidden="true" />
              {t("settings.appIconMarketplaceOpen")}
            </button>
            <label
              className={`${buttonClass} cursor-pointer has-[:focus-visible]:ring-2 has-[:focus-visible]:ring-ring`}
            >
              <Upload aria-hidden="true" className="size-3.5" />
              {t("settings.appIconImport")}
              <input
                className="sr-only"
                type="file"
                accept="image/png,.png"
                disabled={busy}
                aria-label={t("settings.appIconImport")}
                onChange={(event) => {
                  const file = event.currentTarget.files?.[0];
                  event.currentTarget.value = "";
                  if (file) void change(file);
                }}
              />
            </label>
            {presentation?.customized && (
              <button
                type="button"
                className={buttonClass}
                disabled={busy}
                onClick={() => void change()}
              >
                <RotateCcw aria-hidden="true" className="size-3.5" />
                {presetName
                  ? t("settings.appIconUsePreset", { name: presetName })
                  : t("settings.appIconReset")}
              </button>
            )}
            {surface === "shortcut" && (
              <button
                type="button"
                className={buttonClass}
                disabled={busy}
                onClick={() => void createShortcut()}
              >
                {t("settings.appIconShortcut")}
              </button>
            )}
          </div>
        </div>
      )}
      {!feedback?.marketplace && <IconFeedback feedback={feedback} />}
    </section>
  );
}
