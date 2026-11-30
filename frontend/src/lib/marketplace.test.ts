import { expect, it } from "vitest";
import { marketplaceUrl } from "./marketplace";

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
