import { invoke, isTauri } from "@tauri-apps/api/core";
import type { ImageWaitArtwork } from "./pack";
import { create } from "zustand";

export interface IconTheme {
  imageWait?: ImageWaitArtwork;
  desktop?: string;
  tray?: string;
  brand?: string;
  brandText?: string;
  window?: string;
}

export type DefaultPreset = "classic" | "glacier" | "aurora" | "graphite";

export interface IconPresentation {
  defaultPreset?: DefaultPreset;
  followCustomIcon?: boolean;
  desktop: string | null;
  brand: string | null;
  brandText?: string | null;
  imageWait?: ImageWaitArtwork | null;
  customized: boolean;
  warning: boolean;
}

export const useAppBrand = create<{
  imageWait: ImageWaitArtwork | null;
  png: string | null;
  text: string | null;
}>(() => ({
  imageWait: null,
  png: null,
  text: null,
}));

let revision = 0;

export async function loadAppIconTheme() {
  const current = revision;
  const presentation = await invoke<IconPresentation>("get_app_icon_theme");
  if (current === revision)
    useAppBrand.setState({
      imageWait: presentation.imageWait ?? null,
      png: presentation.brand,
      text: presentation.brandText ?? null,
    });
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
  useAppBrand.setState({
    imageWait: presentation.imageWait ?? null,
    png: presentation.brand,
    text: presentation.brandText ?? null,
  });
  return presentation;
}

export async function selectDefaultAppIcon(
  preset: DefaultPreset,
  followCustomIcon?: boolean,
) {
  const value = await invoke<IconPresentation>("set_default_app_icon", {
    preset,
    followCustomIcon,
  });
  revision += 1;
  useAppBrand.setState({
    png: value.brand,
    text: value.brandText ?? null,
    imageWait: value.imageWait ?? null,
  });
  return value;
}
