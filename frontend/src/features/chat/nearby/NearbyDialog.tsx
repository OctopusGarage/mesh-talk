import { useState } from "react";
import { Dialog } from "@/components/ui/dialog";
import { deferredView } from "../deferredView";
import { Radio } from "lucide-react";
import { FeatureTrigger } from "../FeatureStage";
const NearbyContents = deferredView(
  async () => (await import("./NearbyContents")).default,
  "reader",
);
export function NearbyDialog({ ready }: { ready: boolean }) {
  const [open, setOpen] = useState(false);
  const [attempt, retry] = useState(0);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <FeatureTrigger
        feature="forum"
        icon={Radio}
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
