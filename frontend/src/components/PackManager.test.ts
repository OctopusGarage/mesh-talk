// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import {
  MAX_PACK_ZIP_BYTES,
  type ThemePack,
  type CustomizationPack,
} from "@/lib/pack";
import { PackManager } from "./PackManager";

const state = vi.hoisted(() => ({
  generation: 0,
  replaceFailure: undefined as Error | undefined,
  sources: new Map<string, unknown[]>(),
  install: vi
    .fn<
      (
        bytes: Uint8Array,
        validate: (pack: CustomizationPack) => void,
        marketplace?: unknown,
      ) => Promise<void>
    >()
    .mockResolvedValue(undefined),
  refresh: vi.fn(),
  packs: [] as { id: string; name: string; kind: string; version: string }[],
  remove: vi.fn(),
  scope: undefined as
    { owner: string; account: string; session: string } | undefined,
  load: vi.fn(),
  contentToken: vi.fn(() => "empty"),
  marketplaceOrigin: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: async (
    name: string,
    {
      owner,
      operation,
    }: { owner: string; operation: { kind: string; sources: unknown[] } },
  ) => {
    if (operation.kind === "replace" && state.replaceFailure) {
      const failure = state.replaceFailure;
      state.replaceFailure = undefined;
      throw failure;
    }
    if (name !== "marketplace_sources") throw new Error("Unexpected command");
    if (
      operation.kind === "replace" ||
      (operation.kind === "import" && !state.sources.has(owner))
    )
      state.sources.set(owner, operation.sources);
    return state.sources.get(owner) ?? null;
  },
}));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => {
    const generation = state.generation;
    return { current: () => generation === state.generation };
  },
}));
vi.mock("@/store/packs", () => ({
  PackIdConflictError: class extends Error {},
  usePacks: Object.assign(
    (selector: (snapshot: typeof state) => unknown) => selector(state),
    { getState: () => state },
  ),
}));
vi.mock("@/lib/theme", () => ({
  useTheme: { getState: () => ({ refresh: state.refresh }) },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

afterEach(() => vi.unstubAllGlobals());

it("retires a local pack read when the active account changes", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: false }));
  state.install.mockClear();
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
    let finish!: (bytes: ArrayBuffer) => void;
    const bytes = new Uint8Array([1, 2, 3]);
    const file = {
      size: bytes.byteLength,
      arrayBuffer: vi.fn(
        () =>
          new Promise<ArrayBuffer>((resolve) => {
            finish = resolve;
          }),
      ),
    };
    Object.defineProperty(input, "files", { value: [file] });
    const select = () =>
      act(async () => {
        input.dispatchEvent(new Event("change", { bubbles: true }));
      });

    await select();
    state.generation++;
    await act(async () => finish(bytes.buffer));
    expect(state.install).not.toHaveBeenCalled();

    await select();
    await act(async () => finish(bytes.buffer));
    expect(state.install).toHaveBeenCalledExactlyOnceWith(
      bytes,
      expect.any(Function),
    );

    const validate = state.install.mock.lastCall![1];
    expect(() =>
      validate({
        id: "stickers",
        name: "Stickers",
        version: "1.0.0",
        format: 1,
        kind: "sticker",
        stickers: [],
      }),
    ).toThrow("packs.wrongType");

    state.refresh.mockClear();
    state.install.mockImplementationOnce(async () => {
      state.generation++;
    });
    await select();
    await act(async () => finish(bytes.buffer));
    expect(state.install).toHaveBeenCalledTimes(2);
    expect(state.refresh).not.toHaveBeenCalled();

    file.arrayBuffer.mockRejectedValueOnce(new Error("Local pack read failed"));
    await select();
    expect(state.install).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain("Local pack read failed");

    file.size = MAX_PACK_ZIP_BYTES + 1;
    file.arrayBuffer.mockClear();
    await select();
    expect(file.arrayBuffer).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Pack ZIP is too large");
  } finally {
    await act(async () => root.unmount());
  }
});

