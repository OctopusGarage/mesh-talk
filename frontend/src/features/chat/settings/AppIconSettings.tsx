import { useEffect, useState } from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";

import { AppIconMarketplace } from "./AppIconMarketplace";

const MAX_BYTES = 4 * 1024 * 1024;
const buttonClass =
  "rounded-md border border-border px-2.5 py-1.5 hover:bg-accent disabled:opacity-50";

function appIconSurface(native: boolean, userAgent: string) {
  if (!native) return null;
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "dock";
  if (/Windows NT/i.test(userAgent)) return "shortcut";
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

export function AppIconSettings() {
  const { t } = useTranslation();
  const surface = appIconSurface(isTauri(), navigator.userAgent);
  const [marketOpen, setMarketOpen] = useState(false);
  const [icon, setIcon] = useState<string | null>(null);
  const [busy, setBusy] = useState(true);
  const [feedback, setFeedback] = useState<{
    message: string;
    failed?: boolean;
  }>();

  useEffect(() => {
    if (!surface) return;
    let current = true;
    void invoke<string | null>("get_custom_app_icon")
      .then((value) => {
        if (current) setIcon(value);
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

  if (!surface) return null;

  const change = async (file?: File | string) => {
    setFeedback(undefined);
    if (file instanceof File && file.size > MAX_BYTES) {
      setFeedback({ message: "settings.appIconInvalid", failed: true });
      return;
    }
    setBusy(true);
    try {
      setIcon(
        await invoke<string | null>("set_custom_app_icon", {
          png: file instanceof File ? await pngBase64(file) : (file ?? null),
        }),
      );
    } catch {
      setFeedback({ message: "settings.appIconSaveFailed", failed: true });
    } finally {
      setBusy(false);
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
  return (
    <section className="space-y-2 pb-4" aria-labelledby="app-icon-heading">
      <h3 id="app-icon-heading" className="text-sm font-medium">
        {t("settings.appIcon")}
      </h3>
      <p className="text-xs text-muted-foreground">
        {t(
          surface === "dock"
            ? "settings.appIconDockDesc"
            : "settings.appIconShortcutDesc",
        )}
      </p>
      <div className="flex flex-wrap items-center gap-2 text-xs">
        {icon && (
          <img
            width={48}
            height={48}
            className="size-12 object-contain"
            src={`data:image/png;base64,${icon}`}
            alt={t("settings.appIconPreview")}
          />
        )}
        <button
          type="button"
          className={buttonClass}
          aria-expanded={marketOpen}
          onClick={() => setMarketOpen(!marketOpen)}
        >
          {t(
            marketOpen
              ? "settings.appIconMarketplaceClose"
              : "settings.appIconMarketplaceOpen",
          )}
        </button>
        <label className={buttonClass}>
          {t("settings.appIconImport")}
          <input
            className="sr-only"
            type="file"
            accept="image/png,.png"
            disabled={busy}
            aria-label={t("settings.appIconImport")}
            onChange={(event) => {
              const file = event.currentTarget.files?.[0];
              event.currentTarget.value = "";
              if (file) void change(file);
            }}
          />
        </label>
        <button
          type="button"
          className={buttonClass}
          disabled={busy || !icon}
          onClick={() => void change()}
        >
          {t("settings.appIconReset")}
        </button>
        {surface === "shortcut" && (
          <button
            type="button"
            className={buttonClass}
            disabled={busy}
            onClick={() => void createShortcut()}
          >
            {t("settings.appIconShortcut")}
          </button>
        )}
      </div>
      {marketOpen && <AppIconMarketplace busy={busy} onApply={change} />}
      {feedback && (
        <p
          role={feedback.failed ? "alert" : "status"}
          className={
            feedback.failed
              ? "text-xs text-destructive"
              : "text-xs text-muted-foreground"
          }
        >
          {t(feedback.message)}
        </p>
      )}
    </section>
  );
}
