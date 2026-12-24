import { describe, expect, it } from "vitest";
import {
  CLIENT_COMPATIBILITY_TTL_MS,
  clientCompatibilityIssue,
  compatibilityIssueFromStatus,
  freshCompatibilityIssue,
  peerCompatibilityStatus,
} from "./clientCompatibility";

describe("client compatibility guidance", () => {
  it("keeps the capability probe statuses actionable", () => {
    expect(compatibilityIssueFromStatus("offline")).toMatchObject({
      reason: "offline",
      retryable: true,
      canChooseDifferentMembers: true,
    });
    expect(compatibilityIssueFromStatus("outdated")).toMatchObject({
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: true,
    });
    expect(compatibilityIssueFromStatus("identity_changed")).toMatchObject({
      reason: "identity_changed",
      retryable: true,
      canChooseDifferentMembers: false,
    });
    expect(compatibilityIssueFromStatus("unknown")).toMatchObject({
      reason: "temporarily_unavailable",
      retryable: true,
      canChooseDifferentMembers: true,
    });
  });

  it("recognizes legacy capability failures from structured and plain errors", () => {
    expect(
      clientCompatibilityIssue({
        kind: "compatibility",
        message:
          "account invitation compatibility: capability unavailable; update the invited client",
      }),
    ).toMatchObject({ reason: "outdated" });
    expect(
      clientCompatibilityIssue(
        new Error("remote history paging requires a newer client"),
      ),
    ).toMatchObject({ reason: "outdated" });
    expect(
      clientCompatibilityIssue(
        new Error("account invitation compatibility: offline or unreachable"),
      ),
    ).toMatchObject({ reason: "offline" });
  });

  it("expires roster observations without changing the peer fallback", () => {
    const issue = {
      reason: "outdated" as const,
      retryable: true,
      canChooseDifferentMembers: true,
    };
    const observedAt = 10_000;
    expect(
      freshCompatibilityIssue(
        { issue, observedAt },
        observedAt + CLIENT_COMPATIBILITY_TTL_MS,
      ),
    ).toEqual(issue);
    expect(
      freshCompatibilityIssue(
        { issue, observedAt },
        observedAt + CLIENT_COMPATIBILITY_TTL_MS + 1,
      ),
    ).toBeUndefined();
    expect(
      peerCompatibilityStatus(
        { account_id: "account", online: true },
        { issue, observedAt },
        observedAt,
      ),
    ).toBe("outdated");
    expect(
      peerCompatibilityStatus(
        { account_id: "account", online: false },
        { issue, observedAt },
        observedAt + CLIENT_COMPATIBILITY_TTL_MS + 1,
      ),
    ).toBe("offline");
  });
});
