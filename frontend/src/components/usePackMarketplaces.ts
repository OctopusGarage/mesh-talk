import { useEffect, useMemo, useState } from "react";
import {
  fetchMarketplace,
  type CatalogEntry,
  type MarketplaceSource,
} from "@/lib/marketplace";
import { useMarketplaceSources } from "@/lib/marketplaceSources";

interface CatalogState {
  entries: CatalogEntry[];
  failed?: boolean;
  checkedAt?: number;
}

export function usePackMarketplaces(
  owner?: string,
  account?: string,
  session?: string,
) {
  const registry = useMarketplaceSources(owner, session);
  const scope = JSON.stringify([account, session]);
  const cached = useMemo(
    () =>
      new Map(
        registry.sources.map((source) => [source.id, registry.cached(source)]),
      ),
    [registry],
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
        const entries = await fetchMarketplace(source, controller.signal);
        if (!controller.signal.aborted && registry.current(source)) {
          const checkedAt = Date.now();
          registry.cache(source, entries, checkedAt);
          publish({ id: source.id, catalog: { entries, checkedAt } });
        }
      } catch {
        if (!controller.signal.aborted && registry.current(source))
          publish({
            id: source.id,
            catalog: { ...registry.cached(source), failed: true },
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
  }, [registry, retry, scope]);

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
