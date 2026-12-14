import { stageDescription } from "../featureStages";
import { FeatureStage } from "../FeatureStage";
import { DrivePlacement } from "./drivePlacement";
import { deferredView } from "../deferredView";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { HardDrive } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { useChat } from "@/store/chat";
import type { AccountInfo, ChannelInfo } from "@/lib/types";

const Contents = deferredView(
  async () => (await import("./DriveContents")).default,
);

interface Props {
  owner: string;
  accounts: AccountInfo[];
  channels: ChannelInfo[];
}
export function DriveDialog(props: Props) {
  const { t } = useTranslation();
  const ready = useChat((s) => s.ready);
  const [uploading, setUploading] = useState<string>();
  const [placement] = useState(() => new DrivePlacement(setUploading));
  const [visible, show] = useState(false);
  return (
    <Dialog open={visible} onOpenChange={show}>
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          disabled={!ready}
          {...Contents.intent}
          {...stageDescription("drive", t)}
          className="h-auto min-h-8 w-full min-w-0 justify-start gap-2.5 whitespace-normal px-2 py-1.5 text-start text-[13px] leading-5"
        >
          <HardDrive className="size-4" />
          <span>{t("meshDrive.title")}</span>
          <FeatureStage feature="drive" compact />
        </Button>
      </DialogTrigger>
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