function mockMarketDownload() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  state.install.mockClear();
  const sha256 = "00".repeat(32);
  const origin = "https://octopusgarage.github.io";
  const file = `packs/example.theme/1.0.0/${sha256}.zip`;
  const listing = {
    id: "example.theme",
    name: "Example",
    version: "1.0.0",
    kind: "theme",
    description: "Example theme",
    file,
    sha256,
    bytes: 3,
    apps: ["mesh-talk"],
    rightsStatus: "documented",
  };
  const hash = vi.fn().mockResolvedValue(new ArrayBuffer(32));
  vi.stubGlobal("crypto", { subtle: { digest: hash } });
  let completeDownload!: (response: object) => void;
  const bytes = new Uint8Array([1, 2, 3]);
  const fetchPack = vi
    .fn()
    .mockResolvedValueOnce({
      ok: true,
      url: `${origin}/marketplace/catalog.json`,
      body: new ReadableStream({
        start(controller) {
          controller.enqueue(
            new TextEncoder().encode(
              JSON.stringify({ schemaVersion: 1, packs: [listing] }),
            ),
          );
          controller.close();
        },
      }),
    })
    .mockImplementation(
      () =>
        new Promise<object>((resolve) => {
          completeDownload = resolve;
        }),
    );
  vi.stubGlobal("fetch", fetchPack);
  const finishDownload = () =>
    act(async () =>
      completeDownload({
        ok: true,
        url: `${origin}/marketplace/${file}`,
        body: new ReadableStream({
          start(controller) {
            controller.enqueue(bytes);
            controller.close();
          },
        }),
      }),
    );

  return { listing, hash, origin, sha256, bytes, fetchPack, finishDownload };
}

it("discards a marketplace download from the previous session before hashing or installing it", async () => {
  const { listing, hash, bytes, fetchPack, finishDownload } =
    mockMarketDownload();
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    const button = Array.from(host.querySelectorAll("button")).find(
      (item) => item.textContent === "packs.install",
    )!;
    await act(async () => button.click());
    expect(fetchPack).toHaveBeenCalledTimes(2);

    state.generation++;
    await finishDownload();
    expect(hash).not.toHaveBeenCalled();
    expect(state.install).not.toHaveBeenCalled();

    state.refresh.mockClear();
    await act(async () => button.click());
    await finishDownload();
    expect(hash).toHaveBeenCalledOnce();
    expect(state.install).toHaveBeenCalledExactlyOnceWith(
      bytes,
      expect.any(Function),
      expect.objectContaining({ expected: "empty" }),
    );
    expect(state.refresh).toHaveBeenCalledOnce();

    const validate = state.install.mock.lastCall![1];
    const pack: ThemePack = {
      ...listing,
      kind: "theme",
      format: 1,
      base: "light",
      colors: {},
    };
    expect(() => validate(pack)).not.toThrow();
    expect(() => validate({ ...pack, name: "Impostor" })).toThrow(
      "packs.listingMismatch",
    );

    hash.mockResolvedValueOnce(new Uint8Array(32).fill(1).buffer);
    await act(async () => button.click());
    await finishDownload();
    expect(state.install).toHaveBeenCalledOnce();
    const alerts = host.querySelectorAll('[role="alert"]');
    expect(alerts).toHaveLength(1);
    expect(alerts[0].textContent).toBe("packs.checksumFailed");
  } finally {
    await act(async () => root.unmount());
  }
});

