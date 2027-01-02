import { invoke, isTauri } from "@tauri-apps/api/core";
import type { ImageWaitArtwork } from "./pack";
import { create } from "zustand";

import classic from "@/assets/default-icons/classic.png";
import glacier from "@/assets/default-icons/glacier.png";
import aurora from "@/assets/default-icons/aurora.png";
import graphite from "@/assets/default-icons/graphite.png";
import sorbet from "@/assets/default-icons/sorbet.png";
import pine from "@/assets/default-icons/pine.png";
import pearl from "@/assets/default-icons/pearl.png";

export const iconPresets = [
  { preset: "classic", icon: classic, label: "settings.defaultIconClassic" },
  { preset: "glacier", icon: glacier, label: "settings.defaultIconGlacier" },
  { preset: "aurora", icon: aurora, label: "settings.defaultIconAurora" },
  { preset: "graphite", icon: graphite, label: "settings.defaultIconGraphite" },
  { preset: "sorbet", icon: sorbet, label: "settings.defaultIconSorbet" },
  { preset: "pearl", icon: pearl, label: "settings.defaultIconPearl" },
  { preset: "pine", icon: pine, label: "settings.defaultIconPine" },
] as const;

export interface IconTheme {
  imageWait?: ImageWaitArtwork;
  desktop?: string;
  tray?: string;
  brand?: string;
  brandText?: string;
  window?: string;
}

export type DefaultPreset = (typeof iconPresets)[number]["preset"];

export interface IconPresentation {
  defaultPreset?: DefaultPreset;
  desktop: string | null;
  brand: string | null;
  brandText?: string | null;
  imageWait?: ImageWaitArtwork | null;
  customized: boolean;
  warning: boolean;
}

export const useAppBrand = create<{
  imageWait: ImageWaitArtwork | null;
  desktopSrc: string | null;
  brandSrc: string | null;
  text: string | null;
}>(() => ({
  imageWait: null,
  desktopSrc: null,
  brandSrc: null,
  text: null,
}));

export function useAppDisplayName() {
  return useAppBrand((state) => state.text ?? "Mesh-Talk");
}

function publishBrand(value: IconPresentation) {
  // Classic has separate tile and transparent artwork. Keep each surface's fallback.
  const presetSrc =
    !value.customized &&
    value.defaultPreset &&
    value.defaultPreset !== "classic"
      ? iconPresets.find((item) => item.preset === value.defaultPreset)?.icon
      : null;
  const desktopSrc = value.desktop
    ? `data:image/png;base64,${value.desktop}`
    : (presetSrc ?? null);
  useAppBrand.setState({
    imageWait: value.imageWait ?? null,
    desktopSrc,
    brandSrc: value.brand ? `data:image/png;base64,${value.brand}` : desktopSrc,
    text: value.brandText ?? null,
  });
}

let revision = 0;

export async function loadAppIconTheme() {
  const current = revision;
  const presentation = await invoke<IconPresentation>("get_app_icon_theme");
  if (current === revision) publishBrand(presentation);
  return presentation;
}

export function initializeAppBrand() {
  if (isTauri()) void loadAppIconTheme().catch(() => {});
}

export async function applyAppIconTheme(theme: IconTheme, shortcut: boolean) {
  const presentation = await invoke<IconPresentation>("set_app_icon_theme", {
    theme,
    shortcut,
  });
  revision += 1;
  publishBrand(presentation);
  return presentation;
}

export async function selectDefaultAppIcon(preset: DefaultPreset) {
  const value = await invoke<IconPresentation>("set_default_app_icon", {
    preset,
  });
  revision += 1;
  publishBrand(value);
  return value;
}
