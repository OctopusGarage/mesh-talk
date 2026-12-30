// A foreground turn publishes once per authorized office. Its interests and
// proof lifetime are independent of the mailbox selected for chat delivery.
import { availabilityChecks } from "./envelope.js";
import { hex, utf8, fingerprint, unhex } from "./wire.js";
import { mailRequest, observeOffice, type Office } from "./office-request.js";
import { verifyRecipient, type Announcement } from "./recipient.js";
import type { Binding } from "./device.js";
import type { DeviceKeys } from "./message.js";
export type Permission = {
  generation: string;
  through: number;
  tag: string;
  proof: string;
};
type Grant = [string, string, string];
type Proof = { lease: string; signature: string; grant: Grant };
let session: string | undefined;
let sequence = 0;
const unsupported = new Map<string, number>();
const legacy = new Map<string, number>();
export const legacyPresence = (office: Office) =>
  (legacy.get(office.key) ?? 0) > performance.now();
const seconds = () => BigInt(Math.floor(Date.now() / 1000));
// One short audience window in memory, limited to the last visible page.
// Only a previously approved account office may use public participation.
let signedPage:
  | { device: string; through: number; rows: Map<string, Permission> }
  | undefined;
export async function participantPage(
  binding: Binding,
  device: DeviceKeys,
  ids: Iterable<string>,
  guard: () => void,
) {
  const owner = hex(binding.certificate.account_ed25519_pub);
  const writer = hex(binding.certificate.device_ed25519_pub);
  const cert = hex(binding.certificate.signature);
  const checks = await availabilityChecks();
  const through = (Math.floor(Date.now() / 43200000) + 2) * 43200;
  const rows = new Map<string, Permission>();
  for (const id of ids) {
    if (rows.size >= 64) break;
    if (!/^[0-9a-f]{32}$/.test(id)) continue;
    const saved =
      signedPage?.device === cert && signedPage.through === through
        ? signedPage.rows.get(id)
        : undefined;
    if (saved) {
      rows.set(id, saved);
      continue;
    }
    guard();
    const tag = checks.reference(owner, id, BigInt(through));
    const grant = [
      "mesh-talk-directory-participant-v2",
      owner,
      writer,
      "1",
      through,
      tag,
      "dps",
    ].join("\n");
    const proof =
      cert +
      hex(
        new Uint8Array(
          await crypto.subtle.sign(
            "Ed25519",
            device.signing.privateKey,
            utf8(grant),
          ),
        ),
      );
    rows.set(id, { generation: "1", through, tag, proof });
  }
  guard();
  signedPage = { device: cert, through, rows };
  return rows;
}

type PublicPeer = { announce: Announcement; expires_at_secs: number };

export async function acceptAnnouncements(
  peers: PublicPeer[] | undefined,
  interests: Map<string, Permission>,
  expires: number,
  guard: () => void,
  receive: (account: string, until: number, routed?: boolean) => void,
) {
  if (!Array.isArray(peers) || peers.length > interests.size) return;
  for (const row of peers) {
    guard();
    const now = Date.now() / 1000;
    if (
      !Number.isSafeInteger(row?.expires_at_secs) ||
      row.expires_at_secs <= now ||
      row.expires_at_secs > now + 16 ||
      !row.announce
    )
      continue;
    const entry = await verifyRecipient(
      row.announce,
      row.announce.user_id,
    ).catch(() => undefined);
    if (!entry || !interests.has(entry.account)) continue;
    const until = Math.min(expires, row.expires_at_secs) * 1000;
    guard();
    if (until > Date.now()) receive(entry.account, until, true);
  }
}

type Receive = (account: string, until: number, routed?: boolean) => void;

