import {
  accountDocuments,
  sameDocumentVersion,
  documentVersion,
  type AccountDocumentKey,
  type AccountDocumentMeta,
} from "@/lib/api/accountDocuments";
export type Scope = { owner: string; account: string; device: string };
export type Draft = {
  protected?: boolean;
  title: string;
  body: string;
  pinned: boolean;
  state: "active" | "trash" | "deleted";
};
export type Note = Draft & {
  id: string;
  updated: number;
  clock: Record<string, number>;
  meta: AccountDocumentMeta;
};
export function heads(rows: Note[]) {
  return rows
    .filter(
      (row) =>
        !rows.some(
          (other) =>
            other !== row &&
            other.id === row.id &&
            (other.clock[row.meta.writer_device] ?? 0) >= row.meta.revision,
        ),
    )
    .sort(
      (a, b) => Number(b.pinned) - Number(a.pinned) || b.updated - a.updated,
    );
}
async function listNoteGroups({ owner, account }: Scope, signal: AbortSignal) {
  const groups = new Map<string, AccountDocumentMeta[]>();
  let after: AccountDocumentKey | null = null;
  do {
    signal.throwIfAborted();
    const page = await accountDocuments.list(
      owner,
      account,
      "private_note",
      after,
    );
    for (const meta of page.items) {
      if (meta.key.kind !== "private_note" || meta.tombstone) continue;
      const id = meta.key.note_id;
      const group = groups.get(id) ?? [];
      group.push(meta);
      groups.set(id, group);
    }
    after = page.next;
  } while (after);
  signal.throwIfAborted();
  return groups;
}

// Recheck the entire local snapshot, including sibling versions and protection
// changes, before publishing a plaintext archive. Never fetch new bodies here.
export async function notesStillCurrent(
  scope: Scope,
  rows: Note[],
  signal: AbortSignal,
) {
  const groups = await listNoteGroups(scope, signal);
  if (
    rows.length !==
    [...groups.values()].reduce((sum, group) => sum + group.length, 0)
  )
    return false;
  return rows.every((row) =>
    groups.get(row.id)?.some((meta) => sameDocumentVersion(row.meta, meta)),
  );
}

export async function loadNotes(
  scope: Scope,
  signal: AbortSignal,
  previous: Note[] = [],
) {
  const rows: Note[] = [];
  // A sibling revision can change the visibility of an otherwise unchanged
  // row. Only reuse projections if every writer of this note is unchanged.
  const { owner, account } = scope;
  const groups = await listNoteGroups(scope, signal);
  for (const [id, group] of groups) {
    signal.throwIfAborted();
    const prior = previous.filter((n) => n.id === id);
    if (
      prior.length === group.length &&
      prior.every((n, i) => sameDocumentVersion(n.meta, group[i]))
    ) {
      rows.push(...prior);
      continue;
    }
    for (const meta of group) {
      signal.throwIfAborted();
      const data = await accountDocuments.read(
        owner,
        account,
        meta.key,
        documentVersion(meta),
      );
      const payload = JSON.parse(new TextDecoder().decode(data));
      rows.push({
        ...payload,
        ...(payload.protected ? { title: "", body: "" } : {}),
        id,
        meta,
      });
    }
  }
  return rows;
}
// Mirrors the private_note admission limits in account_documents/store.rs.
// The native writer remains authoritative for concurrent edits and shared space.
export const NOTE_RECORD_LIMIT = 256;
export function notebookUsage(rows: Note[]) {
  return {
    used: rows.length,
    bytes: rows.reduce((sum, row) => sum + row.meta.content_len, 0),
    full: rows.length >= NOTE_RECORD_LIMIT,
    near: rows.length >= NOTE_RECORD_LIMIT * 0.9,
  };
}
export function needsNewRecord(rows: Note[], device: string, id: string) {
  return !rows.some(
    (row) => row.id === id && row.meta.writer_device === device,
  );
}
export const NOTE_BYTE_LIMIT = 64 * 1024;
function encodeNote(draft: Draft, clock: Record<string, number>) {
  const { title, body, pinned, state } = draft;
  const payload = {
    ...(draft.protected ? { protected: true } : {}),
    ...(state === "deleted"
      ? { title: "", body: "", pinned: false }
      : { title, body, pinned }),
    state,
    updated: Date.now(),
    clock,
  };
  const bytes = new TextEncoder().encode(JSON.stringify(payload));
  return { payload, bytes };
}
// Imports create a fresh ID without an observed revision clock.
export function oversizedImport(draft: Draft) {
  return encodeNote(draft, {}).bytes.length > NOTE_BYTE_LIMIT;
}
function prepareNote(rows: Note[], device: string, id: string, draft: Draft) {
  const versions = rows.filter((row) => row.id === id);
  const own = versions.find((row) => row.meta.writer_device === device);
  const clock: Record<string, number> = {};
  for (const row of versions) {
    for (const [writer, value] of Object.entries({
      ...row.clock,
      [row.meta.writer_device]: row.meta.revision,
    })) {
      if (writer !== device)
        clock[writer] = Math.max(clock[writer] ?? 0, value);
    }
  }
  const { payload, bytes } = encodeNote(draft, clock);
  return { own, payload, bytes };
}

