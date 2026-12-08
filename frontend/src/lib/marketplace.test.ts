import { expect, it } from "vitest";
import {
  catalogEntries,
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
