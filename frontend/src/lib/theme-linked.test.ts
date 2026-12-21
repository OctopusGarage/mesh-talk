// @vitest-environment jsdom
import { beforeEach, expect, it, vi } from "vitest";

const packs = vi.hoisted(() => ({
  selected: undefined as import("./pack").ThemePack | undefined,
}));
vi.mock("@/store/packs", () => ({
  usePacks: {
    getState: () => ({
      prepareTheme: async () => {
        packs.selected = undefined;
      },
    }),
  },
  installedTheme: (id: string) =>
    packs.selected?.id === id ? packs.selected : undefined,
}));

import {
  appearanceValues,
  savedAppearanceValues,
  applyLinkedAppearance,
  useTheme,
} from "./theme";

beforeEach(() => {
  localStorage.clear();
  packs.selected = undefined;
  useTheme.setState({
    theme: "dark",
    wallpaperEnabled: true,
    packWallpaperIds: {},
  });
});

it("distinguishes fresh defaults from individually saved appearance choices", () => {
  expect(appearanceValues()).toEqual({
    theme: "dark",
    wallpaper_enabled: "on",
    pack_wallpaper_ids: "{}",
  });
  expect(savedAppearanceValues()).toEqual({});

  // Explicitly choosing a default value still counts as a saved choice.
  useTheme.getState().set("dark");
  expect(savedAppearanceValues()).toEqual({ theme: "dark" });
  useTheme.getState().setWallpaperEnabled(true);
  expect(savedAppearanceValues()).toEqual({
    theme: "dark",
    wallpaper_enabled: "on",
  });
  applyLinkedAppearance("pack_wallpaper_ids", '{"nature":"forest-1"}');
  expect(savedAppearanceValues()).toEqual({
    theme: "dark",
    wallpaper_enabled: "on",
    pack_wallpaper_ids: '{"nature":"forest-1"}',
  });
});

it("restores the sidebar palette immediately while manual changes still animate", () => {
  const root = document.documentElement;
  useTheme.getState().set("dark");
  expect(root.classList.contains("theme-transitioning")).toBe(true);

  packs.selected = {
    format: 1,
    id: "source.light",
    kind: "theme",
    version: "1.0.0",
    name: "Light",
    base: "light",
    colors: { "shell-rail": "43 17% 92%" },
  };
  applyLinkedAppearance("theme", "source.light");
  expect(root.classList.contains("theme-transitioning")).toBe(false);
  expect(root.classList.contains("dark")).toBe(false);
  expect(root.dataset.palette).toBe("source.light");
  expect(root.style.getPropertyValue("--shell-rail")).toBe("43 17% 92%");

  useTheme.getState().toggle();
  expect(root.classList.contains("theme-transitioning")).toBe(true);
  applyLinkedAppearance("theme", "dark");
  expect(root.classList.contains("theme-transitioning")).toBe(false);
});

it("accepts only valid linked themes and wallpaper choices", () => {
  applyLinkedAppearance("theme", null);
  applyLinkedAppearance("theme", "../../wrong");
  expect(useTheme.getState().theme).toBe("dark");
  applyLinkedAppearance("theme", "light");
  expect(useTheme.getState().theme).toBe("light");
  expect(localStorage.getItem("mesh-talk-theme")).toBe("light");

  applyLinkedAppearance("wallpaper_enabled", "invalid");
  expect(useTheme.getState().wallpaperEnabled).toBe(true);
  applyLinkedAppearance("wallpaper_enabled", "off");
  expect(useTheme.getState().wallpaperEnabled).toBe(false);
  expect(document.documentElement.dataset.wallpaper).toBe("off");
  expect(appearanceValues()).toMatchObject({
    theme: "light",
    wallpaper_enabled: "off",
  });
});

it("filters malformed linked wallpaper IDs before storing them", () => {
  applyLinkedAppearance("pack_wallpaper_ids", "not json");
  applyLinkedAppearance("pack_wallpaper_ids", "[]");
  expect(useTheme.getState().packWallpaperIds).toEqual({});

  applyLinkedAppearance(
    "pack_wallpaper_ids",
    JSON.stringify({
      nature: "forest-1",
      "../wrong": "unsafe",
      football: "../../wrong",
      cats: 12,
    }),
  );
  expect(useTheme.getState().packWallpaperIds).toEqual({ nature: "forest-1" });
  expect(
    JSON.parse(localStorage.getItem("mesh-talk-pack-wallpapers") ?? "null"),
  ).toEqual({
    nature: "forest-1",
  });
  expect(appearanceValues().pack_wallpaper_ids).toBe(
    JSON.stringify({ nature: "forest-1" }),
  );
});

