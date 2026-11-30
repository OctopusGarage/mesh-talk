import { useMemo, useSyncExternalStore } from "react";
import {
  catalogEntries,
  marketplaceUrl,
  officialMarketplace,
  MAX_CUSTOM_MARKETS,
  type CatalogEntry,
  type MarketplaceSource,
} from "./marketplace";

const EVENT = "mesh-talk-marketplace-sources";

function subscribe(listener: () => void) {
  window.addEventListener(EVENT, listener);
  window.addEventListener("storage", listener);
  return () => {
    window.removeEventListener(EVENT, listener);
    window.removeEventListener("storage", listener);
  };
}

function readSources(value: string): MarketplaceSource[] {
  try {
    const data: unknown = JSON.parse(value);
    if (!Array.isArray(data) || data.length > MAX_CUSTOM_MARKETS) return [];
    const urls = new Set([officialMarketplace.url]);
    const ids = new Set([officialMarketplace.id]);
    return data.filter((row): row is MarketplaceSource => {
      if (!row || typeof row.id !== "string" || typeof row.url !== "string")
        return false;
      if (
        !/^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/.test(
          row.id,
        ) ||
        marketplaceUrl(row.url) !== row.url ||
        urls.has(row.url) ||
        ids.has(row.id)
      )
        return false;
      urls.add(row.url);
      ids.add(row.id);
      return true;
    });
  } catch {
    return [];
  }
}

export function useMarketplaceSources(owner?: string) {
  const key = owner ? `mesh-talk:marketplaces:${owner}` : null;
  const snapshot = () => (key ? (localStorage.getItem(key) ?? "[]") : "[]");
  const value = useSyncExternalStore(subscribe, snapshot);
  return useMemo(() => {
    const snapshot = () => (key ? (localStorage.getItem(key) ?? "[]") : "[]");
    const sources = [officialMarketplace, ...readSources(value)];
    const cacheKey = (source: MarketplaceSource) =>
      `${key}:catalog:${source.id}:${encodeURIComponent(source.url)}`;
    const current = (source: MarketplaceSource) =>
      source.id === officialMarketplace.id ||
      readSources(snapshot()).some(
        ({ id, url }) => id === source.id && url === source.url,
      );
    const write = (next: MarketplaceSource[]) => {
      if (!key) throw new Error("Marketplace requires an active user");
      localStorage.setItem(key, JSON.stringify(next));
      window.dispatchEvent(new Event(EVENT));
    };
    return {
      sources,
      current,
      find: (url: string) =>
        [officialMarketplace, ...readSources(snapshot())].find(
          (item) => item.url === url,
        ),
      save(source: MarketplaceSource, replacing?: MarketplaceSource) {
        const existing = readSources(snapshot());
        if (replacing && !current(replacing))
          throw new Error("Marketplace changed. Preview the link again.");
        if (!replacing && existing.length >= MAX_CUSTOM_MARKETS)
          throw new Error("Marketplace limit reached");
        if (
          [officialMarketplace, ...existing].some(
            (item) => item.url === source.url,
          )
        )
          throw new Error("Marketplace already added");
        write(
          replacing
            ? existing.map((item) => (item.id === replacing.id ? source : item))
            : [...existing, source],
        );
        if (replacing) localStorage.removeItem(cacheKey(replacing));
      },
      remove(source: MarketplaceSource) {
        if (!current(source)) return;
        write(readSources(snapshot()).filter(({ id }) => id !== source.id));
        localStorage.removeItem(cacheKey(source));
      },
      cached(source: MarketplaceSource): {
        entries: CatalogEntry[];
        checkedAt?: number;
      } {
        try {
          if (key) {
            const saved = JSON.parse(
              localStorage.getItem(cacheKey(source)) ?? "null",
            );
            const entries = catalogEntries(saved);
            const checkedAt =
              typeof saved.checkedAt === "number" &&
              Number.isFinite(saved.checkedAt)
                ? saved.checkedAt
                : undefined;
            return { entries, checkedAt };
          }
        } catch {
          // Read legacy or unavailable storage as an empty cache.
        }
        return { entries: [] };
      },
      cache(
        source: MarketplaceSource,
        entries: CatalogEntry[],
        checkedAt = Date.now(),
      ) {
        if (key && current(source)) {
          try {
            localStorage.setItem(
              cacheKey(source),
              JSON.stringify({ schemaVersion: 1, packs: entries, checkedAt }),
            );
          } catch {
            // A storage quota failure does not discard the in-memory catalog.
          }
        }
      },
    };
  }, [key, value]);
}
