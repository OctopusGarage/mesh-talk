import { describe, expect, it } from "vitest";
import { clientCompatibilityIssue } from "./clientCompatibility";

describe("clientCompatibilityIssue", () => {
  it.each([
    "the invited account must be reachable with a compatible client",
    "the invited account needs a compatible client before joining this group",
    "account invitation compatibility: capability unavailable",
    "account invitation verification timed out",
    "account invitation compatibility: verification timed out",
    "account invitation compatibility: verification unavailable",
  ])("keeps inconclusive verification retryable for %s", (message) => {
    expect(clientCompatibilityIssue(new Error(message))).toMatchObject({
      reason: "temporarily_unavailable",
      retryable: true,
    });
  });

  it.each(["connection timed out", "history paging timed out"])(
    "ignores unrelated failures for %s",
    (message) => {
      expect(clientCompatibilityIssue(new Error(message))).toBeNull();
    },
  );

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
    ).toMatchObject({ reason: "unreachable", retryable: true });
    expect(
      clientCompatibilityIssue(
        new Error("This peer does not support history paging"),
      ),
    ).toMatchObject({ reason: "outdated", retryable: true });
  });
});
