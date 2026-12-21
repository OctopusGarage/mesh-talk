import {
  digest,
  downloadMarketplacePack,
  type CatalogEntry,
  type MarketplaceSource,
} from "./marketplace";
import type { CustomizationPack } from "./pack";

export function matchesListing(pack: CustomizationPack, item: CatalogEntry) {
  return (
    pack.id === item.id &&
    pack.name === item.name &&
    (item.version === undefined || pack.version === item.version) &&
    pack.kind === item.kind &&
    (pack.kind !== "avatar" || pack.category === item.category)
  );
}

export async function verifiedArchive(
  source: MarketplaceSource,
  item: CatalogEntry,
  signal: AbortSignal,
  current: () => boolean,
  error: string,
) {
  const bytes = await downloadMarketplacePack(source, item.file, signal);
  if (!current()) return;
  if (bytes.length !== item.bytes || (await digest(bytes)) !== item.sha256)
    throw new Error(error);
  if (current()) return bytes;
}
