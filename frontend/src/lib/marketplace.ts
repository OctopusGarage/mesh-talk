import { invoke, isTauri } from "@tauri-apps/api/core";
import { MAX_PACK_ZIP_BYTES } from "@/lib/pack";

export const MARKET_BASE = "https://octopusgarage.github.io/marketplace/";

export interface CatalogEntry<
  Kind = "avatar" | "theme" | "sticker" | "app-icon",
> {
  id: string;
  name: string;
  version: string;
  kind: Kind;
  category?: "personal" | "group";
  description: string;
  file: string;
  sha256: string;
  bytes: number;
  apps: string[];
  rightsStatus: "pending" | "documented";
}

export function catalogEntries(value: unknown): CatalogEntry[];
export function catalogEntries(
  value: unknown,
  kind: "app-icon",
): CatalogEntry<"app-icon">[];
export function catalogEntries(
  value: unknown,
  kind?: "app-icon",
): CatalogEntry<unknown>[] {
  if (!value || typeof value !== "object")
    throw new Error("Invalid marketplace catalog");
  const document = value as Record<string, unknown>;
  if (
    document.schemaVersion !== 1 ||
    !Array.isArray(document.packs) ||
    document.packs.length > 500
  )
    throw new Error("Invalid marketplace catalog");
  const legacyIcons = document.appIconPacks ?? [];
  const iconThemes = document.appIconThemePacks ?? [];
  if (
    kind &&
    (!Array.isArray(legacyIcons) ||
      !Array.isArray(iconThemes) ||
      legacyIcons.length + iconThemes.length > 500)
  )
    throw new Error("Invalid marketplace catalog");
  const entries = kind
    ? [...(legacyIcons as unknown[]), ...(iconThemes as unknown[])]
    : document.packs;
  if (!Array.isArray(entries) || entries.length > 500)
    throw new Error("Invalid marketplace catalog");
  const ids = new Set<string>();
  return entries
    .map((item) => {
      if (!item || typeof item !== "object")
        throw new Error("Invalid marketplace entry");
      const entry = item as Record<string, unknown>;
      if (
        typeof entry.id !== "string" ||
        !/^[a-z0-9][a-z0-9._-]{2,79}$/.test(entry.id) ||
        typeof entry.name !== "string" ||
        entry.name.length > 80 ||
        typeof entry.version !== "string" ||
        entry.version.length > 32 ||
        !/^\d+\.\d+\.\d+$/.test(entry.version) ||
        typeof entry.description !== "string" ||
        entry.description.length > 2048 ||
        (kind
          ? entry.kind !== kind
          : entry.kind !== "avatar" &&
            entry.kind !== "theme" &&
            entry.kind !== "sticker") ||
        (entry.kind === "avatar"
          ? entry.category !== "personal" && entry.category !== "group"
          : entry.category !== undefined) ||
        typeof entry.file !== "string" ||
        typeof entry.sha256 !== "string" ||
        !/^[a-f0-9]{64}$/.test(entry.sha256) ||
        entry.file !==
          `packs/${entry.id}/${entry.version}/${entry.sha256}.zip` ||
        typeof entry.bytes !== "number" ||
        !Number.isSafeInteger(entry.bytes) ||
        entry.bytes < 1 ||
        entry.bytes > MAX_PACK_ZIP_BYTES ||
        !Array.isArray(entry.apps) ||
        !entry.apps.every((app) => typeof app === "string") ||
        (entry.rightsStatus !== "pending" &&
          entry.rightsStatus !== "documented") ||
        ids.has(entry.id as string)
      ) {
        throw new Error("Invalid marketplace entry");
      }
      ids.add(entry.id as string);
      return entry as unknown as CatalogEntry<unknown>;
    })
    .filter((entry) => entry.apps.includes("mesh-talk"));
}

export async function digest(bytes: Uint8Array): Promise<string> {
  const hash = await crypto.subtle.digest("SHA-256", new Uint8Array(bytes));
  return Array.from(new Uint8Array(hash), (byte) =>
    byte.toString(16).padStart(2, "0"),
  ).join("");
}

