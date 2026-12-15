import { useTranslation } from "react-i18next";
import { featureStages, type EarlyFeature } from "./featureStages";

export function FeatureStage({
  feature,
  compact = false,
}: {
  feature: EarlyFeature;
  compact?: boolean;
}) {
  const { t } = useTranslation();
  const { stage } = featureStages[feature];
  return (
    <span
      aria-hidden={compact || undefined}
      title={t("earlyAccess." + stage + "Hint")}
      className={
        compact
          ? "ms-auto text-[11px] font-medium text-muted-foreground"
          : "rounded-md bg-muted px-2 py-1 text-xs font-medium text-muted-foreground"
      }
    >
      {t("earlyAccess." + stage)}
    </span>
  );
}
