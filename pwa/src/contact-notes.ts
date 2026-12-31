// Each directed pair owns one compact, sealed journal. The desktop remains
// authoritative for membership and the compare-and-set nickname projection.
import { loadDevice, type Binding } from "./device.js";
import { availabilityChecks } from "./envelope.js";
import type { DeviceKeys } from "./message.js";
import { localPreference } from "./message-storage.js";
import { mailRequest, type Office } from "./office-request.js";
import { openCommand, sealCommand } from "./receipt.js";
import { saveRemark, type Contact } from "./recipient.js";
import { hex, unhex, utf8, verify } from "./wire.js";

export type NoteLink = [string, string, string];
type Guard = () => void;
type Change = {
  account: string;
  base: string;
  value: string;
  seq: number;
  seen: Record<string, number>;
};
type Journal = { revision: number; rows: Change[] };
type State = {
  epoch: string;
  receipts: Record<string, number>;
  own: Journal;
  received: Record<string, Journal>;
  applied: Record<string, number>;
};
const domain = "mesh-talk-contact-notes-v1";
const empty = (): Journal => ({ revision: 0, rows: [] });
const positive = (n: number) => Number.isSafeInteger(n) && n > 0;
const now = () => BigInt(Math.floor(Date.now() / 1000));
const limit = 55000;
const stateKey = (b: Binding) =>
  "contact-notes/" + hex(b.certificate.signature);

function valid(j: Journal) {
  const ids = new Set<string>();
  if (
    !positive(j?.revision) ||
    !Array.isArray(j.rows) ||
    j.rows.length > 64 ||
    utf8(JSON.stringify(j)).length > limit
  )
    return false;
  for (const row of j.rows) {
    if (
      !row ||
      typeof row.account !== "string" ||
      !/^[a-f0-9]{32}$/.test(row.account) ||
      ids.has(row.account) ||
      !positive(row.seq) ||
      row.seq > j.revision ||
      [row.base, row.value].some(
        (s) =>
          typeof s !== "string" || Array.from(s).length > 256 || s.trim() !== s,
      ) ||
      typeof row.seen !== "object" ||
      !row.seen ||
      Array.isArray(row.seen) ||
      Object.keys(row.seen).length > 16 ||
      Object.entries(row.seen).some(
        ([id, n]) => !/^[a-f0-9]{64}:[1-9]\d{0,19}$/.test(id) || !positive(n),
      )
    )
      return false;
    ids.add(row.account);
  }
  return true;
}

async function authorize(binding: Binding, links: NoteLink[]) {
  const checks = await availabilityChecks();
  const owner = hex(binding.certificate.account_ed25519_pub);
  const device = hex(binding.certificate.device_ed25519_pub);
  const authorized = [];
  for (const [slot, permit, proof] of links) {
    const parts = permit.split("\n");
    const write = device === parts[2];
    if (!checks.notesWriter(now(), owner, device, slot, write, permit, proof))
      continue;
    const peer = write ? 5 : 2;
    authorized.push({
      slot,
      permit,
      proof,
      owner,
      write,
      until: BigInt(parts[8]),
      epoch: write ? parts[4] : parts[7],
      author: parts[2] + ":" + parts[4],
      other: {
        ed25519_pub: [...unhex(parts[peer], 32)],
        x25519_pub: [...unhex(parts[peer + 1], 32)],
      },
    });
  }
  return authorized;
}
type Link = Awaited<ReturnType<typeof authorize>>[number];

