import { readFileSync } from "node:fs";
import { it, expect } from "vitest";
import { attachOrigin, splitOrigin } from "./stickerOrigin";
import { STICKER_MEDIA_CAP } from "./stickerMedia";

const fixtures = {
  png: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACAQMAAABIeJ9nAAAAA1BMVEX/AAAZ4gk3AAAADElEQVQI12NgYGAAAAAEAAEnNCcKAAAAAElFTkSuQmCC",
  jpeg: "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAACAAIDAREAAhEBAxEB/8QAFAABAAAAAAAAAAAAAAAAAAAACP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/xAAVAQEBAAAAAAAAAAAAAAAAAAAHCf/EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAMAwEAAhEDEQA/ADoDFU3/2Q==",
  gif: "R0lGODlhAgACAPAAAP8AAAAAACH5BAAAAAAALAAAAAACAAIAAAIChFEAOw==",
  webp: "UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoCAAIAAgA0JaACdLoB+AADsAD+8MQL/yC5YXXI1/8gP+QH/ID/+PIAAAA=",
};
it("matches the Android personal sticker vectors, including a multi-block GIF comment", () => {
  const vectors = JSON.parse(
    readFileSync(
      new URL(
        "../../../crates/mesh-talk-mobile-ffi/src/tests/sticker_origin.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  for (const [format, body] of Object.entries(fixtures)) {
    const art = Uint8Array.from(Buffer.from(body, "base64"));
    const wire = attachOrigin(art, "image/" + format, {
      url:
        "https://example.org/" +
        (format === "gif" ? "x".repeat(280) + "/" : "") +
        "catalog.json",
      sha256: "a".repeat(64),
      version: "1.0.0",
    });
    expect(vectors[format]).toEqual([
      Buffer.from(art).toString("hex"),
      Buffer.from(wire).toString("hex"),
    ]);
  }
});

const origin = {
  url: "https://example.org/" + "x".repeat(2000) + "/catalog.json",
  sha256: "a".repeat(64),
  version: "1.0.0",
};
it.each(Object.entries(fixtures))(
  "preserves original %s bytes with bounded source metadata",
  (format, body) => {
    const art = Uint8Array.from(atob(body), (c) => c.charCodeAt(0));
    const mime = "image/" + format;
    expect(splitOrigin(art, mime)).toEqual({ art });
    const wire = attachOrigin(art, mime, origin);
    expect(splitOrigin(wire, mime)).toEqual({ art, origin });
    const index = new TextDecoder("latin1").decode(wire).indexOf("https");
    wire[index] = 0;
    expect(splitOrigin(wire, mime)).toEqual({ art: wire });
  },
);
it("keeps near-limit media sendable and rejects credential-bearing sources", () => {
  const full = new Uint8Array(STICKER_MEDIA_CAP);
  expect(attachOrigin(full, "image/jpeg", origin)).toBe(full);
  expect(() =>
    attachOrigin(full, "image/png", {
      ...origin,
      url: "https://user@host.org/catalog.json",
    }),
  ).toThrow();
});

it("rejects noncanonical sticker sources and leaves unsupported artwork untouched", () => {
  for (const invalid of [
    { sha256: "Z".repeat(64) },
    { version: "1.2" },
    { version: "1".repeat(36) },
    { url: "https://example.org/" + "x".repeat(2050) },
  ]) {
    expect(() =>
      attachOrigin(new Uint8Array(4), "image/png", { ...origin, ...invalid }),
    ).toThrow("Invalid sticker source");
  }
  for (const mime of [
    "image/png",
    "image/gif",
    "image/webp",
    "image/svg+xml",
  ]) {
    for (const bytes of [new Uint8Array(3), new Uint8Array(40)])
      expect(attachOrigin(bytes, mime, origin)).toBe(bytes);
  }
  const jpeg = "image/jpeg";
  const wire = attachOrigin(Uint8Array.of(255, 216, 255, 217), jpeg, origin);
  wire[4] = 255;
  for (const data of [
    wire,
    wire.slice(6),
    wire.slice(1),
    new Uint8Array(STICKER_MEDIA_CAP + 1),
  ]) {
    const result = splitOrigin(data, jpeg);
    expect(result.art).toBe(data);
    expect(result.origin).toBeUndefined();
  }
});
