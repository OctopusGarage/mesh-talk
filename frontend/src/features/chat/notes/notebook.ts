import {
  accountDocuments,
  sameDocumentVersion,
  documentVersion,
  type AccountDocumentKey,
  type AccountDocumentMeta,
} from "@/lib/api/accountDocuments";
export type Scope = { owner: string; account: string; device: string };
export type Draft = {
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
export async function loadNotes(
  { owner, account }: Scope,
  signal: AbortSignal,
  previous: Note[] = [],
) {
  const rows: Note[] = [];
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
      signal.throwIfAborted();
      if (meta.key.kind !== "private_note" || meta.tombstone) continue;
      const cached = previous.find(
        (n) =>
          n.meta.key.kind === "private_note" &&
          meta.key.kind === "private_note" &&
          n.id === meta.key.note_id &&
          sameDocumentVersion(n.meta, meta),
      );
      if (cached) {
        rows.push(cached);
        continue;
      }
      const data = await accountDocuments.read(
        owner,
        account,
        meta.key,
        documentVersion(meta),
      );
      const payload = JSON.parse(new TextDecoder().decode(data));
      rows.push({ ...payload, id: meta.key.note_id, meta });
    }
    after = page.next;
  } while (after);
  return rows;
}
export const NOTE_BYTE_LIMIT = 64 * 1024;
function encodeNote(draft: Draft, clock: Record<string, number>) {
  const { title, body, pinned, state } = draft;
  const payload = {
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
export async function persist(
  scope: Scope,
  rows: Note[],
  id: string,
  draft: Draft,
) {
  const versions = rows.filter((row) => row.id === id);
  const own = versions.find((row) => row.meta.writer_device === scope.device);
  const clock: Record<string, number> = {};
  for (const row of versions) {
    for (const [device, value] of Object.entries({
      ...row.clock,
      [row.meta.writer_device]: row.meta.revision,
    })) {
      if (device !== scope.device)
        clock[device] = Math.max(clock[device] ?? 0, value);
    }
  }
  const { payload, bytes } = encodeNote(draft, clock);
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

// A renderer may remount the sidebar before the save settles. Keep only the
// unfinished interaction for each local identity. Native documents remain the
// sole durable owner. A retired save can acknowledge only its exact draft.
const interrupted = new Map<string, Draft>();
const scopeKey = ({ owner, account, device }: Scope) =>
  JSON.stringify([owner, account, device]);
export function unfinished(scope: Scope) {
  return interrupted.get(scopeKey(scope));
}
export function stageDraft(scope: Scope, draft: Draft) {
  interrupted.set(scopeKey(scope), draft);
}
export function retireDraft(scope: Scope, draft: Draft) {
  if (unfinished(scope) === draft) interrupted.delete(scopeKey(scope));
}
