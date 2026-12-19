import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  isExternalSelectionEnabled,
  watchExternalSelectionEnabled,
} from "@/lib/externalSelection";
import { isMacOverlay } from "@/lib/platform";
import { useTheme } from "@/lib/theme";
import { useSelectionServices } from "./useSelectionServices";

function selectionPalette() {
  const root = document.documentElement;
  const style = getComputedStyle(root);
  const colors = Object.fromEntries(
    [
      "popover",
      "popover-foreground",
      "background",
      "foreground",
      "muted",
      "muted-foreground",
      "border",
      "primary",
      "primary-foreground",
      "accent",
    ].map((key) => [key, style.getPropertyValue("--" + key).trim()]),
  );
  return { ...colors, dark: root.classList.contains("dark") };
}

// The WebView supplies service metadata. External text stays native.
export function ExternalSelectionBridge() {
  const theme = useTheme((s) => s.theme);
  const [enabled, setEnabled] = useState(isExternalSelectionEnabled);
  const { options, loading } = useSelectionServices(
    enabled && isMacOverlay(),
    true,
    theme,
  );
  useEffect(() => watchExternalSelectionEnabled(setEnabled), []);
  useEffect(() => {
    if (loading || !enabled || !isMacOverlay()) return;
    const monitor = (active: boolean) =>
      void invoke("selection_overlay_set_active", {
        active,
        ...(active &&
          options && {
            options: JSON.stringify({
              ...options,
              palette: selectionPalette(),
            }),
          }),
      }).catch(() => {});
    monitor(true);
    return () => monitor(false);
  }, [enabled, options, loading]);
  return null;
}
