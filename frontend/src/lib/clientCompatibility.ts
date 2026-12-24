import { errorKind, errorMessage, type CommandError } from "./error";
import type { PeerInfo } from "./types";

export type ClientCompatibilityReason =
  | "outdated"
  | "offline"
  | "unreachable"
  | "identity_changed"
  | "unknown"
  | "temporarily_unavailable";

export type ClientCompatibilityIssue = {
  reason: ClientCompatibilityReason;
  retryable: boolean;
  canChooseDifferentMembers: boolean;
};

/** Result vocabulary shared by capability probes and their UI adapters. */
export type ClientCapabilityStatus =
  "supported" | "offline" | "outdated" | "identity_changed" | "unknown";

export function compatibilityIssueFromStatus(
  status: Exclude<ClientCapabilityStatus, "supported">,
): ClientCompatibilityIssue {
  if (status === "offline")
    return {
      reason: "offline",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  if (status === "outdated")
    return {
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  if (status === "identity_changed")
    return {
      reason: "identity_changed",
      retryable: true,
      canChooseDifferentMembers: false,
    };
  return {
    reason: "temporarily_unavailable",
    retryable: true,
    canChooseDifferentMembers: true,
  };
}

export function compatibilityStatusMessage(
  status: Exclude<ClientCapabilityStatus, "supported">,
): string {
  if (status === "offline")
    return "account invitation compatibility: offline or unreachable";
  if (status === "outdated")
    return "account invitation compatibility: capability unavailable; update the invited client";
  if (status === "identity_changed")
    return "account invitation compatibility: identity changed; refresh contacts and retry";
  return "account invitation compatibility: capability unavailable";
}

export type ClientCompatibilityObservation = {
  issue: ClientCompatibilityIssue;
  observedAt: number;
};

export const CLIENT_COMPATIBILITY_TTL_MS = 10 * 60 * 1000;

export function freshCompatibilityIssue(
  observation:
    ClientCompatibilityObservation | ClientCompatibilityIssue | undefined,
  now = Date.now(),
): ClientCompatibilityIssue | undefined {
  if (!observation) return undefined;
  if (!("observedAt" in observation)) return observation;
  return now - observation.observedAt <= CLIENT_COMPATIBILITY_TTL_MS
    ? observation.issue
    : undefined;
}

export type PeerCompatibilityStatus =
  ClientCompatibilityReason | "offline" | "unknown";

export function peerCompatibilityStatus(
  peer: Pick<PeerInfo, "online" | "account_id">,
  known?: ClientCompatibilityObservation | ClientCompatibilityIssue,
  now = Date.now(),
): PeerCompatibilityStatus {
  const issue = freshCompatibilityIssue(known, now);
  if (issue) return issue.reason;
  return peer.online ? "unknown" : "offline";
}

export function clientCompatibilityIssue(
  error: unknown,
): ClientCompatibilityIssue | null {
  if (errorKind(error) === "link-upgrade-required")
    return {
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: false,
    };
  if (
    errorKind(error) !== "compatibility" &&
    !/compatible client|updated client|account invitation compatibility|history paging/i.test(
      errorMessage(error),
    )
  )
    return null;
  const message = errorMessage(error).toLowerCase();
  if (message.includes("identity"))
    return {
      reason: "identity_changed",
      retryable: true,
      canChooseDifferentMembers: false,
    };
  if (message.includes("offline"))
    return {
      reason: "offline",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  if (message.includes("unreachable"))
    return {
      reason: "unreachable",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  if (message.includes("capability unavailable"))
    return {
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  if (
    message.includes("outdated") ||
    message.includes("update") ||
    message.includes("history paging")
  )
    return {
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: true,
    };
  return {
    reason: "temporarily_unavailable",
    retryable: true,
    canChooseDifferentMembers: true,
  };
}

export function isClientCompatibilityIssue(
  error: unknown,
): error is CommandError {
  return clientCompatibilityIssue(error) !== null;
}
