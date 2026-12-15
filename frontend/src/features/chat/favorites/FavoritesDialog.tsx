import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { deferredView } from "../deferredView";
import { Star } from "lucide-react";
import { useChat } from "@/store/chat";
const FavoritesContents = deferredView(
  async () => (await import("./FavoritesContents")).default,
);
export function FavoritesDialog() {
  const { t } = useTranslation();
  const ready = useChat((s) => s.ready);
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <DialogTrigger asChild>
        <Button
          {...FavoritesContents.intent}
          data-testid="open-message-favorites"
          variant="ghost"
          disabled={!ready}
          className="@container h-auto min-h-8 w-full min-w-0 justify-start gap-2.5 whitespace-normal px-2 py-1.5 text-start text-[13px] leading-5"
        >
          <Star className="h-4 w-4" aria-hidden="true" />
          <span className="truncate @max-[13rem]:text-xs @max-[13rem]:leading-5">
            {t("messageFavorites.title")}
          </span>
        </Button>
      </DialogTrigger>
      {open && (
        <FavoritesContents
          cancelLoad={() => setOpen(false)}
          onClose={() => setOpen(false)}
        />
      )}
    </Dialog>
  );
}