it("binds cross-market replacement to the previewed content and rejects modified releases", async () => {
  const { listing, sha256, origin, bytes, fetchPack, finishDownload } =
    mockMarketDownload();
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    state.packs.push(listing);
    state.marketplaceOrigin.mockReturnValue({
      url: "https://previous.example/catalog.json",
      sha256,
    });
    const click = async (label: string) => {
      const control = Array.from(host.querySelectorAll("button")).find(
        (item) => item.textContent === label,
      );
      expect(control).toBeDefined();
      await act(async () => control!.click());
    };
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    const beforeReplacement = fetchPack.mock.calls.length;
    await click("packs.marketReplaceFromSource");
    expect(host.textContent).toContain("packs.marketReplacingFrom");
    await click("packs.marketCancel");
    expect(host.textContent).not.toContain("packs.marketReplacingFrom");
    await click("packs.marketReplaceFromSource");
    state.contentToken.mockReturnValueOnce("changed");
    await click("packs.marketConfirmReplacement");
    expect(fetchPack).toHaveBeenCalledTimes(beforeReplacement);
    state.contentToken.mockReturnValueOnce("changed");
    await click("packs.marketConfirmReplacement");
    await finishDownload();
    expect(state.install).toHaveBeenLastCalledWith(
      bytes,
      expect.any(Function),
      expect.objectContaining({ expected: "changed", allowSourceChange: true }),
    );

    state.marketplaceOrigin.mockReturnValue({
      url: `${origin}/marketplace/catalog.json`,
      sha256: "aa".repeat(32),
    });
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    await click("packs.reinstall");
    expect(host.textContent).toContain("packs.marketChangedRelease");
    expect(fetchPack).toHaveBeenCalledTimes(beforeReplacement + 1);

    const remove = host.querySelector<HTMLButtonElement>(
      '[aria-label="packs.remove Example"]',
    )!;
    const confirmRemoval = async () => {
      const confirm = [...host.querySelectorAll("button")].find((b) =>
        b.textContent?.includes("packs.confirmRemoveSource"),
      )!;
      await act(async () => confirm.click());
    };
    state.remove.mockClear().mockRejectedValueOnce(new Error("Access denied"));
    await act(async () => remove.click());
    expect(state.remove).not.toHaveBeenCalled();
    await confirmRemoval();
    expect(host.textContent).toContain("Access denied");
    state.refresh.mockClear();
    await act(async () => remove.click());
    await confirmRemoval();
    expect(state.remove).toHaveBeenLastCalledWith(listing.id);
    expect(state.refresh).toHaveBeenCalledOnce();
  } finally {
    state.packs.length = 0;
    state.marketplaceOrigin.mockReset();
    await act(async () => root.unmount());
  }
});

it("replaces a same-source pack without a second confirmation click", async () => {
  const { listing, sha256, origin, bytes, fetchPack, finishDownload } =
    mockMarketDownload();
  state.packs.push(listing);
  state.marketplaceOrigin.mockReturnValue({
    url: `${origin}/marketplace/catalog.json`,
    sha256,
  });
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    const button = [...host.querySelectorAll("button")].find(
      (item) => item.textContent === "packs.reinstall",
    )!;
    await act(async () => button.click());
    await finishDownload();
    expect(state.install).toHaveBeenCalledWith(
      bytes,
      expect.any(Function),
      expect.objectContaining({ allowSourceChange: false }),
    );
    expect(fetchPack).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
  }
});

