import type { PeerInfo } from "@/lib/types";
import { ANNOUNCEMENT_LIMIT, CAPACITY } from "./packet";

// Device-only callers have no account hints. Membership IPC remains authoritative.
export type VoiceTarget = string | Pick<PeerInfo, "user_id" | "account_id">;
export const deviceId = (target: VoiceTarget) =>
  typeof target === "string" ? target : target.user_id;

export function audience(members: VoiceTarget[], self: string) {
  const targets = new Map<string, string | null>();
  for (const member of members) {
    const id = deviceId(member);
    if (id === self) continue;
    targets.set(id, typeof member === "string" ? null : member.account_id);
    if (targets.size === ANNOUNCEMENT_LIMIT) break;
  }
  return targets;
}

export function supportsDistributedAudio() {
  return (
    typeof AudioContext === "function" &&
    typeof AudioWorkletNode === "function" &&
    !!globalThis.crypto?.subtle
  );
}

// Only the previous hosted meeting can influence a retry. No background work,
// durable call history, peer scores or inference from unanswered invitations.
type Retry = { audience: string; until: number };
let retry: Retry | undefined;

export class VoiceSelection {
  private readonly key: string;
  private peak = 1;
  private admittedAt?: number;
  private heardAt?: number;
  private congestedUntil = 0;
  private needsMesh = false;

  constructor(
    owner: string,
    self: string,
    group: string,
    private readonly targets: Map<string, string | null>,
    readonly mode: "auto" | "mesh" | "distributed",
  ) {
    this.key = JSON.stringify([owner, self, group, [...targets.keys()].sort()]);
  }

  get canFallback() {
    return this.mode === "auto" && typeof RTCPeerConnection === "function";
  }

  distributed(account: string) {
    if (this.mode !== "auto") return this.mode === "distributed";
    if (!this.canFallback) return true;
    if (!supportsDistributedAudio()) return false;
    if (retry?.audience === this.key && performance.now() < retry.until)
      return false;
    const accounts = new Set([account]);
    let unknown = 0;
    for (const hint of this.targets.values()) {
      if (hint) accounts.add(hint);
      else unknown++;
    }
    return accounts.size + unknown > CAPACITY;
  }

  admitted(size: number, supportsDistributed?: boolean) {
    this.peak = Math.max(this.peak, size);
    this.admittedAt ??= performance.now();
    if (supportsDistributed === false) this.needsMesh = true;
  }

  heard() {
    this.heardAt ??= performance.now();
  }

  congested() {
    this.congestedUntil = performance.now() + 20_000;
  }

  finish(distributed: boolean) {
    const now = performance.now();
    // Never shrink a known larger call. Only trust low turnout after audio,
    // and don't keep learning "small" from a room capped at four.
    const small =
      this.heardAt !== undefined &&
      now - this.heardAt >= 30_000 &&
      this.peak < CAPACITY;
    const stalled =
      this.heardAt === undefined &&
      this.admittedAt !== undefined &&
      now - this.admittedAt >= 20_000;
    const impaired = this.congestedUntil > now || stalled;
    retry =
      this.needsMesh ||
      (distributed && this.peak <= CAPACITY && (small || impaired))
        ? { audience: this.key, until: now + 10 * 60_000 }
        : undefined;
  }
}

export function clearVoiceSelection() {
  retry = undefined;
}
