import { create } from "zustand";
import { useAppearanceWrites } from "@/lib/appearancePersistence";
import { Check, Image } from "lucide-react";
import { Switch } from "@/components/ui/switch";
import { SettingsRow } from "./settings/primitives";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { cn } from "@/lib/utils";
import { ALL_THEMES, selectedPackWallpaper, useTheme } from "@/lib/theme";
import { usePacks } from "@/store/packs";
import { useThemePreview } from "@/lib/usePack";

export function SaveFeedback({
  field,
  value,
  label,
}: {
  field: "theme" | "language";
  value: string;
  label: string;
}) {
  const { t } = useTranslation();
  const write = useAppearanceWrites((s) => s[field]);
  if (!write || write.value !== value) return null;
  return (
    <div
      role={write.state === "failed" ? "alert" : "status"}
      className="my-1 text-xs [overflow-wrap:anywhere]"
    >
      {label} ·{" "}
      {write.state === "saving" ? (
        t("settings.saving")
      ) : write.state === "saved" ? (
        t("settings.savedLocally")
      ) : (
        <>
          {t("settings.saveFailed", { error: write.error })}{" "}
          <button
            type="button"
            className="min-h-8 underline"
            aria-label={
              t("common.retry") +
              " · " +
              t("common.save") +
              " · " +
              t("settings." + field) +
              " · " +
              label
            }
            onClick={() => {
              const target =
                document.getElementById(
                  field === "theme"
                    ? "theme-card-" + value
                    : "setting-language",
                ) ?? document.getElementById("theme-card-" + ALL_THEMES[0]);
              target?.focus({ preventScroll: true });
              target?.scrollIntoView?.({ block: "nearest" });
              write.retry();
            }}
          >
            {t("common.retry")} · {t("common.save")}
          </button>
        </>
      )}
    </div>
  );
}
const BASE_SWATCH: Record<string, [string, string, string]> = {
  dark: ["hsl(176 13% 9%)", "hsl(163 42% 61%)", "hsl(176 11% 14%)"],
  light: ["hsl(44 19% 96%)", "hsl(163 43% 30%)", "hsl(43 17% 92%)"],
  oled: ["hsl(0 0% 0%)", "hsl(163 42% 61%)", "hsl(220 12% 5%)"],
};

