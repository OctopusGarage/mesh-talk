import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import {
  applyAppIconTheme,
  selectDefaultAppIcon,
  type DefaultPreset,
  loadAppIconTheme,
  type IconTheme,
  type IconPresentation,
} from "@/lib/appIconTheme";

const MAX_BYTES = 4 * 1024 * 1024;

function appIconSurface(native: boolean, userAgent: string) {
  if (!native) return null;
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "dock";
  if (/Windows NT/i.test(userAgent)) return "shortcut";
  if (/Linux/i.test(userAgent)) return "tray";
  return null;
}

function pngBase64(file: File): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error);
    reader.onload = () => {
      const value = reader.result;
      if (typeof value !== "string" || !value.includes(",")) {
        reject(new Error("Cannot read icon"));
        return;
      }
      resolve(value.slice(value.indexOf(",") + 1));
    };
    reader.readAsDataURL(file);
  });
}

export function useAppIconSettings() {
  const surface = appIconSurface(isTauri(), navigator.userAgent);
  const [presentation, setPresentation] = useState<IconPresentation>();
  const [pendingPreset, setPendingPreset] = useState<DefaultPreset>();
  const [busy, setBusy] = useState(true);
  const [feedback, setFeedback] = useState<{
    message: string;
    failed?: boolean;
    marketplace?: boolean;
  }>();

  useEffect(() => {
    if (!surface) return;
    let current = true;
    void loadAppIconTheme()
      .then((value) => {
        if (current) setPresentation(value);
      })
      .catch(() => {
        if (current)
          setFeedback({ message: "settings.appIconLoadFailed", failed: true });
      })
      .finally(() => {
        if (current) setBusy(false);
      });
    return () => {
      current = false;
    };
  }, [surface]);

  const change = async (input?: File | IconTheme, marketplace = false) => {
    setFeedback(undefined);
    if (input instanceof File && input.size > MAX_BYTES) {
      setFeedback({ message: "settings.appIconInvalid", failed: true });
      return;
    }
    setBusy(true);
    try {
      let theme: IconTheme;
      if (input instanceof File) {
        const desktop = await pngBase64(input);
        theme =
          surface === "tray"
            ? { brand: desktop, tray: desktop, window: desktop }
            : { desktop };
      } else {
        theme = input ?? {};
      }
      const applied = await applyAppIconTheme(theme, !(input instanceof File));
      setPresentation(applied);
      if (applied.warning) {
        setFeedback({
          message: "settings.appIconApplyPartial",
          marketplace,
          failed: true,
        });
      } else if (marketplace) {
        setFeedback({ message: "settings.appIconApplied", marketplace });
      }
    } catch {
      setFeedback({
        message: "settings.appIconSaveFailed",
        marketplace,
        failed: true,
      });
    } finally {
      setBusy(false);
    }
  };
  const chooseDefault = async (preset: DefaultPreset) => {
    if (preset === presentation?.defaultPreset) return;
    setPendingPreset(preset);
    setBusy(true);
    setFeedback(undefined);
    try {
      const applied = await selectDefaultAppIcon(preset);
      setPresentation(applied);
      if (applied.warning)
        setFeedback({ message: "settings.appIconApplyPartial", failed: true });
    } catch {
      setFeedback({ message: "settings.appIconSaveFailed", failed: true });
    } finally {
      setBusy(false);
      setPendingPreset(undefined);
    }
  };
  const createShortcut = async () => {
    setBusy(true);
    setFeedback(undefined);
    try {
      await invoke("create_app_icon_shortcut");
      setFeedback({ message: "settings.appIconShortcutReady" });
    } catch (error) {
      setFeedback({
        message:
          typeof error === "string" ? error : "settings.appIconShortcutFailed",
        failed: true,
      });
    } finally {
      setBusy(false);
    }
  };
  return {
    surface,
    presentation,
    busy,
    feedback,
    pendingPreset,
    change,
    chooseDefault,
    createShortcut,
  };
}

export type AppIconController = ReturnType<typeof useAppIconSettings>;
