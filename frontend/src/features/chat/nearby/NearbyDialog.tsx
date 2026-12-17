import { useState } from "react";
import { Dialog } from "@/components/ui/dialog";
import { deferredView } from "../deferredView";
import { Radar } from "lucide-react";
import { FeatureTrigger } from "../FeatureStage";
const NearbyContents = deferredView(
  async () => (await import("./NearbyContents")).default,
  "reader",
  "trigger",
);
export function NearbyDialog({ ready }: { ready: boolean }) {
  const [open, setOpen] = useState(false);
  const [attempt, retry] = useState(0);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <FeatureTrigger
        feature="forum"
        icon={Radar}
        disabled={!ready}
        {...NearbyContents.intent}
      />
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
