import {
  nativeAppearance,
  rememberPublicChoice,
} from "./appearancePersistence";
import { create } from "zustand";
import { installedTheme, usePacks, type PackScope } from "@/store/packs";
import type { ThemePack } from "@/lib/pack";

// Base modes use the default Ink & Signal look. Football and nature themes apply
// their own palette via `data-palette`; nature also selects a separate wallpaper.
export type Theme = string;

/** Personal palettes (driven by `html[data-palette=…]`); the rest are base modes. */
/** Every selectable theme, in display order. */
export const ALL_THEMES: Theme[] = ["dark", "light", "oled"];

const KEY = "mesh-talk-theme";
const PUBLIC_THEME_KEY = "mesh-talk-public-theme";
const WALLPAPER_KEY = "mesh-talk-wallpaper";
const PACK_WALLPAPERS_KEY = "mesh-talk-pack-wallpapers";
const LEGACY_PACK_WALLPAPER_KEY = "mesh-talk-pack-wallpaper";
const LEGACY_NATURE_WALLPAPER_KEY = "mesh-talk-nature-wallpaper";
const LEGACY_CAT_ACRYLIC_WALLPAPER_KEY = "mesh-talk-cat-acrylic-wallpaper";
let themeTransitionTimer: number | undefined;

// Browser state is an optional first-paint cache.
function cached(key: string) {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}
function cache(key: string, value: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else localStorage.setItem(key, value);
    return true;
  } catch {
    return false;
  }
}

function readWallpaper(): boolean {
  return cached(WALLPAPER_KEY) !== "off";
}

function applyWallpaper(enabled: boolean) {
  if (typeof document !== "undefined") {
    document.documentElement.dataset.wallpaper = enabled ? "on" : "off";
  }
}

function read(): Theme {
  const v =
    (nativeAppearance() ? cached(PUBLIC_THEME_KEY) : null) ?? cached(KEY);
  if (nativeAppearance() && v && !ALL_THEMES.includes(v)) return "dark";
  return v && /^[a-z0-9][a-z0-9._-]{2,79}$/.test(v) ? v : "dark";
}

function readPackWallpapers(
  activeTheme: string,
  readLegacy = false,
): Record<string, string> {
  if (nativeAppearance() && !readLegacy) return {};
  let selections: Record<string, string> = {};
  try {
    const saved = cached(PACK_WALLPAPERS_KEY);
    if (saved) {
      const parsed: unknown = JSON.parse(saved);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        selections = Object.fromEntries(
          Object.entries(parsed).filter(
            ([packId, wallpaperId]) =>
              /^[a-z0-9][a-z0-9._-]{2,79}$/.test(packId) &&
              typeof wallpaperId === "string" &&
              /^[a-z0-9-]+$/.test(wallpaperId),
          ),
        );
      }
    }
  } catch {
    // A damaged preference must not prevent the theme picker from loading.
  }
  const legacy = cached(LEGACY_PACK_WALLPAPER_KEY);
  const legacyNature = cached(LEGACY_NATURE_WALLPAPER_KEY);
  const legacyCatAcrylic = cached(LEGACY_CAT_ACRYLIC_WALLPAPER_KEY);
  const obsolete: string[] = [];
  let migrated = false;
  if (
    legacy &&
    !ALL_THEMES.includes(activeTheme) &&
    /^[a-z0-9-]+$/.test(legacy)
  ) {
    if (!selections[activeTheme]) {
      selections[activeTheme] = legacy;
      migrated = true;
    }
    obsolete.push(LEGACY_PACK_WALLPAPER_KEY);
  }
  if (legacyNature && /^[a-z0-9-]+$/.test(legacyNature)) {
    if (!selections.nature) {
      selections.nature = legacyNature;
      migrated = true;
    }
    obsolete.push(LEGACY_NATURE_WALLPAPER_KEY);
  }
  if (legacyCatAcrylic && /^[a-z0-9-]+$/.test(legacyCatAcrylic)) {
    if (!selections["cat-acrylic"]) {
      selections["cat-acrylic"] = legacyCatAcrylic;
      migrated = true;
    }
    obsolete.push(LEGACY_CAT_ACRYLIC_WALLPAPER_KEY);
  }
  if (
    !readLegacy &&
    (!migrated || cache(PACK_WALLPAPERS_KEY, JSON.stringify(selections)))
  ) {
    for (const key of obsolete) cache(key, null);
  }
  return selections;
}

