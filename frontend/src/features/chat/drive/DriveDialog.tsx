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
  const [visible, show] = useState(false);
  return (
    <Dialog open={visible} onOpenChange={show}>
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          disabled={!ready}
          className="mt-2 w-full justify-start gap-2 text-[13px]"
        >
          <HardDrive className="size-4" />
          {t("meshDrive.title")}
        </Button>
      </DialogTrigger>
      {visible && (
        <Suspense
          fallback={<span role="status">{t("meshDrive.loading")}</span>}
        >
          <Contents {...props} />
        </Suspense>
      )}
    </Dialog>
  );
}
