import { describe, expect, it } from "vitest";
import {
  CLIENT_COMPATIBILITY_TTL_MS,
  clientCompatibilityIssue,
  freshCompatibilityIssue,
  peerCompatibilityStatus,
} from "./clientCompatibility";

describe("client compatibility guidance", () => {
  it.each([
    ["unsupported invitation version", "outdated"],
    ["identity changed", "identity_changed"],
    ["offline", "offline"],
    ["unreachable", "unreachable"],
  ])("maps the invitation failure %s", (message, reason) => {
    expect(
      clientCompatibilityIssue({
        kind: "compatibility",
        message: "account invitation compatibility: " + message,
      }),
    ).toMatchObject({ reason });
  });

  it("recognizes legacy capability failures from structured and plain errors", () => {
    expect(
      clientCompatibilityIssue({
        kind: "compatibility",
        message:
          "account invitation compatibility: capability unavailable; update the invited client",
      }),
    ).toMatchObject({ reason: "temporarily_unavailable" });
    expect(
      clientCompatibilityIssue(
        new Error("remote history paging requires a newer client"),
      ),
    ).toMatchObject({ reason: "outdated" });
    expect(
      clientCompatibilityIssue(
        new Error("account invitation compatibility: offline or unreachable"),
      ),
    ).toMatchObject({ reason: "unreachable" });
  });

  it("requires explicit offline presence on every device of the account", () => {
    expect(peerCompatibilityStatus([{ online: false }, { online: true }])).toBe(
      "unknown",
    );
    expect(peerCompatibilityStatus([{ online: false }, {}])).toBe("unknown");
    expect(peerCompatibilityStatus([])).toBe("unknown");
    expect(
      peerCompatibilityStatus([{ online: false }, { online: false }]),
    ).toBe("offline");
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
        [{ online: true }],
        { issue, observedAt },
        observedAt,
      ),
    ).toBe("outdated");
    expect(
      peerCompatibilityStatus(
        [{ online: false }],
        { issue, observedAt },
        observedAt + CLIENT_COMPATIBILITY_TTL_MS + 1,
      ),
    ).toBe("offline");
  });
});