async function readDownload(
  response: Response,
  limit: number,
): Promise<Uint8Array> {
  if (!response.body) throw new Error("Empty download");
  const reader = response.body.getReader();
  const chunks: Uint8Array[] = [];
  let size = 0;
  try {
    for (;;) {
      const result = await reader.read();
      if (result.done) break;
      size += result.value.byteLength;
      if (size > limit) {
        await reader.cancel();
        throw new Error("Marketplace response exceeds its size limit");
      }
      chunks.push(result.value);
    }
  } finally {
    reader.releaseLock();
  }
  const bytes = new Uint8Array(size);
  let offset = 0;
  for (const chunk of chunks) {
    bytes.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return bytes;
}

export interface MarketplaceSource {
  id: string;
  url: string;
}

export const officialMarketplace: MarketplaceSource = {
  id: "official",
  url: new URL("catalog.json", MARKET_BASE).href,
};
export const MAX_CUSTOM_MARKETS = 8;
const CATALOG_LIMIT = 128 * 1024;

export function marketplaceUrl(input: string): string {
  const value = input.trim();
  const url = new URL(value);
  if (
    value.length > 2048 ||
    url.protocol !== "https:" ||
    url.port ||
    !url.hostname.includes(".") ||
    url.hostname.endsWith(".") ||
    /^\d+\.\d+\.\d+\.\d+$/.test(url.hostname) ||
    url.username ||
    url.password ||
    value.includes("?") ||
    value.includes("#") ||
    !url.pathname.endsWith("/catalog.json")
  )
    throw new Error("Enter a public HTTPS link ending in /catalog.json.");
  return url.href;
}

async function resource(
  source: MarketplaceSource,
  file: string | undefined,
  signal: AbortSignal,
): Promise<Uint8Array> {
  if (source.id !== officialMarketplace.id && isTauri()) {
    const bytes = await invoke<ArrayBuffer | number[]>(
      "download_marketplace_resource",
      {
        catalogUrl: source.url,
        archive: file ?? null,
      },
    );
    if (signal.aborted) throw signal.reason;
    const result = Array.isArray(bytes)
      ? Uint8Array.from(bytes)
      : new Uint8Array(bytes);
    if (result.byteLength > (file ? MAX_PACK_ZIP_BYTES : CATALOG_LIMIT))
      throw new Error("Marketplace response exceeds its size limit");
    return result;
  }
  const url = file ? new URL(file, source.url) : new URL(source.url);
  if (signal.aborted) throw signal.reason;
  const controller = new AbortController();
  const cancel = () => controller.abort();
  signal.addEventListener("abort", cancel, { once: true });
  const timeout = setTimeout(cancel, 20_000);
  try {
    const response = await fetch(url, {
      credentials: "omit",
      redirect: "error",
      referrerPolicy: "no-referrer",
      signal: controller.signal,
    });
    if (!response.ok || new URL(response.url).origin !== url.origin)
      throw new Error("Marketplace unavailable");
    return await readDownload(
      response,
      file ? MAX_PACK_ZIP_BYTES : CATALOG_LIMIT,
    );
  } finally {
    clearTimeout(timeout);
    signal.removeEventListener("abort", cancel);
  }
}

export type CatalogSection = "packs" | "app-icon";

export function marketplaceEntries(document: unknown, section: CatalogSection) {
  return section === "app-icon"
    ? catalogEntries(document, "app-icon")
    : catalogEntries(document);
}

export async function fetchMarketplace(
  source: MarketplaceSource,
  signal: AbortSignal,
  section: CatalogSection = "packs",
) {
  const bytes = await resource(source, undefined, signal);
  return marketplaceEntries(
    JSON.parse(new TextDecoder().decode(bytes)),
    section,
  );
}

export function downloadMarketplacePack(
  source: MarketplaceSource,
  file: string,
  signal: AbortSignal,
) {
  return resource(source, file, signal);
}
