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
  ...props
}: ButtonProps & { feature: EarlyFeature; icon: LucideIcon }) {
  const { t } = useTranslation();
  const { label, content } = useStageHint(feature);
  return (
    <ControlHint content={content} side="right">
      <DialogTrigger asChild>
        <Button
          {...props}
          variant="ghost"
          aria-description={label}
          className="group @container h-auto min-h-8 w-full min-w-0 justify-start gap-1 ps-2 pe-1.5 py-1.5 text-start text-[13px] leading-5"
        >
          <Icon aria-hidden="true" className="me-1.5" />
          <span className="me-auto truncate @max-[13rem]:text-xs @max-[13rem]:leading-5">
            {t(featureStages[feature].title)}
          </span>
          <FeatureStage feature={feature} />
        </Button>
      </DialogTrigger>
    </ControlHint>
  );
}
