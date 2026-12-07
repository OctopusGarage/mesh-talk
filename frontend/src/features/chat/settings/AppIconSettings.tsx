import { useEffect, useState } from "react";
import {
  Check,
  LoaderCircle,
  ChevronDown,
  Grid2X2,
  Upload,
  RotateCcw,
} from "lucide-react";
import { Logo } from "@/components/Logo";
import { invoke, isTauri } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";

import {
  applyAppIconTheme,
  selectDefaultAppIcon,
  type DefaultPreset,
  loadAppIconTheme,
  type IconTheme,
  type IconPresentation,
} from "@/lib/appIconTheme";
import { AppIconMarketplace } from "./AppIconMarketplace";

import classic from "@/assets/default-icons/classic.png";
import glacier from "@/assets/default-icons/glacier.png";

import aurora from "@/assets/default-icons/aurora.png";
import graphite from "@/assets/default-icons/graphite.png";

const presets = [
  { preset: "classic", icon: classic, label: "settings.defaultIconClassic" },
  { preset: "glacier", icon: glacier, label: "settings.defaultIconGlacier" },
  { preset: "aurora", icon: aurora, label: "settings.defaultIconAurora" },
  { preset: "graphite", icon: graphite, label: "settings.defaultIconGraphite" },
] as const;

const MAX_BYTES = 4 * 1024 * 1024;
const buttonClass =
  "inline-flex min-h-8 items-center justify-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-45";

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

export function AppIconSettings() {
  const { t } = useTranslation();
  const surface = appIconSurface(isTauri(), navigator.userAgent);
  const [marketOpen, setMarketOpen] = useState(false);
  const [presentation, setPresentation] = useState<IconPresentation>();
  const icon = presentation?.desktop ?? presentation?.brand;
  const [pendingPreset, setPendingPreset] = useState<DefaultPreset>();
  const [busy, setBusy] = useState(true);
  const [feedback, setFeedback] = useState<{
    message: string;
    failed?: boolean;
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

  if (!surface) return null;

  const change = async (input?: File | IconTheme) => {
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
        setFeedback({ message: "settings.appIconApplyPartial", failed: true });
      }
    } catch {
      setFeedback({ message: "settings.appIconSaveFailed", failed: true });
    } finally {
      setBusy(false);
    }
  };
  const chooseDefault = async (
    preset: DefaultPreset,
    followCustomIcon?: boolean,
  ) => {
    if (
      followCustomIcon === undefined &&
      preset === presentation?.defaultPreset
    )
      return;
    setPendingPreset(preset);
    setBusy(true);
    setFeedback(undefined);
    try {
      const applied = await selectDefaultAppIcon(preset, followCustomIcon);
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
  return (
    <section
      className="overflow-hidden rounded-xl border bg-card text-card-foreground"
      aria-labelledby="app-icon-heading"
    >
      <div className="flex items-center gap-4 px-4 pb-3 pt-4">
        <div className="grid size-16 shrink-0 place-items-center rounded-2xl bg-muted/70 ring-1 ring-inset ring-border">
          {icon ? (
            <img
              width={48}
              height={48}
              className="size-12 object-contain"
              src={`data:image/png;base64,${icon}`}
              alt={t("settings.appIconPreview")}
            />
          ) : (
            <Logo size={48} tile />
          )}
        </div>
        <div className="min-w-0">
          <h3
            id="app-icon-heading"
            className="font-display text-base font-semibold leading-5 tracking-tight"
          >
            {t("settings.appIcon")}
          </h3>
          <p className="mt-1 max-w-prose text-xs leading-5 text-muted-foreground">
            {t(
              surface === "tray"
                ? "settings.appIconTrayDesc"
                : surface === "dock"
                  ? "settings.appIconDockDesc"
                  : "settings.appIconShortcutDesc",
            )}
          </p>
        </div>
      </div>
      {surface === "dock" && presentation?.defaultPreset && (
        <fieldset className="mx-4 mb-4 flex flex-wrap gap-2.5" disabled={busy}>
          <legend className="mb-2 text-xs font-medium">
            {t("settings.defaultAppIcon")}
          </legend>
          {presets.map(({ preset, icon, label }) => (
            <button
              key={preset}
              type="button"
              aria-pressed={presentation.defaultPreset === preset}
              aria-busy={pendingPreset === preset}
              className="group relative flex min-w-24 flex-col items-center gap-1.5 rounded-xl border bg-muted/30 px-4 pb-2 pt-3 text-xs font-medium transition-colors hover:bg-accent focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-primary aria-pressed:border-primary aria-pressed:bg-accent motion-reduce:transition-none"
              onClick={() => void chooseDefault(preset)}
            >
              <img
                className="drop-shadow-sm motion-safe:transition-transform motion-safe:duration-200 motion-safe:group-hover:-translate-y-0.5"
                src={icon}
                alt=""
                width={48}
                height={48}
              />
              {pendingPreset === preset && (
                <LoaderCircle
                  aria-hidden="true"
                  className="absolute right-1.5 top-1.5 size-3 text-primary motion-safe:animate-spin"
                />
              )}
              {presentation.defaultPreset === preset && (
                <Check
                  aria-hidden="true"
                  className="absolute right-1.5 top-1.5 size-3 text-primary"
                />
              )}
              {t(label)}
            </button>
          ))}
          <label className="flex w-full items-center gap-2 text-sm">
            <input
              type="checkbox"
              checked={presentation.followCustomIcon ?? false}
              onChange={(event) =>
                void chooseDefault(
                  presentation.defaultPreset!,
                  event.currentTarget.checked,
                )
              }
            />
            {t("settings.launchpadUseCustomIcon")}
          </label>
        </fieldset>
      )}
      <div className="flex flex-wrap items-center gap-1 px-4 pb-4">
        <button
          type="button"
          className="inline-flex min-h-8 items-center gap-2 rounded-md bg-secondary px-3 text-xs font-semibold text-secondary-foreground hover:bg-accent"
          aria-expanded={marketOpen}
          onClick={() => setMarketOpen(!marketOpen)}
        >
          <Grid2X2 className="size-3.5" aria-hidden="true" />
          {t(
            marketOpen
              ? "settings.appIconMarketplaceClose"
              : "settings.appIconMarketplaceOpen",
          )}
          <ChevronDown
            aria-hidden="true"
            className={marketOpen ? "size-3.5 rotate-180" : "size-3.5"}
          />
        </button>
        <label
          className={`${buttonClass} cursor-pointer focus-within:ring-2 focus-within:ring-ring`}
        >
          <Upload aria-hidden="true" className="size-3.5" />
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
          disabled={busy || !presentation?.customized}
          onClick={() => void change()}
        >
          <RotateCcw aria-hidden="true" className="size-3.5" />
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
              ? "px-4 pb-3 text-xs text-destructive"
              : "px-4 pb-3 text-xs text-muted-foreground"
          }
        >
          {t(feedback.message)}
        </p>
      )}
    </section>
  );
}
