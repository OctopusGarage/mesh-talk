import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { deferredView } from "../deferredView";
import { Radio } from "lucide-react";
import { stageDescription } from "../featureStages";
import { FeatureStage } from "../FeatureStage";
const NearbyContents = deferredView(
  async () => (await import("./NearbyContents")).default,
);
export function NearbyDialog({ ready }: { ready: boolean }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const [attempt, retry] = useState(0);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button
          {...NearbyContents.intent}
          variant="ghost"
          disabled={!ready}
          className="h-auto min-h-8 w-full min-w-0 justify-start gap-2.5 whitespace-normal px-2 py-1.5 text-start text-[13px] leading-5"
          {...stageDescription("forum", t)}
        >
          <Radio className="h-4 w-4" aria-hidden="true" />
          <span>{t("nearby.title")}</span>
          <FeatureStage feature="forum" compact />
        </Button>
      </DialogTrigger>
      {open && ready && (
        <NearbyContents
          cancelLoad={() => setOpen(false)}
          key={attempt}
          onRetry={() => retry((value) => value + 1)}
        />
      )}
    </Dialog>
  );
}
