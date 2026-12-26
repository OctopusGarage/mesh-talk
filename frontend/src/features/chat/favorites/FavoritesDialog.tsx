import { useState } from "react";
import { useTranslation } from "react-i18next";
import { Dialog, DialogTrigger } from "@/components/ui/dialog";
import { ControlHint } from "@/components/ui/control-hint";
import { Button } from "@/components/ui/button";
import { deferredView } from "../deferredView";
import { Star } from "lucide-react";
import { useChat } from "@/store/chat";
const FavoritesContents = deferredView(
  async () => (await import("./FavoritesContents")).default,
  "wide",
  "trigger",
);
export function FavoritesDialog() {
  const { t } = useTranslation();
  const ready = useChat((s) => s.ready);
  const [open, setOpen] = useState(false);
  return (
    <Dialog open={open} onOpenChange={setOpen}>
      <ControlHint
        content={
          ready
            ? t("messageFavorites.title")
            : t("messageFavorites.title") + " · " + t("sidebar.nodeUnavailable")
        }
      >
        <DialogTrigger
          asChild
          onClick={ready ? undefined : (event) => event.preventDefault()}
        >
          <Button
            {...(ready ? FavoritesContents.intent : {})}
            data-testid="open-message-favorites"
            variant="ghost"
            aria-disabled={!ready}
            aria-description={ready ? undefined : t("sidebar.nodeUnavailable")}
            aria-label={t("messageFavorites.title")}
            className="sidebar-shortcut"
          >
            <Star className="h-4 w-4" aria-hidden="true" />
            <span className="max-w-full truncate">
              {t("messageFavorites.title")}
            </span>
          </Button>
        </DialogTrigger>
      </ControlHint>
      {open && (
        <FavoritesContents
          cancelLoad={() => setOpen(false)}
          onClose={() => setOpen(false)}
        />
      )}
    </Dialog>
  );
}
