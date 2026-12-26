import React from "react";
import ReactDOM from "react-dom/client";
import "@fontsource-variable/space-grotesk";
import App from "./App";
import { ErrorBoundary } from "./components/ErrorBoundary";
// Bundle fonts LOCALLY (offline desktop app, CSP-safe — no CDN). Variable packages.
import "./lib/theme"; // apply the persisted theme before first paint
import {
  restorePublicAppearance,
  reportAppearanceError,
} from "./lib/appearancePersistence";
import {
  savedAppearanceValues,
  applyLinkedAppearance,
  useTheme,
} from "./lib/theme";
import { usePacks } from "./store/packs";
import { savedLanguage, applyAccountLanguage, i18nReady } from "./lib/i18n";
import { applyPlatformClass } from "./lib/platform";
import "./index.css";

// Mark the root with `data-os="macos"` under the overlay title bar so the sidebar header
// gets traffic-light clearance (macOS only; no-op elsewhere). Runs before first paint.
applyPlatformClass();
const savedAppearance = savedAppearanceValues();
const language = savedLanguage();
if (language) savedAppearance.language = language;
void restorePublicAppearance(savedAppearance, (key, value) => {
  if (key === "language") applyAccountLanguage(value);
  else applyLinkedAppearance(key, value);
}).catch(reportAppearanceError);
void usePacks
  .getState()
  .load()
  .then(() => useTheme.getState().refresh(true))
  .catch((error) => {
    console.error("Could not load customization packs", error);
  });

// Desktop app: suppress the webview's native right-click context menu (Cut/Copy/Inspect…)
// in production builds so it doesn't behave like a browser. Kept in dev for debugging.
// Exception: regions that opt into a custom in-app menu (marked `[data-context-menu]`,
// e.g. message bubbles) keep their right-click so our own menu can open there.
if (import.meta.env.PROD) {
  document.addEventListener("contextmenu", (e) => {
    if ((e.target as Element | null)?.closest("[data-context-menu]")) return;
    e.preventDefault();
  });
}

void i18nReady.then(
  () => {
    ReactDOM.createRoot(document.getElementById("root")!).render(
      <React.StrictMode>
        <ErrorBoundary>
          <App />
        </ErrorBoundary>
      </React.StrictMode>,
    );
  },
  () => {
    ReactDOM.createRoot(document.getElementById("root")!).render(
      <main role="alert" className="p-6">
        <p>Mesh Talk could not load its language resources.</p>
        <button
          type="button"
          className="mt-4 rounded border px-4 py-2"
          onClick={() => window.location.reload()}
        >
          Retry
        </button>
      </main>,
    );
  },
);