async function signedTurn(
  binding: Binding, device: DeviceKeys, interests: Map<string, Permission>,
  guard: () => void, onProof: Receive, participant: boolean,
) {
  const owner = hex(binding.certificate.account_ed25519_pub);
  const writer = hex(binding.certificate.device_ed25519_pub);
  const now = seconds();
  const checks = await availabilityChecks();
  const grants: Grant[] = [];
  let generation = "",
    through = 0;
  for (const {
    generation: g,
    through: end,
    tag,
    proof,
  } of interests.values()) {
    if (generation && (generation !== g || through !== end)) continue;
    if (
      !participant &&
      !checks.grant(
        now,
        [
          "mesh-talk-availability-grant-v1",
          owner,
          writer,
          g,
          end,
          tag,
          "ps",
        ].join("\n"),
        proof,
      )
    )
      continue;
    generation = g;
    through = end;
    grants.push([tag, participant ? "dps" : "ps", proof]);
    if (grants.length === 64) break;
  }
  if (!grants.length) return;
  session ??= hex(crypto.getRandomValues(new Uint8Array(32)));
  const lease = [
    "mesh-talk-availability-lease-v1",
    owner,
    writer,
    generation,
    through,
    session,
    ++sequence,
    Math.min(Number(now) + 15, through),
  ].join("\n");
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8(lease),
      ),
    ),
  );
  const data = {
    availability: participant ? 2 : 1,
    // This viewer verifies signed public announcements as well as proofs.
    // Older offices ignore the preference and still return both.
    preferAnnouncements: participant || undefined,
    lease,
    signature,
    grants,
  };
  const accept = async (proof: Proof) => {
    const time = seconds();
    if (
      typeof proof?.lease !== "string" ||
      typeof proof.signature !== "string" ||
      !checks.lease(time, proof.lease, proof.signature) ||
      !Array.isArray(proof.grant) ||
      proof.grant.length !== 3 ||
      proof.grant.some((v) => typeof v !== "string" || v.includes("\n"))
    )
      return;
    const [, account, deviceId, version, limit, , , expires] =
      proof.lease.split("\n");
    const id = await fingerprint("mesh-talk-account-v1", unhex(account, 32));
    const interest = interests.get(id);
    const [tag, rights, token] = proof.grant;
    const peerParticipates = rights === "dps";
    if (
      !interest ||
      !rights.includes("p") ||
      interest.tag !==
        (participant ? checks.participantReference : checks.reference)(
          owner,
          account,
          BigInt(interest.through),
        ) ||
      tag !==
        (peerParticipates ? checks.participantReference : checks.reference)(
          account,
          owner,
          BigInt(limit),
        ) ||
      !(peerParticipates ? checks.participant : checks.grant)(
        time,
        [
          peerParticipates
            ? "mesh-talk-directory-participant-v2"
            : "mesh-talk-availability-grant-v1",
          account,
          deviceId,
          version,
          limit,
          tag,
          rights,
        ].join("\n"),
        token,
      )
    )
      return;
    guard();
    if (Number(expires) * 1000 > Date.now())
      onProof(id, Number(expires) * 1000);
  };
  return { data, accept, owner, through, now, grants };
}

export interface Observation {
  proofs: Proof[];
  changes?: unknown;
}

type Changes = {
  id: string;
  version: number;
  reset: boolean;
  peers: PublicPeer[];
  fresh: [string, number][];
};

// The cache belongs to the current socket and exact signed audience. Only
// re-use announcement bytes, never a verdict or an earlier expiry.
export function participantStream(current: () => boolean) {
  const id = hex(crypto.getRandomValues(new Uint8Array(32)));
  let version = 0, generation = 0, verifying = false;
  const known = new Map<string, PublicPeer>();
  const pending = new Map<string, PublicPeer>();
  let deliver: ((peers: PublicPeer[], live: () => boolean) => Promise<void>) | undefined;
  const reset = () => {
    generation++;
    version = 0;
    known.clear();
    pending.clear();
  };
  const drain = async () => {
    if (verifying) return;
    verifying = true;
    try {
      while (current() && pending.size && deliver) {
        const batch = [...pending.values()];
        pending.clear();
        const prior = generation;
        await deliver(batch, () => current() && prior === generation);
      }
    } catch {
      reset();
    } finally {
      verifying = false;
    }
  };
  const update = (value: unknown) => {
    const page = value as Changes;
    if (!current() || !page || page.id !== id) return;
    if (page.reset === true) reset();
    if (page.version !== version + 1 || (!version && !page.reset) ||
        !Array.isArray(page.peers) || !Array.isArray(page.fresh) ||
        page.peers.length + page.fresh.length > 64) return reset();
    const now = Date.now()/1000;
    for (const [key,row] of known) if (row.expires_at_secs <= now) known.delete(key);
    for (const peer of page.peers) {
      const key = peer?.announce?.user_id;
      if (typeof key !== "string" || !/^[a-f0-9]{32}$/.test(key) ||
          !Number.isSafeInteger(peer.expires_at_secs) || peer.expires_at_secs > now+16)
        return reset();
      known.set(key,peer);
      pending.set(key,peer);
    }
    for (const item of page.fresh) {
      if (!Array.isArray(item) || item.length !== 2) return reset();
      const [key,until] = item;
      const row = known.get(key);
      if (!row || !Number.isSafeInteger(until) || until > now+16 || until <= now)
        return reset();
      const renewed = {announce:row.announce,expires_at_secs:until};
      known.set(key,renewed);
      pending.set(key,renewed);
    }
    if (known.size > 64 || pending.size > 64) return reset();
    version = page.version;
    void drain();
  };
  return {update, reset, bind(receive: NonNullable<typeof deliver>) {
    deliver = receive;
    return {id,version};
  }};
}