export function selectedPackWallpaper(
  pack: ThemePack,
  selections: Record<string, string>,
): NonNullable<ThemePack["wallpapers"]>[number] | undefined {
  return (
    pack.wallpapers?.find((item) => item.id === selections[pack.id]) ??
    pack.wallpapers?.[0]
  );
}

let activeTokens: string[] = [];

function apply(
  t: Theme,
  animate: boolean,
  wallpaperSelections: Record<string, string>,
) {
  if (typeof document === "undefined") return;
  const root = document.documentElement;

  // Only structural surfaces soften a theme switch. Clear the prior timer so a rapid
  // second switch retargets from the current colors and cannot end the new transition.
  if (themeTransitionTimer !== undefined) {
    window.clearTimeout(themeTransitionTimer);
    themeTransitionTimer = undefined;
  }
  root.classList.remove("theme-transitioning");
  const reduceMotion =
    typeof window !== "undefined" &&
    window.matchMedia?.("(prefers-reduced-motion: reduce)").matches;
  if (animate && !reduceMotion) root.classList.add("theme-transitioning");

  for (const token of activeTokens) root.style.removeProperty(`--${token}`);
  activeTokens = [];
  root.style.removeProperty("--pack-wallpaper-url");
  const pack = installedTheme(t);
  const darkBase =
    t === "dark" ||
    t === "oled" ||
    pack?.base === "dark" ||
    (!pack && !ALL_THEMES.includes(t));
  root.classList.toggle("dark", darkBase);
  root.classList.toggle("oled", t === "oled");
  if (pack) {
    for (const [token, value] of Object.entries(pack.colors)) {
      root.style.setProperty(`--${token}`, value);
      activeTokens.push(token);
    }
    const wallpaper =
      selectedPackWallpaper(pack, wallpaperSelections)?.url ?? pack.wallpaper;
    if (wallpaper)
      root.style.setProperty("--pack-wallpaper-url", `url("${wallpaper}")`);
    root.setAttribute("data-pack-theme", "");
  } else root.removeAttribute("data-pack-theme");
  if (pack) root.setAttribute("data-palette", t);
  else root.removeAttribute("data-palette");

  if (animate && !reduceMotion) {
    themeTransitionTimer = window.setTimeout(() => {
      root.classList.remove("theme-transitioning");
      themeTransitionTimer = undefined;
    }, 180);
  }
}

const initial = read();
const initialWallpaper = readWallpaper();
const initialPackWallpapers = readPackWallpapers(initial);
apply(initial, false, initialPackWallpapers); // before first paint — no animation
applyWallpaper(initialWallpaper);

interface ThemeState {
  restoredScope: PackScope | null;
  theme: Theme;
  wallpaperEnabled: boolean;
  packWallpaperIds: Record<string, string>;
  /** Quick light↔dark toggle (the sidebar icon button); from any brand/oled it lands on dark. */
  toggle: () => void;
  /** Only an explicit picker change should animate from the previous palette. */
  set: (t: Theme, source?: "picker" | "restore") => void;
  setWallpaperEnabled: (enabled: boolean) => void;
  setPackWallpaper: (id: string) => void;
  refresh: (preserveMissing?: boolean) => void;
}

function persist(
  t: Theme,
  animate: boolean,
  wallpaperSelections: Record<string, string>,
) {
  if (!nativeAppearance()) cache(KEY, t);
  else if (ALL_THEMES.includes(t)) cache(PUBLIC_THEME_KEY, t);
  rememberPublicChoice("theme", t);
  apply(t, animate, wallpaperSelections);
}