type Choice = {
  id: string;
  name: string;
  scope: ReturnType<typeof usePacks.getState>["scope"];
};
const useThemeChoice = create<{ pending?: Choice; failed?: Choice }>(
  () => ({}),
);
export function ThemePicker() {
  const { t } = useTranslation();
  const wallpaper = useTheme((s) => s.wallpaperEnabled);
  const setWallpaperEnabled = useTheme((s) => s.setWallpaperEnabled);
  const currentScope = usePacks((s) => s.scope);
  const { pending: preparing, failed: failedSelection } = useThemeChoice();
  async function selectTheme(id: string) {
    const scope = usePacks.getState().scope;
    const request = {
      id,
      scope,
      name: packs.find((p) => p.id === id)?.name ?? id,
    };
    const current = () =>
      useThemeChoice.getState().pending === request &&
      usePacks.getState().scope === scope;
    useThemeChoice.setState({ pending: request, failed: undefined });
    try {
      if (
        !ALL_THEMES.includes(id) &&
        !(await usePacks.getState().prepareTheme(id, current))
      )
        throw new Error("Theme preparation superseded");
      if (current()) {
        if (
          !ALL_THEMES.includes(id) &&
          !usePacks
            .getState()
            .packs.some((pack) => pack.kind === "theme" && pack.id === id)
        ) {
          useThemeChoice.setState({ failed: request });
          return;
        }
        setTheme(id);
      }
    } catch {
      if (current()) useThemeChoice.setState({ failed: request });
    } finally {
      if (useThemeChoice.getState().pending === request)
        useThemeChoice.setState({ pending: undefined });
    }
  }
  const theme = useTheme((s) => s.theme);
  const setTheme = useTheme((s) => s.set);
  const wallpaperIds = useTheme((s) => s.packWallpaperIds);
  const setWallpaper = useTheme((s) => s.setPackWallpaper);
  const packs = usePacks((s) => s.packs).filter(
    (pack) => pack.kind === "theme",
  );
  const hydrated = usePacks((s) => s.selectedTheme);
  const current =
    hydrated?.kind === "theme" && hydrated.id === theme ? hydrated : undefined;
  const selectedWallpaperId = current
    ? selectedPackWallpaper(current, wallpaperIds)?.id
    : undefined;

  const cards = (
    items: { id: string; name: string; swatch: [string, string, string] }[],
  ) =>
    items.map((item) => (
      <div key={item.id} className="grid min-w-0 content-start gap-1">
        <ThemePreviewCard
          {...item}
          wallpaperId={wallpaperIds[item.id]}
          preparing={
            preparing?.id === item.id && preparing.scope === currentScope
          }
          selected={theme === item.id}
          select={() => void selectTheme(item.id)}
        />
        {theme === item.id && (
          <SaveFeedback field="theme" value={item.id} label={item.name} />
        )}
        {failedSelection?.id === item.id &&
          failedSelection.scope === currentScope && (
            <p role="alert" className="[overflow-wrap:anywhere] text-sm">
              {t("settings.themeApplyFailed", {
                name:
                  packs.find((p) => p.id === failedSelection.id)?.name ??
                  failedSelection.id,
              })}{" "}
              <button
                type="button"
                className="underline"
                aria-label={
                  t("common.retry") +
                  " · " +
                  t("settings.theme") +
                  " · " +
                  t("settings.themeApplyFailed", { name: item.name })
                }
                onClick={() => {
                  document
                    .getElementById("theme-card-" + failedSelection.id)
                    ?.focus();
                  void selectTheme(failedSelection.id);
                }}
              >
                {t("common.retry")} · {t("settings.theme")}
              </button>
            </p>
          )}
      </div>
    ));

  return (
    <div data-testid="theme-picker" className="space-y-4">
      {!ALL_THEMES.includes(theme) &&
        !current &&
        !packs.some((p) => p.id === theme) && (
          <div className="text-sm [overflow-wrap:anywhere]">
            <p role="status">
              {t("settings.themeUnavailable", {
                name: theme,
                fallback: t("settings.theme_dark"),
              })}
            </p>
            <SaveFeedback field="theme" value={theme} label={theme} />
          </div>
        )}
      {failedSelection &&
        failedSelection.scope === currentScope &&
        !ALL_THEMES.includes(failedSelection.id) &&
        !packs.some((p) => p.id === failedSelection.id) && (
          <p role="alert" className="text-sm [overflow-wrap:anywhere]">
            {t("settings.themeApplyFailed", { name: failedSelection.name })}{" "}
            <button
              type="button"
              className="underline"
              onClick={() => {
                (
                  document.getElementById("theme-card-" + theme) ??
                  document.getElementById("theme-card-" + ALL_THEMES[0])
                )?.focus();
                useThemeChoice.setState({ failed: undefined });
              }}
            >
              {t("common.dismiss")}
            </button>
          </p>
        )}
      <div className="grid grid-cols-[repeat(auto-fit,minmax(min(100%,9rem),1fr))] gap-2">
        {cards(
          ALL_THEMES.map((id) => ({
            id,
            name: t(`settings.theme_${id}`),
            swatch: BASE_SWATCH[id],
          })),
        )}
      </div>
      <div>
        {packs.length > 0 && (
          <>
            <p className="mb-2 text-xs font-medium text-muted-foreground">
              {t("redesign.personalThemes")}
            </p>

            <div className="grid grid-cols-[repeat(auto-fill,minmax(min(100%,10rem),1fr))] gap-2">
              {cards(
                packs.map((pack) => ({
                  id: pack.id,
                  name: pack.name,
                  swatch: [
                    `hsl(${pack.colors.background ?? "185 20% 8%"})`,
                    `hsl(${pack.colors.signal ?? pack.colors.primary ?? "163 42% 61%"})`,
                    `hsl(${pack.colors["shell-rail"] ?? pack.colors.secondary ?? "178 17% 13%"})`,
                  ] as [string, string, string],
                })),
              )}
            </div>
          </>
        )}
        <SettingsRow
          id="setting-wallpaper"
          icon={<Image className="h-4 w-4" />}
          title={t("redesign.wallpaper")}
          desc={t("redesign.wallpaperDesc")}
          control={
            <Switch
              id="setting-wallpaper"
              data-testid="settings-wallpaper"
              checked={wallpaper}
              onCheckedChange={setWallpaperEnabled}
            />
          }
        />
        {current?.wallpapers && (
          <div
            className="mt-3"
            data-testid={
              current.id === "nature"
                ? "nature-wallpaper-picker"
                : current.id === "cat-acrylic"
                  ? "cat-acrylic-wallpaper-picker"
                  : "pack-wallpaper-picker"
            }
          >
            <p className="mb-2 text-xs font-medium text-muted-foreground">
              {t(
                current.id === "nature"
                  ? "settings.natureWallpapers"
                  : current.id === "cat-acrylic"
                    ? "settings.catAcrylicWallpapers"
                    : "redesign.wallpaper",
              )}
            </p>
            <div className="grid max-h-64 grid-cols-[repeat(auto-fill,minmax(min(100%,7rem),1fr))] gap-2 overflow-y-auto rounded-lg border border-border bg-card p-2">
              {current.wallpapers.map((wallpaper) => (
                <button
                  key={wallpaper.id}
                  type="button"
                  data-testid={`${current.id}-wallpaper-${wallpaper.id}`}
                  aria-label={wallpaper.title}
                  aria-pressed={selectedWallpaperId === wallpaper.id}
                  onClick={() => setWallpaper(wallpaper.id)}
                  className={cn(
                    "overflow-hidden rounded-md border text-left focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-offset-2",
                    selectedWallpaperId === wallpaper.id
                      ? "border-signal ring-2 ring-signal"
                      : "border-border",
                  )}
                >
                  <img
                    src={wallpaper.url}
                    alt=""
                    loading="lazy"
                    className="aspect-[3/2] w-full object-cover"
                  />
                  <span className="block [overflow-wrap:anywhere] px-1.5 py-1 text-[11px]">
                    {wallpaper.title}
                  </span>
                </button>
              ))}
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

/** Cards hydrate only while intersecting the visible settings panel. */
function ThemePreviewCard({
  id,
  name,
  swatch,
  wallpaperId,
  preparing,
  selected,
  select,
}: {
  id: string;
  name: string;
  swatch: [string, string, string];
  wallpaperId?: string;
  preparing: boolean;
  selected: boolean;
  select: () => void;
}) {
  const { t } = useTranslation();
  const card = useRef<HTMLDivElement>(null);
  const target = useRef<HTMLButtonElement>(null);
  const [visible, setVisible] = useState(false);
  useEffect(() => {
    if (!card.current) return;
    if (typeof IntersectionObserver === "undefined") {
      setVisible(true);
      return;
    }
    const observer = new IntersectionObserver((entries) =>
      setVisible(entries.some((entry) => entry.isIntersecting)),
    );
    observer.observe(card.current);
    return () => observer.disconnect();
  }, []);
  const preview = useThemePreview(id, wallpaperId, visible);
  return (
    <div ref={card} className="min-w-0">
      <button
        ref={target}
        type="button"
        id={"theme-card-" + id}
        data-testid={`theme-${id}`}
        aria-pressed={selected}
        onClick={select}
        className={cn(
          "group flex min-w-0 flex-col gap-2 w-full rounded-lg border p-1.5 text-left",
          selected
            ? "border-signal bg-signal/5"
            : "border-border hover:border-muted-foreground/40",
        )}
      >
        <span
          data-testid={`theme-preview-${id}`}
          data-preview-signal={swatch[1]}
          data-preview-rail={swatch[2]}
          className="flex h-12 items-center justify-center overflow-hidden rounded-lg ring-1 ring-inset ring-white/5"
          style={{ background: swatch[0] }}
        >
          {preview.value ? (
            <img
              src={preview.value}
              alt=""
              className="h-full w-full object-cover"
            />
          ) : (
            <span className="flex items-center gap-1.5">
              <span
                className="h-4 w-4 rounded-full ring-1 ring-white/20"
                style={{ background: swatch[1] }}
              />
              <span
                className="h-3 w-3 rounded-full ring-1 ring-white/15"
                style={{ background: swatch[2] }}
              />
            </span>
          )}
        </span>
        <span className="max-w-full [overflow-wrap:anywhere] px-1 pb-0.5 text-center text-xs font-medium">
          {selected && (
            <Check aria-hidden="true" className="inline size-3 me-1" />
          )}
          {name}
        </span>
      </button>
      {preview.loading && (
        <p role="status" className="text-xs [overflow-wrap:anywhere]">
          {t("settings.themePreviewLoading", { name })}
        </p>
      )}
      {preparing && (
        <p role="status" className="text-xs [overflow-wrap:anywhere]">
          {t("settings.themePreparing", { name })}
        </p>
      )}
      {preview.error && (
        <p role="alert" className="[overflow-wrap:anywhere] text-xs">
          {t("settings.themePreviewFailed", { name })}{" "}
          <button
            type="button"
            aria-label={
              t("common.retry") +
              " · " +
              t("settings.chatLayout.preview") +
              " · " +
              t("settings.themePreviewFailed", { name })
            }
            onClick={() => {
              target.current?.focus();
              preview.retry();
            }}
            className="underline"
          >
            {t("common.retry")} · {t("settings.chatLayout.preview")}
          </button>
        </p>
      )}
    </div>
  );
}
