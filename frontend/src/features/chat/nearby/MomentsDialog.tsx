import { useState } from "react";
import { Dialog } from "@/components/ui/dialog";
import { deferredView } from "../deferredView";
import { Images } from "lucide-react";
import { FeatureTrigger } from "../FeatureStage";
const MomentsContents = deferredView(
  async () => (await import("./MomentsContents")).default,
  "reader",
);
export function MomentsDialog({ ready }: { ready: boolean }) {
  const [open, setOpen] = useState(false);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <FeatureTrigger
        feature="moments"
        icon={Images}
        disabled={!ready}
        {...MomentsContents.intent}
      />
      {open && ready && <MomentsContents cancelLoad={() => setOpen(false)} />}
    </Dialog>
  );
}