export async function exchangeNotes(
  office: Office,
  binding: Binding,
  device: DeviceKeys,
  grant: NoteLink,
  journal: Journal,
  guard: Guard,
  onCustody?: () => void,
) {
  const [link] = await authorize(binding, [grant]);
  if (!link) return;
  const { slot, permit, proof, owner, write, other, until } = link;
  const check = () => {
    guard();
    if (until <= now()) throw new DOMException("Expired", "AbortError");
  };
  check();
  let data: string | undefined;
  if (write) {
    if (!valid(journal)) return;
    const message = utf8(JSON.stringify([domain, slot, journal]));
    const signature = new Uint8Array(
      await crypto.subtle.sign("Ed25519", device.signing.privateKey, message),
    );
    data = hex(
      await sealCommand(
        device,
        other,
        new Uint8Array([...signature, ...message]),
      ),
    );
  }
  const answer = await mailRequest(
    {
      ...office,
      notesOnly: true,
      beforeRequest: check,
      signal: office.signal ?? AbortSignal.timeout(4500),
    },
    { ...device, certificate: binding.certificate },
    owner,
    slot,
    "directory",
    JSON.stringify({
      revision: journal.revision,
      notes: [permit, proof],
      data,
    }),
  );
  check();
  if (answer && write && answer.revision === journal.revision) onCustody?.();
  if (
    !answer ||
    write ||
    !positive(answer.revision) ||
    answer.revision <= journal.revision ||
    typeof answer.data !== "string" ||
    answer.data.length > 120 * 1024
  )
    return;
  const opened = await openCommand(
    device,
    other,
    unhex(answer.data, answer.data.length / 2),
  );
  const body = opened.subarray(64);
  if (
    !(await verify(
      Uint8Array.from(other.ed25519_pub),
      opened.subarray(0, 64),
      body,
    ))
  )
    return;
  const [tag, id, next] = JSON.parse(
    new TextDecoder("utf-8", { fatal: true }).decode(body),
  );
  check();
  if (
    tag === domain &&
    id === slot &&
    next?.revision === answer.revision &&
    valid(next)
  )
    return next as Journal;
}

// No network I/O under the local transaction lock. Re-read after each
// exchange so a late result cannot overwrite a newer local edit or cursor.
async function transaction<T>(
  binding: Binding,
  links: Link[],
  guard: Guard,
  change: (state: State) => T,
) {
  const key = stateKey(binding);
  return navigator.locks.request(key, async () => {
    guard();
    const saved = await localPreference<State>(key);
    const epoch = links[0].epoch;
    if (links.some((link) => link.epoch !== epoch))
      throw Error("Inconsistent device grant");
    const state =
      saved?.epoch === epoch
        ? saved
        : {
            epoch,
            receipts: {},
            own: empty(),
            received: {},
            applied: {},
          };
    const before = JSON.stringify(state);
    const result = change(state);
    guard();
    if (links.some((link) => link.until <= now()))
      throw new DOMException("Expired", "AbortError");
    if (before !== JSON.stringify(state)) await localPreference(key, state);
    return result;
  });
}

function observed(state: State, links: Link[], account: string) {
  const byWriter = new Map<string, Change>();
  for (const link of links) {
    const journal = link.write ? state.own : state.received[link.slot];
    const change = journal?.rows.find((row) => row.account === account);
    if (change) byWriter.set(link.author, change);
  }
  return [...byWriter];
}
function candidates(state: State, links: Link[], account: string) {
  const all = observed(state, links, account);
  return all
    .filter(
      ([id, change]) =>
        (state.applied[id + "/" + account] ?? 0) < change.seq &&
        !all.some(
          ([other, row]) => other !== id && (row.seen[id] ?? 0) >= change.seq,
        ),
    )
    .sort(([a], [b]) => (a < b ? -1 : 1));
}

export async function recordNote(
  binding: Binding,
  grants: NoteLink[],
  peer: Contact,
  value: string,
  guard: Guard,
  confirmed = false,
) {
  if (!grants.length || peer.remark === undefined) return false;
  const links = await authorize(binding, grants);
  const author = links.find((link) => link.write)?.author;
  if (!author) return false;
  return transaction(binding, links, guard, (state) => {
    const account = peer.account;
    const seen: Record<string, number> = {};
    const previous = candidates(state, links, account);
    for (const [id, row] of observed(state, links, account)) seen[id] = row.seq;
    const base =
      previous.find(([id]) => id === author)?.[1].base ?? peer.remark ?? "";
    const seq = state.own.revision + 1;
    const rows = state.own.rows.filter((c) => c.account !== account);
    rows.push({ account, base, value, seq, seen });
    if (!valid({ revision: seq, rows })) return false;
    state.own = { revision: seq, rows };
    if (confirmed) state.applied[author + "/" + account] = seq;
    return true;
  });
}

