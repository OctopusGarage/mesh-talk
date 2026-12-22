import { expect, it } from "vitest";
import {
  indexResourceCopies,
  pageFrontier,
  resourcePeers,
} from "./resourceDirectory";

it("keeps routed service observations separate from direct browsing", () => {
  const base = {
    user_id: "a",
    name: "a",
    addr: "",
    account_id: "1",
    post_office: false,
  };
  const roster = [
    base,
    { ...base, user_id: "me" },
    { ...base, user_id: "office", post_office: true },
    { ...base, user_id: "routed", directly_reachable: false },
    { ...base, user_id: "offline", online: false },
  ];
  expect(
    [
      ...resourcePeers(roster, { kind: "direct", self: "me", offices: true }),
    ].map((p) => p.user_id),
  ).toEqual(["a", "office"]);
  expect(
    [
      ...resourcePeers(roster, {
        kind: "service",
        devices: new Set(["office", "routed", "offline"]),
      }),
    ].map((p) => p.user_id),
  ).toEqual(["routed"]);
});

it("preserves source revisions and isolates unknown digests", () => {
  const copy = (
    device: string,
    revision: number,
    sha256?: string,
    size = 10,
  ) => ({
    origin: { device, source: "owner" },
    file: { id: "f", revision, sha256, size },
  });
  const a = copy("a", 1, "a".repeat(64)),
    b = copy("b", 2, "A".repeat(64));
  const other = copy("b", 3, "a".repeat(64), 11),
    x = copy("a", 4),
    y = copy("b", 5, "bad");
  expect(indexResourceCopies([a, b, other, x, y]).select()).toEqual([
    [a, b],
    [other],
    [x],
    [y],
  ]);
});

it("chooses the first matching copy in filtered discovery order", () => {
  const copy = (id: string, hash: string) => ({
    origin: { device: id, source: "s" },
    file: { id, size: 1, sha256: hash.repeat(64) },
  });
  const a = copy("a", "a"),
    b = copy("b", "b"),
    c = copy("c", "a");
  const index = indexResourceCopies([a, b, c]);
  expect(index.count).toBe(2);
  expect(index.select((r) => r !== a)).toEqual([[b], [c]]);
  expect(index.select()).toEqual([[a, c], [b]]);
});

it("keeps failed continuations ahead of older retries and retires a device", () => {
  const pages = pageFrontier(
    [
      { device: "a", offset: 40 },
      { device: "a", offset: 0 },
    ],
    20,
  );
  expect(pages.advance("a", 20)).toBeUndefined();
  expect(pages.advance("a", 40)).toBe(60);
  expect(pages.advance("a", 40)).toBeUndefined();
  expect(pages.advance("b", 0)).toBe(20);
  pages.retire("a");
  expect(pages.advance("a", 0)).toBe(20);
});
