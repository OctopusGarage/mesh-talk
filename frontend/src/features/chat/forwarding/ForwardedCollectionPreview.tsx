import { ChevronRight, MessagesSquare } from "lucide-react";
import { useEffect, useState } from "react";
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

function ForwardedAttachment({
  attachment,
}: {
  attachment: NonNullable<Collection["messages"][number]["attachment"]>;
}) {
  const [url, setUrl] = useState<string>();
  const [zoomed, setZoomed] = useState(false);
  const [scale, setScale] = useState(1);
  useEffect(() => {
    const objectUrl = URL.createObjectURL(
      new Blob([new Uint8Array(attachment.bytes)], { type: attachment.mime }),
    );
    setUrl(objectUrl);
    return () => URL.revokeObjectURL(objectUrl);
  }, [attachment]);
  if (!attachment.bytes.length) {
    return (
      <span className="mt-1 block text-xs text-muted-foreground">
        {attachment.name}
      </span>
    );
  }
  if (!url) return null;
  if (attachment.mime.startsWith("image/")) {
    return (
      <>
        <button
          type="button"
          className="mt-2 block max-w-full cursor-zoom-in rounded-lg focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          aria-label={`Open ${attachment.name}`}
          onClick={() => {
            setScale(1);
            setZoomed(true);
          }}
        >
          <img
            src={url}
            alt={attachment.name}
            className="max-h-[42rem] w-full max-w-full rounded-lg object-contain"
          />
        </button>
        <Dialog open={zoomed} onOpenChange={setZoomed}>
          <DialogContent
            frame="workspace"
            className="max-w-[min(96vw,100rem)] bg-black/95 p-3"
          >
            <DialogTitle className="sr-only">{attachment.name}</DialogTitle>
            <div
              className="flex min-h-0 items-center justify-center overflow-auto"
              onWheel={(event) => {
                event.preventDefault();
                setScale((value) =>
                  Math.min(
                    4,
                    Math.max(1, value + (event.deltaY < 0 ? 0.2 : -0.2)),
                  ),
                );
              }}
            >
              <img
                src={url}
                alt={attachment.name}
                className="max-h-[86vh] max-w-[94vw] select-none rounded-lg object-contain transition-transform"
                style={{ transform: `scale(${scale})` }}
                onClick={() =>
                  setScale((value) => (value >= 4 ? 1 : Math.min(4, value + 1)))
                }
                onDoubleClick={() => setScale((value) => (value > 1 ? 1 : 2))}
              />
            </div>
            <span className="text-center text-xs text-white/75">
              {Math.round(scale * 100)}% · click to zoom · scroll to resize
            </span>
          </DialogContent>
        </Dialog>
      </>
    );
  }
  if (attachment.mime.startsWith("video/")) {
    return (
      <video
        src={url}
        controls
        preload="metadata"
        className="mt-2 max-h-64 max-w-full rounded-lg"
      />
    );
  }
  return (
    <span className="mt-1 block text-xs text-muted-foreground">
      {attachment.name}
    </span>
  );
}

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
      <DialogContent
        frame="workspace"
        className="min-w-0 max-w-[min(90vw,80rem)] overflow-x-hidden"
      >
        <DialogHeader>
          <DialogTitle>{t("messageForwarding.recordTitle")}</DialogTitle>
          <DialogDescription>
            {t("messageForwarding.recordDescription")}
          </DialogDescription>
        </DialogHeader>
        <ol
          className="min-h-0 divide-y overflow-y-auto"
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
                {item.text || item.sticker || (!item.attachment && "[消息]")}
              </p>
              {item.attachment && (
                <ForwardedAttachment attachment={item.attachment} />
              )}
            </li>
          ))}
        </ol>
      </DialogContent>
    </Dialog>
  );
}
