// @vitest-environment jsdom
import { act, createElement, Fragment, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { strToU8, zipSync } from "fflate";
import { readFileSync } from "node:fs";
import { URL as FileURL } from "node:url";
import { ImageWaitSurface } from "../ReceiveProgress";
import { Logo } from "@/components/Logo";
import aurora from "@/assets/default-icons/aurora.png";
import classic from "@/assets/default-icons/classic.png";
import {
  loadAppIconTheme,
  selectDefaultAppIcon,
  useAppBrand,
} from "@/lib/appIconTheme";
import { useAuth } from "@/store/auth";
import { usePacks } from "@/store/packs";
import { AppIconMarketplace } from "./AppIconMarketplace";
import { AppIconSettings, AppIconMarketplacePanel } from "./AppIconSettings";
import { useAppIconSettings } from "./useAppIconSettings";

const market = vi.hoisted(() => ({
  fetchMarketplace: vi.fn(),
  downloadMarketplacePack: vi.fn(),
  digest: vi.fn(),
  officialMarketplace: {
    id: "official",
    url: "https://example.com/catalog.json",
  },
}));
vi.mock("@/lib/marketplace", async (original) => ({
  ...(await original<typeof import("@/lib/marketplace")>()),
  ...market,
}));

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: native.invoke,
}));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string, options?: { name?: string }) =>
      options?.name ? key + ": " + options.name : key,
  }),
}));

function IconSettingsHarness() {
  const controller = useAppIconSettings();
  const [marketOpen, setMarketOpen] = useState(false);
  return createElement(
    Fragment,
    null,
    createElement(AppIconSettings, {
      controller,
      onBrowse: () => setMarketOpen(true),
    }),
    marketOpen &&
      createElement(
        Fragment,
        null,
        createElement(
          "button",
          { onClick: () => setMarketOpen(false) },
          "Close marketplace",
        ),
        createElement(AppIconMarketplacePanel, { controller }),
      ),
  );
}

async function expandDetails(host: HTMLElement) {
  const toggle = host.querySelector<HTMLButtonElement>(
    "button[aria-expanded]",
  )!;
  expect(toggle.getAttribute("aria-expanded")).toBe("false");
  await act(async () => toggle.click());
  expect(toggle.getAttribute("aria-expanded")).toBe("true");
}

const defaults = {
  desktop: null,
  brand: null,
  customized: false,
  warning: false,
};

afterEach(() => {
  useAppBrand.setState({
    desktopSrc: null,
    brandSrc: null,
    text: null,
    imageWait: null,
  });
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
    await act(async () => root.render(createElement(IconSettingsHarness)));
    expect(host.textContent).not.toContain("settings.appIconDockDesc");
    await expandDetails(host);
    expect(host.textContent).toContain("settings.appIconDockDesc");
    expect(host.textContent).not.toContain("settings.appIconShortcut");
    platform.mockReturnValue("Linux x86_64");
    await act(async () => root.render(createElement(IconSettingsHarness)));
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
    await act(async () => root.render(createElement(IconSettingsHarness)));
    expect(host.querySelector("img")?.getAttribute("src")).toBe(
      "data:image/png;base64,aW1hZ2U=",
    );
    expect(useAppBrand.getState().brandSrc).toBe(
      "data:image/png;base64,aW1hZ2U=",
    );
    const click = (name: string) =>
      act(async () => {
        Array.from(host.querySelectorAll("button"))
          .find((item) => item.textContent === name)!
          .click();
      });
    await expandDetails(host);
    await click("settings.appIconReset");
    expect(native.invoke).toHaveBeenNthCalledWith(2, "set_app_icon_theme", {
      theme: {},
      shortcut: true,
    });
    expect(useAppBrand.getState().brandSrc).toBeNull();
    expect(host.querySelector("img")?.getAttribute("src")).toBe(classic);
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
  market.fetchMarketplace.mockResolvedValue([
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
          createElement(IconSettingsHarness),
          createElement(ImageWaitSurface),
          createElement(Logo, { title: "Brand mark" }),
        ),
      ),
    );
    await expandDetails(host);
    expect(market.fetchMarketplace).not.toHaveBeenCalled();
    await click("settings.appIconMarketplaceOpen");
    expect(market.downloadMarketplacePack).not.toHaveBeenCalled();
    await click("Football Icons");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "settings.appIconMarketplaceFailed",
    );
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await click("settings.appIconMarketplaceRetry");
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await click("settings.appIconMarketplaceApply: Ball");
    expect(host.textContent).toContain("settings.appIconApplied");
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
    await click("settings.appIconMarketplaceApply: Legacy");
    expect(native.invoke).toHaveBeenLastCalledWith("set_app_icon_theme", {
      theme: {
        desktop: encoded,
        tray: undefined,
        brand: undefined,
        window: undefined,
      },
      shortcut: true,
    });
    expect(
      host.querySelector('img[alt="Brand mark"]')?.getAttribute("src"),
    ).toBe("data:image/png;base64," + encoded);
    expect(useAppBrand.getState().text).toBeNull();
    expect(host.querySelector(".image-wait-trace")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    Reflect.deleteProperty(HTMLImageElement.prototype, "decode");
  }
});

