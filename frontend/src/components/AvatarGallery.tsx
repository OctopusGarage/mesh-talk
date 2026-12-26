import { useEffect, useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
} from "@/components/ui/dialog";
import { presetToAvatarDataUrl } from "@/lib/avatarImage";
import { usePacks } from "@/store/packs";
import { PackManager } from "@/components/PackManager";
import { useAvatarCover, usePackRequest } from "@/lib/usePack";

export type AvatarGalleryCategory = "personal" | "group";

const bundledLabels: Record<string, { name: string; key: string }> = {
  players: { name: "Football stars", key: "avatar.tabFootballStars" },
  "nba-players": { name: "NBA stars", key: "avatar.tabNbaStars" },
  sports: { name: "Sports stars", key: "avatar.tabSportsStars" },
  famous: { name: "Famous people", key: "avatar.tabFamousPeople" },
  "cat-acrylic-avatars": {
    name: "Cat Acrylic",
    key: "avatar.tabCatAcrylic",
  },
  cities: { name: "City paintings", key: "avatar.tabCities" },
  clubs: { name: "Football clubs", key: "avatar.tabFootballClubs" },
  "nba-teams": { name: "NBA teams", key: "avatar.tabNbaTeams" },
};

function GalleryImage({
  src,
  onError,
  ...props
}: React.ImgHTMLAttributes<HTMLImageElement>) {
  const { t } = useTranslation();
  const [failed, setFailed] = useState<string>();
  if (src && src === failed)
    return (
      <span
        role="img"
        aria-label={t("avatar.broken")}
        className="grid size-full place-items-center overflow-hidden text-center text-[10px] leading-tight text-muted-foreground"
      >
        {t("avatar.broken")}
      </span>
    );
  return (
    <img
      {...props}
      src={src}
      onError={(event) => {
        setFailed(src);
        onError?.(event);
      }}
    />
  );
}

function PackCover({
  id,
  selected,
  url,
}: {
  id: string;
  selected: boolean;
  url?: string;
}) {
  const target = useRef<HTMLSpanElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    const element = target.current;
    if (!element || selected) return;
    const observer = new IntersectionObserver(([entry]) =>
      setVisible(entry.isIntersecting),
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, [selected]);
  const preview = useAvatarCover(id, visible && !selected);
  const src = selected ? url : preview;
  return (
    <span
      ref={target}
      className="block size-12 shrink-0 overflow-hidden rounded-lg bg-muted"
    >
      {src && (
        <GalleryImage
          src={src}
          alt=""
          decoding="async"
          className="size-full object-cover"
        />
      )}
    </span>
  );
}

/**
 * A grid of installed avatar libraries with tab navigation for people or channels.
 *
 * Clicking an image normalizes it to the same 256×256 JPEG an upload produces and
 * hands it back via `onPick`, so the caller stores it exactly like a custom photo.
 */
