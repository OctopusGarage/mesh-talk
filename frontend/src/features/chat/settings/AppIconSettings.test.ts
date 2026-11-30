// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { strToU8, zipSync } from "fflate";
import { readFileSync } from "node:fs";
import { URL as FileURL } from "node:url";
import { AppIconSettings } from "./AppIconSettings";

const market = vi.hoisted(() => ({
  fetchAppIconMarketplace: vi.fn(),
  downloadMarketplacePack: vi.fn(),
  digest: vi.fn(),
  officialMarketplace: {
    id: "official",
    url: "https://example.com/catalog.json",
  },
}));
vi.mock("@/lib/marketplace", () => market);

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: native.invoke,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  native.invoke.mockReset();
  vi.resetAllMocks();
});

it("shows Dock controls on macOS and hides unsupported Linux controls", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  native.invoke.mockResolvedValue(null);
  const platform = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("Macintosh");
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.textContent).toContain("settings.appIconDockDesc");
    expect(host.textContent).not.toContain("settings.appIconShortcut");
    platform.mockReturnValue("Linux x86_64");
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.textContent).toBe("");
  } finally {
    await act(async () => root.unmount());
  }
});

it("restores the preview from disk and sends an explicit reset followed by shortcut creation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT");
  native.invoke
    .mockResolvedValueOnce("aW1hZ2U=")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(undefined);
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.querySelector("img")?.getAttribute("src")).toBe(
      "data:image/png;base64,aW1hZ2U=",
    );
    const click = (name: string) =>
      act(async () => {
        Array.from(host.querySelectorAll("button"))
          .find((item) => item.textContent === name)!
          .click();
      });
    await click("settings.appIconReset");
    expect(native.invoke).toHaveBeenNthCalledWith(2, "set_custom_app_icon", {
      png: null,
    });
    expect(host.querySelector("img")).toBeNull();
    await click("settings.appIconShortcut");
    expect(native.invoke).toHaveBeenNthCalledWith(
      3,
      "create_app_icon_shortcut",
    );
    expect(host.querySelector('[role="status"]')?.textContent).toBe(
      "settings.appIconShortcutReady",
    );
  } finally {
    await act(async () => root.unmount());
  }
});

it("downloads on demand, rejects a bad digest, and applies only the explicitly selected icon", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  Object.defineProperty(HTMLImageElement.prototype, "decode", {
    configurable: true,
    value: vi.fn().mockResolvedValue(undefined),
  });
  native.invoke.mockResolvedValue(null);
  const png = readFileSync(
    new FileURL("../../../../../src-tauri/icons/icon.png", import.meta.url),
  );
  const manifest = {
    format: 1,
    id: "test.icons",
    version: "1.0.0",
    name: "Football Icons",
    kind: "app-icon",
    icons: [{ id: "ball", label: "Ball", file: "images/ball.png" }],
  };
  const bytes = zipSync({
    "manifest.json": strToU8(JSON.stringify(manifest)),
    "images/ball.png": png,
  });
  market.fetchAppIconMarketplace.mockResolvedValue([
    { ...manifest, file: "archive", sha256: "valid", bytes: bytes.length },
  ]);
  market.downloadMarketplacePack.mockResolvedValue(bytes);
  market.digest.mockResolvedValueOnce("invalid").mockResolvedValueOnce("valid");

  const host = document.createElement("div");
  const root = createRoot(host);
  const click = (name: string) =>
    act(async () => {
      const button = [...host.querySelectorAll("button")].find(
        (item) => item.textContent?.trim() === name,
      );
      expect(button).toBeDefined();
      button!.click();
    });
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(market.fetchAppIconMarketplace).not.toHaveBeenCalled();
    await click("settings.appIconMarketplaceOpen");
    expect(market.downloadMarketplacePack).not.toHaveBeenCalled();
    await click("Football Icons");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "settings.appIconMarketplaceFailed",
    );
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await click("settings.appIconMarketplaceRetry");
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await click("Ball");
    expect(native.invoke).toHaveBeenLastCalledWith("set_custom_app_icon", {
      png: png.toString("base64"),
    });
  } finally {
    await act(async () => root.unmount());
    Reflect.deleteProperty(HTMLImageElement.prototype, "decode");
  }
});
