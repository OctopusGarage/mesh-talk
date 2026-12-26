import { FeatureTrigger } from "../FeatureStage";
import type { NameDrafts } from "./DriveContents";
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
  return <OwnerDialog key={props.owner} {...props} />;
}
function OwnerDialog(props: Props) {
  const [drafts] = useState<NameDrafts>(() => new Map());
  const ready = useChat((s) => s.ready);
  const [uploading, setUploading] = useState<string>();
  const [placement] = useState(() => new DrivePlacement(setUploading));
  const [locked, lock] = useState(false);
  const [visible, show] = useState(false);
  return (
    <Dialog
      open={visible}
      onOpenChange={(next) => {
        if (next || !locked) show(next);
      }}
    >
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
          drafts={drafts}
          onBusy={lock}
          placement={placement}
          uploading={uploading}
        />
      )}
    </Dialog>
  );
}
