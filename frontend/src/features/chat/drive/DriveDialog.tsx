import { FeatureTrigger } from "../FeatureStage";
import { DrivePlacement } from "./drivePlacement";
import { deferredView } from "../deferredView";
import { useState } from "react";
import { HardDrive } from "lucide-react";
import { Dialog } from "@/components/ui/dialog";
import { useChat } from "@/store/chat";
import type { AccountInfo, ChannelInfo } from "@/lib/types";

const Contents = deferredView(
  async () => (await import("./DriveContents")).default,
  "workspace",
  "trigger",
);

interface Props {
  owner: string;
  accounts: AccountInfo[];
  channels: ChannelInfo[];
}
export function DriveDialog(props: Props) {
  const ready = useChat((s) => s.ready);
  const [uploading, setUploading] = useState<string>();
  const [placement] = useState(() => new DrivePlacement(setUploading));
  const [visible, show] = useState(false);
  return (
    <Dialog open={visible} onOpenChange={show}>
      <FeatureTrigger
        feature="drive"
        icon={HardDrive}
        disabled={!ready}
        {...Contents.intent}
      />
      {visible && (
        <Contents
          {...props}
          cancelLoad={() => show(false)}
          placement={placement}
          uploading={uploading}
        />
      )}
    </Dialog>
  );
}