// Roster hints also carry presence changes. Bound passive journal reads
// without delaying a local edit, an explicit refresh or a changed grant.
const readAfter = new Map<string, number>();
export async function syncNotes(
  binding: Binding,
  grants: NoteLink[],
  offices: Office[],
  contacts: Contact[],
  direct: boolean,
  guard: Guard,
  passive = false,
) {
  if (!grants.length) return contacts;
  const links = await authorize(binding, grants);
  if (!links.length) return contacts;
  const device = await loadDevice();
  const snapshot = await transaction(binding, links, guard, (state) => {
    const ids = new Set(contacts.map((c) => c.account));
    for (const slot of Object.keys(state.received))
      if (!links.some((l) => !l.write && l.slot === slot))
        delete state.received[slot];
    if (direct) {
      const kept = state.own.rows.filter((row) => ids.has(row.account));
      if (kept.length !== state.own.rows.length)
        state.own = { revision: state.own.revision + 1, rows: kept };
    }
    return state;
  });
  const incoming = new Map<string, Journal>();
  const checked: string[] = [];
  // Two requests at a time per device. The refresh owner cancels on hide.
  const work = links.flatMap((link) =>
    offices.map((office) => ({ link, office })),
  );
  const custody = new Set<string>();
  const keyOf = (link: Link, office: Office) =>
    JSON.stringify([link.slot, office.key, office.url]);
  const activeKeys = new Set(
    work.map(({ link, office }) => keyOf(link, office)),
  );
  // Keep the authorized local projection and outstanding office receipts
  // intact while offline. A manual refresh may still reach a LAN office.
  if (passive && !navigator.onLine) work.length = 0;
  const signal = work.length ? AbortSignal.timeout(4500) : undefined;
  const worker = async () => {
    while (signal && !signal.aborted) {
      const item = work.shift();
      if (!item) break;
      guard();
      const { link, office } = item;
      const current = link.write
        ? snapshot.own
        : (snapshot.received[link.slot] ?? empty());
      const key = keyOf(link, office);
      const read = key + "/" + link.proof + "/";
      if (passive && !link.write && (readAfter.get(read + current.revision) ?? 0) > performance.now())
        continue;
      if (
        !link.write ||
        (current.revision && snapshot.receipts[key] !== current.revision)
      ) {
        let result;
        try {
          result = await exchangeNotes(
            { ...office, signal },
            binding,
            device,
            [link.slot, link.permit, link.proof],
            current,
            guard,
            () => custody.add(key),
          );
        } catch {
          continue;
        }
        guard();
        if (!link.write && passive)
          checked.push(read + (result?.revision ?? current.revision));
        if (
          result &&
          result.revision > (incoming.get(link.slot)?.revision ?? 0)
        )
          incoming.set(link.slot, result);
      }
    }
  };
  await Promise.all([worker(), worker()]);
  const changes = await transaction(binding, links, guard, (state) => {
    for (const key of Object.keys(state.receipts))
      if (!activeKeys.has(key)) delete state.receipts[key];
    for (const key of custody)
      state.receipts[key] = Math.max(
        state.receipts[key] ?? 0,
        snapshot.own.revision,
      );
    for (const [slot, journal] of incoming)
      if ((state.received[slot]?.revision ?? 0) < journal.revision)
        state.received[slot] = journal;
    const active = new Set<string>();
    for (const link of links)
      for (const row of (link.write ? state.own : state.received[link.slot])
        ?.rows ?? []) {
        const key = link.author + "/" + row.account;
        active.add(key);
        if (direct && !contacts.some((c) => c.account === row.account))
          state.applied[key] = row.seq;
      }
    for (const id of Object.keys(state.applied))
      if (!active.has(id)) delete state.applied[id];
    return contacts.map((c) => candidates(state, links, c.account));
  });
  // An interrupted local commit must leave the next read eligible.
  for (const read of checked) {
    readAfter.delete(read);
    if (readAfter.size >= 128) readAfter.delete(readAfter.keys().next().value!);
    readAfter.set(read, performance.now() + 30000);
  }
  const projected: Contact[] = [];
  for (const [i, peer] of contacts.entries()) {
    const options = changes[i];
    const current = peer.remark ?? "";
    if (peer.remark === undefined || !options.length) {
      projected.push(peer);
      continue;
    }
    const row = options[0][1];
    const distinct = [...new Set(options.map(([, c]) => c.value))];
    if (
      distinct.length > 1 ||
      (current !== row.base && current !== row.value)
    ) {
      projected.push({ ...peer, noteConflict: distinct });
      continue;
    }
    if (direct) {
      if (current !== row.value) {
        guard();
        if (links.some((l) => l.until <= now()))
          throw new DOMException("Expired", "AbortError");
        await saveRemark(peer, binding, row.value, guard);
      }
      await transaction(binding, links, guard, (state) => {
        for (const [id, c] of options)
          state.applied[id + "/" + c.account] = c.seq;
      });
    }
    projected.push({ ...peer, remark: row.value || null });
  }
  return projected;
}
