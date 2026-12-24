// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { create } from "zustand";
import { AvatarGallery } from "./AvatarGallery";
import { presetToAvatarDataUrl } from "@/lib/avatarImage";
import { usePacks } from "@/store/packs";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./PackManager", () => ({ PackManager: () => "manage libraries" }));
vi.mock("@/lib/avatarImage", () => ({
  presetToAvatarDataUrl: vi.fn(async (url: string) => url),
}));
vi.mock("@/store/packs", () => {
  const packs = ["players", "custom"].map((id) => ({
    id,
    name: id === "players" ? "Football stars" : "Custom",
    kind: "avatar",
    category: "personal",
    fit: "contain",
    avatars: [{ url: id + ".png", label: id + " portrait" }],
  }));
  return {
    usePacks: create(() => ({
      packs,
      scope: {},
      readPack: vi.fn(async (id: string) => packs.find((p) => p.id === id)),
    })),
  };
});

it("reads visible covers on demand, picks from the selected pack and restores it after managing libraries", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let observe!: (entries: { isIntersecting: boolean }[]) => void;
  const disconnect = vi.fn();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(callback: typeof observe) {
        observe = callback;
      }
      observe() {}
      disconnect = disconnect;
    },
  );
  const root = createRoot(document.createElement("div"));
  const pick = vi.fn();
  const close = vi.fn();
  const button = (label: string) => {
    const result = Array.from(document.querySelectorAll("button")).find(
      (b) => b.textContent === label,
    );
    if (!result) throw new Error("Missing button " + label);
    return result;
  };
  try {
    await act(async () =>
      root.render(
        createElement(AvatarGallery, {
          open: true,
          category: "personal",
          onPick: pick,
          onClose: close,
        }),
      ),
    );
    expect(
      button("avatar.tabFootballStars")
        .querySelector("img")
        ?.getAttribute("src"),
    ).toBe("players.png");
    expect(usePacks.getState().readPack).toHaveBeenCalledTimes(1);
    await act(async () => observe([{ isIntersecting: true }]));
    expect(button("Custom").querySelector("img")?.getAttribute("src")).toBe(
      "custom.png",
    );
    await act(async () => observe([{ isIntersecting: false }]));
    expect(button("Custom").querySelector("img")).toBeNull();
    await act(async () => button("Custom").click());
    const unavailable = button("custom portrait");
    await act(async () => {
      unavailable.querySelector("img")!.dispatchEvent(new Event("error"));
    });
    await act(async () => button("Custom").click());
    expect(unavailable.disabled).toBe(true);
    expect(unavailable.title).toBe("avatar.broken");
    await act(async () => button("packs.libraries").click());
    expect(document.body.textContent).toContain("manage libraries");
    await act(async () => button("common.back").click());
    expect(button("Custom").getAttribute("aria-pressed")).toBe("true");
    vi.mocked(presetToAvatarDataUrl).mockRejectedValueOnce(
      new Error("encoding failed"),
    );
    await act(async () => button("custom portrait").click());
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "avatar.presetFailed",
    );
    expect(pick).not.toHaveBeenCalled();
    await act(async () => button("custom portrait").click());
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(pick).toHaveBeenCalledWith("custom.png");
    let finish!: (photo: string) => void;
    vi.mocked(presetToAvatarDataUrl).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    await act(async () => button("custom portrait").click());
    await act(async () => button("common.close").click());
    await act(async () => finish("ignored"));
    expect(pick).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledOnce();
    expect(disconnect).toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
