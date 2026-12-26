// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  usePacks,
  PackRefreshError,
  PackChangedError,
  PackIdConflictError,
} from "@/store/packs";
import { chat } from "@/lib/api/chat";
import { attachOrigin } from "@/lib/stickerOrigin";
import * as market from "@/lib/marketplace";
import { useStickerActions } from "./useStickerActions";
import { StickerPackDialog } from "./StickerPackDialog";
import type { StickerPack } from "@/lib/pack";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, values?: { url?: string }) => key + (values?.url ?? ""),
  }),
}));
vi.mock("@/lib/marketplaceSources", () => ({
  useMarketplaceSources: () => ({
    current: () => true,
    sources: [market.officialMarketplace, { id: "custom", url: origin.url }],
  }),
}));
const dialogEvents = vi.hoisted(() => ({
  change: (_open: boolean) => {},
  focus: (_event: Event) => {},
}));
vi.mock("@/components/ui/dialog", () => {
  const part = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange: (value: boolean) => void;
    }) => {
      dialogEvents.change = onOpenChange;
      return part({ children });
    },
    DialogContent: ({
      children,
      onCloseAutoFocus,
      onClick,
    }: {
      children: ReactNode;
      onCloseAutoFocus: (event: Event) => void;
      onClick: () => void;
    }) => {
      dialogEvents.focus = onCloseAutoFocus;
      return createElement("div", { onClick }, children);
    },
    DialogTitle: part,
    DialogDescription: part,
  };
});
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({ current: () => true }),
}));
const origin = {
  url: "https://third.example.org/catalog.json",
  version: "1.0.0",
  sha256: "a".repeat(64),
};
const item = {
  ...origin,
  kind: "sticker" as const,
  id: "cats",
  name: "Cats",
  file: "cats.zip",
  bytes: 1,
  apps: ["mesh-talk"],
  rightsStatus: "pending" as const,
  description: "",
};
const pack: StickerPack = {
  kind: "sticker",
  format: 1,
  id: "cats",
  version: item.version,
  name: item.name,
  stickers: [
    {
      id: "wave",
      label: "Wave",
      fallback: "👋",
      url: "data:image/jpeg;base64,/9j/2Q==",
    },
  ],
};
const wire = attachOrigin(
  Uint8Array.of(255, 216, 255, 217),
  "image/jpeg",
  origin,
);
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const initial = usePacks.getState();
const install = vi.fn<typeof initial.install>();
beforeEach(async () => {
  root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL() {
        return "blob:test";
      }
      static revokeObjectURL() {}
    },
  );
  vi.spyOn(chat, "readMedia").mockResolvedValue(new Uint8Array(wire).buffer);
  vi.spyOn(market, "fetchMarketplace").mockResolvedValue([item]);
  vi.spyOn(market, "downloadMarketplacePack").mockResolvedValue(
    Uint8Array.of(1),
  );
  vi.spyOn(market, "digest").mockResolvedValue(origin.sha256);
  install.mockReset().mockImplementation(async (_, validate) => {
    validate?.(pack);
    return pack;
  });
  usePacks.setState({
    scope: { owner: "me", account: "account" },
    packs: [],
    load: async () => {},
    install,
  });
  await act(async () =>
    root.render(
      createElement(StickerPackDialog, {
        id: "pack:cats:wave",
        packId: "cats",
        file: {
          media: true,
          fileConv: "image",
          size: wire.length,
          mime: "image/jpeg",
          name: "wave.jpg",
        },
        close: vi.fn(),
      }),
    ),
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  usePacks.setState(initial, true);
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function click() {
  await act(async () => host.querySelector("button")!.click());
}
it("does not contact a publisher when media metadata is incomplete", async () => {
  await act(async () =>
    root.render(
      createElement(StickerPackDialog, {
        key: "incomplete",
        id: "pack:cats:wave",
        packId: "cats",
        file: {
          media: true,
          fileConv: "",
          size: wire.length,
          mime: "image/jpeg",
          name: "wave.jpg",
        },
        close: vi.fn(),
      }),
    ),
  );
  expect(host.textContent).toContain("files.unavailable");
  await click();
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
  expect(install).not.toHaveBeenCalled();
});
it("only contacts the unsubscribed publisher after install and checks membership", async () => {
  expect(host.textContent).toContain(origin.url);
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
  await click();
  expect(market.fetchMarketplace).toHaveBeenCalledWith(
    { id: "message", url: origin.url },
    expect.anything(),
  );
  expect(install).toHaveBeenCalledOnce();
  const [, validate, authorization] = install.mock.calls[0];
  expect(authorization?.origin).toEqual({
    url: origin.url,
    sha256: origin.sha256,
  });
  expect(() => validate?.({ ...pack, stickers: [] })).toThrow();
  expect(() =>
    validate?.({
      ...pack,
      stickers: [{ ...pack.stickers[0], url: "data:image/jpeg;base64,AQ==" }],
    }),
  ).toThrow();
});
it("rejects changed releases before fetching a ZIP and supports retry", async () => {
  vi.mocked(market.fetchMarketplace).mockResolvedValueOnce([
    { ...item, sha256: "b".repeat(64) },
  ]);
  await click();
  expect(market.downloadMarketplacePack).not.toHaveBeenCalled();
  expect(host.textContent).toContain("packs.listingMismatch");
  await click();
  expect(install).toHaveBeenCalledOnce();
});
it("discards a late download on dismissal", async () => {
  let finish!: (bytes: Uint8Array) => void;
  vi.mocked(market.downloadMarketplacePack).mockReturnValueOnce(
    new Promise((resolve) => (finish = resolve)),
  );
  await click();
  await act(async () => root.render(null));
  await act(async () => finish(Uint8Array.of(1)));
  expect(install).not.toHaveBeenCalled();
});

it("requires confirmation before replacing an existing pack and fences the original installation", async () => {
  const token = usePacks.getState().contentToken("cats");
  await act(async () => {
    usePacks.setState({
      packs: [pack],
      readPack: async () => pack,
      marketplaceOrigin: () => ({
        url: "https://original.example.org/catalog.json",
        sha256: "b".repeat(64),
      }),
    });
  });
  await click();
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
  expect(host.textContent).toContain("packs.marketConfirmReplacement");
  const confirm = host.querySelectorAll("button")[1];
  await act(async () => {
    confirm.dispatchEvent(
      new MouseEvent("click", { bubbles: true, detail: 2 }),
    );
  });
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
  await act(async () => confirm.click());
  expect(install.mock.calls[0][2]).toMatchObject({
    allowSourceChange: true,
    expected: usePacks.getState().contentToken("cats"),
  });
  expect(install.mock.calls[0][2]?.expected).not.toBe(token);
});

it("retires a pending pack when the active account changes", async () => {
  let finish!: (bytes: Uint8Array) => void;
  vi.mocked(market.downloadMarketplacePack).mockReturnValueOnce(
    new Promise((resolve) => (finish = resolve)),
  );
  await click();
  await act(async () => {
    usePacks.setState({ scope: { owner: "me", account: "replacement" } });
  });
  expect(host.textContent).toBe("");
  await act(async () => finish(Uint8Array.of(1)));
  expect(install).not.toHaveBeenCalled();
  expect(chat.readMedia).toHaveBeenCalledOnce();
});

it("retries only the local refresh after a successful write", async () => {
  const refresh = vi.fn().mockResolvedValue(undefined);
  install.mockRejectedValueOnce(new PackRefreshError(refresh));
  await click();
  expect(host.textContent).toContain("personalStickers.refreshInstalled");
  await click();
  expect(refresh).toHaveBeenCalledOnce();
  expect(market.downloadMarketplacePack).toHaveBeenCalledOnce();
  expect(install).toHaveBeenCalledOnce();
});

it("shows matching local artwork without contacting the publisher", async () => {
  await act(async () =>
    usePacks.setState({
      packs: [pack],
      readPack: async () => pack,
      marketplaceOrigin: () => origin,
    }),
  );
  expect(host.querySelector("[role=region] img")?.getAttribute("alt")).toBe(
    "Wave",
  );
  expect(host.textContent).toContain("personalStickers.openPack");
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
});
it("cancels replacement when the installed version differs", async () => {
  await act(async () =>
    usePacks.setState({
      packs: [pack],
      readPack: async () => ({ ...pack, version: "0.1.0" }),
      marketplaceOrigin: () => origin,
    }),
  );
  await click();
  expect(host.textContent).toContain("packs.marketConfirmReplacement");
  await click();
  expect(host.textContent).not.toContain("packs.marketConfirmReplacement");
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
});
it.each([
  [new PackChangedError(), "personalStickers.libraryChanged"],
  [new PackIdConflictError(), "packs.idConflict"],
] as const)(
  "reports a changed installation and never retries the write automatically (%s)",
  async (error, label) => {
    install.mockRejectedValueOnce(error);
    await click();
    expect(host.textContent).toContain(label);
    expect(install).toHaveBeenCalledOnce();
  },
);
it("allows retrying a failed library refresh without writing the pack again", async () => {
  const refresh = vi
    .fn()
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue(undefined);
  install.mockRejectedValueOnce(new PackRefreshError(refresh));
  await click();
  await click();
  expect(host.textContent).toContain("common.loadFailed");
  await click();
  expect(host.textContent).not.toContain("common.loadFailed");
  expect(install).toHaveBeenCalledOnce();
  expect(refresh).toHaveBeenCalledTimes(2);
});

it("installs a fileless sticker from the chosen registry and restores focus on dismissal", async () => {
  const close = vi.fn(),
    trigger = document.createElement("button");
  const focus = vi.spyOn(trigger, "focus");
  await act(async () =>
    root.render(
      createElement(StickerPackDialog, {
        key: "fileless",
        id: "pack:cats:wave",
        packId: "cats",
        close,
        triggerRef: { current: trigger },
      }),
    ),
  );
  const source = host.querySelector("select")!;
  expect(source.value).toBe(market.officialMarketplace.url);
  await act(async () => {
    source.value = origin.url;
    source.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(source.value).toBe(origin.url);
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
  await click();
  expect(market.fetchMarketplace).toHaveBeenCalledWith(
    { id: "custom", url: origin.url },
    expect.anything(),
  );
  expect(install).toHaveBeenCalledOnce();
  const event = new Event("closeAutoFocus", { cancelable: true });
  await act(async () => {
    dialogEvents.change(false);
    dialogEvents.focus(event);
  });
  expect(close).toHaveBeenCalled();
  expect(event.defaultPrevented).toBe(true);
  expect(focus).toHaveBeenCalledWith({ preventScroll: true });
});

it("only hands off a local sticker to an active picker and leaves focus to that picker", async () => {
  const close = vi.fn(),
    open = vi.fn(),
    trigger = document.createElement("button");
  const focus = vi.spyOn(trigger, "focus");
  function Picker() {
    useStickerActions(open);
    return null;
  }
  const render = async (enabled: boolean) =>
    act(async () =>
      root.render(
        createElement(
          "div",
          null,
          createElement(StickerPackDialog, {
            id: "pack:cats:wave",
            packId: "cats",
            close,
            triggerRef: { current: trigger },
          }),
          enabled && createElement(Picker),
        ),
      ),
    );
  await act(async () =>
    usePacks.setState({ packs: [pack], readPack: async () => pack }),
  );
  await render(false);
  await click();
  expect(close).not.toHaveBeenCalled();
  expect(open).not.toHaveBeenCalled();
  await render(true);
  await click();
  expect(open).toHaveBeenCalledWith("cats");
  expect(close).toHaveBeenCalledOnce();
  dialogEvents.focus(new Event("closeAutoFocus"));
  expect(focus).not.toHaveBeenCalled();
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
});

it.each(["resolve", "reject"] as const)(
  "ignores a late catalog %s after the dialog closes",
  async (mode) => {
    let finish!: () => void;
    vi.mocked(market.fetchMarketplace).mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = () =>
            mode === "resolve" ? resolve([item]) : reject(new Error("offline"));
        }),
    );
    dialogEvents.change(true);
    await click();
    expect(market.fetchMarketplace).toHaveBeenCalledOnce();
    await act(async () => {
      dialogEvents.change(false);
      finish();
    });
    expect(market.downloadMarketplacePack).not.toHaveBeenCalled();
    expect(install).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);

it("reports transport and write failures separately and retries with newly verified bytes", async () => {
  vi.mocked(market.fetchMarketplace).mockRejectedValueOnce(
    new Error("offline"),
  );
  install.mockRejectedValueOnce(new Error("disk full"));
  await click();
  expect(host.textContent).toContain("packs.marketUnavailable");
  expect(install).not.toHaveBeenCalled();
  await click();
  expect(host.textContent).toContain("personalStickers.failed");
  await click();
  expect(install).toHaveBeenCalledTimes(2);
  expect(market.downloadMarketplacePack).toHaveBeenCalledTimes(2);
});

it.each(["missing", "invalid"] as const)(
  "never opens a local pack with %s artwork",
  async (mode) => {
    const stickers =
      mode === "missing" ? [] : [{ ...pack.stickers[0], url: "not-data" }];
    await act(async () =>
      usePacks.setState({
        packs: [pack],
        readPack: async () => ({ ...pack, stickers }),
        marketplaceOrigin: () => origin,
      }),
    );
    expect(host.textContent).not.toContain("personalStickers.openPack");
    await click();
    expect(host.textContent).toContain("packs.marketConfirmReplacement");
    expect(market.fetchMarketplace).not.toHaveBeenCalled();
  },
);

it("discards media completions after a sticker switch and retries a truncated preview", async () => {
  let finish!: (bytes: ArrayBuffer) => void;
  vi.mocked(chat.readMedia)
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce(new ArrayBuffer(0));
  const render = async (key: string) =>
    act(async () =>
      root.render(
        createElement(StickerPackDialog, {
          key,
          id: "pack:cats:wave",
          packId: "cats",
          close: vi.fn(),
          file: {
            media: true,
            fileConv: key,
            size: wire.length,
            mime: "image/jpeg",
            name: "wave.jpg",
          },
        }),
      ),
    );
  await render("first");
  await render("second");
  expect(host.textContent).toContain("files.unavailable");
  await act(async () => finish(new Uint8Array(wire).buffer));
  expect(host.textContent).toContain("files.unavailable");
  await click();
  expect(host.textContent).toContain(origin.url);
  expect(market.fetchMarketplace).not.toHaveBeenCalled();
});
