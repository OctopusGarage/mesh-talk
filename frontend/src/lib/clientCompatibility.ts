import { errorKind, errorMessage } from "./error";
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

export type ClientCompatibilityObservation = {
  issue: ClientCompatibilityIssue;
  observedAt: number;
};

export const CLIENT_COMPATIBILITY_TTL_MS = 10 * 60 * 1000;

export function freshCompatibilityIssue(
  observation: ClientCompatibilityObservation | undefined,
  now = Date.now(),
): ClientCompatibilityIssue | undefined {
  if (!observation) return undefined;
  return now - observation.observedAt <= CLIENT_COMPATIBILITY_TTL_MS
    ? observation.issue
    : undefined;
}

export function peerCompatibilityStatus(
  devices: readonly Pick<PeerInfo, "online">[],
  known?: ClientCompatibilityObservation,
  now = Date.now(),
): ClientCompatibilityReason {
  const issue = freshCompatibilityIssue(known, now);
  if (issue) return issue.reason;
  return devices.length && devices.every((device) => device.online === false)
    ? "offline"
    : "unknown";
}

export function clientCompatibilityIssue(
  error: unknown,
): ClientCompatibilityIssue | null {
  const kind = errorKind(error);
  const message = errorMessage(error).toLowerCase();
  const historyUnsupported =
    /does not support history paging|history paging requires a newer client/.test(
      message,
    );
  const invitation =
    message.includes("account invitation compatibility:") ||
    message.includes("account invitation verification timed out");
  if (kind === "link-upgrade-required")
    return {
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: false,
    };
  if (
    kind !== "compatibility" &&
    !invitation &&
    !historyUnsupported &&
    !/compatible client|updated client/.test(message)
  )
    return null;

  let reason: ClientCompatibilityReason = "temporarily_unavailable";
  if (message.includes("identity changed")) reason = "identity_changed";
  else if (message.includes("unreachable")) reason = "unreachable";
  else if (message.includes("offline")) reason = "offline";
  // Older hosts appended update advice even when the handshake timed out.
  else if (
    !message.includes("capability unavailable") &&
    (historyUnsupported ||
      /outdated|updated client|update the client|unsupported invitation version/.test(
        message,
      ))
  )
    reason = "outdated";
  return {
    reason,
    retryable: true,
    canChooseDifferentMembers: reason !== "identity_changed",
  };
}
