import { useState } from "react";
import { Dialog } from "@/components/ui/dialog";
import { deferredView } from "../deferredView";
import { Images } from "lucide-react";
import { FeatureTrigger } from "../FeatureStage";
const MomentsContents = deferredView(
  async () => (await import("./MomentsContents")).default,
  "reader",
  "trigger",
);
export function MomentsDialog({ ready }: { ready: boolean }) {
  const [open, setOpen] = useState(false);
  // Sidebar keys this owner by user, session generation and runtime. Keep
  // unfinished content only for this session, including transient closes.
  const [text, setText] = useState("");
  const [images, setImages] = useState<string[]>([]);
  if (!ready && open) setOpen(false);
  return (
    <Dialog open={open && ready} onOpenChange={setOpen}>
      <FeatureTrigger
        feature="moments"
        icon={Images}
        disabled={!ready}
        {...MomentsContents.intent}
      />
      {open && ready && (
        <MomentsContents
          text={text}
          images={images}
          setText={(value) =>
            setText((current) => (current === text ? value : current))
          }
          setImages={(value) =>
            setImages((current) => (current === images ? value : current))
          }
          cancelLoad={() => setOpen(false)}
        />
      )}
    </Dialog>
  );
}
