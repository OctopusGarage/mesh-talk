import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type ExternalSelectionPayload = {
  active: boolean;
  bundleId: string;
  text: string;
  anchorX: number;
  anchorY: number;
};

const CHANGE_EVENT_NAME = "selection-overlay-changed";
const ACTION_EVENT_NAME = "selection-overlay-action";
const ENABLED_EVENT_NAME = "external-selection-enabled";
const ENABLED_KEY = "mesh-talk.external-selection.enabled";

function normalize(
  value: Record<string, unknown>,
): ExternalSelectionPayload | null {
  const active = value.active;
  const bundleId = value.bundleId;
  const text = value.text;
  const anchorX = value.anchorX;
  const anchorY = value.anchorY;
  if (
    typeof active !== "boolean" ||
    typeof bundleId !== "string" ||
    typeof text !== "string" ||
    typeof anchorX !== "number" ||
    typeof anchorY !== "number"
  )
    return null;
  return { active, bundleId, text, anchorX, anchorY };
}

export async function startExternalSelectionMonitor(
  onChange: (payload: ExternalSelectionPayload) => void,
  onAction?: (payload: ExternalSelectionPayload) => void,
): Promise<() => void> {
  let unlistenChange: UnlistenFn | undefined;
  let unlistenAction: UnlistenFn | undefined;
  try {
    await invoke("selection_overlay_set_active", { active: true });
    unlistenChange = await listen<Record<string, unknown>>(
      CHANGE_EVENT_NAME,
      ({ payload }) => {
        const next = normalize(payload);
        if (next) onChange(next);
      },
    );
    unlistenAction = await listen<Record<string, unknown>>(
      ACTION_EVENT_NAME,
      ({ payload }) => {
        const next = normalize(payload);
        if (next && onAction) onAction(next);
      },
    );
  } catch {
    return () => {};
  }
  return () => {
    unlistenChange?.();
    unlistenAction?.();
    void invoke("selection_overlay_set_active", { active: false }).catch(
      () => {},
    );
  };
}

export async function applyExternalSelectionText(text: string): Promise<void> {
  await invoke("selection_overlay_apply_text", { text });
}

export async function triggerExternalSelectionAction(): Promise<void> {
  await invoke("selection_overlay_trigger");
}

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
