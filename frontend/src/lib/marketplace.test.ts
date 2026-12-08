import { afterEach, expect, it, vi } from "vitest";
import {
  catalogEntries,
  downloadMarketplacePack,
  fetchMarketplace,
  officialMarketplace,
  marketplaceEntries,
  marketplaceUrl,
} from "./marketplace";

it("canonicalizes a source without erasing case-sensitive catalog paths", () => {
  expect(marketplaceUrl(" HTTPS://EXAMPLE.COM:443/Team/catalog.json ")).toBe(
    "https://example.com/Team/catalog.json",
  );
});

it.each([
  "http://example.com/catalog.json",
  "https://user@example.com/catalog.json",
  "https://example.com/catalog.json#fragment",
  "https://example.com/catalog.json?token=secret",
  "https://example.com/",
])("rejects an unsupported source %s", (url) => {
  expect(() => marketplaceUrl(url)).toThrow();
});

it("keeps app icon listings separate from the legacy catalog", () => {
  const sha256 = "a".repeat(64);
  const entry = {
    id: "football-app-icons",
    name: "Football",
    version: "1.0.0",
    kind: "app-icon",
    description: "Football icons",
    file: `packs/football-app-icons/1.0.0/${sha256}.zip`,
    sha256,
    bytes: 100,
    apps: ["mesh-talk"],
    rightsStatus: "documented",
  };
  const document = { schemaVersion: 1, packs: [], appIconPacks: [entry] };
  expect(catalogEntries(document)).toEqual([]);
  expect(catalogEntries(document, "app-icon")).toEqual([entry]);
  expect(() => catalogEntries({ ...document, packs: [entry] })).toThrow();
  expect(
    marketplaceEntries(
      { ...document, appIconPacks: null, appIconThemePacks: 42 },
      "packs",
    ),
  ).toEqual([]);
  expect(
    marketplaceEntries({ ...document, packs: [entry] }, "app-icon"),
  ).toEqual([entry]);
  expect(() =>
    catalogEntries(
      { ...document, appIconPacks: [{ ...entry, file: "bad" }] },
      "app-icon",
    ),
  ).toThrow();
});

const native = vi.hoisted(() => ({ invoke: vi.fn(), isTauri: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => native);
afterEach(() => {
  vi.resetAllMocks();
  vi.unstubAllGlobals();
});

it("reads custom catalogs and archives through the desktop download command", async () => {
  native.isTauri.mockReturnValue(true);
  const source = { id: "custom", url: "https://team.example/catalog.json" };
  const signal = new AbortController().signal;
  const catalog = new TextEncoder().encode(
    JSON.stringify({ schemaVersion: 1, packs: [] }),
  );
  native.invoke
    .mockResolvedValueOnce(catalog.buffer)
    .mockResolvedValueOnce([1, 2, 3]);
  await expect(fetchMarketplace(source, signal)).resolves.toEqual([]);
  expect(native.invoke).toHaveBeenCalledWith("download_marketplace_resource", {
    catalogUrl: source.url,
    archive: null,
  });
  await expect(
    downloadMarketplacePack(source, "pack.zip", signal),
  ).resolves.toEqual(new Uint8Array([1, 2, 3]));
  expect(native.invoke).toHaveBeenLastCalledWith(
    "download_marketplace_resource",
    {
      catalogUrl: source.url,
      archive: "pack.zip",
    },
  );

  native.invoke.mockResolvedValueOnce(new Uint8Array(128 * 1024 + 1).buffer);
  await expect(fetchMarketplace(source, signal)).rejects.toThrow("size limit");
  const controller = new AbortController();
  native.invoke.mockImplementationOnce(async () => {
    controller.abort(new Error("session closed"));
    return catalog.buffer;
  });
  await expect(fetchMarketplace(source, controller.signal)).rejects.toThrow(
    "session closed",
  );
});

it("cancels oversized browser catalog streams before parsing them", async () => {
  const cancel = vi.fn();
  const body = new ReadableStream({
    start(controller) {
      controller.enqueue(new Uint8Array(128 * 1024 + 1));
    },
    cancel,
  });
  const fetch = vi
    .fn()
    .mockResolvedValue({ ok: true, url: officialMarketplace.url, body });
  vi.stubGlobal("fetch", fetch);
  const controller = new AbortController();
  await expect(
    fetchMarketplace(officialMarketplace, controller.signal),
  ).rejects.toThrow("size limit");
  expect(cancel).toHaveBeenCalledOnce();
  expect(body.locked).toBe(false);
  controller.abort(new Error("retired"));
  await expect(
    fetchMarketplace(officialMarketplace, controller.signal),
  ).rejects.toThrow("retired");
  expect(fetch).toHaveBeenCalledOnce();
});

it.each([
  { schemaVersion: 2, packs: [] },
  { schemaVersion: 1, packs: Array(501).fill(null) },
  {
    schemaVersion: 1,
    packs: [],
    appIconPacks: Array(499).fill(null),
    appIconThemePacks: [null, null],
  },
])(
  "rejects invalid catalog versions and combined listing counts",
  (document) => {
    expect(() => marketplaceEntries(document, "app-icon")).toThrow(
      "Invalid marketplace catalog",
    );
  },
);

it("rejects malformed entries before rendering a catalog", () => {
  expect(() =>
    marketplaceEntries({ schemaVersion: 1, packs: [null] }, "packs"),
  ).toThrow("Invalid marketplace entry");
});
