// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { strToU8, zipSync } from "fflate";
import { readFileSync } from "node:fs";
import { URL as FileURL } from "node:url";
import { ImageWaitSurface } from "../ReceiveProgress";
import { Logo } from "@/components/Logo";
import { useAppBrand } from "@/lib/appIconTheme";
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
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));

const defaults = {
  desktop: null,
  brand: null,
  customized: false,
  warning: false,
};

afterEach(() => {
  useAppBrand.setState({ png: null, text: null, imageWait: null });
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  native.invoke.mockReset();
  vi.resetAllMocks();
});

it("shows Dock and tray controls on the corresponding platforms", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  native.invoke.mockResolvedValue(defaults);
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
    expect(host.textContent).toContain("settings.appIconTrayDesc");
  } finally {
    await act(async () => root.unmount());
  }
});

it("restores the preview from disk and sends an explicit reset followed by shortcut creation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT");
  native.invoke
    .mockResolvedValueOnce({
      ...defaults,
      desktop: "aW1hZ2U=",
      customized: true,
    })
    .mockResolvedValueOnce(defaults)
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
    expect(native.invoke).toHaveBeenNthCalledWith(2, "set_app_icon_theme", {
      theme: {},
      shortcut: true,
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
  native.invoke.mockResolvedValue(defaults);
  const png = readFileSync(
    new FileURL("../../../../../src-tauri/icons/icon.png", import.meta.url),
  );
  const manifest = {
    format: 1,
    id: "test.icons",
    version: "1.0.0",
    name: "Football Icons",
    kind: "app-icon",
    icons: [
      {
        id: "ball",
        label: "Ball",
        file: "images/ball.png",
        desktop: "images/ball.png",
        tray: "images/ball.png",
        brand: "images/ball.png",
        brandText: "Ball Talk",
        imageWait: { path: "M12 2L3 14H12Z", color: "#edb532", duration: 1200 },
        window: "images/ball.png",
      },
      { id: "legacy", label: "Legacy", file: "images/ball.png" },
    ],
  };
  const encoded = png.toString("base64");
  native.invoke
    .mockResolvedValueOnce(defaults)
    .mockResolvedValueOnce({
      ...defaults,
      desktop: encoded,
      brand: encoded,
      brandText: "Ball Talk",
      imageWait: { path: "M12 2L3 14H12Z", color: "#edb532", duration: 1200 },
      customized: true,
    })
    .mockResolvedValueOnce({ ...defaults, desktop: encoded, customized: true });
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
    await act(async () =>
      root.render(
        createElement(
          "div",
          null,
          createElement(AppIconSettings),
          createElement(ImageWaitSurface),
          createElement(Logo, { title: "Brand mark" }),
        ),
      ),
    );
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
    expect(native.invoke).toHaveBeenLastCalledWith("set_app_icon_theme", {
      theme: {
        desktop: encoded,
        tray: encoded,
        brand: encoded,
        brandText: "Ball Talk",
        imageWait: { path: "M12 2L3 14H12Z", color: "#edb532", duration: 1200 },
        window: encoded,
      },
      shortcut: true,
    });
    expect(host.querySelector('img[alt="Brand mark"]')).not.toBeNull();
    expect(useAppBrand.getState().text).toBe("Ball Talk");
    expect(host.querySelector(".image-wait-trace")?.getAttribute("d")).toBe(
      "M12 2L3 14H12Z",
    );
    await click("Legacy");
    expect(native.invoke).toHaveBeenLastCalledWith("set_app_icon_theme", {
      theme: {
        desktop: encoded,
        tray: undefined,
        brand: undefined,
        window: undefined,
      },
      shortcut: true,
    });
    expect(host.querySelector('svg[aria-label="Brand mark"]')).not.toBeNull();
    expect(useAppBrand.getState().text).toBeNull();
    expect(host.querySelector(".image-wait-trace")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    Reflect.deleteProperty(HTMLImageElement.prototype, "decode");
  }
});

it("cancels the selected icon download on Back and shows the refreshed empty catalog", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  native.invoke.mockResolvedValue(defaults);
  market.fetchAppIconMarketplace
    .mockResolvedValueOnce([
      { id: "test.icons", name: "Football Icons", file: "icons.zip" },
    ])
    .mockResolvedValueOnce([]);
  let finish!: (bytes: Uint8Array) => void;
  market.downloadMarketplacePack.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  const click = (label: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((item) => item.textContent === label)!
        .click(),
    );
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    const toggle = host.querySelector<HTMLButtonElement>(
      "button[aria-expanded]",
    )!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    await act(async () => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    await click("Football Icons");
    expect(host.querySelector('[role="status"]')?.textContent).toBe(
      "settings.appIconMarketplaceLoading",
    );
    const signal: AbortSignal = market.downloadMarketplacePack.mock.calls[0][2];
    await click("settings.appIconMarketplaceBack");
    expect(signal.aborted).toBe(true);
    await act(async () => finish(new Uint8Array()));
    expect(host.textContent).toContain("settings.appIconMarketplaceEmpty");
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(market.digest).not.toHaveBeenCalled();
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await act(async () => toggle.click());
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    expect(host.textContent).not.toContain("settings.appIconMarketplaceEmpty");
  } finally {
    await act(async () => root.unmount());
  }
});

it.each(["Glacier", "Aurora", "Graphite", "Sorbet", "Pearl"])(
  "selects %s without overwriting an active custom theme",
  async (label) => {
    const preset = label.toLowerCase();
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
    const saved = {
      ...defaults,
      customized: true,
      desktop: "Y3VzdG9t",
      brand: "Y3VzdG9t",
      defaultPreset: "classic",
    };
    native.invoke
      .mockResolvedValueOnce(saved)
      .mockResolvedValueOnce({ ...saved, defaultPreset: preset });
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      await act(async () => root.render(createElement(AppIconSettings)));
      const choice = Array.from(host.querySelectorAll("button")).find(
        (button) => button.textContent === `settings.defaultIcon${label}`,
      )!;
      await act(async () => choice.click());
      expect(native.invoke).toHaveBeenLastCalledWith("set_default_app_icon", {
        preset,
      });
      expect(choice.getAttribute("aria-pressed")).toBe("true");
      expect(host.querySelector("img")?.getAttribute("src")).toBe(
        "data:image/png;base64,Y3VzdG9t",
      );
    } finally {
      await act(async () => root.unmount());
    }
  },
);

it("keeps the active preset on failure and allows retry with a partial native update", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  const saved = { ...defaults, defaultPreset: "aurora" };
  native.invoke
    .mockResolvedValueOnce(saved)
    .mockRejectedValueOnce(new Error("Cannot write preset"))
    .mockResolvedValueOnce({
      ...saved,
      defaultPreset: "classic",
      warning: true,
    });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    const choice = (name: string) =>
      [...host.querySelectorAll("button")].find(
        (button) => button.textContent === "settings.defaultIcon" + name,
      )!;
    expect(host.querySelector('input[type="checkbox"]')).toBeNull();
    await act(async () => choice("Aurora").click());
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await act(async () => choice("Classic").click());
    expect(choice("Aurora").getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "settings.appIconSaveFailed",
    );
    await act(async () => choice("Classic").click());
    expect(choice("Classic").getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "settings.appIconApplyPartial",
    );
  } finally {
    await act(async () => root.unmount());
  }
});
