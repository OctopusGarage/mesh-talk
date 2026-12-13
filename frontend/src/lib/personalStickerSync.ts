import {
  accountDocuments,
  documentVersion,
  sameDocumentVersion,
  encodeDocumentBytes,
  type AccountDocumentMeta,
} from "./api/accountDocuments";
import {
  type PersonalStickers,
  type Saved,
  fromBody,
  identity,
  ordered,
  stickerTag,
} from "./personalStickers";
import { digest } from "./marketplace";
import { snapshotSticker, STICKER_MEDIA_CAP } from "./stickerMedia";
import { readWithDeadline } from "./readDeadline";

// A leading period is outside the installable pack ID grammar.
export const prefix = ".sticker-v1-";
export async function encodeItem(lib: PersonalStickers, r: Saved) {
  const sticker = await lib.read(r);
  const { name, mime, size, hash, rank } = r;
  const header = new TextEncoder().encode(
    JSON.stringify({ name, mime, size, hash, rank, tag: r.tag }) + "\n",
  );
  const bytes = snapshotSticker(sticker, sticker.emoji).bytes;
  const data = new Uint8Array(header.length + bytes.length);
  data.set(header);
  data.set(bytes, header.length);
  return data;
}
export async function decodeItem(data: Uint8Array) {
  const n = data.subarray(0, 1024).indexOf(10);
  if (n < 1 || data.length > STICKER_MEDIA_CAP + 1024)
    throw new Error("Invalid sticker record");
  const { name, mime, size, hash, rank, tag } = JSON.parse(
    new TextDecoder("utf8", { fatal: true }).decode(data.subarray(0, n)),
  );
  const bytes = data.subarray(n + 1);
  if (
    (tag !== undefined &&
      (typeof tag !== "string" || stickerTag(tag) !== tag)) ||
    typeof name !== "string" ||
    typeof mime !== "string" ||
    !Number.isFinite(rank) ||
    rank <= 0 ||
    rank > Number.MAX_SAFE_INTEGER ||
    size !== bytes.length ||
    (await digest(bytes)) !== hash
  )
    throw new Error("Invalid sticker");
  const row: Saved = {
    tag,
    name,
    mime,
    size,
    hash,
    rank,
    version: null,
    pending: false,
    recent: null,
  };
  identity(row);
  return { row, asset: fromBody(row, encodeDocumentBytes(bytes)) };
}
export async function publishPersonal(
  lib: PersonalStickers,
  current: () => boolean,
  strict = false,
) {
  await lib.load();
  const { owner, account } = lib.scope;
  // Free capacity before uploading new images in the same reconciliation.
  const changes = lib
    .snapshot()
    .catalog.rows.filter((r) => r.pending)
    .sort((a, b) => Number(a.rank != null) - Number(b.rank != null));
  for (const r of changes) {
    if (!r.pending || !current()) continue;
    try {
      const key = {
        kind: "customization_pack" as const,
        pack_id: prefix + r.hash,
      };
      const meta = await readWithDeadline(() =>
        accountDocuments.meta(owner, account, key),
      );
      const version = meta ? documentVersion(meta) : null;
      if (!current()) return;
      if (
        meta?.tombstone &&
        r.version &&
        !sameDocumentVersion(meta, r.version) &&
        r.rank != null
      ) {
        // An offline reorder or tag edit cannot resurrect a remote deletion.
        await lib.edit(
          ({ rows }) => {
            const row = rows.find((x) => x.hash === r.hash);
            if (
              !current() ||
              !row?.pending ||
              row.rank !== r.rank ||
              row.tag !== r.tag ||
              row.version !== r.version
            )
              return false;
            row.rank = null;
            row.pending = false;
            row.version = version;
            return true;
          },
          undefined,
          false,
        );
        continue;
      }
      const bytes = r.rank == null ? null : await encodeItem(lib, r);
      if (!current()) return;
      const latest = lib.snapshot().catalog.rows.find((x) => x.hash === r.hash);
      if (
        !latest?.pending ||
        latest.rank !== r.rank ||
        latest.name !== r.name ||
        latest.tag !== r.tag
      )
        continue;
      const result = bytes
        ? await accountDocuments.put(owner, account, key, bytes, version)
        : await accountDocuments.remove(owner, account, key, version);
      if (!current()) return;
      await lib.edit(
        ({ rows }) => {
          const row = rows.find((x) => x.hash === r.hash);
          if (
            !row?.pending ||
            row.rank !== r.rank ||
            row.name !== r.name ||
            row.tag !== r.tag
          )
            return false;
          row.pending = false;
          row.version = documentVersion(result);
          return true;
        },
        undefined,
        false,
      );
    } catch (e) {
      if (strict) throw e;
    }
  }
}
export async function receivePersonal(
  lib: PersonalStickers,
  meta: AccountDocumentMeta,
  current: () => boolean,
) {
  if (meta.key.kind !== "customization_pack") return;
  const hash = meta.key.pack_id.slice(prefix.length);
  if (
    !/^[a-f0-9]{64}$/.test(hash) ||
    meta.content_len > STICKER_MEDIA_CAP + 1024
  )
    return;
  const version = documentVersion(meta);
  const previous = lib.snapshot().catalog.rows.find((r) => r.hash === hash);
  if (
    (meta.tombstone && previous?.rank == null) ||
    previous?.pending ||
    (previous?.version && sameDocumentVersion(previous.version, version))
  )
    return;
  const { owner, account } = lib.scope;
  const item = meta.tombstone
    ? null
    : await decodeItem(
        new Uint8Array(
          await readWithDeadline(() =>
            accountDocuments.read(owner, account, meta.key, version),
          ),
        ),
      );
  if (!current() || (item && item.row.hash !== hash)) return;
  await lib.edit(
    ({ rows }) => {
      const old = rows.find((r) => r.hash === hash);
      if (old?.pending || !current()) return false;
      if (item) {
        const next = {
          ...item.row,
          undo: undefined,
          version,
          recent: old?.recent ?? null,
        };
        if (old) Object.assign(old, next);
        else rows.push(next);
      } else if (old) {
        old.rank = null;
        old.recent = null;
        old.version = version;
      } else return false;
      return true;
    },
    item?.asset,
    false,
  );
}
export async function exportLibrary(lib: PersonalStickers) {
  const parts: BlobPart[] = ["MTS1"];
  for (const row of ordered(lib.snapshot().catalog.rows).reverse()) {
    const bytes = await encodeItem(lib, row);
    const length = new DataView(new ArrayBuffer(4));
    length.setUint32(0, bytes.length);
    parts.push(length.buffer, bytes);
  }
  lib.check();
  return new Blob(parts, { type: "application/octet-stream" });
}
export async function importLibrary(lib: PersonalStickers, file: Blob) {
  if (
    file.size > 260 * 1024 * 1024 ||
    (await file.slice(0, 4).text()) !== "MTS1"
  )
    throw new Error("Invalid sticker collection");
  let count = 0;
  for (let pos = 4; pos < file.size;) {
    lib.check();
    const size = new DataView(
      await file.slice(pos, pos + 4).arrayBuffer(),
    ).getUint32(0);
    pos += 4;
    if (
      !size ||
      size > STICKER_MEDIA_CAP + 1024 ||
      pos + size > file.size ||
      ++count > 2048
    )
      throw new Error("Invalid sticker length");
    const item = await decodeItem(
      new Uint8Array(await file.slice(pos, pos + size).arrayBuffer()),
    );
    await lib.add(item.asset, false, item.row.tag);
    pos += size;
  }
}
