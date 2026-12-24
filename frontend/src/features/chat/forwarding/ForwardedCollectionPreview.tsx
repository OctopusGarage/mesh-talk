import { ChevronRight, MessagesSquare } from "lucide-react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import type { ChatMessage } from "@/store/chat";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";

type Collection = NonNullable<ChatMessage["forwarded"]>;

export function ForwardedCollectionPreview({
  collection,
}: {
  collection: Collection;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <button
          type="button"
          data-testid="forwarded-collection-open"
          className="mt-2 flex w-[min(20rem,calc(100vw-6rem))] min-w-0 items-center gap-3 rounded-xl border border-primary/20 bg-[#f1ddd1] p-3 text-left shadow-sm transition-colors hover:bg-[#ead1c3]"
        >
          <MessagesSquare className="h-6 w-6 shrink-0 text-primary" />
          <span className="min-w-0 flex-1">
            <span className="block truncate text-sm font-medium">
              {t("messageForwarding.recordTitle")}
            </span>
            <span className="block truncate text-xs text-muted-foreground">
              {t("messageForwarding.mergedCardHint")} ·{" "}
              {t("messageForwarding.recordTitle")}
            </span>
          </span>
          <ChevronRight className="h-4 w-4 shrink-0 text-muted-foreground" />
        </button>
      </DialogTrigger>
      <DialogContent frame="browser" className="min-w-0 overflow-x-hidden">
        <DialogHeader>
          <DialogTitle>{t("messageForwarding.recordTitle")}</DialogTitle>
          <DialogDescription>
            {t("messageForwarding.recordDescription")}
          </DialogDescription>
        </DialogHeader>
        <ol
          className="max-h-[60vh] divide-y overflow-y-auto"
          data-testid="forwarded-collection-messages"
        >
          {collection.messages.map((item, index) => (
            <li
              key={`${item.sender_id}-${index}`}
              className="min-w-0 py-3 first:pt-0"
            >
              <div className="mb-1 flex items-baseline gap-3">
                <span className="break-words text-sm font-medium">
                  {item.sender_name}
                </span>
                <time className="text-xs text-muted-foreground">
                  {new Date(item.wall_clock).toLocaleString()}
                </time>
              </div>
              <p className="whitespace-pre-wrap break-words text-sm">
                {item.text || item.sticker || item.attachment?.name || "[消息]"}
              </p>
            </li>
          ))}
        </ol>
      </DialogContent>
    </Dialog>
  );
}
