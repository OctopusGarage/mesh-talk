import { invoke } from "@tauri-apps/api/core";

export interface SelectionOverlayPermission {
  status: "granted" | "denied" | "prompt" | "unknown";
  platform: "macos" | "windows" | "linux" | "other";
  can_open_settings: boolean;
  can_drag?: boolean;
}

export const selectionOverlayPermission = {
  check: () =>
    invoke<SelectionOverlayPermission>("selection_overlay_permission"),
  request: () =>
    invoke<SelectionOverlayPermission>("request_selection_overlay_permission"),
  openSettings: () => invoke<void>("open_selection_overlay_settings"),
};
