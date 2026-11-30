import { invoke, isTauri } from "@tauri-apps/api/core";
import { create } from "zustand";

export interface IconTheme {
  desktop?: string;
  tray?: string;
  brand?: string;
  window?: string;
}

export interface IconPresentation {
  desktop: string | null;
  brand: string | null;
  customized: boolean;
  warning: boolean;
}

export const useAppBrand = create<{ png: string | null }>(() => ({
  png: null,
}));

let revision = 0;

export async function loadAppIconTheme() {
  const current = revision;
  const presentation = await invoke<IconPresentation>("get_app_icon_theme");
  if (current === revision) useAppBrand.setState({ png: presentation.brand });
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
  useAppBrand.setState({ png: presentation.brand });
  return presentation;
}
