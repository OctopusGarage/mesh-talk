// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { FileSettings, PersonalDownloadLimit } from "./FileSettings";
import type { SettingsController } from "./useSettingsController";
vi.mock("../AttachmentReceiveSettings", () => ({
  AttachmentReceiveSettings: () => null,
}));
const device = vi.hoisted(() => ({
  downloadLimit: vi.fn(),
  setDownloadLimit: vi.fn(),
}));
vi.mock("@/lib/api/deviceSettings", () => ({ deviceSettings: () => device }));

it("restores focus after a folder picker closes without stealing focus from another control", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const chooseDownloadDir = vi.fn();
  const other = document.body.appendChild(document.createElement("button"));
  const render = (choosingFolder: boolean) =>
    act(async () =>
      root.render(
        createElement(FileSettings, {
          controller: {
            settings: {},
            choosingFolder,
            chooseDownloadDir,
          } as unknown as SettingsController,
        }),
      ),
    );
  try {
    await render(false);
    const folder = host.querySelector<HTMLButtonElement>(
      "button#setting-download-folder",
    )!;
    await act(async () => folder.click());
    expect(chooseDownloadDir).toHaveBeenCalledOnce();
    await render(true);
    expect(folder.disabled).toBe(true);
    await render(false);
    expect(document.activeElement).toBe(folder);
    await act(async () => folder.click());
    await render(true);
    other.focus();
    await render(false);
    expect(document.activeElement).toBe(other);
  } finally {
    act(() => root.unmount());
    host.remove();
    other.remove();
    vi.unstubAllGlobals();
  }
});

it("clears a restored draft when the device already acknowledges that limit", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  const onDraft = vi.fn();
  device.downloadLimit.mockResolvedValueOnce(100);
  try {
    await act(async () =>
      root.render(
        createElement(PersonalDownloadLimit, {
          owner: "alice",
          device: "here",
          initialDraft: "100",
          onDraft,
        }),
      ),
    );
    expect(onDraft).toHaveBeenCalledWith(undefined);
    expect(device.setDownloadLimit).not.toHaveBeenCalled();
    expect(
      host.querySelector<HTMLSelectElement>("#setting-personal-download-limit")!
        .value,
    ).toBe("100");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});
