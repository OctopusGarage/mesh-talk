import {
  useId,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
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
import {
  usePacks,
  PackIdConflictError,
  PackRefreshError,
  PackChangedError,
} from "@/store/packs";
import { captureRuntimeOwner } from "@/store/ownership";
import type { ChatMessage } from "@/store/conversationModel";
import { personal } from "@/lib/personalStickers";
import { signal } from "./useStickerActions";

type Artwork = { art?: Uint8Array; origin?: StickerOrigin; preview?: string };
export function StickerPackDialog({
  triggerRef,
  id,
  packId,
  file,
  close,
}: {
  id: string;
  packId: string;
  file?: ChatMessage["file"];
  close: () => void;
  triggerRef?: React.RefObject<HTMLButtonElement | null>;
}) {
  const { t } = useTranslation();
  const scope = usePacks((s) => s.scope);
  const [initialScope] = useState(scope);
  const retired = scope !== initialScope;
  useEffect(() => {
    if (retired) close();
  }, [retired, close]);
  const entry = usePacks((s) => s.packs.find((p) => p.id === packId));
  const local = usePackRequest(packId, !retired && entry?.kind === "sticker");
  const [image, setImage] = useState<Artwork>();
  const [failed, setFailed] = useState<"library" | "media">();
  const disclosure = useId();
  const warning = useId();
  const hasFile = !!file;
  const conflict = entry && entry.kind !== "sticker";
  const [attempt, retry] = useState(0);
  const [selected, select] = useState("");
  const [busy, setBusy] = useState(false);
  const [refreshFailed, setRefreshFailed] = useState(false);
  const [refresh, setRefresh] = useState<PackRefreshError>();
  const [error, setError] = useState("");
  const [confirm, setConfirm] = useState<string>();
  const task = useRef<AbortController | null>(null);
  const conv = file?.fileConv,
    mime = file?.mime,
    size = file?.size;
  useEffect(() => {
    if (retired) return;
    const owner = captureRuntimeOwner();
    let live = true;
    let preview: string | undefined;
    let stage: "library" | "media" = "library";
    void (async () => {
      await usePacks.getState().load();
      if (!live || !owner.current()) return;
      stage = "media";
      if (!hasFile) {
        setImage({});
        return;
      }
      if (!mime || !conv) throw new Error("Incomplete sticker media");
      const bytes = new Uint8Array(await chat.readMedia(conv));
      if (!live || !owner.current()) return;
      if (bytes.length !== size) throw new Error();
      preview = URL.createObjectURL(new Blob([bytes], { type: mime }));
      setImage({ ...splitOrigin(bytes, mime), preview });
    })().catch(() => {
      if (live && owner.current()) setFailed(stage);
    });
    return () => {
      live = false;
      task.current?.abort();
      if (preview) URL.revokeObjectURL(preview);
    };
  }, [hasFile, conv, mime, size, attempt, scope, retired]);
  const origin = image?.origin;
  const registry = useMarketplaceSources(
    !retired && image && !origin ? scope?.owner : undefined,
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
  const revealSticker = useCallback((node: HTMLImageElement | null) => {
    node?.scrollIntoView?.({ block: "nearest" });
  }, []);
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
  async function install(replace = false) {
    if (!image || task.current) return;
    if (entry && entry.kind !== "sticker") {
      setError(t("packs.idConflict"));
      return;
    }
    if (entry && (!replace || confirm !== key)) {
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
    let writing = false;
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
      writing = true;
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
          allowSourceChange: replace && confirm === key,
        },
      );
    } catch (cause) {
      if (!current()) return;
      if (cause instanceof PackRefreshError) {
        setRefresh(cause);
        return;
      }
      if (cause instanceof PackIdConflictError) {
        setError(t("packs.idConflict"));
        return;
      }
      if (
        store.contentToken(packId) !== token ||
        cause instanceof PackChangedError
      ) {
        setConfirm(undefined);
        setImage(undefined);
        setError(t("personalStickers.libraryChanged"));
        retry((n) => n + 1);
        return;
      }
      setError(
        cause instanceof Error &&
          [t("packs.listingMismatch"), t("packs.checksumFailed")].includes(
            cause.message,
          )
          ? cause.message
          : t(writing ? "personalStickers.failed" : "packs.marketUnavailable"),
      );
    } finally {
      task.current = null;
      if (!controller.signal.aborted) setBusy(false);
    }
  }
  const openingPicker = useRef(false);
  const safeAction = useRef<HTMLButtonElement>(null);
  const phase = refresh
    ? "refresh"
    : conflict
      ? "conflict"
      : failed || local.error
        ? "retry"
        : !image || local.loading
          ? "loading"
          : installed
            ? "installed"
            : confirm === key
              ? "confirm"
              : "install";
  useEffect(() => {
    if (!retired && !busy)
      safeAction.current?.focus({ preventScroll: phase === "install" });
  }, [phase, retired, busy]);
  if (retired) return null;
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
        onCloseAutoFocus={(event) => {
          event.preventDefault();
          if (
            !openingPicker.current &&
            usePacks.getState().scope === initialScope
          )
            triggerRef?.current?.focus({ preventScroll: true });
        }}
        className="max-w-sm overflow-y-auto"
        onClick={(e) => e.stopPropagation()}
      >
        <DialogTitle className="break-all pe-6">
          {installed ? pack?.name : packId}
        </DialogTitle>
        <DialogDescription>
          {t("personalStickers.source")} {origin?.version}
        </DialogDescription>
        {refresh ? (
          <>
            <p role="alert">
              {t("personalStickers.refreshInstalled")}{" "}
              {refreshFailed && t("common.loadFailed")}
            </p>
            <button
              ref={safeAction}
              disabled={busy}
              onClick={async () => {
                setRefreshFailed(false);
                setBusy(true);
                try {
                  await refresh.retry();
                  setRefresh(undefined);
                } catch {
                  setRefreshFailed(true);
                } finally {
                  setBusy(false);
                }
              }}
            >
              {t("packs.marketRefresh")}
            </button>
          </>
        ) : conflict ? (
          <>
            <p role="alert" className="[overflow-wrap:anywhere]">
              {t("packs.idConflict")} {entry.name}
            </p>
            <button ref={safeAction} type="button" onClick={close}>
              {t("common.close")}
            </button>
          </>
        ) : failed || local.error ? (
          <>
            <p role="alert">
              {t(
                failed === "media" ? "files.unavailable" : "common.loadFailed",
              )}
            </p>
            <button
              ref={safeAction}
              onClick={() => {
                setImage(undefined);
                setConfirm(undefined);
                setError("");
                setFailed(undefined);
                retry(attempt + 1);
                local.retry();
              }}
            >
              {t("common.retry")}
            </button>
          </>
        ) : !image || local.loading ? (
          <p role="status">{t("common.loading")}</p>
        ) : installed && pack ? (
          <>
            {error && <p role="alert">{error}</p>}
            <div
              tabIndex={0}
              role="region"
              aria-label={pack.name}
              className="grid max-h-[50dvh] grid-cols-4 gap-2 overflow-auto"
            >
              {pack.stickers.map((s) => (
                <img
                  key={s.id}
                  src={s.url}
                  alt={s.label ?? s.fallback}
                  loading="lazy"
                  ref={
                    id === `pack:${packId}:${s.id}` ? revealSticker : undefined
                  }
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
              ref={safeAction}
              className="rounded-md bg-primary p-2 text-primary-foreground"
              onClick={() => {
                const lib = personal();
                if (lib && signal({ lib, pack: packId })) {
                  openingPicker.current = true;
                  close();
                } else setError(t("personalStickers.libraryChanged"));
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
                className="min-w-0 max-w-full"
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
            <p
              id={disclosure}
              className="break-all text-sm text-muted-foreground"
            >
              {t("personalStickers.connect", { url: source.url })}
            </p>
            {confirm === key && (
              <div id={warning} role="alert" className="break-all">
                <p>
                  {entry?.name} · {entry?.version} → {packId}{" "}
                  {origin?.version ?? t("packs.versionUnknown")}
                </p>
                {t("packs.marketReplacingFrom", {
                  origin: from?.url ?? t("packs.marketUnknownSource"),
                  target: source.url,
                })}
              </div>
            )}
            {error && <p role="alert">{error}</p>}
            {confirm === key ? (
              <div className="flex flex-wrap justify-end gap-2">
                <button
                  ref={safeAction}
                  type="button"
                  disabled={busy}
                  className="rounded-md px-3 py-2 hover:bg-accent"
                  onClick={() => {
                    setConfirm(undefined);
                    setError("");
                  }}
                >
                  {t("common.cancel")}
                </button>
                <button
                  type="button"
                  disabled={busy}
                  aria-describedby={`${disclosure} ${warning}`}
                  className="rounded-md bg-destructive p-2 text-destructive-foreground"
                  onClick={(e) => {
                    if (e.detail <= 1) void install(true);
                  }}
                >
                  {t(
                    busy ? "common.loading" : "packs.marketConfirmReplacement",
                  )}
                </button>
              </div>
            ) : (
              <button
                ref={safeAction}
                type="button"
                disabled={busy}
                aria-describedby={disclosure}
                className="rounded-md bg-primary p-2 text-primary-foreground disabled:opacity-60"
                onClick={() => void install()}
              >
                {t(busy ? "common.loading" : "personalStickers.installPack")}
              </button>
            )}
          </>
        )}
      </DialogContent>
    </Dialog>
  );
}
