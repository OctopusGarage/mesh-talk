import {
  useNewGroupAnnouncement,
  useDismissAnnouncement,
  useAnnouncementAuthor,
} from "./useGroupAnnouncement";
import { useState } from "react";
import { Megaphone, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import type { ChannelMetadataValue } from "@/lib/types";
import { useChat } from "@/store/chat";

export function AnnouncementDetails({
  channelId,
  open,
  onOpenChange,
  returnToComposer = false,
}: {
  channelId: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  returnToComposer?: boolean;
}) {
  const { t } = useTranslation();
  const pending = useChat((s) => {
    const metadata = s.channels.find(
      (c) => c.channel_id === channelId,
    )?.metadata;
    return metadata?.query_pending || metadata?.announcement_pending;
  });
  const value = useChat(
    (s) =>
      s.channels.find((c) => c.channel_id === channelId)?.metadata
        ?.announcement,
  );
  const publisherName = useAnnouncementAuthor(value?.author);
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        onCloseAutoFocus={(event) => {
          if (!returnToComposer) return;
          const input = document.querySelector<HTMLElement>(
            '[data-testid="composer-input"]',
          );
          if (input) {
            event.preventDefault();
            input.focus();
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>{t("groupMetadata.announcement")}</DialogTitle>
          <DialogDescription>
            {!pending && value?.content
              ? t("groupMetadata.publishedBy", {
                  author: publisherName,
                  time: new Date(value.authored_at).toLocaleString(),
                })
              : t(pending ? "groupMetadata.waiting" : "groupMetadata.empty")}
          </DialogDescription>
        </DialogHeader>
        <p className="whitespace-pre-wrap break-words text-sm leading-relaxed [overflow-wrap:anywhere]">
          {pending
            ? t("groupMetadata.waiting")
            : (value?.content ?? t("groupMetadata.empty"))}
        </p>
      </DialogContent>
    </Dialog>
  );
}

export function ChannelAnnouncementStrip({ channelId }: { channelId: string }) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const dismiss = useDismissAnnouncement(channelId);
  const value = useChat(
    (s) =>
      s.channels.find((c) => c.channel_id === channelId)?.metadata
        ?.announcement,
  );
  const unseen = useNewGroupAnnouncement(channelId);
  const acknowledge = () => {
    if (value) dismiss(value.revision);
  };
  return (
    <>
      {unseen && (
        <div
          data-testid="group-announcement-reminder"
          className="flex min-w-0 items-center gap-2 border-b border-border bg-card px-4 py-1 text-sm"
        >
          <Megaphone aria-hidden className="h-4 w-4 shrink-0 text-signal" />
          <button
            type="button"
            className="flex min-h-10 min-w-0 flex-1 items-center gap-2 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
            onClick={() => {
              acknowledge();
              setOpen(true);
            }}
          >
            <span className="min-w-0 max-w-[75%] break-words font-medium">
              {t("groupMetadata.newAnnouncement")}
            </span>
            <span className="truncate text-muted-foreground">
              {value?.content}
            </span>
          </button>
          <button
            type="button"
            aria-label={t("groupMetadata.dismiss")}
            onClick={() => {
              acknowledge();
              document
                .querySelector<HTMLElement>('[data-testid="composer-input"]')
                ?.focus();
            }}
            className="flex h-10 w-10 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          >
            <X className="h-4 w-4" />
          </button>
        </div>
      )}
      <AnnouncementDetails
        returnToComposer
        channelId={channelId}
        open={open}
        onOpenChange={setOpen}
      />
    </>
  );
}

/** One card per accepted event; opening always resolves the current announcement. */
export function AnnouncementPublication({
  channelId,
  value,
}: {
  channelId: string;
  value: ChannelMetadataValue;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const dismiss = useDismissAnnouncement(channelId);
  const metadata = useChat(
    (s) => s.channels.find((c) => c.channel_id === channelId)?.metadata,
  );
  const pending = metadata?.query_pending || metadata?.announcement_pending;
  const current = pending ? undefined : metadata?.announcement;
  return (
    <div
      data-testid="announcement-publication"
      className="mx-auto my-3 max-w-md px-4"
    >
      <button
        type="button"
        onClick={() => {
          if (current) dismiss(current.revision);
          setOpen(true);
        }}
        className="w-full space-y-2 rounded-lg border border-border bg-card p-3 text-left text-sm outline-none hover:bg-accent focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="flex items-center gap-2 font-medium">
          <Megaphone aria-hidden className="h-4 w-4 text-signal" />
          {t("groupMetadata.announcement")}
        </span>
        <span className="block whitespace-pre-wrap break-words text-muted-foreground [overflow-wrap:anywhere]">
          {pending
            ? t("groupMetadata.waiting")
            : value.content === null
              ? t("groupMetadata.removed")
              : current?.revision === value.revision
                ? value.content
                : t("groupMetadata.earlier")}
        </span>
        <span className="block text-xs text-muted-foreground">
          {new Date(value.authored_at).toLocaleString()} ·{" "}
          {t("groupMetadata.viewCurrent")}
        </span>
      </button>
      <AnnouncementDetails
        channelId={channelId}
        open={open}
        onOpenChange={setOpen}
      />
    </div>
  );
}
