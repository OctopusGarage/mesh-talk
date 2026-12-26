import { expect, it, vi } from "vitest";
import { zipSync, strToU8 } from "fflate";
import { parsePack } from "@/lib/pack";
import { nativePackStorage } from "./nativePackStorage";
import { packMetadata, type PackStorage, type StoredPack } from "./packs";

const ipc = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: ipc,
}));
const scope = { owner: "local", account: "original", session: "session" };
const archive = zipSync({
  "manifest.json": strToU8(
    JSON.stringify({
      format: 1,
      id: "offline.theme",
      name: "Forest",
      version: "1.0.0",
      kind: "theme",
      base: "dark",
      colors: { background: "0 0% 0%" },
    }),
  ),
});
const old: StoredPack = {
  id: "offline.theme",
  pack: parsePack(archive),
  archive,
  sequence: 2,
  pending: true,
  version: null,
  marketplaceOrigin: {
    url: "https://example.org/catalog.json",
    sha256: "1".repeat(64),
  },
};
function metadata({ archive: _archive, pack, ...rest }: StoredPack) {
  return { ...rest, pack: pack && packMetadata(pack) };
}
function legacy(): PackStorage {
  return {
    publicPacks: async () => [],
    legacyPacks: vi.fn(),
    list: vi.fn(),
    update: vi.fn(),
    get: vi.fn().mockResolvedValue(old),
    catalog: vi.fn().mockResolvedValue([metadata(old)]),
  };
}

it("recovers only native pending IDs and retires a late response", async () => {
  const browser = legacy();
  const request = vi.fn().mockResolvedValue({ ids: [], migrated: true });
  const io = nativePackStorage(browser, metadata, request);
  io.setScope!(scope);
  expect(await io.pendingIds!(scope)).toEqual([]);
  expect(request).toHaveBeenCalledExactlyOnceWith(scope, {
    kind: "pending_ids",
  });
  expect(browser.catalog).not.toHaveBeenCalled();
  const late = io.pendingIds!(scope);
  io.setScope!(null);
  await expect(late).rejects.toThrow("scope changed");
});

it("uses the completed import when the pending index is not authoritative yet", async () => {
  const browser = legacy();
  browser.catalog = vi.fn().mockResolvedValue([]);
  const request = vi
    .fn()
    .mockResolvedValueOnce({ ids: [], migrated: false })
    .mockResolvedValueOnce({ rows: [], migrated: false })
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce({ rows: [metadata(old)], migrated: true });
  const io = nativePackStorage(browser, metadata, request);
  io.setScope!(scope);
  expect(await io.pendingIds!(scope)).toEqual([old.id]);
  expect(browser.catalog).toHaveBeenCalledOnce();
});

it("resumes a scoped import after a lost reply, then reads archives after WebView data is gone", async () => {
  const browser = legacy();
  const invoke = vi
    .fn()
    .mockResolvedValueOnce({ rows: [], migrated: false })
    .mockResolvedValueOnce({ record: null, migrated: false })
    .mockRejectedValueOnce(new Error("reply lost"));
  const io = nativePackStorage(browser, metadata, invoke);
  io.setScope!(scope);
  await expect(io.catalog!(scope)).rejects.toThrow("reply lost");
  const [, write] = invoke.mock.calls[2];
  expect(write).toMatchObject({
    kind: "replace",
    id: old.id,
    expected: null,
    catalog: metadata(old),
  });
  const record = {
    revision: 1,
    catalog: write.catalog,
    archive: write.archive,
  };
  invoke
    .mockResolvedValueOnce({ rows: [write.catalog], migrated: false })
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce({ rows: [write.catalog], migrated: true });
  expect(await io.catalog!(scope)).toEqual([metadata(old)]);
  expect(browser.get).toHaveBeenCalledTimes(1);
  expect(browser.legacyPacks).not.toHaveBeenCalled();
  const cleared = legacy();
  const reopened = nativePackStorage(cleared, metadata, invoke);
  reopened.setScope!(scope);
  invoke
    .mockResolvedValueOnce({ ids: [old.id], migrated: true })
    .mockResolvedValueOnce({ record });
  expect(await reopened.pending!(scope)).toEqual([old]);
  expect(cleared.get).not.toHaveBeenCalled();
  expect(cleared.catalog).not.toHaveBeenCalled();
});

it("retires a delayed browser row before it can be attributed to a replacement account", async () => {
  let resume!: (row: StoredPack) => void;
  const browser = legacy();
  browser.get = vi.fn().mockImplementation(
    () =>
      new Promise<StoredPack>((resolve) => {
        resume = resolve;
      }),
  );
  const invoke = vi.fn().mockResolvedValue({ record: null, migrated: false });
  const io = nativePackStorage(browser, metadata, invoke);
  io.setScope!(scope);
  const pending = io.get!(scope, old.id);
  await vi.waitFor(() => expect(browser.get).toHaveBeenCalledOnce());
  io.setScope!({ ...scope, account: "replacement" });
  resume(old);
  await expect(pending).rejects.toThrow("scope changed");
  expect(invoke).toHaveBeenCalledOnce();
});

