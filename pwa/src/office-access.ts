// This installation owns these choices. Office keys survive endpoint changes.
// A removed key keeps no endpoint and prevents silent re-enrollment from hints.
import { borrowDatabase, releaseDatabase } from "./device.js";
import {
  committed, localPreference, protect, result, storageKey, unprotect,
} from "./message-storage.js";
import type { Office } from "./office-request.js";

export type OfficeChoice = { office?: Office; backup?: Office; backups?: Office[] };
export type OfficeAction = "enable" | "disable" | "delete";
type Restriction = { key: string; url?: string };
const preference = "office-restrictions-v1";
const lock = "mesh-talk-pwa/office-settings";
export const officeWrite = <T>(work: () => Promise<T>) =>
  navigator.locks.request(lock, work);

export function readRestrictions() {
  return localPreference<Restriction[]>(preference).then((rows) => rows ?? []);
}

export function filterChoice(choice: OfficeChoice | undefined, allowed: (office: Office) => boolean) {
  const backups = choice?.backups?.filter(allowed) ?? [];
  const backup = choice?.backup && allowed(choice.backup) ? choice.backup : backups[0];
  return {
    office: choice?.office && allowed(choice.office) ? choice.office : undefined,
    backup,
    backups,
  };
}

// Only deletion visits past route settings. Never open messages, ratchets,
// notification grants or the outbox. Seal outside the IDB transaction and
// commit all replacements with the removed key under the settings writer.
async function removeRoutes(removed: string, restrictions: Restriction[]) {
  const db = await borrowDatabase();
  try {
    const key = await storageKey(db);
    const keep = (office: Office) => office.key !== removed;
    const edits = new Map([[preference, await protect(key, preference, restrictions)]]);
    const selected = await localPreference<Office>("post-office");
    const list = (await localPreference<Office[]>("office-list")) ?? [];
    const retained = list.filter(keep);
    if (retained.length !== list.length)
      edits.set("office-list", await protect(key, "office-list", retained));
    if (selected && !keep(selected))
      edits.set("post-office", await protect(key, "post-office", retained[0] ?? null));
    for (const prefix of ["account-offices/", "route/"]) {
      let lower = prefix;
      for (;;) {
        const range = IDBKeyRange.bound(lower, prefix + "\uffff", true);
        const store = db.transaction("identity").objectStore("identity");
        const [names, records] = await Promise.all([
          result(store.getAllKeys(range, 32)), result(store.getAll(range, 32)),
        ]);
        if (!names.length) break;
        for (const [i, id] of names.entries()) {
          lower = String(id);
          const value = await unprotect<Office[] | OfficeChoice>(key, lower, records[i]);
          if (Array.isArray(value)) {
            const next = value.filter(keep);
            if (next.length !== value.length) edits.set(lower, await protect(key, lower, next));
          } else if ([value.office, value.backup, ...(value.backups ?? [])].some(o => o?.key === removed)) {
            edits.set(lower, await protect(key, lower, { ...value, ...filterChoice(value, keep) }));
          }
        }
        if (names.length < 32) break;
      }
    }
    const tx = db.transaction("identity", "readwrite");
    const done = committed(tx);
    for (const [name, value] of edits) tx.objectStore("identity").put(value, name);
    await done;
  } finally {
    releaseDatabase(db);
  }
}

export async function changeAccess(office: Office, action: OfficeAction) {
  return officeWrite(async () => {
    const restrictions = await readRestrictions();
    const prior = restrictions.find(r => r.key === office.key);
    if (prior && !prior.url) {
      // Two windows can discover the retired endpoint during the same launch.
      if (action === "delete") return restrictions;
      throw Error("Office removed");
    }
    const next = restrictions.filter(r => r.key !== office.key);
    if (action === "delete") await removeRoutes(office.key, [...next, { key: office.key }]);
    else {
      if (action === "disable") next.push({ key: office.key, url: office.url });
      await localPreference(preference, next);
    }
    return readRestrictions();
  });
}

// Called only after the user explicitly verifies the individual office.
// Bulk checks, retries and discovery cannot grant access here.
export async function allowVerifiedOffice(office: Office) {
  const rows = await readRestrictions();
  const next = rows.filter(r => r.key !== office.key);
  if (rows.length !== next.length) await localPreference(preference, next);
  return next;
}
