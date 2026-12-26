import { useEffect, useState, useRef } from "react";
import { invoke } from "@tauri-apps/api/core";
import {
  isExternalSelectionEnabled,
  useSelectionMonitor,
  watchExternalSelectionEnabled,
} from "@/lib/externalSelection";
import { isMacOverlay } from "@/lib/platform";
import { useTheme } from "@/lib/theme";
import { listen } from "@tauri-apps/api/event";
import {
  refreshSelectionRecipients,
  useSelectionServices,
} from "./useSelectionServices";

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
  const activeRequest = useRef(false);
  const retry = useSelectionMonitor((s) => s.retry);
  const theme = useTheme((s) => s.theme);
  const [enabled, setEnabled] = useState(isExternalSelectionEnabled);
  const { scope, options, loading } = useSelectionServices(
    enabled && isMacOverlay(),
    true,
  );
  useEffect(() => watchExternalSelectionEnabled(setEnabled), []);
  const listenerFailed = useRef(false);
  const menuFailed = useRef(false);
  useEffect(() => {
    menuFailed.current = false;
    if (!enabled || !isMacOverlay()) return;
    let live = true;
    const fail = () => {
      if (!live) return;
      menuFailed.current = true;
      useSelectionMonitor.setState({ failed: true });
    };
    const registration = Promise.resolve().then(() =>
      listen("selection-menu-unavailable", fail),
    );
    void registration.catch(fail);
    return () => {
      live = false;
      void registration.then((stop) => stop()).catch(() => {});
    };
  }, [enabled, retry]);
  const lastOptions = useRef<typeof options>(undefined);
  useEffect(() => {
    listenerFailed.current = false;
    if (!isMacOverlay() || !enabled) return;
    let live = true;
    const registration = Promise.resolve().then(() =>
      listen("selection-preference-changed", () => {
        if (live) refreshSelectionRecipients();
      }),
    );
    void registration.catch(() => {
      if (live) {
        listenerFailed.current = true;
        useSelectionMonitor.setState({ failed: true });
      }
    });
    return () => {
      live = false;
      void registration.then((stop) => stop?.()).catch(() => {});
    };
  }, [enabled, retry]);
  useEffect(
    () => () => {
      if (activeRequest.current)
        void invoke("selection_overlay_set_active", { active: false }).catch(
          () => {},
        );
    },
    [],
  );
  useEffect(() => {
    // A same-owner refresh retains live metadata and the native editor.
    // Only disable or a changed session may retire it while loading.
    if (
      !isMacOverlay() ||
      (loading &&
        (!activeRequest.current || lastOptions.current?.scope === scope))
    )
      return;
    let current = true;
    const active = enabled && !loading;
    const paletteOnly =
      activeRequest.current && !!options && options === lastOptions.current;
    lastOptions.current = options;
    activeRequest.current = active;
    useSelectionMonitor.setState({
      failed: listenerFailed.current || menuFailed.current,
    });
    void invoke("selection_overlay_set_active", {
      active,
      ...(active &&
        options && {
          options: JSON.stringify({
            ...options,
            paletteOnly,
            palette: selectionPalette(),
          }),
        }),
    }).catch(() => {
      if (current) useSelectionMonitor.setState({ failed: true });
    });
    return () => {
      current = false;
    };
  }, [enabled, options, loading, retry, theme, scope]);
  return null;
}
