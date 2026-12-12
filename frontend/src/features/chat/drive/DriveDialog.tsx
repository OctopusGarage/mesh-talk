import { DrivePlacement } from "./drivePlacement";
import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import { HardDrive } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { useChat } from "@/store/chat";
import type { AccountInfo, ChannelInfo } from "@/lib/types";

const Contents = lazy(() => import("./DriveContents"));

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
          title={t("meshDrive.title")}
          className="mt-2 min-w-0 justify-start gap-2 px-2 text-[13px]"
        >
          <HardDrive className="size-4" />
          <span className="truncate">{t("meshDrive.title")}</span>
        </Button>
      </DialogTrigger>
      {visible && (
        <Suspense
          fallback={<span role="status">{t("meshDrive.loading")}</span>}
        >
          <Contents {...props} placement={placement} uploading={uploading} />
        </Suspense>
      )}
    </Dialog>
  );
}
