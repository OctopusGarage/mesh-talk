import { getCurrentWindow } from "@tauri-apps/api/window";
import { useState, useEffect, useRef } from "react";
import { Copy, Minus, Square, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { needsCustomWindowControls } from "@/lib/platform";

/**
 * Custom minimize/maximize/close controls for the frameless window. We drop the native
 * title bar on Windows/Linux (macOS keeps its overlay traffic-lights), so the app draws its
 * own controls top-right. Renders nothing on macOS or in a plain browser (e2e/dev tab).
 *
 * Close routes through the normal window close → the Rust `on_window_event` handler honors
 * "minimize to tray" (hide vs quit), so this behaves exactly like the old native button.
 */
export function WindowControls() {
  const { t } = useTranslation();
  const [failed, setFailed] = useState(false);
  const recheck = useRef<() => void>(() => {});
  const latest = useRef(0);
  const [maximized, setMaximized] = useState<boolean>();
  const custom = needsCustomWindowControls();
  useEffect(() => {
    if (!custom) return;
    const native = getCurrentWindow();
    let live = true,
      reading = false,
      dirty = false;
    async function refresh() {
      if (reading) {
        dirty = true;
        return;
      }
      reading = true;
      try {
        do {
          dirty = false;
          const value = await native.isMaximized().catch(() => undefined);
          if (live && !dirty)
            setMaximized(typeof value === "boolean" ? value : undefined);
        } while (live && dirty);
      } finally {
        reading = false;
      }
    }
    recheck.current = refresh;
    void refresh();
    window.addEventListener("resize", refresh);
    return () => {
      live = false;
      recheck.current = () => {};
      window.removeEventListener("resize", refresh);
    };
  }, [custom]);
  const origin = useRef<HTMLButtonElement | null>(null);
  const perform = async (
    button: HTMLButtonElement,
    action: () => Promise<void>,
  ) => {
    origin.current = button;
    const ticket = ++latest.current;
    setFailed(false);
    try {
      await action();
    } catch {
      if (ticket === latest.current) setFailed(true);
    }
  };
  if (!custom) return null;
  const win = getCurrentWindow();
  const btn =
    "flex h-8 w-12 items-center justify-center text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:-outline-offset-2";
  return (
    <div
      data-testid="window-controls"
      className="fixed right-0 top-0 z-[60] flex select-none"
    >
      {failed && (
        <p
          role="alert"
          className="absolute right-1 top-full max-h-[min(50dvh,16rem)] overflow-y-auto w-48 max-w-[calc(100vw-1rem)] [overflow-wrap:anywhere] rounded border bg-popover p-2 text-sm"
        >
          {t("windowControls.failed")}{" "}
          <button
            type="button"
            className="min-h-9 underline"
            onClick={() => {
              origin.current?.focus();
              setFailed(false);
            }}
          >
            {t("common.dismiss")}
          </button>
        </p>
      )}
      <button
        type="button"
        aria-label={t("windowControls.minimize")}
        className={btn}
        onClick={(event) =>
          void perform(event.currentTarget, () => win.minimize())
        }
      >
        <Minus className="h-3.5 w-3.5" />
      </button>
      <button
        type="button"
        aria-label={t(
          maximized === undefined
            ? "windowControls.maximize"
            : maximized
              ? "windowControls.restore"
              : "windowControls.expand",
        )}
        className={btn}
        onClick={(event) =>
          void perform(event.currentTarget, async () => {
            await win.toggleMaximize();
            recheck.current();
          })
        }
      >
        {maximized ? (
          <Copy className="h-3 w-3" />
        ) : (
          <Square className="h-3 w-3" />
        )}
      </button>
      <button
        type="button"
        aria-label={t("common.close")}
        className={`${btn} hover:bg-red-600 hover:text-white`}
        onClick={(event) =>
          void perform(event.currentTarget, () => win.close())
        }
      >
        <X className="h-4 w-4" />
      </button>
    </div>
  );
}
