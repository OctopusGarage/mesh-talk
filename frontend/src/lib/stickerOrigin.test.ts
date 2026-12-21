import { it, expect } from "vitest";
import { attachOrigin, splitOrigin } from "./stickerOrigin";
import { STICKER_MEDIA_CAP } from "./stickerMedia";

const fixtures = {
  png: "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACAQMAAABIeJ9nAAAAA1BMVEX/AAAZ4gk3AAAADElEQVQI12NgYGAAAAAEAAEnNCcKAAAAAElFTkSuQmCC",
  jpeg: "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAMCAgICAgMCAgIDAwMDBAYEBAQEBAgGBgUGCQgKCgkICQkKDA8MCgsOCwkJDRENDg8QEBEQCgwSExIQEw8QEBD/2wBDAQMDAwQDBAgEBAgQCwkLEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBD/wAARCAACAAIDAREAAhEBAxEB/8QAFAABAAAAAAAAAAAAAAAAAAAACP/EABQQAQAAAAAAAAAAAAAAAAAAAAD/xAAVAQEBAAAAAAAAAAAAAAAAAAAHCf/EABQRAQAAAAAAAAAAAAAAAAAAAAD/2gAMAwEAAhEDEQA/ADoDFU3/2Q==",
  gif: "R0lGODlhAgACAPAAAP8AAAAAACH5BAAAAAAALAAAAAACAAIAAAIChFEAOw==",
  webp: "UklGRjwAAABXRUJQVlA4IDAAAADQAQCdASoCAAIAAgA0JaACdLoB+AADsAD+8MQL/yC5YXXI1/8gP+QH/ID/+PIAAAA=",
};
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
