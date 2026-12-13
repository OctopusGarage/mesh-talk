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

vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: vi.fn(),
}));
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

it("restores batch order and recents after deletion acknowledgement and expires the last undo", async () => {
  vi.useFakeTimers();
  const lib = fresh();
  try {
    await lib.add(cat);
    await lib.add(newCat);
    await lib.add(cat, true);
    const rows = () => lib.snapshot().catalog.rows;
    const hashes = ordered(rows()).map((r) => r.hash);
    await lib.remove(new Set(hashes), true);
    const until = rows()[0].undo!.until;
    await lib.edit(
      (c) => {
        for (const r of c.rows) r.pending = false;
        return true;
      },
      undefined,
      false,
    );
    expect(ordered(rows())).toHaveLength(0);
    expect(await lib.undoRemove(until)).toBe(true);
    expect(ordered(rows()).map((r) => r.hash)).toEqual(hashes);
    expect(await lib.read(ordered(rows(), true)[0])).toEqual(cat);
    const saved = ordered(rows())[0];
    await lib.remove(new Set(hashes), true);
    await vi.advanceTimersByTimeAsync(12001);
    expect(await lib.undoRemove(until)).toBe(false);
    await expect(lib.read(saved)).rejects.toThrow();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    lib.dispose();
    vi.useRealTimers();
  }
});
it("round trips private tags independently of the outgoing description and rejects stale edits after a linked removal", async () => {
  const lib = fresh();
  await lib.add(cat);
  const row = lib.snapshot().catalog.rows[0];
  await lib.setTag(row.hash, "private wave");
  const archive = await exportLibrary(lib);
  const other = fresh();
  await importLibrary(other, archive);
  const saved = other.snapshot().catalog.rows[0];
  expect(saved.tag).toBe("private wave");
  expect(await other.read(saved)).toEqual(cat);
  const meta: AccountDocumentMeta = {
    key: { kind: "customization_pack", pack_id: prefix + row.hash },
    revision: 1,
    writer_device: "a".repeat(32),
    content_hash: [2],
    content_len: 100,
    tombstone: false,
  };
  const lookup = vi.spyOn(accountDocuments, "meta").mockResolvedValue(null);
  const put = vi.spyOn(accountDocuments, "put").mockResolvedValue(meta);
  await publishPersonal(other, () => true, true);
  await other.setTag(row.hash, "offline edit");
  lookup.mockResolvedValue({
    ...meta,
    revision: 2,
    tombstone: true,
    content_len: 0,
  });
  await publishPersonal(other, () => true, true);
  expect(put).toHaveBeenCalledTimes(1);
  expect(ordered(other.snapshot().catalog.rows)).toHaveLength(0);
  await other.add(cat);
  await publishPersonal(other, () => true, true);
  expect(put).toHaveBeenCalledTimes(2);
});

