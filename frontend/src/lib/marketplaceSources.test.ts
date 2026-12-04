// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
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
