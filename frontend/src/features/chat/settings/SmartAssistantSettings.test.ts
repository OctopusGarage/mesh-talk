// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { SmartAssistantSettings } from "./SmartAssistantSettings";
import {
  useSelectionMonitor,
  isExternalSelectionEnabled,
  setExternalSelectionEnabled,
} from "@/lib/externalSelection";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<typeof import("@/lib/platform")>()),
  isMacOverlay: () => true,
}));
vi.mock("@/lib/selectionOverlayPermission", () => ({
  watchSelectionOverlayPermission: () => () => {},
}));
vi.mock("../SelectionOverlayPermissionHelp", () => ({
  SelectionOverlayPermissionHelp: () => null,
}));

it("preserves selection intent while retrying monitor startup and requires confirmation to disable it", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const previous = isExternalSelectionEnabled(),
    monitor = useSelectionMonitor.getState();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  try {
    setExternalSelectionEnabled(false);
    useSelectionMonitor.setState({ failed: true });
    await act(async () =>
      root.render(createElement(SmartAssistantSettings, { saving: false })),
    );
    const control = host.querySelector<HTMLButtonElement>("[role=switch]")!;
    await act(async () => control.click());
    expect(isExternalSelectionEnabled()).toBe(true);
    await act(async () =>
      host.querySelector<HTMLButtonElement>("[role=alert] button")!.click(),
    );
    expect(useSelectionMonitor.getState().retry).toBe(monitor.retry + 1);
    await act(async () => control.click());
    expect(document.activeElement?.textContent).toBe("Cancel");
    expect(isExternalSelectionEnabled()).toBe(true);
    await act(async () =>
      (document.activeElement as HTMLButtonElement).click(),
    );
    await vi.waitFor(() => expect(document.activeElement).toBe(control));
    expect(isExternalSelectionEnabled()).toBe(true);
  } finally {
    act(() => root.unmount());
    host.remove();
    setExternalSelectionEnabled(previous);
    useSelectionMonitor.setState(monitor, true);
    vi.unstubAllGlobals();
  }
});
