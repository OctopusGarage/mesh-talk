import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeft, ChevronRight, X, Video } from "lucide-react";
import { Button } from "@/components/ui/button";
import type { Preview } from "./transfer";

export function AlbumReview({
  items,
  decide,
}: {
  items: Preview[];
  decide: (order: number[]) => void;
}) {
  const { t } = useTranslation();
  const [order, setOrder] = useState(() => items.map((_, i) => i));
  function move(at: number, delta: number) {
    const next = [...order];
    next.splice(at + delta, 0, ...next.splice(at, 1));
    setOrder(next);
  }
  return (
    <>
      <h3 className="text-sm font-medium">
        {t("cameraCapture.phone.review")} · {order.length}
      </h3>
      {order.some((i) => items[i].original) && (
        <p className="text-sm text-muted-foreground">
          {t("cameraCapture.phone.original")}
        </p>
      )}
      <div className="grid max-h-[48dvh] grid-cols-2 gap-3 overflow-y-auto p-1 sm:grid-cols-3">
        {order.map((index, at) => (
          <div key={index} className="relative rounded-xl bg-muted">
            <img
              className="aspect-square w-full rounded-xl object-cover"
              src={items[index].thumb}
              alt={
                t(
                  items[index].video
                    ? "cameraCapture.picker.videos"
                    : "cameraCapture.picker.photos",
                ) +
                " " +
                (index + 1)
              }
            />
            <span className="absolute left-1.5 top-1.5 flex h-6 min-w-6 items-center justify-center gap-1 rounded-full bg-black/65 px-1 text-xs text-white">
              {at + 1}
              {items[index].video && <Video className="size-3" />}
            </span>
            <div className="flex justify-evenly">
              <Button
                size="icon"
                variant="ghost"
                title={t("cameraCapture.phone.earlier")}
                aria-label={t("cameraCapture.phone.earlier") + " " + (at + 1)}
                disabled={!at}
                onClick={() => move(at, -1)}
              >
                <ChevronLeft />
              </Button>
              <Button
                size="icon"
                variant="ghost"
                title={t("common.remove")}
                aria-label={t("common.remove") + " " + (at + 1)}
                onClick={() => setOrder(order.filter((i) => i !== index))}
              >
                <X />
              </Button>
              <Button
                size="icon"
                variant="ghost"
                title={t("cameraCapture.phone.later")}
                aria-label={t("cameraCapture.phone.later") + " " + (at + 1)}
                disabled={at === order.length - 1}
                onClick={() => move(at, 1)}
              >
                <ChevronRight />
              </Button>
            </div>
          </div>
        ))}
      </div>
      <div className="flex flex-wrap justify-end gap-2">
        <Button variant="outline" onClick={() => decide([])}>
          {t("cameraCapture.phone.back")}
        </Button>
        <Button disabled={!order.length} onClick={() => decide(order)}>
          {t("composer.send")} ({order.length})
        </Button>
      </div>
    </>
  );
}
