// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { packMetadata, usePacks } from "@/store/packs";
import type { StickerPack } from "@/lib/pack";
import { StickerPicker } from "./StickerPicker";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./StickerThumb", () => ({ StickerThumb: () => null }));

vi.mock("@/components/PackManager", () => ({
  PackManager: ({ kind }: { kind: string }) =>
    createElement("section", { "aria-label": kind }),
}));

function pack(id: string, name = id): StickerPack {
  return {
    format: 1,
    id,
    name,
    kind: "sticker",
    version: "1.0.0",
    stickers: [{ id: "wave", label: "Wave", fallback: "👋", url: "" }],
  };
}

const previous = usePacks.getState();
const onSend = vi.fn();
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  onSend.mockClear();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  usePacks.setState(previous, true);
  vi.unstubAllGlobals();
});

function Picker({ disabled = false }: { disabled?: boolean }) {
  const [selected, onSelect] = useState<string | null>(null);
  return createElement(StickerPicker, { selected, onSelect, disabled, onSend });
}

async function render(disabled = false) {
  await act(async () => root.render(createElement(Picker, { disabled })));
}

function button(id: string) {
  return host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
}
async function click(id: string) {
  await act(async () => button(id).click());
}
async function key(value: string, isComposing = false) {
  const event = new KeyboardEvent("keydown", {
    key: value,
    bubbles: true,
    cancelable: true,
    isComposing,
  });
  await act(async () => document.activeElement!.dispatchEvent(event));
  return event;
}

it("keeps the last selected pack visible when two earlier reads finish late", async () => {
  const packs = ["alpha", "beta", "gamma"].map((id) => pack(id));
  const pending = new Map<string, (pack: StickerPack) => void>();
  const readPack = vi.fn(
    (id: string) =>
      new Promise<StickerPack>((resolve) => pending.set(id, resolve)),
  );
  usePacks.setState({ packs: packs.map(packMetadata), readPack });
  await render();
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
});

