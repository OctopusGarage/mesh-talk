import { Eye, FlaskConical, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, type ButtonProps } from "@/components/ui/button";
import { DialogTrigger } from "@/components/ui/dialog";
import { ControlHint } from "@/components/ui/control-hint";
import { featureStages, type EarlyFeature } from "./featureStages";

const marks = { experimental: FlaskConical, preview: Eye };

export function FeatureStage({ feature }: { feature: EarlyFeature }) {
  const stage = featureStages[feature].stage;
  const Mark = marks[stage];
  return (
    <Mark
      aria-hidden="true"
      data-stage={stage}
      strokeWidth={1.75}
      className="size-3.5! shrink-0 text-muted-foreground group-hover:text-foreground group-focus-visible:text-foreground"
    />
  );
}

export function useStageHint(feature: EarlyFeature) {
  const { t } = useTranslation();
  const { stage } = featureStages[feature];
  const label = t("earlyAccess." + stage);
  const hint = t("earlyAccess." + stage + "Hint");
  return {
    label,
    hint,
    content: (
      <>
        <strong className="block font-medium">{label}</strong>
        <span className="text-muted-foreground">{hint}</span>
      </>
    ),
  };
}

export function FeatureTrigger({
  feature,
  icon: Icon,
  disabled,
  ...props
}: ButtonProps & { feature: EarlyFeature; icon: LucideIcon }) {
  const { t } = useTranslation();
  const { label, content } = useStageHint(feature);
  return (
    <ControlHint
      content={
        <>
          <span className="block font-semibold">
            {t(featureStages[feature].title)}
          </span>
          {content}
        </>
      }
      side="top"
    >
      <DialogTrigger
        asChild
        onClick={disabled ? (event) => event.preventDefault() : undefined}
      >
        <Button
          {...(disabled ? {} : props)}
          aria-disabled={disabled}
          variant="ghost"
          aria-label={t(featureStages[feature].title)}
          aria-description={label}
          className="sidebar-shortcut group"
        >
          <Icon aria-hidden="true" />
          <span className="max-w-full truncate">
            {t(
              feature === "moments"
                ? "moments.title"
                : feature === "drive"
                  ? "sidebar.driveShortcut"
                  : "sidebar.nearbyShortcut",
            )}
          </span>
        </Button>
      </DialogTrigger>
    </ControlHint>
  );
}

export function RemoteViewStage() {
  const { label, hint } = useStageHint("remoteControl");
  return (
    <span
      className="inline-flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground"
      title={hint}
    >
      <FeatureStage feature="remoteControl" />
      {label}
    </span>
  );
}
