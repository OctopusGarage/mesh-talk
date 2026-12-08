// @vitest-environment jsdom
import { act, createElement, useContext, useState } from "react";
import { MarketplaceSourceFilter } from "@/components/usePackMarketplaces";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import {
  AppearanceMarketplace,
  type AppearanceMarketCategory,
} from "./AppearanceMarketplace";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@/components/PackManager", () => ({
  PackManager: function FilterProbe({
    kind,
    category,
  }: {
    kind: string;
    category?: string;
  }) {
    const filter = useContext(MarketplaceSourceFilter)!;
    return createElement(
      "div",
      null,
      createElement("output", null, category ?? kind),
      createElement(
        "button",
        {
          "data-testid": "select-custom-source",
          onClick: () => filter[1]("custom"),
        },
        filter[0] || "All sources",
      ),
    );
  },
}));

it("mounts only the requested pack browser and supports both avatar audiences", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  function Hub({ native }: { native: boolean }) {
    const [category, setCategory] = useState<AppearanceMarketCategory | null>(
      null,
    );
    return createElement(AppearanceMarketplace, {
      category,
      onCategoryChange: setCategory,
      iconMarketplace: native ? createElement("output", null, "icons") : null,
    });
  }
  const toggle = () =>
    host.querySelector<HTMLButtonElement>(
      '[data-testid="appearance-marketplace-toggle"]',
    )!;
  const switchTo = async (label: string) => {
    const button = Array.from(host.querySelectorAll("button")).find(
      (item) => item.textContent === label,
    )!;
    await act(async () => button.click());
  };
  try {
    await act(async () => root.render(createElement(Hub, { native: false })));
    expect(host.querySelector("output")).toBeNull();
    await act(async () => toggle().click());
    expect(host.querySelector("output")?.textContent).toBe("theme");
    expect(host.textContent).not.toContain("settings.appIcon");
    const sourceControl = () =>
      host.querySelector<HTMLButtonElement>(
        '[data-testid="select-custom-source"]',
      )!;
    await act(async () => sourceControl().click());
    await switchTo("packs.marketAvatars");
    expect(sourceControl().textContent).toBe("custom");
    expect(host.querySelector("output")?.textContent).toBe("personal");
    const select = host.querySelector("select")!;
    await act(async () => {
      select.value = "group";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.querySelector("output")?.textContent).toBe("group");
    await switchTo("composer.stickers");
    expect(host.querySelector("output")?.textContent).toBe("sticker");
    await act(async () => root.render(createElement(Hub, { native: true })));
    await switchTo("settings.appIcon");
    expect(host.querySelectorAll("output")).toHaveLength(1);
    expect(host.querySelector("output")?.textContent).toBe("icons");
    await act(async () => toggle().click());
    expect(host.querySelector("output")).toBeNull();
    await act(async () => toggle().click());
    expect(sourceControl().textContent).toBe("All sources");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