it("retries a native load, reuses installed artwork and reloads after a conflicting edit", async () => {
  const { invoke } = await import("@tauri-apps/api/core");
  const request = vi.mocked(invoke);
  vi.stubGlobal("window", { isTauri: true });
  const lib = fresh();
  vi.unstubAllGlobals();
  request
    .mockRejectedValueOnce(new Error("locked"))
    .mockResolvedValueOnce({
      revision: 7,
      catalog: { selected: null, rows: [] },
    })
    .mockResolvedValueOnce(true);
  await expect(lib.load()).rejects.toThrow("locked");
  await lib.add(cat);
  expect(request).toHaveBeenLastCalledWith(
    "local_pack_storage",
    expect.objectContaining({
      owner: "local",
      account: "account",
      request: expect.objectContaining({
        kind: "save_personal",
        expected: 7,
        body: "AQID",
      }),
    }),
  );
  const [row] = lib.snapshot().catalog.rows;
  request.mockResolvedValueOnce({ body: null, pack: "cats", member: "wave" });
  const read = vi.spyOn(usePacks.getState(), "readPack").mockResolvedValue({
    kind: "sticker",
    id: "cats",
    name: "Cats",
    version: "1.0.0",
    format: 1,
    stickers: [
      { id: "wave", label: "Wave", fallback: cat.emoji, url: cat.url },
    ],
  });
  expect(await lib.read(row)).toEqual(cat);
  expect(read).toHaveBeenCalledOnce();
  request
    .mockResolvedValueOnce({ body: "BAUG" })
    .mockResolvedValueOnce({ body: null });
  await expect(lib.read(row)).rejects.toThrow("Sticker changed");
  await expect(lib.read(row)).rejects.toThrow("Sticker missing");
  request.mockResolvedValueOnce(false);
  await expect(lib.select(":mine")).rejects.toThrow("library changed");
  expect(request).toHaveBeenLastCalledWith(
    "local_pack_storage",
    expect.objectContaining({
      request: expect.objectContaining({ expected: 8, body: undefined }),
    }),
  );
  expect(lib.snapshot().catalog.selected).toBeNull();
  request.mockResolvedValueOnce({
    revision: 10,
    catalog: { selected: ":mine", rows: [row] },
  });
  expect(await lib.select(":mine")).toBe(false);
  expect(lib.snapshot().revision).toBe(10);
});
it("rejects damaged records, unsupported images and over-budget edits without changing the collection", async () => {
  const lib = fresh();
  await expect(imageSticker(new Uint8Array(), "image/png")).rejects.toThrow(
    "Invalid sticker image",
  );
  await expect(decodeItem(Uint8Array.of(1))).rejects.toThrow(
    "Invalid sticker record",
  );
  await expect(
    decodeItem(new TextEncoder().encode('{"tag":2}\n')),
  ).rejects.toThrow("Invalid sticker");
  for (const blob of [
    new Blob(["MTS0"]),
    new Blob(["MTS1", Uint8Array.of(0, 0, 0, 4, 1)]),
  ])
    await expect(importLibrary(lib, blob)).rejects.toThrow("Invalid sticker");
  await lib.add(cat);
  const before = lib.snapshot();
  expect(() => identity({ ...before.catalog.rows[0], name: "bad" })).toThrow(
    "Invalid sticker metadata",
  );
  await expect(
    lib.edit(({ rows }) => {
      rows[0].size = 256 * 1024 * 1024 + 1;
      return true;
    }),
  ).rejects.toThrow("library full");
  expect(lib.snapshot()).toBe(before);
});
it("renumbers exhausted ranks and ignores missing drag targets", async () => {
  const lib = fresh();
  await lib.add(cat);
  await lib.add(newCat);
  const [first, last] = ordered(lib.snapshot().catalog.rows);
  await lib.edit(({ rows }) => {
    rows.find((r) => r.hash === first.hash)!.rank = Number.MAX_SAFE_INTEGER;
    return true;
  });
  expect(await lib.move(last.hash, "missing")).toBe(false);
  expect(await lib.move(last.hash)).toBe(true);
  const after = ordered(lib.snapshot().catalog.rows);
  expect(after.map((r) => r.hash)).toEqual([last.hash, first.hash]);
  expect(after.every((r) => Number.isSafeInteger(r.rank))).toBe(true);
});
it("publishes deletions first and never acknowledges a newer tag with an earlier upload", async () => {
  const lib = fresh();
  await lib.add(cat);
  const old = lib.snapshot().catalog.rows[0];
  await lib.remove(new Set([old.hash]));
  await lib.add(newCat);
  const [row] = ordered(lib.snapshot().catalog.rows);
  const meta: AccountDocumentMeta = {
    key: { kind: "customization_pack", pack_id: prefix + row.hash },
    revision: 1,
    writer_device: "a".repeat(32),
    content_hash: [1],
    content_len: 3,
    tombstone: false,
  };
  const read = vi.spyOn(accountDocuments, "meta").mockResolvedValue(null);
  const remove = vi.spyOn(accountDocuments, "remove").mockResolvedValue({
    ...meta,
    tombstone: true,
    key: { kind: "customization_pack", pack_id: prefix + old.hash },
  });
  const put = vi
    .spyOn(accountDocuments, "put")
    .mockImplementationOnce(async () => {
      await lib.setTag(row.hash, "new");
      return meta;
    })
    .mockResolvedValue(meta);
  await publishPersonal(lib, () => true, true);
  expect(remove).toHaveBeenCalledBefore(put);
  expect(lib.snapshot().catalog.rows[0]).toMatchObject({
    pending: true,
    tag: "new",
  });
  read.mockImplementationOnce(async () => {
    await lib.setTag(row.hash, "newer");
    return null;
  });
  await publishPersonal(lib, () => true, true);
  expect(put).toHaveBeenCalledOnce();
  read.mockRejectedValueOnce(new Error("offline"));
  await expect(publishPersonal(lib, () => true, true)).rejects.toThrow(
    "offline",
  );
  await publishPersonal(lib, () => true, true);
  expect(lib.snapshot().catalog.rows[0]).toMatchObject({
    pending: false,
    tag: "newer",
  });
});

