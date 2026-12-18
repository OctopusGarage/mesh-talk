import { Languages } from "lucide-react";
import { useEffect } from "react";
import { useTranslation } from "react-i18next";
import { triggerExternalSelectionAction } from "@/lib/externalSelection";

export function SelectionOverlayWindow() {
  const { t } = useTranslation();
  useEffect(() => {
    document.documentElement.setAttribute("data-window", "selection-overlay");
    return () => {
      document.documentElement.removeAttribute("data-window");
    };
  }, []);

  return (
    <main className="h-full w-full bg-transparent">
      <button
        type="button"
        aria-label={t("smartAssistant.ariaAction")}
        className="flex h-full w-full items-center justify-center rounded-full border border-border/70 bg-popover/95 text-foreground shadow-elevation backdrop-blur-sm hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
        onClick={() => {
          void triggerExternalSelectionAction().catch(() => {});
        }}
      >
        <Languages className="h-4 w-4" />
      </button>
    </main>
  );
}
