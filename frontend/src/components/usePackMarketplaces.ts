import { createContext, useContext, useEffect, useMemo, useState } from "react";
import {
  fetchMarketplace,
  type CatalogEntry,
  type CatalogSection,
  type MarketplaceSource,
} from "@/lib/marketplace";
import { useMarketplaceSources } from "@/lib/marketplaceSources";

import { usePacks } from "@/store/packs";

interface CatalogState {
  entries: CatalogEntry[];
  failed?: boolean;
  checkedAt?: number;
}

export function usePackMarketplaces(
  owner?: string,
  account?: string,
  session?: string,
  section: CatalogSection = "packs",
) {
  const registry = useMarketplaceSources(owner, session);
  const scope = JSON.stringify([account, session, section]);
  const cached = useMemo(
    () =>
      new Map(
        registry.sources.map((source) => [
          source.id,
          registry.cached(source, section),
        ]),
      ),
    [registry, section],
  );
  const [result, setResult] = useState<{
    registry: typeof registry;
    scope: string;
    catalogs: Map<string, CatalogState>;
    finished?: boolean;
  }>();
  const [retry, setRetry] = useState<{
    registry: typeof registry;
    source: MarketplaceSource;
  }>();

  useEffect(() => {
    const controller = new AbortController();
    const sources =
      retry?.registry === registry ? [retry.source] : registry.sources;
    const publish = (updated?: { id: string; catalog: CatalogState }) => {
      if (controller.signal.aborted) return;
      setResult((previous) => {
        const catalogs = new Map(
          previous?.registry === registry && previous.scope === scope
            ? previous.catalogs
            : undefined,
        );
        if (updated) catalogs.set(updated.id, updated.catalog);
        return { registry, scope, catalogs, finished: !updated };
      });
    };
    const load = async (source: MarketplaceSource) => {
      try {
        const entries = await fetchMarketplace(
          source,
          controller.signal,
          section,
        );
        if (!controller.signal.aborted && registry.current(source)) {
          const checkedAt = Date.now();
          registry.cache(source, entries, checkedAt, section);
          publish({ id: source.id, catalog: { entries, checkedAt } });
        }
      } catch {
        if (!controller.signal.aborted && registry.current(source))
          publish({
            id: source.id,
            catalog: { ...registry.cached(source, section), failed: true },
          });
      }
    };
    const official = sources.find((source) => source.id === "official");
    void Promise.all([
      official && load(official),
      (async () => {
        for (const source of sources) {
          if (controller.signal.aborted) break;
          if (source !== official) await load(source);
        }
      })(),
    ]).then(() => publish());
    return () => controller.abort();
  }, [registry, retry, scope, section]);

  return {
    registry,
    refreshing:
      result?.registry !== registry ||
      result.scope !== scope ||
      !result.finished,
    refresh: (source: MarketplaceSource) => {
      setResult((previous) => previous && { ...previous, finished: false });
      setRetry({ registry, source });
    },
    catalog: (source: MarketplaceSource): CatalogState =>
      (result?.registry === registry && result.scope === scope
        ? result.catalogs.get(source.id)
        : undefined) ??
      cached.get(source.id) ?? { entries: [] },
  };
}

export interface SourceDraft {
  link: string;
  editing?: MarketplaceSource;
  preview?: {
    source: MarketplaceSource;
    entries: CatalogEntry[];
    current: () => boolean;
    replacing?: MarketplaceSource;
  };
}
export const MarketplaceDrafts = createContext<Map<string, SourceDraft> | null>(
  null,
);

export const MarketplaceSourceFilter = createContext<
  readonly [string, (id: string) => void] | null
>(null);

export function useMarketplaceBrowser(section: CatalogSection = "packs") {
  const scope = usePacks((state) => state.scope);
  const market = usePackMarketplaces(
    scope?.owner,
    scope?.account,
    scope?.session,
    section,
  );
  const localFilter = useState("");
  const sharedFilter = useContext(MarketplaceSourceFilter);
  const [requested, setFilter] = sharedFilter ?? localFilter;
  // Keep the filter while a remounted category is loading its source registry.
  const filter =
    market.registry.loaded &&
    !market.registry.sources.some((source) => source.id === requested)
      ? ""
      : requested;
  const visible = market.registry.sources.filter(
    (source) => !filter || source.id === filter,
  );
  return { ...market, scope, section, filter, setFilter, visible };
}

export type MarketplaceBrowser = ReturnType<typeof useMarketplaceBrowser>;