it("filters installed packs, moves keyboard focus, and preserves IME composition", async () => {
  const packs = [
    pack("cats", "Cat Stickers"),
    ...["beta", "gamma", "delta", "epsilon", "google-noto"].map((id) =>
      pack(id),
    ),
  ];
  usePacks.setState({
    packs: packs.map(packMetadata),
    readPack: async (id) => packs.find((item) => item.id === id)!,
  });
  await render();
  expect(button("sticker-pack-switcher").textContent).toBe("google-noto");
  await click("sticker-pack-switcher");
  const search = host.querySelector("input")!;
  expect(document.activeElement).toBe(search);
  expect(button("sticker-pack-cats").textContent).toBe(
    "composer.stickerPackCats",
  );
  await key("ArrowUp");
  expect(document.activeElement).toBe(button("sticker-pack-google-noto"));
  await key("ArrowDown");
  expect(document.activeElement).toBe(button("sticker-pack-google-noto"));
  await key("ArrowUp");
  expect(document.activeElement).toBe(button("sticker-pack-epsilon"));
  search.focus();
  await key("ArrowDown");
  expect(document.activeElement).toBe(button("sticker-pack-cats"));
  search.focus();
  async function type(query: string) {
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(search, query);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  await type("unknown");
  expect(host.querySelector("[role=status]")?.textContent).toBe(
    "composer.noMatchingStickerPacks",
  );
  expect((await key("ArrowDown")).defaultPrevented).toBe(false);
  expect((await key("Escape", true)).defaultPrevented).toBe(false);
  expect(document.activeElement).toBe(search);
  await type("  BeTA ");
  expect(host.querySelectorAll("[aria-pressed]")).toHaveLength(1);
  await click("sticker-pack-beta");
  expect(button("sticker-pack-switcher").textContent).toBe("beta");
  expect(document.activeElement).toBe(button("sticker-pack-switcher"));
  await click("sticker-pack-switcher");
  expect(host.querySelector("input")!.value).toBe("");
  await click("sticker-pack-manage");
  expect(host.querySelector("section[aria-label=sticker]")).not.toBeNull();
  expect((await key("Escape")).defaultPrevented).toBe(true);
  expect(document.activeElement).toBe(button("sticker-pack-manage"));
  await key("Escape");
  expect(document.activeElement).toBe(button("sticker-pack-switcher"));
});

it("opens management from an empty library and restores focus on back", async () => {
  const readPack = vi.fn();
  usePacks.setState({ packs: [], readPack });
  await render();
  expect(host.textContent).toContain("composer.noStickerPacks");
  await click("sticker-pack-manage");
  expect(host.querySelector("section[aria-label=sticker]")).not.toBeNull();
  await click("sticker-pack-back");
  expect(document.activeElement).toBe(button("sticker-pack-manage"));
  expect(host.querySelector("[role=status]")?.textContent).toBe(
    "composer.noStickerPacks",
  );
  await click("sticker-pack-back");
  expect(document.activeElement).toBe(button("sticker-pack-manage"));
  expect(readPack).not.toHaveBeenCalled();
});

it("retries a failed pack read and sends the fallback only when enabled", async () => {
  const cats = pack("cats");
  const readPack = vi
    .fn()
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValue(cats);
  usePacks.setState({ packs: [packMetadata(cats)], readPack });
  await render(true);
  const retry = host.querySelector<HTMLButtonElement>("[role=alert] button")!;
  expect(retry.textContent).toBe("common.retry");
  await act(async () => retry.click());
  expect(host.querySelector("[role=alert]")).toBeNull();
  const id = "sticker-option-pack:cats:wave";
  expect(button(id).disabled).toBe(true);
  await click(id);
  expect(onSend).not.toHaveBeenCalled();
  await render();
  await click(id);
  expect(onSend).toHaveBeenCalledExactlyOnceWith("pack:cats:wave", "👋");
});

it("opens saved artwork without packs and sends its immutable content selector", async () => {
  const { personal } = await import("@/lib/personalStickers");
  const { encodeStickerMediaName } = await import("@/lib/stickerMedia");
  const readPack = vi.fn();
  usePacks.setState({
    scope: { owner: "local", account: "me" },
    packs: [],
    readPack,
  });
  const lib = personal()!;
  const row = {
    hash: "a".repeat(64),
    name: encodeStickerMediaName("pack:cats:wave", "👋", "png", "Wave"),
    size: 3,
    mime: "image/png",
    rank: 1,
    recent: null,
    version: null,
    pending: false,
  };
  vi.spyOn(lib, "load").mockResolvedValue(undefined);
  vi.spyOn(lib, "select").mockResolvedValue(true);
  vi.spyOn(lib, "snapshot").mockReturnValue({
    revision: 1,
    catalog: { rows: [row], selected: null },
  });
  vi.spyOn(lib, "read").mockResolvedValue({
    id: "pack:cats:wave",
    emoji: "👋",
    url: "data:image/png;base64,AQID",
  });
  await render();
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[aria-label="personalStickers.mine"]')!
      .click(),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[aria-label="composer.sendSticker"]')!
      .click(),
  );
  expect(onSend).toHaveBeenCalledExactlyOnceWith("pack:cats:wave", "👋", row);
  expect(readPack).not.toHaveBeenCalled();
});

it.each([true, false])(
  "returns from the source to an available pack or personal collection (installed=%s)",
  async (installed) => {
    const onSelect = vi.fn();
    usePacks.setState({ packs: installed ? [packMetadata(pack("cats"))] : [] });
    await act(async () =>
      root.render(
        createElement(StickerPicker, {
          selected: ":source:cats",
          onSelect,
          disabled: false,
          onSend,
        }),
      ),
    );
    expect(host.querySelector("section")?.getAttribute("aria-label")).toBe(
      "sticker",
    );
    await click("sticker-pack-back");
    expect(onSelect).toHaveBeenCalledWith(installed ? "cats" : ":mine");
  },
);

it("only shares a custom catalog when the sender selects its URL", async () => {
  const cats = pack("cats");
  const url = "https://third.example.org/catalog.json";
  usePacks.setState({
    packs: [packMetadata(cats)],
    readPack: async () => cats,
    marketplaceOrigin: () => ({ url, sha256: "a".repeat(64) }),
  });
  await render();
  const choice = host.querySelector<HTMLInputElement>(
    'input[type="checkbox"]',
  )!;
  expect(choice.checked).toBe(false);
  await click("sticker-option-pack:cats:wave");
  expect(onSend).toHaveBeenLastCalledWith("pack:cats:wave", "👋");
  await act(async () => choice.click());
  await click("sticker-option-pack:cats:wave");
  expect(onSend).toHaveBeenLastCalledWith(
    "pack:cats:wave",
    "👋",
    undefined,
    url,
  );
});