export function AvatarGallery({
  category,
  open,
  onPick,
  onClose,
}: {
  category: AvatarGalleryCategory;
  open: boolean;
  onPick: (dataUrl: string) => void;
  onClose: () => void;
}) {
  const { t } = useTranslation();
  const [broken, setBroken] = useState<Set<string>>(() => new Set());
  const [managing, setManaging] = useState(false);
  const [activeTab, setActiveTab] = useState<string>("");
  const [failed, setFailed] = useState(false);
  const [busy, setBusy] = useState<{ url: string } | null>(null);

  const tabs = usePacks((state) => state.packs).filter(
    (pack) => pack.kind === "avatar" && pack.category === category,
  );
  const currentTab = tabs.find((tab) => tab.id === activeTab) ?? tabs[0];
  const request = usePackRequest(currentTab?.id, open && !managing);
  const hydrated = request.pack;
  const presets = hydrated?.kind === "avatar" ? hydrated.avatars : [];

  const selection = useRef<{ url: string } | null>(null);
  useEffect(() => {
    return () => {
      selection.current = null;
    };
  }, [open, managing, currentTab?.id, currentTab?.version, category]);

  const cancelSelection = () => {
    selection.current = null;
    setBroken(new Set());
    setBusy(null);
    setFailed(false);
  };

  const choose = async (url: string) => {
    const attempt = { url };
    selection.current = attempt;
    setFailed(false);
    setBusy(attempt);
    let photo: string;
    try {
      photo = await presetToAvatarDataUrl(
        url,
        hydrated?.kind === "avatar" ? hydrated.fit : "cover",
      );
    } catch {
      if (attempt === selection.current) setFailed(true);
      return;
    } finally {
      setBusy((current) => (current === attempt ? null : current));
    }
    if (attempt === selection.current) onPick(photo);
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        if (!o) {
          cancelSelection();
          setManaging(false);
          onClose();
        }
      }}
    >
      <DialogContent className="grid-rows-[auto_minmax(0,1fr)] h-[min(760px,calc(100dvh-2rem))] gap-0 overflow-clip p-0 sm:max-w-[740px]">
        <DialogHeader className="border-b px-5 pb-5 pt-6 pr-14 sm:px-7 sm:pr-16">
          <DialogTitle className="text-xl leading-7">
            {t("avatar.galleryTitle")}
          </DialogTitle>
          <DialogDescription>{t("avatar.galleryHint")}</DialogDescription>
          {failed && (
            <p role="alert" className="text-sm text-destructive">
              {t("avatar.presetFailed")}
            </p>
          )}
          <button
            type="button"
            aria-expanded={managing}
            onClick={() => {
              cancelSelection();
              setManaging(!managing);
            }}
            className="w-fit rounded-md border px-3 py-2 text-sm font-medium hover:bg-muted"
          >
            {t(managing ? "common.back" : "packs.libraries")}
          </button>
        </DialogHeader>

        {managing ? (
          <div className="min-h-0 overflow-y-auto px-5 py-4">
            <PackManager kind="avatar" category={category} />
          </div>
        ) : (
          <div className="min-h-0 overflow-y-auto sm:grid sm:grid-cols-[192px_minmax(0,1fr)] sm:overflow-hidden">
            <nav
              aria-label={t("avatar.galleryTitle")}
              className="grid grid-cols-2 content-start gap-1 border-b bg-muted/40 p-2.5 sm:grid-cols-1 sm:gap-1.5 sm:overflow-y-auto sm:border-b-0 sm:border-r sm:p-4"
            >
              {tabs.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  aria-pressed={currentTab?.id === tab.id}
                  onClick={() => {
                    if (currentTab?.id === tab.id) return;
                    cancelSelection();
                    setActiveTab(tab.id);
                  }}
                  className={`flex min-w-0 items-center gap-2 rounded-lg p-2 text-left text-sm font-medium break-words outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-popover sm:w-full ${
                    currentTab?.id === tab.id
                      ? "bg-popover font-semibold text-foreground shadow-sm"
                      : "text-muted-foreground hover:bg-popover/70 hover:text-foreground"
                  }`}
                >
                  <PackCover
                    id={tab.id}
                    selected={currentTab?.id === tab.id}
                    url={presets[0]?.url}
                  />
                  <span className="min-w-0">
                    {bundledLabels[tab.id]?.name === tab.name
                      ? t(bundledLabels[tab.id].key)
                      : tab.name}
                  </span>
                </button>
              ))}
            </nav>

            <div className="min-h-0 min-w-0">
              <div
                data-testid="avatar-gallery"
                className="grid grid-cols-3 content-start gap-2 p-3 sm:h-full sm:overflow-y-auto sm:grid-cols-4 sm:gap-3 sm:p-5"
              >
                {request.error && (
                  <div role="alert" className="col-span-full p-4 text-sm">
                    {t("common.loadFailed")}{" "}
                    <button
                      type="button"
                      onClick={request.retry}
                      className="underline"
                    >
                      {t("common.retry")}
                    </button>
                  </div>
                )}
                {presets.length === 0 && !request.error && (
                  <p className="col-span-full p-4 text-center text-sm text-muted-foreground">
                    {currentTab && !hydrated
                      ? t("common.loading")
                      : t("packs.noAvatars")}
                  </p>
                )}
                {presets.map((p) => (
                  <button
                    key={p.url}
                    type="button"
                    aria-busy={busy?.url === p.url}
                    onClick={() => void choose(p.url)}
                    disabled={busy !== null || broken.has(p.url)}
                    title={broken.has(p.url) ? t("avatar.broken") : p.label}
                    className="flex min-w-0 flex-col items-center gap-2 rounded-xl border border-transparent bg-muted/45 p-2.5 text-center outline-none transition-colors hover:border-border hover:bg-accent/70 focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2 focus-visible:ring-offset-popover disabled:opacity-50"
                  >
                    <div className="relative aspect-square w-full max-w-16 rounded-[28%] ring-1 ring-border/70 sm:max-w-[76px]">
                      <GalleryImage
                        src={p.url}
                        onError={() =>
                          setBroken((previous) => new Set(previous).add(p.url))
                        }
                        alt=""
                        loading="lazy"
                        decoding="async"
                        className="h-full w-full rounded-[28%] bg-secondary object-cover"
                        style={
                          hydrated?.kind === "avatar" &&
                          hydrated.fit === "contain"
                            ? { objectFit: "contain" }
                            : undefined
                        }
                      />
                      {busy?.url === p.url && (
                        <span className="absolute inset-0 flex items-center justify-center rounded-[28%] bg-black/40">
                          <Loader2 className="h-5 w-5 animate-spin text-white motion-reduce:hidden" />
                          <span className="hidden max-w-full rounded bg-popover px-1 py-0.5 text-center text-[10px] leading-tight font-semibold text-popover-foreground motion-reduce:block">
                            {t("common.loading")}
                          </span>
                        </span>
                      )}
                    </div>
                    <span className="line-clamp-2 min-h-8 w-full text-xs leading-4 text-foreground/85">
                      {p.label}
                    </span>
                  </button>
                ))}
              </div>
            </div>
          </div>
        )}
      </DialogContent>
    </Dialog>
  );
}
