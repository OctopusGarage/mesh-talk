import { beforeEach, expect, it, vi } from "vitest";
import { usePacks } from "@/store/packs";
import { personal, identity, ordered, imageSticker } from "./personalStickers";
import {
  decodeItem,
  encodeItem,
  exportLibrary,
  importLibrary,
  prefix,
  publishPersonal,
  receivePersonal,
} from "./personalStickerSync";
import {
  accountDocuments,
  type AccountDocumentMeta,
} from "./api/accountDocuments";

vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({ current: () => true }),
}));
vi.mock("./packImages", () => ({ verifyPackImages: async () => {} }));
const cat = {
  id: "pack:cats:wave",
  label: "Wave",
  emoji: "👋",
  url: "data:image/png;base64,AQID",
};
const newCat = { ...cat, url: "data:image/png;base64,BAUG" };
function fresh() {
  usePacks.setState({
    scope: { owner: "local", account: "account" },
    packs: [],
  });
  return personal()!;
}
beforeEach(() => {
  vi.restoreAllMocks();
});
it("keeps the exact original artwork and source across ID aliases, pack replacements and account changes", async () => {
  const lib = fresh();
  expect(await lib.add(cat)).toBe(true);
  expect(await lib.add({ ...cat, id: "pack:other:wave" })).toBe(false);
  await lib.add(newCat);
  const rows = ordered(lib.snapshot().catalog.rows);
  expect(rows).toHaveLength(2);
  expect(identity(rows[1]).id).toBe(cat.id);
  expect(await lib.read(rows[1])).toEqual(cat);
  expect(await lib.read(rows[0])).toEqual(newCat);
  await lib.move(rows[1].hash);
  expect(ordered(lib.snapshot().catalog.rows)[0].hash).toBe(rows[1].hash);
  const next = fresh();
  await expect(lib.read(rows[1])).rejects.toThrow();
  expect(next.snapshot().catalog.rows).toEqual([]);
});
it("round trips a portable collection in order, rejects damage, and clears selected references", async () => {
  const lib = fresh();
  await lib.add(cat);
  await lib.add(newCat);
  const archive = await exportLibrary(lib);
  const data = await encodeItem(lib, lib.snapshot().catalog.rows[0]);
  data[data.length - 1] ^= 1;
  await expect(decodeItem(data)).rejects.toThrow();
  const other = fresh();
  await importLibrary(other, archive);
  await importLibrary(other, archive);
  const rows = ordered(other.snapshot().catalog.rows);
  expect(await Promise.all(rows.map((r) => other.read(r)))).toEqual([
    newCat,
    cat,
  ]);
  await other.remove(new Set(rows.map((r) => r.hash)));
  expect(ordered(other.snapshot().catalog.rows)).toEqual([]);
  await expect(other.read(rows[0])).rejects.toThrow();
});
it("bounds device-only recents and preserves a saved image after recents eviction", async () => {
  const lib = fresh();
  await lib.add(cat);
  await lib.add(cat, true);
  for (let i = 0; i < 26; i++)
    await lib.add(await imageSticker(new Uint8Array([i]), "image/png"), true);
  const rows = lib.snapshot().catalog.rows;
  expect(ordered(rows, true)).toHaveLength(24);
  expect(rows.filter((r) => r.pending)).toHaveLength(1);
  expect(await lib.read(ordered(rows)[0])).toEqual(cat);
});
it("publishes only saved items, retries failed publication and applies linked deletion without resurrecting local edits", async () => {
  const lib = fresh();
  await lib.add(cat);
  await lib.add(newCat, true);
  const row = lib.snapshot().catalog.rows[0];
  const bytes = await encodeItem(lib, row);
  const meta: AccountDocumentMeta = {
    key: { kind: "customization_pack", pack_id: prefix + row.hash },
    revision: 1,
    writer_device: "a".repeat(32),
    content_hash: [1],
    content_len: bytes.length,
    tombstone: false,
  };
  vi.spyOn(accountDocuments, "meta").mockResolvedValue(null);
  const put = vi
    .spyOn(accountDocuments, "put")
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue(meta);
  await publishPersonal(lib, () => true);
  expect(lib.snapshot().catalog.rows[0].pending).toBe(true);
  await publishPersonal(lib, () => true);
  expect(put).toHaveBeenCalledTimes(2);
  expect(lib.snapshot().catalog.rows[0].pending).toBe(false);
  vi.spyOn(accountDocuments, "read").mockResolvedValue(bytes.buffer);
  const other = fresh();
  await receivePersonal(other, meta, () => true);
  expect(await other.read(other.snapshot().catalog.rows[0])).toEqual(cat);
  await receivePersonal(
    other,
    { ...meta, tombstone: true, revision: 2, content_len: 0 },
    () => true,
  );
  expect(ordered(other.snapshot().catalog.rows)).toHaveLength(0);
  await other.add(cat);
  await other.remove(new Set([row.hash]));
  await receivePersonal(other, meta, () => true);
  expect(ordered(other.snapshot().catalog.rows)).toHaveLength(0);
});
