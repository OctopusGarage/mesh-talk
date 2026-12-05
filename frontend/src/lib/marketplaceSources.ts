import { useEffect, useMemo, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { errorMessage } from "./error";
import {
  catalogEntries,
  officialMarketplace,
  MAX_CUSTOM_MARKETS,
  type CatalogEntry,
  type MarketplaceSource,
} from "./marketplace";

const EVENT = "mesh-talk-marketplace-sources";

const EMPTY: MarketplaceSource[] = [];
type Operation =
  | { kind: "load" }
  | { kind: "import"; sources: MarketplaceSource[] }
  | {
      kind: "replace";
      expected: MarketplaceSource[];
      sources: MarketplaceSource[];
    };

const request = (owner: string, operation: Operation) =>
  invoke<MarketplaceSource[] | null>("marketplace_sources", {
    owner,
    operation,
  });

export function useMarketplaceSources(owner?: string, session?: string) {
  const key = owner ? `mesh-talk:marketplaces:${owner}` : null;
  const registry = useMemo(
    () => ({
      owner,
      session,
      rows: null as MarketplaceSource[] | null,
      active: false,
    }),
    [owner, session],
  );
  const [view, setView] = useState<{
    registry: typeof registry;
    rows: MarketplaceSource[];
    error?: string;
  }>();
  useEffect(() => {
    if (!key || !owner) return;
    registry.active = true;
    let active = true;
    const publish = (rows: MarketplaceSource[]) => {
      registry.rows = rows;
      setView({ registry, rows });
    };
    const receive = (event: Event) => {
      const update = (
        event as CustomEvent<{ owner: string; rows: MarketplaceSource[] }>
      ).detail;
      if (update.owner === owner) publish(update.rows);
    };
    window.addEventListener(EVENT, receive);
    void (async () => {
      let rows = await request(owner, { kind: "load" });
      if (!active) return;
      if (rows === null) {
        const legacy = localStorage.getItem(key);
        rows = await request(owner, {
          kind: "import",
          sources: legacy === null ? [] : JSON.parse(legacy),
        });
        if (!active) return;
        if (!rows) throw new Error("Marketplace sources could not be imported");
      }
      if (!registry.rows) publish(rows);
      try {
        localStorage.removeItem(key);
      } catch {
        /* Retry cleanup on next open. */
      }
    })().catch((error) => {
      if (active)
        setView({
          registry,
          rows: registry.rows ?? EMPTY,
          error: errorMessage(error),
        });
    });
    return () => {
      active = false;
      registry.active = false;
      registry.rows = null;
      window.removeEventListener(EVENT, receive);
    };
  }, [key, owner, registry]);
  const rows = view?.registry === registry ? view.rows : EMPTY;
  const error = view?.registry === registry ? view.error : undefined;
  return useMemo(() => {
    const sources = [officialMarketplace, ...rows];
    const cacheKey = (source: MarketplaceSource) =>
      `${key}:catalog:${source.id}:${encodeURIComponent(source.url)}`;
    const current = (source: MarketplaceSource) =>
      source.id === officialMarketplace.id ||
      (registry.active &&
        Boolean(
          registry.rows?.some(
            ({ id, url }) => id === source.id && url === source.url,
          ),
        ));
    const write = async (
      expected: MarketplaceSource[],
      next: MarketplaceSource[],
    ) => {
      if (!owner || !registry.active || !registry.rows)
        throw new Error("Marketplace sources unavailable");
      const updated = await request(owner, {
        kind: "replace",
        expected,
        sources: next,
      });
      if (!updated || !registry.active)
        throw new Error("Marketplace session changed");
      window.dispatchEvent(
        new CustomEvent(EVENT, { detail: { owner, rows: updated } }),
      );
    };
    const dropCache = (source: MarketplaceSource) => {
      try {
        localStorage.removeItem(cacheKey(source));
      } catch {
        /* Disposable response cache. */
      }
    };
    return {
      sources,
      error,
      current,
      find: (url: string) => sources.find((item) => item.url === url),
      async save(source: MarketplaceSource, replacing?: MarketplaceSource) {
        const existing = registry.rows;
        if (!existing) throw new Error("Marketplace sources unavailable");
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
        await write(
          existing,
          replacing
            ? existing.map((item) => (item.id === replacing.id ? source : item))
            : [...existing, source],
        );
        if (replacing) dropCache(replacing);
      },
      async remove(source: MarketplaceSource) {
        const existing = registry.rows;
        if (!existing || !current(source)) return;
        await write(
          existing,
          existing.filter(({ id }) => id !== source.id),
        );
        dropCache(source);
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
  }, [key, rows, registry, owner, error]);
}
