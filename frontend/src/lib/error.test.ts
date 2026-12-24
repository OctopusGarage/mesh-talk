import { describe, expect, it } from "vitest";
import { isClientCompatibilityError } from "./error";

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
  });

  it("does not turn ordinary network errors into upgrade advice", () => {
    expect(isClientCompatibilityError(new Error("connection timed out"))).toBe(
      false,
    );
  });
});