it("adds two independent markets, keeps same-ID listings visible, and removes only the selected source", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  state.scope = {
    owner: "market-test",
    account: "account",
    session: "session",
  };
  localStorage.clear();
  const sha256 = "00".repeat(32);
  const id = "example.theme";
  const request = vi.fn(async (url: URL) => {
    const payload = {
      schemaVersion: 1,
      packs: [
        {
          id,
          name: url.hostname,
          version: "1.0.0",
          kind: "theme",
          description: "",
          file: `packs/${id}/1.0.0/${sha256}.zip`,
          sha256,
          bytes: 3,
          apps: ["mesh-talk"],
          rightsStatus: "documented",
        },
      ],
    };
    return {
      ok: true,
      url: url.href,
      body: new ReadableStream({
        start(controller) {
          controller.enqueue(new TextEncoder().encode(JSON.stringify(payload)));
          controller.close();
        },
      }),
    };
  });
  vi.stubGlobal("fetch", request);
  const host = document.createElement("div");
  const root = createRoot(host);
  const click = (label: string) =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((item) => item.textContent === label)!
        .click(),
    );
  async function preview(url: string) {
    const input = host.querySelector<HTMLInputElement>('input[type="url"]')!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, url);
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input
        .closest("form")!
        .dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        );
    });
  }
  async function add(url: string) {
    await preview(url);
    await click("packs.marketAdd");
  }
  try {
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    await click("packs.marketManage");
    await add("https://first.example/catalog.json");
    await add("https://second.example/catalog.json");
    const select = host.querySelector("select")!;
    expect(select.options).toHaveLength(4);
    await act(async () => {
      select.value = "";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(
      host.querySelectorAll('div[aria-label="packs.marketplace"] strong'),
    ).toHaveLength(3);
    await click("packs.marketChangeLink");
    expect(
      host.querySelector<HTMLInputElement>('input[type="url"]')?.value,
    ).toBe("https://first.example/catalog.json");
    await click("packs.marketCancel");
    expect(
      host.querySelector<HTMLInputElement>('input[type="url"]')?.value,
    ).toBe("");
    request.mockRejectedValueOnce(new Error("preview unavailable"));
    await preview("https://unavailable.example/catalog.json");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "preview unavailable",
    );
    await preview("https://second.example/catalog.json");
    expect(host.textContent).toContain("packs.marketAlreadyAdded");
    expect(select.selectedOptions[0].textContent).toBe(
      "https://second.example/catalog.json",
    );
    expect(
      host.querySelector<HTMLInputElement>('input[type="url"]')?.value,
    ).toBe("https://second.example/catalog.json");
    await click("packs.marketCancel");
    await click("packs.marketChangeLink");
    await preview("https://updated.example/catalog.json");
    expect(host.textContent).toContain("packs.marketPreviousLink");
    state.replaceFailure = new Error("source changed before save");
    await click("packs.marketSaveLink");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "source changed before save",
    );
    expect(state.sources.get("market-test")).toContainEqual(
      expect.objectContaining({ url: "https://first.example/catalog.json" }),
    );
    await click("packs.marketSaveLink");
    expect(select.selectedOptions[0].textContent).toBe(
      "https://updated.example/catalog.json",
    );
    const updated = Array.from(host.querySelectorAll("li")).find((row) =>
      row.textContent?.includes("updated.example"),
    )!;
    const refresh = Array.from(updated.querySelectorAll("button")).find(
      (button) => button.textContent === "packs.marketRefresh",
    )!;
    request.mockRejectedValueOnce(new Error("offline"));
    await act(async () => refresh.click());
    expect(host.textContent).toContain("packs.marketLastChecked");
    expect(
      host.querySelector('div[aria-label="packs.marketplace"] strong')
        ?.textContent,
    ).toContain("updated.example");
    const beforeRetry = request.mock.calls.length;
    await click("packs.retry");
    expect(request).toHaveBeenCalledTimes(beforeRetry + 1);
    expect(request.mock.lastCall?.[0].hostname).toBe("updated.example");
    expect(host.textContent).not.toContain("packs.marketUnavailable");

    state.replaceFailure = new Error("source changed before removal");
    await click("packs.marketRemoveSource");
    expect(select.options).toHaveLength(4);
    await click("packs.confirmRemoveSource");
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "source changed before removal",
    );
    expect(select.options).toHaveLength(4);
    await click("packs.confirmRemoveSource");
    expect(select.options).toHaveLength(3);
    expect(
      localStorage.getItem("mesh-talk:marketplaces:market-test"),
    ).toBeNull();
    expect(state.sources.get("market-test")).toMatchObject([
      { url: "https://second.example/catalog.json" },
    ]);
    expect(
      host.querySelectorAll('div[aria-label="packs.marketplace"] strong'),
    ).toHaveLength(2);
    expect(host.textContent).toContain("second.example");
    expect(host.textContent).not.toContain("first.example");
  } finally {
    await act(async () => root.unmount());
    state.scope = undefined;
    localStorage.clear();
  }
});

