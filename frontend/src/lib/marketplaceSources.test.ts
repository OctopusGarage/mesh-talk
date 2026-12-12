// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { MAX_CUSTOM_MARKETS } from "./marketplace";
import { useMarketplaceSources } from "./marketplaceSources";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
const source = {
  id: "a1234567-0123-4abc-8123-0123456789ab",
  url: "https://team.example/catalog.json",
};
const key = "mesh-talk:marketplaces:alice";
function pendingSources() {
  let resolve!: (value: (typeof source)[]) => void;
  const promise = new Promise<(typeof source)[]>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
let registry: ReturnType<typeof useMarketplaceSources>;
let root: ReturnType<typeof createRoot>;
function Surface({ owner }: { owner: string }) {
  registry = useMarketplaceSources(owner, "session");
  return null;
}
const render = (owner: string) =>
  act(async () => root.render(createElement(Surface, { owner })));
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  localStorage.clear();
  invoke.mockReset();
  root = createRoot(document.createElement("div"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});

it("retains a legacy source on failed import and retries cleanup after a lost reply", async () => {
  localStorage.setItem(key, JSON.stringify([source]));
  invoke
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("disk full"));
  await render("alice");
  expect(registry.error).toBe("disk full");
  expect(localStorage.getItem(key)).not.toBeNull();
  await expect(registry.save(source)).rejects.toThrow("unavailable");
  invoke.mockResolvedValueOnce([]).mockResolvedValueOnce([source]);
  await render("bob");
  await render("alice");
  expect(registry.find(source.url)).toEqual(source);
  expect(localStorage.getItem(key)).toBeNull();
});

it("discards retired reads and pending edits across owner switches", async () => {
  const read = pendingSources();
  invoke.mockReturnValueOnce(read.promise).mockResolvedValueOnce([source]);
  await render("alice");
  await render("bob");
  await act(async () => read.resolve([]));
  expect(registry.sources).toContainEqual(source);
  const saved = pendingSources();
  invoke.mockReturnValueOnce(saved.promise).mockResolvedValueOnce([]);
  const request = registry.remove(source);
  await render("alice");
  saved.resolve([]);
  await expect(request).rejects.toThrow("session changed");
  expect(registry.sources).toHaveLength(1);
});

it("commits a replacement against the previewed list and drops only that catalog cache", async () => {
  const replacement = { ...source, url: "https://next.example/catalog.json" };
  invoke.mockResolvedValueOnce([source]).mockResolvedValueOnce([replacement]);
  await render("alice");
  const cacheKey =
    key + ":catalog:" + source.id + ":" + encodeURIComponent(source.url);
  registry.cache(source, []);
  expect(localStorage.getItem(cacheKey)).not.toBeNull();
  await act(async () => registry.save(replacement, source));
  expect(invoke).toHaveBeenLastCalledWith("marketplace_sources", {
    owner: "alice",
    operation: { kind: "replace", expected: [source], sources: [replacement] },
  });
  expect(localStorage.getItem(cacheKey)).toBeNull();
  expect(registry.find(replacement.url)).toEqual(replacement);
  await expect(registry.save(source, source)).rejects.toThrow("changed");
  await registry.remove(source);
  expect(invoke).toHaveBeenCalledTimes(2);
});

it("leaves legacy rows untouched if the account retires while the import is pending", async () => {
  localStorage.setItem(key, JSON.stringify([source]));
  const imported = pendingSources();
  invoke
    .mockResolvedValueOnce(null)
    .mockReturnValueOnce(imported.promise)
    .mockResolvedValueOnce([]);
  await render("alice");
  await render("bob");
  await act(async () => imported.resolve([source]));
  expect(localStorage.getItem(key)).not.toBeNull();
  expect(registry.find(source.url)).toBeUndefined();
});

it("keeps a source edit from another surface when its earlier native load finishes", async () => {
  const read = pendingSources();
  invoke.mockReturnValueOnce(read.promise);
  await render("alice");
  const publish = (owner: string) =>
    act(async () => {
      window.dispatchEvent(
        new CustomEvent("mesh-talk-marketplace-sources", {
          detail: { owner, rows: [source] },
        }),
      );
    });

  await publish("bob");
  expect(registry.find(source.url)).toBeUndefined();
  await publish("alice");
  await act(async () => read.resolve([]));
  expect(registry.current(source)).toBe(true);
  expect(registry.find(source.url)).toEqual(source);
});

it("keeps the legacy list for retry when the native import does not confirm a result", async () => {
  const legacy = JSON.stringify([source]);
  localStorage.setItem(key, legacy);
  invoke.mockResolvedValue(null);
  await render("alice");
  expect(registry.error).toBe("Marketplace sources could not be imported");
  expect(localStorage.getItem(key)).toBe(legacy);
  expect(registry.current(source)).toBe(false);
});

it("rejects duplicate URLs and enforces the limit without blocking replacement at capacity", async () => {
  const sources = Array.from({ length: MAX_CUSTOM_MARKETS }, (_, index) => ({
    id: String(index),
    url: `https://team${index}.example/catalog.json`,
  }));
  invoke.mockResolvedValueOnce([source]).mockResolvedValueOnce(sources);
  await render("alice");
  await expect(registry.save(source)).rejects.toThrow("already added");
  await render("bob");
  await expect(registry.save(source)).rejects.toThrow("limit reached");
  expect(invoke).toHaveBeenCalledTimes(2);
  const replacement = { ...sources[0], url: source.url };
  invoke.mockResolvedValueOnce([replacement, ...sources.slice(1)]);
  await act(async () => registry.save(replacement, sources[0]));
  expect(registry.find(sources[0].url)).toBeUndefined();
  expect(registry.find(replacement.url)).toEqual(replacement);
});

it("keeps validated icon and library caches independent and clears both on unsubscribe", async () => {
  invoke.mockResolvedValueOnce([source]).mockResolvedValueOnce([]);
  await render("alice");
  const sha256 = "a".repeat(64);
  const icon = {
    id: "team.icons",
    name: "Team",
    version: "1.0.0",
    kind: "app-icon" as const,
    description: "",
    file: `packs/team.icons/1.0.0/${sha256}.zip`,
    sha256,
    bytes: 100,
    apps: ["mesh-talk"],
    rightsStatus: "documented" as const,
  };
  registry.cache(source, [icon], 20, "app-icon");
  registry.cache(source, [], 30);
  expect(registry.cached(source, "app-icon")).toEqual({
    entries: [icon],
    checkedAt: 20,
  });
  expect(registry.cached(source)).toEqual({ entries: [], checkedAt: 30 });
  await act(async () => registry.remove(source));
  expect(registry.cached(source, "app-icon")).toEqual({ entries: [] });
  expect(registry.cached(source)).toEqual({ entries: [] });
});
