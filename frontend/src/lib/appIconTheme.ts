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

export type DefaultPreset =
  "classic" | "glacier" | "aurora" | "graphite" | "sorbet" | "pearl" | "pine";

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
  desktop: string | null;
  png: string | null;
  text: string | null;
}>(() => ({
  imageWait: null,
  desktop: null,
  png: null,
  text: null,
}));

export function useAppDisplayName() {
  return useAppBrand((state) => state.text ?? "Mesh-Talk");
}

function publishBrand(value: IconPresentation) {
  useAppBrand.setState({
    imageWait: value.imageWait ?? null,
    desktop: value.desktop,
    png: value.brand ?? value.desktop,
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