it("orders same-pack edits through durable settlement so the final tombstone advances the sequence", async () => {
  const invoke = vi
    .fn()
    .mockResolvedValueOnce({ record: null, migrated: true });
  let commit!: () => void;
  invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        commit = () => resolve(true);
      }),
  );
  const io = nativePackStorage(legacy(), metadata, invoke);
  io.setScope!(scope);
  const install = io.update(scope, old.id, () => old);
  await vi.waitFor(() => expect(invoke).toHaveBeenCalledTimes(2));
  const remove = io.update(scope, old.id, (previous) => ({
    ...old,
    sequence: previous!.sequence + 1,
    archive: null,
    pack: null,
  }));
  await Promise.resolve();
  expect(invoke).toHaveBeenCalledTimes(2);
  const write = invoke.mock.calls[1][1];
  invoke
    .mockResolvedValueOnce({
      record: { revision: 4, catalog: write.catalog, archive: write.archive },
    })
    .mockResolvedValueOnce(true);
  commit();
  await Promise.all([install, remove]);
  expect(invoke.mock.calls[3][1]).toMatchObject({
    expected: 4,
    archive: null,
    catalog: { sequence: 3, pending: true },
  });
});

it("imports decoded legacy rows and tombstones through the desktop IPC and releases the old store", async () => {
  const browser = legacy();
  const tomb: StoredPack = {
    id: "removed.theme",
    archive: null,
    pack: null,
    sequence: 5,
    pending: true,
    version: null,
  };
  browser.get = vi.fn(async (_scope, id) =>
    id === old.id
      ? { ...old, archive: null }
      : id === tomb.id
        ? tomb
        : undefined,
  );
  browser.catalog = vi.fn(async () => [metadata(old), metadata(tomb)]);
  browser.setScope = vi.fn();
  const rows = new Map<
    string,
    {
      revision: number;
      archive: string | null;
      catalog: ReturnType<typeof metadata>;
    }
  >();
  let migrated = false;
  ipc.mockImplementation(async (cmd, { owner, account, request }) => {
    expect([cmd, owner, account]).toEqual([
      "local_pack_storage",
      scope.owner,
      scope.account,
    ]);
    if (request.kind === "catalog")
      return { migrated, rows: [...rows.values()].map((r) => r.catalog) };
    if (request.kind === "get")
      return { migrated, record: rows.get(request.id) ?? null };
    if (request.kind === "finish_migration") {
      migrated = true;
      return true;
    }
    expect(request.expected).toBeNull();
    rows.set(request.id, { ...request, revision: 1 });
    return true;
  });
  const io = nativePackStorage(browser, metadata);
  io.setScope!(scope);
  expect(await io.get!(scope, "absent.theme")).toBeUndefined();
  expect(await io.list(scope)).toMatchObject([
    { id: old.id, pack: old.pack },
    tomb,
  ]);
  expect(browser.setScope).toHaveBeenLastCalledWith(null);
  expect(await io.getCatalog!(scope, tomb.id)).toEqual(metadata(tomb));
  expect(await io.get!(scope, tomb.id)).toEqual(tomb);
  ipc
    .mockResolvedValueOnce({ record: rows.get(tomb.id) })
    .mockResolvedValueOnce(false);
  await expect(io.update(scope, tomb.id, () => tomb)).rejects.toThrow(
    "Library changed",
  );
  expect(await io.get!(scope, tomb.id)).toEqual(tomb);
});

it("rejects mismatched legacy and native archives without silently treating them as removals", async () => {
  const browser = legacy();
  const invoke = vi
    .fn()
    .mockResolvedValueOnce({ record: null, migrated: false });
  const io = nativePackStorage(browser, metadata, invoke);
  io.setScope!(scope);
  await expect(io.get!(scope, "different.theme")).rejects.toThrow(
    "Invalid saved library",
  );
  invoke.mockResolvedValueOnce({
    record: { revision: 1, archive: null, catalog: metadata(old) },
  });
  await expect(io.get!(scope, old.id)).rejects.toThrow("does not match");
  invoke.mockResolvedValueOnce({ ids: [], migrated: true });
  expect(await io.pending!(scope)).toEqual([]);
});

it("indexes a legacy sticker pack on demand and retains only referenced bytes on uninstall", async () => {
  const gif = Uint8Array.from([...strToU8("GIF89a"), 1, 0, 1, 0]);
  const id = "test.stickers";
  const archive = zipSync({
    "manifest.json": strToU8(
      JSON.stringify({
        format: 1,
        id,
        name: "Cats",
        version: "1.0.0",
        kind: "sticker",
        stickers: [
          {
            id: "wave",
            label: "Wave",
            fallback: "👋",
            file: "images/wave.gif",
          },
        ],
      }),
    ),
    "images/wave.gif": gif,
  });
  const row = { ...old, id, archive, pack: parsePack(archive) };
  const record = {
    catalog: metadata(row),
    revision: 3,
    archive: Buffer.from(archive).toString("base64"),
    indexed: false,
  };
  const invoke = vi
    .fn()
    .mockResolvedValueOnce({ record })
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce({ record })
    .mockResolvedValueOnce(true);
  const io = nativePackStorage(legacy(), metadata, invoke);
  io.setScope!(scope);
  await expect(io.get!(scope, id)).rejects.toThrow("Library changed");
  expect(await io.get!(scope, id)).toEqual(row);
  const { index, release } = invoke.mock.calls[3][1].artwork;
  const hash = Buffer.from(await crypto.subtle.digest("SHA-256", gif)).toString(
    "hex",
  );
  expect(index).toEqual({ [hash]: "wave" });
  expect(release).toEqual({});
  invoke
    .mockResolvedValueOnce({
      record: { ...record, indexed: true, revision: 4, references: [hash] },
    })
    .mockResolvedValueOnce(true);
  await io.update(scope, id, () => ({ ...row, pack: null, archive: null }));
  expect(invoke.mock.calls[5][1]).toMatchObject({
    expected: 4,
    artwork: {
      index: {},
      release: { [hash]: Buffer.from(gif).toString("base64") },
    },
  });
});
