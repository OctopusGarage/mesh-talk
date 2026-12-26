import { Slot } from "@radix-ui/react-slot";
import { Eye, FlaskConical, type LucideIcon } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button, type ButtonProps } from "@/components/ui/button";
import { DialogTrigger } from "@/components/ui/dialog";
import { ControlHint } from "@/components/ui/control-hint";
import { featureStages, type EarlyFeature } from "./featureStages";

const marks = { experimental: FlaskConical, preview: Eye };

export function FeatureStage({
  feature,
  badge = false,
}: {
  feature: EarlyFeature;
  badge?: boolean;
}) {
  const stage = featureStages[feature].stage;
  const Mark = marks[stage];
  return (
    <Mark
      aria-hidden="true"
      data-stage={stage}
      strokeWidth={badge ? 2.6 : 1.75}
      className={
        badge
          ? "pointer-events-none absolute -right-2 -top-1 size-2.5! text-muted-foreground"
          : "size-3.5! shrink-0 text-muted-foreground group-hover:text-foreground group-focus-visible:text-foreground"
      }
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
  const title = t(
    feature === "forum"
      ? "earlyAccess.forumAlias"
      : featureStages[feature].title,
  );
  const Trigger = feature === "forum" || props.onClick ? Slot : DialogTrigger;
  return (
    <ControlHint
      content={
        <>
          <span className="block font-semibold">{title}</span>
          {disabled && (
            <span className="block">{t("sidebar.nodeUnavailable")}</span>
          )}
          {content}
        </>
      }
      side={"data-tool" in props ? "right" : "top"}
    >
      <Trigger
        {...(Trigger === Slot ? {} : { asChild: true })}
        onClick={disabled ? (event) => event.preventDefault() : undefined}
      >
        <Button
          {...(disabled ? {} : props)}
          aria-disabled={disabled}
          variant="ghost"
          aria-label={title}
          aria-description={
            disabled ? [label, t("sidebar.nodeUnavailable")].join(" · ") : label
          }
          className="sidebar-shortcut group"
        >
          <span className="sidebar-shortcut-icon relative inline-flex">
            <Icon aria-hidden="true" />
            <FeatureStage feature={feature} badge />
          </span>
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
      </Trigger>
    </ControlHint>
  );
}

export function RemoteViewStage() {
  const { label, hint, content } = useStageHint("remoteControl");
  return (
    <ControlHint content={content}>
      <span
        tabIndex={0}
        className="inline-flex shrink-0 items-center gap-1 text-xs font-normal text-muted-foreground"
        aria-description={hint}
      >
        <FeatureStage feature="remoteControl" />
        {label}
      </span>
    </ControlHint>
  );
}
