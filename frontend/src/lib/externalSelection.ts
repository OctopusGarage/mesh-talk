import { create } from "zustand";
const ENABLED_EVENT_NAME = "external-selection-enabled";
const ENABLED_KEY = "mesh-talk.external-selection.enabled";
function readEnabledValue(): boolean {
  if (typeof window === "undefined") return false;
  return window.localStorage.getItem(ENABLED_KEY) === "1";
}

export function isExternalSelectionEnabled(): boolean {
  return readEnabledValue();
}

export function setExternalSelectionEnabled(enabled: boolean): void {
  if (typeof window === "undefined") return;
  window.localStorage.setItem(ENABLED_KEY, enabled ? "1" : "0");
  window.dispatchEvent(
    new CustomEvent<boolean>(ENABLED_EVENT_NAME, { detail: enabled }),
  );
}

export function watchExternalSelectionEnabled(
  onChange: (enabled: boolean) => void,
): () => void {
  const handleCustom = (event: Event) => {
    const value = (event as CustomEvent<boolean>).detail;
    if (typeof value === "boolean") onChange(value);
  };
  const handleStorage = (event: StorageEvent) => {
    if (event.key !== ENABLED_KEY) return;
    onChange(readEnabledValue());
  };
  window.addEventListener(ENABLED_EVENT_NAME, handleCustom);
  window.addEventListener("storage", handleStorage);
  return () => {
    window.removeEventListener(ENABLED_EVENT_NAME, handleCustom);
    window.removeEventListener("storage", handleStorage);
  };
}

// Session-only feedback for the native monitor. The preference remains the user's intent.
export const useSelectionMonitor = create<{ failed: boolean; retry: number }>(
  () => ({ failed: false, retry: 0 }),
);