it.each([
  "loading",
  "downloading",
  "retired",
  "retired-error",
  "installed",
] as const)(
  "checks authority again when a market request is %s",
  async (stage) => {
    const { finishDownload, fetchPack } = mockMarketDownload();
    const prior = state.packs;
    state.packs = [];
    const markets = await import("./usePackMarketplaces");
    const useBrowser = markets.useMarketplaceBrowser;
    let available = true;
    const browse = vi
      .spyOn(markets, "useMarketplaceBrowser")
      .mockImplementation(function useTestBrowser() {
        const browser = useBrowser();
        return {
          ...browser,
          registry: { ...browser.registry, current: () => available },
        };
      });
    const host = document.createElement("div"),
      root = createRoot(host);
    let finish!: () => void;
    const waiting = new Promise<void>((resolve) => {
      finish = resolve;
    });
    state.load.mockReturnValueOnce(waiting);
    try {
      await act(async () =>
        root.render(createElement(PackManager, { kind: "theme" })),
      );
      const install = [...host.querySelectorAll("button")].find(
        (b) => b.textContent === "packs.install",
      )!;
      await act(async () => install.click());
      if (stage === "loading") available = false;
      if (stage === "retired") state.generation++;
      await act(async () => finish());
      if (
        stage === "downloading" ||
        stage === "installed" ||
        stage === "retired-error"
      ) {
        expect(fetchPack).toHaveBeenCalledTimes(2);
        if (stage === "downloading") available = false;
        else
          state.install.mockImplementationOnce(async () => {
            state.generation++;
            if (stage === "retired-error") throw new Error("old error");
          });
        await finishDownload();
      } else expect(fetchPack).toHaveBeenCalledOnce();
      if (!available)
        expect(host.textContent).toContain("packs.marketUnavailable");
      else expect(host.textContent).not.toContain("packs.marketUnavailable");
      expect(state.install).toHaveBeenCalledTimes(
        stage === "installed" || stage === "retired-error" ? 1 : 0,
      );
      expect(host.textContent).not.toContain("old error");
    } finally {
      await act(async () => root.unmount());
      browse.mockRestore();
      state.packs = prior;
    }
  },
);

it("restores the remove button on cancel and leaves unrelated focus in place", async () => {
  const { listing } = mockMarketDownload();
  const prior = state.packs;
  state.packs = [listing];
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const other = document.body.appendChild(document.createElement("button"));
  try {
    await act(async () =>
      root.render(createElement(PackManager, { kind: "theme" })),
    );
    const remove = host.querySelector<HTMLButtonElement>(
      '[aria-label="packs.remove Example"]',
    )!;
    for (const target of [remove, other]) {
      await act(async () => remove.click());
      const cancel = host.querySelector<HTMLButtonElement>(
        "[role=group] button",
      )!;
      if (target === other) other.focus();
      await act(async () => cancel.click());
      expect(document.activeElement).toBe(target);
    }
    expect(state.packs).toContain(listing);
  } finally {
    await act(async () => root.unmount());
    state.packs = prior;
    host.remove();
    other.remove();
  }
});

it("restores an edited source preview only during its owner session and clears it on removal", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { MarketplaceSourceControls } =
    await import("./MarketplaceSourceControls");
  const { MarketplaceDrafts } = await import("./usePackMarketplaces");
  const drafts = new Map<string, import("./usePackMarketplaces").SourceDraft>();
  const source = { id: "mine", url: "https://assets.example/catalog.json" };
  const remove = vi.fn(),
    save = vi.fn(),
    setFilter = vi.fn();
  const browser = {
    registry: { sources: [source], remove, save },
    scope: { owner: "alice", account: "a", session: "1" },
    section: "packs",
    filter: "",
    setFilter,
  } as unknown as import("./usePackMarketplaces").MarketplaceBrowser;
  const key = JSON.stringify(["alice", "a", "1", "packs"]);
  let current = true;
  drafts.set(key, {
    link: source.url,
    editing: source,
    preview: { source, replacing: source, current: () => current, entries: [] },
  });
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  const other = document.body.appendChild(document.createElement("button"));
  const click = (label: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === label)!
        .click(),
    );
  const render = () =>
    act(async () =>
      root.render(
        createElement(
          MarketplaceDrafts.Provider,
          { value: drafts },
          createElement(MarketplaceSourceControls, { browser }),
        ),
      ),
    );
  try {
    await render();
    expect(host.textContent).toContain("packs.marketPreviousLink");
    current = false;
    await click("packs.marketSaveLink");
    expect(save).not.toHaveBeenCalled();
    await act(async () => root.render(null));
    current = true;
    await render();
    await click("packs.marketRemoveSource");
    other.focus();
    await click("common.cancel");
    expect(document.activeElement).toBe(other);
    expect(remove).not.toHaveBeenCalled();
    await click("packs.marketRemoveSource");
    await click("packs.confirmRemoveSource");
    expect(remove).toHaveBeenCalledWith(source);
    expect(setFilter).not.toHaveBeenCalled();
    expect(host.querySelector("input")!.value).toBe("");
    expect(drafts.size).toBe(0);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    other.remove();
  }
});