it("preserves pending changes if account ownership ends during lookup, encoding or publication", async () => {
  const lib = fresh();
  await lib.add(cat);
  const row = lib.snapshot().catalog.rows[0];
  let active = false;
  const current = () => active;
  const lookup = vi.spyOn(accountDocuments, "meta").mockResolvedValue(null);
  const put = vi.spyOn(accountDocuments, "put").mockImplementation(async () => {
    active = false;
    return {
      key: { kind: "customization_pack", pack_id: prefix + row.hash },
      revision: 1,
      writer_device: "a".repeat(32),
      content_hash: [1],
      content_len: 3,
      tombstone: false,
    };
  });
  await publishPersonal(lib, current, true);
  expect(lookup).not.toHaveBeenCalled();
  active = true;
  lookup.mockImplementationOnce(async () => {
    active = false;
    return null;
  });
  await publishPersonal(lib, current, true);
  expect(put).not.toHaveBeenCalled();
  active = true;
  const read = lib.read.bind(lib);
  vi.spyOn(lib, "read").mockImplementationOnce(async (r) => {
    const result = await read(r);
    active = false;
    return result;
  });
  await publishPersonal(lib, current, true);
  expect(put).not.toHaveBeenCalled();
  active = true;
  await publishPersonal(lib, current, true);
  expect(put).toHaveBeenCalledOnce();
  expect(lib.snapshot().catalog.rows[0]).toMatchObject({
    pending: true,
    version: null,
  });
});
it("checks linked document identity, preserves device recency and ignores late reads after a local edit", async () => {
  const lib = fresh();
  await lib.add(cat, false, "remote");
  const row = lib.snapshot().catalog.rows[0];
  const bytes = await encodeItem(lib, row);
  const meta: AccountDocumentMeta = {
    key: { kind: "customization_pack", pack_id: prefix + row.hash },
    revision: 1,
    writer_device: "a".repeat(32),
    content_hash: [2],
    content_len: bytes.length,
    tombstone: false,
  };
  const other = fresh();
  await other.add(cat, true);
  const recent = other.snapshot().catalog.rows[0].recent;
  const read = vi
    .spyOn(accountDocuments, "read")
    .mockResolvedValue(bytes.buffer);
  const receive = (id: string) =>
    receivePersonal(
      other,
      { ...meta, key: { kind: "customization_pack", pack_id: prefix + id } },
      () => true,
    );
  await receive("short");
  expect(read).not.toHaveBeenCalled();
  await receive("0".repeat(64));
  expect(ordered(other.snapshot().catalog.rows)).toHaveLength(0);
  await receive(row.hash);
  expect(other.snapshot().catalog.rows).toHaveLength(1);
  expect(other.snapshot().catalog.rows[0]).toMatchObject({
    recent,
    tag: "remote",
    pending: false,
  });
  read.mockImplementationOnce(async () => {
    await other.setTag(row.hash, "local");
    return bytes.buffer;
  });
  await receivePersonal(other, { ...meta, revision: 2 }, () => true);
  expect(other.snapshot().catalog.rows[0]).toMatchObject({
    tag: "local",
    pending: true,
  });
  expect(await other.setTag(row.hash, "local")).toBe(false);
  expect(await other.setTag(row.hash, "")).toBe(true);
  expect(await other.move(row.hash, row.hash)).toBe(false);
});
