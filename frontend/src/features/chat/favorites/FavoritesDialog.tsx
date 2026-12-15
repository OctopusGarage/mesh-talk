import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { Button } from "@/components/ui/button";
import { deferredView } from "../deferredView";
import { Star } from "lucide-react";
import { useChat } from "@/store/chat";
const FavoritesContents = deferredView(
  async () => (await import("./FavoritesContents")).default,
  "wide",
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
          title={t("messageFavorites.title")}
          className="sidebar-shortcut"
        >
          <Star className="h-4 w-4" aria-hidden="true" />
          <span className="max-w-full truncate">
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
