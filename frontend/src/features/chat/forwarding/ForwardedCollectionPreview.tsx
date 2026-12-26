import { ChevronRight, MessagesSquare } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { useImageViewport } from "../useImageViewport";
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

type ImageProps = { url: string; name: string };

function ImageStage({ url, name, close }: ImageProps & { close: () => void }) {
  const image = useRef<HTMLImageElement>(null);
  const flight = useRef<Animation | null>(null);
  const { t } = useTranslation();
  const { stageRef, stageInput, view, dragging, zoomBy, reset } =
    useImageViewport(true, image, close, flight);
  return (
    <>
      <div
        ref={stageRef}
        {...stageInput}
        data-testid="forwarded-image-stage"
        className="flex min-h-0 touch-none items-center justify-center overflow-hidden"
      >
        <img
          ref={image}
          src={url}
          alt={name}
          draggable={false}
          className="max-h-full max-w-full shrink-0 select-none"
          style={{
            cursor: dragging ? "grabbing" : view.scale > 1 ? "grab" : "zoom-in",
            transform: `translate(${view.x}px,${view.y}px) scale(${view.scale})`,
          }}
        />
      </div>
      <div className="flex items-center justify-center gap-4 pb-3 text-white">
        <button
          type="button"
          className="size-10 text-xl"
          aria-label={t("files.zoomOut")}
          disabled={view.scale <= 1}
          onClick={() => zoomBy(0.8)}
        >
          −
        </button>
        <button
          type="button"
          className="min-w-16"
          title={t("files.fitToWindow")}
          onClick={reset}
        >
          {Math.round(view.scale * 100)}%
        </button>
        <button
          type="button"
          className="size-10 text-xl"
          aria-label={t("files.zoomIn")}
          disabled={view.scale >= 8}
          onClick={() => zoomBy(1.25)}
        >
          +
        </button>
      </div>
    </>
  );
}

export function ForwardedImage({ url, name }: ImageProps) {
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <button type="button" className="mt-2 block w-full cursor-zoom-in">
          <img
            src={url}
            alt={name}
            loading="lazy"
            className="mx-auto max-h-[75dvh] max-w-full rounded-lg object-contain"
          />
        </button>
      </DialogTrigger>
      <DialogContent
        frame="workspace"
        aria-describedby={undefined}
        className="h-dvh max-h-dvh w-screen max-w-none grid-rows-[minmax(0,1fr)_auto] overflow-hidden rounded-none border-0 bg-black/95 p-0 text-white"
      >
        <DialogTitle className="sr-only">{name}</DialogTitle>
        <ImageStage url={url} name={name} close={() => setOpen(false)} />
      </DialogContent>
    </Dialog>
  );
}

function ForwardedAttachment({
  attachment,
}: {
  attachment: NonNullable<Collection["messages"][number]["attachment"]>;
}) {
  const [url, setUrl] = useState<string>();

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
    return <ForwardedImage url={url} name={attachment.name} />;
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
              {t("messageForwarding.recordCount", {
                count: collection.messages.length,
              })}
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
                {item.text ||
                  item.sticker ||
                  (!item.attachment && t("composer.message"))}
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
