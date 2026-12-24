import { describe, expect, it } from "vitest";
import { isClientCompatibilityError } from "./error";
import {
  clientCompatibilityIssue,
  CLIENT_COMPATIBILITY_TTL_MS,
  compatibilityIssueFromStatus,
  compatibilityStatusMessage,
  freshCompatibilityIssue,
} from "./clientCompatibility";
import { peerCompatibilityStatus } from "./clientCompatibility";

describe("isClientCompatibilityError", () => {
  it("recognizes compatibility failures from the core", () => {
    expect(
      isClientCompatibilityError({
        kind: "compatibility",
        message: "account invitation compatibility: update the client",
      }),
    ).toBe(true);
    expect(
      isClientCompatibilityError(
        new Error(
          "the invited account must be reachable with a compatible client",
        ),
      ),
    ).toBe(true);
    expect(
      isClientCompatibilityError(
        new Error(
          "the invited account needs a compatible client before joining this group",
        ),
      ),
    ).toBe(true);
    expect(
      isClientCompatibilityError(
        new Error("account invitation compatibility: capability unavailable"),
      ),
    ).toBe(true);
    expect(
      isClientCompatibilityError({
        kind: "link-upgrade-required",
        message: "The linked client must upgrade before continuing",
      }),
    ).toBe(true);
    expect(
      isClientCompatibilityError(
        new Error("This peer does not support history paging"),
      ),
    ).toBe(true);
  });

  it("does not turn ordinary network errors into upgrade advice", () => {
    expect(isClientCompatibilityError(new Error("connection timed out"))).toBe(
      false,
    );
  });

  it("returns a reusable reason for compatibility failures", () => {
    expect(
      clientCompatibilityIssue({
        kind: "compatibility",
        message: "account invitation compatibility: update the client",
      }),
    ).toEqual({
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: true,
    });
    expect(
      clientCompatibilityIssue({
        kind: "link-upgrade-required",
        message: "upgrade required",
      }),
    ).toEqual({
      reason: "outdated",
      retryable: true,
      canChooseDifferentMembers: false,
    });
  });

  it("distinguishes an unavailable route from an outdated capability", () => {
    expect(
      clientCompatibilityIssue({
        kind: "compatibility",
        message: "account invitation compatibility: offline or unreachable",
      }),
    ).toMatchObject({ reason: "offline", retryable: true });
    expect(
      clientCompatibilityIssue(
        new Error("This peer does not support history paging"),
      ),
    ).toMatchObject({ reason: "outdated", retryable: true });
  });

  it("keeps capability probe statuses mapped to shared guidance", () => {
    expect(compatibilityIssueFromStatus("offline")).toMatchObject({
      reason: "offline",
    });
    expect(compatibilityIssueFromStatus("outdated")).toMatchObject({
      reason: "outdated",
    });
    expect(compatibilityIssueFromStatus("identity_changed")).toMatchObject({
      reason: "identity_changed",
      canChooseDifferentMembers: false,
    });
    expect(compatibilityStatusMessage("unknown")).toContain(
      "capability unavailable",
    );
  });

  it("only labels peers as offline when presence says they are offline", () => {
    expect(
      peerCompatibilityStatus({ online: false, account_id: "account-a" }),
    ).toBe("offline");
    expect(
      peerCompatibilityStatus({ online: true, account_id: "account-a" }),
    ).toBe("unknown");
  });

  it("prefers a known account capability issue over live presence", async () => {
    const { peerCompatibilityStatus } = await import("./clientCompatibility");
    expect(
      peerCompatibilityStatus(
        { online: true, account_id: "account-a" },
        {
          reason: "outdated",
          retryable: true,
          canChooseDifferentMembers: true,
        },
      ),
    ).toBe("outdated");
  });

  it("expires account compatibility observations and returns to unknown", () => {
    const issue = {
      reason: "outdated" as const,
      retryable: true,
      canChooseDifferentMembers: true,
    };
    expect(
      freshCompatibilityIssue(
        { issue, observedAt: 1_000 },
        1_000 + CLIENT_COMPATIBILITY_TTL_MS,
      ),
    ).toEqual(issue);
    expect(
      freshCompatibilityIssue(
        { issue, observedAt: 1_000 },
        1_001 + CLIENT_COMPATIBILITY_TTL_MS,
      ),
    ).toBeUndefined();
  });
});
