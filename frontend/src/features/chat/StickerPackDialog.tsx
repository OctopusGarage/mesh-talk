import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { chat } from "@/lib/api/chat";
import { fetchMarketplace, officialMarketplace } from "@/lib/marketplace";
import { matchesListing, verifiedArchive } from "@/lib/marketplaceInstall";
import { useMarketplaceSources } from "@/lib/marketplaceSources";
import { usePackRequest } from "@/lib/usePack";
import { stickerById } from "@/lib/stickerPacks";
import { snapshotSticker } from "@/lib/stickerMedia";
import {
  splitOrigin,
  sameBytes,
  type StickerOrigin,
} from "@/lib/stickerOrigin";
import { usePacks } from "@/store/packs";
import { captureRuntimeOwner } from "@/store/ownership";
import type { ChatMessage } from "@/store/conversationModel";
import { personal } from "@/lib/personalStickers";
import { signal } from "./useStickerActions";

type Artwork = { art?: Uint8Array; origin?: StickerOrigin; preview?: string };
export function StickerPackDialog({
  id,
  packId,
  file,
  close,
}: {
  id: string;
  packId: string;
  file?: ChatMessage["file"];
  close: () => void;
}) {
  const { t } = useTranslation();
  const scope = usePacks((s) => s.scope);
  const entry = usePacks((s) => s.packs.find((p) => p.id === packId));
  const local = usePackRequest(packId, entry?.kind === "sticker");
  const [image, setImage] = useState<Artwork>();
  const [failed, setFailed] = useState(false);
  const [attempt, retry] = useState(0);
  const [selected, select] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState<string>();
  const task = useRef<AbortController | null>(null);
  const conv = file?.fileConv,
    mime = file?.mime,
    size = file?.size;
  useEffect(() => {
    const owner = captureRuntimeOwner();
    let live = true;
    let preview: string | undefined;
    void (async () => {
      await usePacks.getState().load();
      if (!live || !owner.current()) return;
      if (!mime || !conv) {
        setImage({});
        return;
      }
      const bytes = new Uint8Array(await chat.readMedia(conv));
      if (!live || !owner.current()) return;
      if (bytes.length !== size) throw new Error();
      preview = URL.createObjectURL(new Blob([bytes], { type: mime }));
      setImage({ ...splitOrigin(bytes, mime), preview });
    })().catch(() => {
      if (live) setFailed(true);
    });
    return () => {
      live = false;
      task.current?.abort();
      if (preview) URL.revokeObjectURL(preview);
    };
  }, [conv, mime, size, attempt, scope]);
  const origin = image?.origin;
  const registry = useMarketplaceSources(
    image && !origin ? scope?.owner : undefined,
    scope?.session,
  );
  const source = origin
    ? {
        url: origin.url,
        id: origin.url === officialMarketplace.url ? "official" : "message",
      }
    : (registry.sources.find((s) => s.url === selected) ?? officialMarketplace);
  const store = usePacks.getState();
  const from = store.marketplaceOrigin(packId);
  const pack = local.pack?.kind === "sticker" ? local.pack : undefined;
  const installed = useMemo(() => {
    if (
      !pack ||
      !image ||
      (origin &&
        (from?.url !== origin.url ||
          from.sha256 !== origin.sha256 ||
          pack.version !== origin.version))
    )
      return false;
    const member = stickerById(id, [pack]);
    if (!member) return false;
    try {
      return (
        !image.art ||
        sameBytes(snapshotSticker(member, member.emoji).bytes, image.art)
      );
    } catch {
      return false;
    }
  }, [pack, image, origin, from, id]);
  const token = store.contentToken(packId);
  const key = JSON.stringify([source.url, token]);
  async function install() {
    if (!image || task.current) return;
    if (entry && confirm !== key) {
      setConfirm(key);
      return;
    }
    const controller = new AbortController();
    task.current = controller;
    const owner = captureRuntimeOwner();
    const current = () =>
      owner.current() &&
      !controller.signal.aborted &&
      usePacks.getState().scope === scope &&
      (!!origin || source.id === "official" || registry.current(source));
    setBusy(true);
    setError("");
    try {
      const entries = await fetchMarketplace(source, controller.signal);
      if (!current()) return;
      const item = entries.find((i) => i.id === packId && i.kind === "sticker");
      if (
        !item ||
        (origin &&
          (item.sha256 !== origin.sha256 || item.version !== origin.version)) ||
        (from?.url === source.url &&
          entry?.version === item.version &&
          from.sha256 !== item.sha256)
      ) {
        setError(t("packs.listingMismatch"));
        return;
      }
      const bytes = await verifiedArchive(
        source,
        item,
        controller.signal,
        current,
        t("packs.checksumFailed"),
      );
      if (!bytes) return;
      await store.install(
        bytes,
        (candidate) => {
          const sticker = stickerById(id, [candidate]);
          if (
            !matchesListing(candidate, item) ||
            !sticker ||
            (image.art &&
              !sameBytes(
                snapshotSticker(sticker, sticker.emoji).bytes,
                image.art,
              ))
          )
            throw new Error(t("packs.listingMismatch"));
        },
        {
          origin: { url: source.url, sha256: item.sha256 },
          expected: token,
          current,
          allowSourceChange: confirm === key,
        },
      );
    } catch (cause) {
      if (current())
        setError(
          cause instanceof Error &&
            [t("packs.listingMismatch"), t("packs.checksumFailed")].includes(
              cause.message,
            )
            ? cause.message
            : t("packs.marketUnavailable"),
        );
    } finally {
      task.current = null;
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          task.current?.abort();
          close();
        }
      }}
    >
      <DialogContent
        className="max-w-sm overflow-y-auto"
        onClick={(e) => e.stopPropagation()}
      >
        <DialogTitle className="break-all pe-6">
          {installed ? pack?.name : packId}
        </DialogTitle>
        <DialogDescription>
          {t("personalStickers.source")} {origin?.version}
        </DialogDescription>
        {failed || local.error ? (
          <button
            onClick={() => {
              setFailed(false);
              retry(attempt + 1);
              local.retry();
            }}
          >
            {t("common.retry")}
          </button>
        ) : !image || local.loading ? (
          <p role="status">{t("common.loading")}</p>
        ) : installed && pack ? (
          <>
            <div className="grid max-h-[50dvh] grid-cols-4 gap-2 overflow-auto">
              {pack.stickers.map((s) => (
                <img
                  key={s.id}
                  src={s.url}
                  alt={s.label ?? s.fallback}
                  loading="lazy"
                  ref={(node) => {
                    if (node && id === `pack:${packId}:${s.id}`)
                      node.scrollIntoView?.({ block: "nearest" });
                  }}
                  className={
                    "aspect-square rounded-lg object-contain p-1 " +
                    (id === `pack:${packId}:${s.id}`
                      ? "bg-accent ring-1 ring-inset ring-ring"
                      : "")
                  }
                />
              ))}
            </div>
            <button
              className="rounded-md bg-primary p-2 text-primary-foreground"
              onClick={() => {
                const lib = personal();
                if (lib) signal({ lib, pack: packId });
                close();
              }}
            >
              {t("personalStickers.openPack")}
            </button>
          </>
        ) : (
          <>
            {image.preview && (
              <img
                src={image.preview}
                alt=""
                className="mx-auto size-32 object-contain"
              />
            )}
            {!origin && registry.sources.length > 1 && (
              <select
                aria-label={t("packs.marketSource")}
                disabled={busy}
                value={source.url}
                onChange={(e) => {
                  select(e.target.value);
                  setError("");
                  setConfirm(undefined);
                }}
              >
                {registry.sources.map((s) => (
                  <option key={s.id} value={s.url}>
                    {s.url}
                  </option>
                ))}
              </select>
            )}
            <p className="break-all text-sm text-muted-foreground">
              {t("personalStickers.connect", { url: source.url })}
            </p>
            {confirm === key && (
              <p role="alert">
                {t("packs.marketReplacingFrom", {
                  origin: from?.url ?? t("packs.marketUnknownSource"),
                  target: source.url,
                })}
              </p>
            )}
            {error && <p role="alert">{error}</p>}
            <button
              disabled={busy}
              className="rounded-md bg-primary p-2 text-primary-foreground disabled:opacity-60"
              onClick={() => void install()}
            >
              {t(
                busy
                  ? "common.loading"
                  : confirm === key
                    ? "packs.marketConfirmReplacement"
                    : "personalStickers.installPack",
              )}
            </button>
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
