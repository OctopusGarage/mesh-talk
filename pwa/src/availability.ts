// A foreground turn publishes once per authorized office. Its interests and
// proof lifetime are independent of the mailbox selected for chat delivery.
import { availabilityChecks } from "./envelope.js";
import { hex, utf8, fingerprint, unhex } from "./wire.js";
import { mailRequest, type Office } from "./office-request.js";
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
const seconds = () => BigInt(Math.floor(Date.now() / 1000));
export async function availabilityTurn(
  offices: Office[],
  binding: Binding,
  device: DeviceKeys,
  mailbox: string,
  interests: Map<string, Permission>,
  guard: () => void,
  onProof: (account: string, until: number) => void,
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
    grants.push([tag, "ps", proof]);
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
  const packet = JSON.stringify({ availability: 1, lease, signature, grants });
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
    if (
      !interest ||
      !rights.includes("p") ||
      interest.tag !==
        checks.reference(owner, account, BigInt(interest.through)) ||
      tag !== checks.reference(account, owner, BigInt(limit)) ||
      !checks.grant(
        time,
        [
          "mesh-talk-availability-grant-v1",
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
              beforeRequest: guard,
              signal: AbortSignal.timeout(5000),
            },
            { ...device, certificate: binding.certificate },
            owner,
            mailbox,
            "directory",
            packet,
          )) as unknown as { proofs: Proof[] } | undefined;
          guard();
          if (!result) {
            if (unsupported.size >= 8) unsupported.clear();
            unsupported.set(office.key, performance.now() + 60000);
            return;
          }
          if (
            !Array.isArray(result.proofs) ||
            result.proofs.length > grants.length
          )
            return;
          for (const proof of result.proofs) await accept(proof);
        },
      ),
    ),
  );
}