export function remainingBytes(
  rows: Note[],
  device: string,
  id: string,
  draft: Draft,
) {
  return NOTE_BYTE_LIMIT - prepareNote(rows, device, id, draft).bytes.length;
}

export async function persist(
  scope: Scope,
  rows: Note[],
  id: string,
  draft: Draft,
) {
  const { own, payload, bytes } = prepareNote(rows, scope.device, id, draft);
  if (bytes.length > NOTE_BYTE_LIMIT) throw new RangeError();
  const meta = await accountDocuments.put(
    scope.owner,
    scope.account,
    { kind: "private_note", note_id: id, source_device: scope.device },
    bytes,
    own ? documentVersion(own.meta) : null,
  );
  return [...rows.filter((row) => row !== own), { ...payload, id, meta }];
}
export function newId() {
  return crypto.randomUUID().replace(/-/g, "");
}

// Ordinary edits resume automatically. Park protected edits by note so that
// leaving an identity challenge never makes another note overwrite that draft.
type PendingDraft = { draft: Draft; updated: number; sourceId: string };
const interrupted = new Map<string, Map<string, PendingDraft>>();
const scopeKey = ({ owner, account, device }: Scope) =>
  JSON.stringify([owner, account, device]);
export function unfinished(scope: Scope, slot = "") {
  return interrupted.get(scopeKey(scope))?.get(slot)?.draft;
}
export function protectedDrafts(scope: Scope) {
  return Array.from(interrupted.get(scopeKey(scope)) ?? []).filter(
    ([id]) => id !== "",
  );
}
export function stageDraft(
  scope: Scope,
  draft: Draft,
  slot = "",
  sourceId = slot,
) {
  const key = scopeKey(scope);
  const drafts = interrupted.get(key) ?? new Map<string, PendingDraft>();
  if (drafts.get(slot)?.draft !== draft)
    drafts.set(slot, { draft, updated: Date.now(), sourceId });
  interrupted.set(key, drafts);
}
export function retireDraft(scope: Scope, draft: Draft, slot = "") {
  const key = scopeKey(scope);
  const drafts = interrupted.get(key);
  if (drafts?.get(slot)?.draft === draft) {
    drafts.delete(slot);
    if (!drafts.size) interrupted.delete(key);
  }
}

// Reconcile a resumed edit with the latest locally available sibling versions
// before the editor mounts. Keep any previously parked protected edit intact.
export function resumeDraft(scope: Scope, rows: Note[]) {
  const pending = interrupted.get(scopeKey(scope))?.get("");
  if (!pending) return;
  const { sourceId, draft } = pending;
  if (!heads(rows.filter((n) => n.id === sourceId)).some((n) => n.protected))
    return pending;
  stageDraft(
    scope,
    { ...draft, protected: true },
    unfinished(scope, sourceId) ? newId() : sourceId,
    sourceId,
  );
  retireDraft(scope, draft);
}
