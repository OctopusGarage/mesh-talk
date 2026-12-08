// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { packMetadata, usePacks } from "@/store/packs";
import type { StickerPack } from "@/lib/pack";
import { StickerPicker } from "./StickerPicker";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./StickerThumb", () => ({ StickerThumb: () => null }));

it("keeps the last selected pack visible when two earlier reads finish late", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const previous = usePacks.getState();
  const packs = ["alpha", "beta", "gamma"].map((id): StickerPack => ({
    format: 1,
    id,
    name: id,
    kind: "sticker",
    version: "1.0.0",
    stickers: [{ id: "wave", label: "Wave", fallback: "👋", url: "" }],
  }));
  const pending = new Map<string, (pack: StickerPack) => void>();
  const readPack = vi.fn(
    (id: string) =>
      new Promise<StickerPack>((resolve) => pending.set(id, resolve)),
  );
  usePacks.setState({ packs: packs.map(packMetadata), readPack });
  const host = document.createElement("div");
  const root = createRoot(host);
  function Picker() {
    const [selected, onSelect] = useState<string | null>(null);
    return createElement(StickerPicker, {
      selected,
      onSelect,
      disabled: false,
      onSend: vi.fn(),
    });
  }
  const click = async (id: string) => {
    const button = host.querySelector<HTMLButtonElement>(
      `[data-testid="${id}"]`,
    );
    expect(button).not.toBeNull();
    await act(async () => button!.click());
  };
  try {
    await act(async () => root.render(createElement(Picker)));
    for (const id of ["beta", "gamma"]) {
      await click("sticker-pack-switcher");
      await click(`sticker-pack-${id}`);
    }
    expect(readPack.mock.calls.map(([id]) => id)).toEqual([
      "alpha",
      "beta",
      "gamma",
    ]);
    for (const pack of [...packs].reverse()) {
      await act(async () => pending.get(pack.id)!(pack));
      expect(
        host.querySelectorAll('[data-testid^="sticker-option-"]'),
      ).toHaveLength(1);
      expect(
        host.querySelector('[data-testid="sticker-option-pack:gamma:wave"]'),
      ).not.toBeNull();
    }
  } finally {
    await act(async () => root.unmount());
    usePacks.setState(previous, true);
    vi.unstubAllGlobals();
  }
});