export async function observeParticipants(
  office: Office, binding: Binding, device: DeviceKeys, mailbox: string,
  interests: Map<string, Permission>, guard: () => void, onProof: Receive,
) {
  const cert = binding.certificate;
  const scope = JSON.stringify([...interests.values()].map(row => [row.through,row.tag]));
  const stream = observeOffice(office, hex(cert.account_ed25519_pub),
    hex(cert.device_ed25519_pub),mailbox,scope,participantStream);
  if (!stream) return;
  const signed = await signedTurn(binding,device,interests,guard,onProof,true);
  if (!signed) return;
  guard();
  const until = Math.min(Number(signed.now) + 15,signed.through);
  const {id,version} = stream.bind((peers,current) => acceptAnnouncements(
    peers,interests,until,() => {
      guard();
      if (!current()) throw new DOMException("Inactive","AbortError");
    },onProof));
  return {
    packet: {...signed.data,id,version,grants:version ? undefined : signed.grants},
    async accept(result?: Observation) {
      guard();
      if (!result?.changes || !Array.isArray(result.proofs) ||
          result.proofs.length > signed.grants.length) {
        stream.reset();
        return false;
      }
      stream.update(result.changes);
      for (const proof of result.proofs) await signed.accept(proof);
      return true;
    },
  };
}

export async function availabilityTurn(
  offices: Office[],
  binding: Binding,
  device: DeviceKeys,
  mailbox: string,
  interests: Map<string, Permission>,
  guard: () => void,
  onProof: (account: string, until: number, routed?: boolean) => void,
  participant = false,
) {
  const eligible = offices.filter(
    (office) =>
      office.presence && (unsupported.get(office.key) ?? 0) < performance.now(),
  );
  if (!eligible.length || !interests.size) return;
  const signed = await signedTurn(binding,device,interests,guard,onProof,participant);
  if (!signed) return;
  const {owner,through,now,grants,accept,data} = signed;
  const packet = JSON.stringify(data);
  await Promise.allSettled(
    eligible.map((office) =>
      navigator.locks.request(
        "availability/" + office.key,
        { ifAvailable: true },
        async (lock) => {
          if (!lock) return;
          guard();
          const result = (await mailRequest(
            {
              ...office,
              availabilityOnly: true,
              participantOnly: participant || undefined,
              beforeRequest: guard,
              signal: AbortSignal.timeout(5000),
            },
            { ...device, certificate: binding.certificate },
            owner,
            mailbox,
            "directory",
            packet,
          )) as unknown as
            { proofs: Proof[]; peers?: PublicPeer[] } | undefined;
          guard();
          if (!result) {
            const unavailable = participant ? legacy : unsupported;
            if (unavailable.size >= 8) unavailable.clear();
            unavailable.set(office.key, performance.now() + 60000);
            return;
          }
          if (
            !Array.isArray(result.proofs) ||
            result.proofs.length > grants.length
          )
            return;
          for (const proof of result.proofs) await accept(proof);
          if (participant)
            await acceptAnnouncements(
              result.peers,
              interests,
              Math.min(Number(now) + 15, through),
              guard,
              onProof,
            );
        },
      ),
    ),
  );
}
