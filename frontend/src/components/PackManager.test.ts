// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { PackManager } from "./PackManager";

const state = vi.hoisted(() => ({
  generation: 0,
  sources: new Map<string, unknown[]>(),
  install: vi.fn(async () => {}),
  refresh: vi.fn(),
  packs: [],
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
  } finally {
    await act(async () => root.unmount());
  }
});

it("discards a marketplace download from the previous session before hashing or installing it", async () => {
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

    hash.mockResolvedValueOnce(new Uint8Array(32).fill(1).buffer);
    await act(async () => button.click());
    await finishDownload();
    expect(state.install).toHaveBeenCalledOnce();
    expect(host.textContent).toContain("packs.checksumFailed");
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
  async function add(url: string) {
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
    await click("packs.marketRemoveSource");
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