it("restores focus to the listing on Back and cancels the download without refetching catalogs", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  native.invoke.mockResolvedValue(defaults);
  market.fetchMarketplace.mockResolvedValue([
    {
      kind: "app-icon",
      id: "test.icons",
      name: "Football Icons",
      file: "icons.zip",
    },
  ]);
  let finish!: (bytes: Uint8Array) => void;
  market.downloadMarketplacePack.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const click = (label: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((item) => item.textContent === label)!
        .click(),
    );
  try {
    await act(async () => root.render(createElement(IconSettingsHarness)));
    await expandDetails(host);
    await click("settings.appIconMarketplaceOpen");
    await click("Football Icons");
    expect(document.activeElement?.textContent).toBe(
      "settings.appIconMarketplaceBack",
    );
    expect(host.querySelector('[role="status"]')?.textContent).toBe(
      "settings.appIconMarketplaceLoading",
    );
    const signal: AbortSignal = market.downloadMarketplacePack.mock.calls[0][2];
    await click("settings.appIconMarketplaceBack");
    expect(signal.aborted).toBe(true);
    await act(async () => finish(new Uint8Array()));
    expect(document.activeElement?.textContent).toBe("Football Icons");
    expect(market.fetchMarketplace).toHaveBeenCalledTimes(1);
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(market.digest).not.toHaveBeenCalled();
    expect(native.invoke).toHaveBeenCalledTimes(1);
    await click("Close marketplace");
    expect(host.textContent).not.toContain("Football Icons");
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it.each(["Glacier", "Aurora", "Graphite", "Sorbet", "Pearl", "Pine"])(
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
      await act(async () => root.render(createElement(IconSettingsHarness)));
      expect(host.textContent).toContain("settings.appIconCustom");
      expect(host.querySelector("fieldset")).toBeNull();
      await expandDetails(host);
      expect(host.querySelector("legend")?.textContent).toBe(
        "settings.appIconFallback",
      );
      const choice = Array.from(host.querySelectorAll("button")).find(
        (button) => button.textContent === `settings.defaultIcon${label}`,
      )!;
      await act(async () => choice.click());
      expect(native.invoke).toHaveBeenLastCalledWith("set_default_app_icon", {
        preset,
      });
      expect(choice.getAttribute("aria-pressed")).toBe("true");
      expect(host.textContent).toContain(
        "settings.appIconUsePreset: settings.defaultIcon" + label,
      );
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
    await act(async () => root.render(createElement(IconSettingsHarness)));
    await expandDetails(host);
    const choice = (name: string) =>
      [...host.querySelectorAll("button")].find(
        (button) => button.textContent === "settings.defaultIcon" + name,
      )!;
    expect(host.querySelector('input[type="checkbox"]')).toBeNull();
    await act(async () => choice("Aurora").click());
    expect(native.invoke).toHaveBeenLastCalledWith("set_default_app_icon", {
      preset: "aurora",
    });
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

it("filters duplicate icon listings by source and retires a pending download when its publisher is removed", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const source = { id: "custom", url: "https://team.example/catalog.json" };
  const scope = { owner: "source-test", account: "verified", session: "live" };
  const previousScope = usePacks.getState().scope;
  const previousUser = useAuth.getState().user;
  usePacks.setState({ scope });
  useAuth.setState({
    user: { id: scope.owner, username: "tester", display_name: "Tester" },
  });
  native.invoke.mockResolvedValue([source]);
  const entry = {
    kind: "app-icon",
    id: "same.pack",
    name: "Shared icons",
    file: "same.zip",
  };
  market.fetchMarketplace.mockResolvedValue([entry]);
  let finish!: (bytes: Uint8Array) => void;
  market.downloadMarketplacePack.mockImplementation(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  const apply = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(AppIconMarketplace, { busy: false, onApply: apply }),
      ),
    );
    const listings = () =>
      [...host.querySelectorAll("button")].filter((button) =>
        button.textContent?.includes("Shared icons"),
      );
    expect(listings()).toHaveLength(2);
    const filter = host.querySelector("select")!;
    await act(async () => {
      filter.value = source.id;
      filter.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(listings()).toHaveLength(1);
    await act(async () => listings()[0].click());
    expect(market.downloadMarketplacePack).toHaveBeenCalledWith(
      source,
      "same.zip",
      expect.any(AbortSignal),
    );
    const signal = market.downloadMarketplacePack.mock
      .calls[0][2] as AbortSignal;
    await act(async () => {
      window.dispatchEvent(
        new CustomEvent("mesh-talk-marketplace-sources", {
          detail: { owner: scope.owner, rows: [] },
        }),
      );
    });
    expect(signal.aborted).toBe(true);
    await act(async () => finish(new Uint8Array()));
    expect(market.digest).not.toHaveBeenCalled();
    expect(apply).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain(source.url);
  } finally {
    await act(async () => root.unmount());
    usePacks.setState({ scope: previousScope });
    useAuth.setState({ user: previousUser });
    localStorage.clear();
  }
});

const encodedPng = btoa("PNG");
it.each([
  {
    platform: "Linux",
    theme: { brand: encodedPng, tray: encodedPng, window: encodedPng },
  },
  { platform: "Windows NT", theme: { desktop: encodedPng } },
])(
  "imports a local PNG on $platform after a failed load and rejects oversized files",
  async ({ platform, theme }) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(platform);
    native.invoke
      .mockRejectedValueOnce(new Error("Load failed"))
      .mockResolvedValueOnce({ ...defaults, warning: true });
    const host = document.createElement("div");
    const root = createRoot(host);
    try {
      await act(async () => root.render(createElement(IconSettingsHarness)));
      const feedback = () => host.querySelector('[role="alert"]')?.textContent;
      expect(feedback()).toBe("settings.appIconLoadFailed");
      await expandDetails(host);
      const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
      const choose = (file: File) => {
        Object.defineProperty(input, "files", {
          configurable: true,
          value: [file],
        });
        input.dispatchEvent(new Event("change", { bubbles: true }));
      };
      await act(async () =>
        choose(new File([new Uint8Array(4 * 1024 * 1024 + 1)], "large.png")),
      );
      expect(feedback()).toBe("settings.appIconInvalid");
      expect(native.invoke).toHaveBeenCalledTimes(1);
      const image = new File(["PNG"], "icon.png", { type: "image/png" });
      await act(async () => {
        choose(image);
        await vi.waitFor(() =>
          expect(native.invoke).toHaveBeenCalledWith("set_app_icon_theme", {
            theme,
            shortcut: false,
          }),
        );
      });
      expect(feedback()).toBe("settings.appIconApplyPartial");
      expect(input.disabled).toBe(false);
      vi.spyOn(FileReader.prototype, "readAsDataURL").mockImplementation(
        function (this: FileReader) {
          this.dispatchEvent(new ProgressEvent("error"));
        },
      );
      await act(async () => choose(image));
      expect(feedback()).toBe("settings.appIconSaveFailed");
      expect(native.invoke).toHaveBeenCalledTimes(2);
      if (platform === "Windows NT") {
        native.invoke.mockRejectedValueOnce("Shortcut creation unavailable");
        await act(async () =>
          [...host.querySelectorAll("button")]
            .find(
              (button) => button.textContent === "settings.appIconShortcut",
            )!
            .click(),
        );
        expect(feedback()).toBe("Shortcut creation unavailable");
      }
    } finally {
      await act(async () => root.unmount());
    }
  },
);

it("skips native icon loading for an unsupported platform", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Unknown OS");
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(IconSettingsHarness)));
    expect(host.childElementCount).toBe(0);
    expect(native.invoke).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("resolves built-in artwork locally and restores it after clearing a custom theme", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const preset = { ...defaults, defaultPreset: "aurora" };
  native.invoke
    .mockResolvedValueOnce(preset)
    .mockResolvedValueOnce({ ...preset, customized: true, brandText: "Custom" })
    .mockResolvedValueOnce(preset)
    .mockResolvedValueOnce({ ...defaults, defaultPreset: "classic" });
  const host = document.createElement("div");
  const root = createRoot(host);
  const src = () => host.querySelector("img")?.getAttribute("src");
  try {
    await act(async () => root.render(createElement(Logo, { tile: true })));
    await act(async () => {
      await loadAppIconTheme();
    });
    expect(src()).toBe(aurora);
    await act(async () => {
      await loadAppIconTheme();
    });
    expect(src()).toBe(classic);
    await act(async () => {
      await loadAppIconTheme();
    });
    expect(src()).toBe(aurora);
    await act(async () => {
      await selectDefaultAppIcon("classic");
    });
    expect(src()).toBe(classic);
  } finally {
    await act(async () => root.unmount());
  }
});

it("discards a stale icon theme load after a newer selection updates the brand", async () => {
  let resolveStale!: (value: unknown) => void;
  native.invoke
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveStale = resolve;
        }),
    )
    .mockResolvedValueOnce({
      ...defaults,
      desktop: "YXVyb3Jh",
      brand: "YXVyb3Jh",
      brandText: "Aurora Brand",
      defaultPreset: "aurora",
    });
  const pendingLoad = loadAppIconTheme();
  await selectDefaultAppIcon("aurora");
  resolveStale({
    ...defaults,
    desktop: "c3RhbGU=",
    brand: "c3RhbGU=",
    brandText: "Stale Brand",
  });
  await pendingLoad;
  expect(useAppBrand.getState().desktopSrc).toBe(
    "data:image/png;base64,YXVyb3Jh",
  );
  expect(useAppBrand.getState().brandSrc).toBe(
    "data:image/png;base64,YXVyb3Jh",
  );
  expect(useAppBrand.getState().text).toBe("Aurora Brand");
});
