// A foreground turn publishes once per authorized office. Its interests and
// proof lifetime are independent of the mailbox selected for chat delivery.
import { availabilityChecks } from "./envelope.js";
import { hex, utf8, fingerprint, unhex } from "./wire.js";
import { mailRequest, type Office } from "./office-request.js";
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
  const packet = JSON.stringify({
    availability: participant ? 2 : 1,
    // This viewer verifies signed public announcements as well as proofs.
    // Older offices ignore the preference and still return both.
    preferAnnouncements: participant || undefined,
    lease,
    signature,
    grants,
  });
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