it("preserves a selected account theme while its assets are still loading", () => {
  useTheme.getState().set("source.custom-theme");
  useTheme.getState().refresh(true);
  expect(useTheme.getState().theme).toBe("source.custom-theme");
  expect(savedAppearanceValues().theme).toBe("source.custom-theme");
  useTheme.getState().refresh();
  expect(useTheme.getState().theme).toBe("dark");
});
it("refreshes imported and removed pack CSS without changing the linked selection", () => {
  useTheme.getState().set("source.custom-theme");
  packs.selected = {
    format: 1,
    id: "source.custom-theme",
    kind: "theme",
    version: "1.0.0",
    name: "Source",
    base: "dark",
    colors: { primary: "120 100% 40%" },
  };
  const changed = vi.fn();
  const unsubscribe = useTheme.subscribe(changed);
  useTheme.getState().refresh(true);
  expect(document.documentElement.style.getPropertyValue("--primary")).toBe(
    "120 100% 40%",
  );
  packs.selected = undefined;
  useTheme.getState().refresh(true);
  expect(document.documentElement.style.getPropertyValue("--primary")).toBe("");
  expect(useTheme.getState().theme).toBe("source.custom-theme");
  expect(changed).not.toHaveBeenCalled();
  unsubscribe();
});

it("applies linked appearance tombstones as field defaults", () => {
  applyLinkedAppearance("theme", "source.custom-theme");
  applyLinkedAppearance("wallpaper_enabled", "off");
  applyLinkedAppearance("pack_wallpaper_ids", '{"nature":"forest-1"}');
  applyLinkedAppearance("theme", null);
  applyLinkedAppearance("wallpaper_enabled", null);
  applyLinkedAppearance("pack_wallpaper_ids", null);
  expect(appearanceValues()).toEqual({
    theme: "dark",
    wallpaper_enabled: "on",
    pack_wallpaper_ids: "{}",
  });
});

it("keeps private choices out of native public caches and attributes legacy IDs only from the verified source library", async () => {
  vi.stubGlobal("isTauri", true);
  const { legacyPackChoices } = await import("./theme");
  try {
    localStorage.setItem("mesh-talk-theme", "previous.private");
    localStorage.setItem(
      "mesh-talk-pack-wallpapers",
      '{"previous.private":"old","other.private":"foreign"}',
    );
    useTheme.getState().set("current.private");
    applyLinkedAppearance(
      "pack_wallpaper_ids",
      '{"current.private":"current"}',
    );
    expect(localStorage.getItem("mesh-talk-theme")).toBe("previous.private");
    expect(localStorage.getItem("mesh-talk-public-theme")).toBeNull();
    expect(savedAppearanceValues()).toEqual({});
    expect(legacyPackChoices(new Set(["previous.private"]))).toEqual({
      theme: "previous.private",
      pack_wallpaper_ids: '{"previous.private":"old"}',
    });
    expect(legacyPackChoices(new Set())).toEqual({});
  } finally {
    vi.unstubAllGlobals();
  }
});

it("starts with a public base when a previous native owner left a custom theme, and keeps denied browser caches optional", async () => {
  vi.stubGlobal("isTauri", true);
  vi.stubGlobal("__TAURI_INTERNALS__", {
    invoke: vi.fn(async () => ({ values: {}, pending: [] })),
  });
  localStorage.setItem("mesh-talk-theme", "another.private");
  vi.resetModules();
  const theme = await import("./theme");
  try {
    expect(theme.useTheme.getState().theme).toBe("dark");
    expect(theme.useTheme.getState().packWallpaperIds).toEqual({});
    theme.useTheme.getState().set("light");
    expect(localStorage.getItem("mesh-talk-public-theme")).toBe("light");
    const denied = vi
      .spyOn(Storage.prototype, "getItem")
      .mockImplementation(() => {
        throw new Error("denied");
      });
    const full = vi
      .spyOn(Storage.prototype, "setItem")
      .mockImplementation(() => {
        throw new Error("full");
      });
    try {
      expect(theme.savedAppearanceValues()).toEqual({});
      theme.useTheme.getState().setWallpaperEnabled(false);
      expect(theme.useTheme.getState().wallpaperEnabled).toBe(false);
    } finally {
      denied.mockRestore();
      full.mockRestore();
    }
  } finally {
    vi.unstubAllGlobals();
  }
});

it("migrates all three legacy wallpaper selections only after caching the replacement", async () => {
  for (const succeeds of [false, true]) {
    vi.resetModules();
    localStorage.setItem("mesh-talk-theme", "user.pack");
    localStorage.setItem("mesh-talk-pack-wallpaper", "sun");
    localStorage.setItem("mesh-talk-nature-wallpaper", "lake");
    localStorage.setItem("mesh-talk-cat-acrylic-wallpaper", "cat");
    const full = !succeeds
      ? vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
          throw new Error("full");
        })
      : null;
    try {
      const theme = await import("./theme");
      expect(theme.useTheme.getState().packWallpaperIds).toEqual({
        "user.pack": "sun",
        nature: "lake",
        "cat-acrylic": "cat",
      });
      expect(localStorage.getItem("mesh-talk-pack-wallpaper")).toBe(
        succeeds ? null : "sun",
      );
    } finally {
      full?.mockRestore();
    }
  }
});
