// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { PackManager } from "./PackManager";

const state = vi.hoisted(() => ({
  generation: 0,
  install: vi.fn(async () => {}),
  refresh: vi.fn(),
  packs: [],
}));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => {
    const generation = state.generation;
    return { current: () => generation === state.generation };
  },
}));
vi.mock("@/store/packs", () => ({
  PackIdConflictError: class extends Error {},
  usePacks: (selector: (snapshot: typeof state) => unknown) => selector(state),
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
      json: async () => ({ schemaVersion: 1, packs: [listing] }),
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