export const useTheme = create<ThemeState>((set, get) => ({
  restoredScope: null,
  theme: initial,
  wallpaperEnabled: initialWallpaper,
  packWallpaperIds: initialPackWallpapers,
  toggle: () => {
    const next: Theme = get().theme === "light" ? "dark" : "light";
    persist(next, true, get().packWallpaperIds);
    set({ theme: next });
    if (ALL_THEMES.includes(next)) void usePacks.getState().prepareTheme(next);
  },
  set: (next: Theme, source = "picker") => {
    persist(next, source === "picker", get().packWallpaperIds);
    set({ theme: next });
    if (ALL_THEMES.includes(next)) void usePacks.getState().prepareTheme(next);
  },
  setWallpaperEnabled: (enabled: boolean) => {
    cache(WALLPAPER_KEY, enabled ? "on" : "off");
    rememberPublicChoice("wallpaper_enabled", enabled ? "on" : "off");
    applyWallpaper(enabled);
    set({ wallpaperEnabled: enabled });
  },
  setPackWallpaper: (id: string) => {
    const pack = installedTheme(get().theme);
    const wallpaper = pack?.wallpapers?.find((item) => item.id === id);
    if (!pack || !wallpaper) return;
    const selections = { ...get().packWallpaperIds, [pack.id]: wallpaper.id };
    if (!nativeAppearance()) {
      cache(PACK_WALLPAPERS_KEY, JSON.stringify(selections));
    }
    apply(get().theme, true, selections);
    set({ packWallpaperIds: selections });
  },
  refresh: (preserveMissing = false) => {
    const current = get().theme;
    if (
      !preserveMissing &&
      !ALL_THEMES.includes(current) &&
      !installedTheme(current)
    ) {
      persist("dark", false, get().packWallpaperIds);
      set({ theme: "dark" });
    } else apply(current, false, get().packWallpaperIds);
  },
}));

/** Small, validated values stored in the account preference log for linked devices. */
export function appearanceValues(): Record<string, string> {
  const state = useTheme.getState();
  return {
    theme: state.theme,
    wallpaper_enabled: state.wallpaperEnabled ? "on" : "off",
    pack_wallpaper_ids: JSON.stringify(state.packWallpaperIds),
  };
}

/** Only the explicit keep-source linking action can attribute legacy pack choices. */
export function legacyPackChoices(
  installed: Set<string>,
): Record<string, string> {
  const theme = cached(KEY) ?? "";
  const wallpaperIds = Object.fromEntries(
    Object.entries(readPackWallpapers(theme, true)).filter(([pack]) =>
      installed.has(pack),
    ),
  );
  const result: Record<string, string> = {};
  if (installed.has(theme)) result.theme = theme;
  if (Object.keys(wallpaperIds).length)
    result.pack_wallpaper_ids = JSON.stringify(wallpaperIds);
  return result;
}

/** Initial account seeding excludes defaults that have never been saved locally. */
export function savedAppearanceValues(): Record<string, string> {
  const values = appearanceValues();
  const storageKeys = [
    ["theme", KEY],
    ["wallpaper_enabled", WALLPAPER_KEY],
    ["pack_wallpaper_ids", PACK_WALLPAPERS_KEY],
  ] as const;
  return Object.fromEntries(
    storageKeys
      .filter(([key, storageKey]) => {
        const stored =
          (nativeAppearance() && key === "theme"
            ? cached(PUBLIC_THEME_KEY)
            : null) ?? cached(storageKey);
        return (
          stored !== null &&
          (!nativeAppearance() ||
            (key !== "pack_wallpaper_ids" &&
              (key !== "theme" || ALL_THEMES.includes(stored))))
        );
      })
      .map(([key]) => [key, values[key]]),
  );
}

export function applyLinkedAppearance(key: string, value: string | null): void {
  if (value === null) {
    if (key === "theme") value = "dark";
    else if (key === "wallpaper_enabled") value = "on";
    else if (key === "pack_wallpaper_ids") value = "{}";
    else return;
  }
  const state = useTheme.getState();
  if (key === "theme") {
    if (/^[a-z0-9][a-z0-9._-]{2,79}$/.test(value) && state.theme !== value) {
      // A hidden WebView can present the first transition frame on reopen.
      state.set(value, "restore");
    }
  } else if (key === "wallpaper_enabled") {
    if (value === "on" || value === "off")
      state.setWallpaperEnabled(value === "on");
  } else if (key === "pack_wallpaper_ids") {
    let parsed: unknown;
    try {
      parsed = JSON.parse(value);
    } catch {
      return;
    }
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return;
    const selected = Object.fromEntries(
      Object.entries(parsed).filter(
        ([packId, wallpaperId]) =>
          /^[a-z0-9][a-z0-9._-]{2,79}$/.test(packId) &&
          typeof wallpaperId === "string" &&
          /^[a-z0-9-]+$/.test(wallpaperId),
      ),
    );
    if (!nativeAppearance())
      cache(PACK_WALLPAPERS_KEY, JSON.stringify(selected));
    apply(state.theme, false, selected);
    useTheme.setState({ packWallpaperIds: selected });
  }
}
