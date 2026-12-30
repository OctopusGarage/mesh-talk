import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Heart, PackageOpen } from "lucide-react";
import { ContextMenuItem } from "@/components/ui/context-menu";
import { usePacks } from "@/store/packs";
import type { ChatMessage } from "@/store/conversationModel";
import { chat } from "@/lib/api/chat";
import { digest } from "@/lib/marketplace";
import { personal, imageSticker, usePersonal } from "@/lib/personalStickers";
import { stickerPackId, type Sticker } from "@/lib/stickerPacks";
import {
  decodeStickerMedia,
  snapshotSticker,
  STICKER_MEDIA_CAP,
} from "@/lib/stickerMedia";
import { canCollect } from "../favorites/selection";

import { splitOrigin } from "@/lib/stickerOrigin";
import { signal } from "./useStickerActions";
export function SourceAction({ id, open }: { id: string; open?: () => void }) {
  const { t } = useTranslation();
  const packs = usePacks((s) => s.packs);
  const pack = stickerPackId(id, packs);
  const lib = personal();
  if (!lib || !pack || !/^[a-z0-9][a-z0-9._-]{2,79}$/.test(pack)) return null;
  const installed = packs.some((p) => p.kind === "sticker" && p.id === pack);
  return (
    <ContextMenuItem
      onSelect={
        open ??
        (() => signal({ lib, pack: installed ? pack : ":source:" + pack }))
      }
    >
      <PackageOpen className="size-4" />
      {t("personalStickers.source")}
    </ContextMenuItem>
  );
}
export function AddSticker({ asset }: { asset: Sticker }) {
  const { lib, rows } = usePersonal();
  const { t } = useTranslation();
  const [hash, setHash] = useState("");
  useEffect(() => {
    let live = true;
    void (async () => digest(snapshotSticker(asset, asset.emoji).bytes))()
      .then((h) => {
        if (live) setHash(h);
      })
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [asset]);
  if (!lib) return null;
  const saved = rows.some((r) => r.hash === hash && r.rank != null);
  return (
    <ContextMenuItem
      data-testid="save-sticker"
      disabled={saved}
      onSelect={() => {
        void lib
          .add(asset)
          .then(() => signal({ lib, notice: t("personalStickers.saved") }))
          .catch(() => signal({ lib, notice: t("personalStickers.failed") }));
      }}
    >
      <Heart className="size-4" fill={saved ? "currentColor" : "none"} />
      {t(saved ? "personalStickers.saved" : "personalStickers.add")}
    </ContextMenuItem>
  );
}
function canSaveImage(m: ChatMessage) {
  const f = m.file;
  return (
    canCollect(m) &&
    m.expiresAtMs == null &&
    !!f?.media &&
    !!f.fileConv &&
    f.size > 0 &&
    f.size <= STICKER_MEDIA_CAP &&
    /^image\/(png|jpeg|webp|gif)$/.test(f.mime)
  );
}
export function MessageStickerActions({
  message,
  legacy,
  open,
}: {
  message: ChatMessage;
  legacy?: Sticker;
  open?: () => void;
}) {
  const { t } = useTranslation();
  const lib = personal();
  const [asset, set] = useState<Sticker>();
  const [error, fail] = useState(false);
  const f = message.file;
  useEffect(() => {
    let live = true;
    if (lib && f && canSaveImage(message)) {
      void (async () => {
        const bytes = new Uint8Array(await chat.readMedia(f.fileConv));
        if (!live || !lib.current() || bytes.length !== f.size)
          throw new Error("Unavailable");
        const meta = decodeStickerMedia(f);
        const image = await imageSticker(
          meta ? splitOrigin(bytes, f.mime).art : bytes,
          f.mime,
        );
        if (live && lib.current())
          set(
            meta
              ? {
                  ...image,
                  id: meta.id,
                  label: meta.label,
                  emoji: meta.fallback,
                }
              : image,
          );
      })().catch(() => {
        if (live) fail(true);
      });
    }
    return () => {
      live = false;
    };
  }, [message, f, lib]);
  if (!lib || message.expiresAtMs != null || !canCollect(message)) return null;
  const image = f ? asset : legacy;
  if (!image)
    return canSaveImage(message) ? (
      <ContextMenuItem disabled>
        {t(error ? "files.unavailable" : "common.loading")}
      </ContextMenuItem>
    ) : null;
  return (
    <>
      <AddSticker asset={image} />
      <SourceAction id={image.id} open={open} />
    </>
  );
}
