import { describe, expect, it } from "vitest";
import {
  distributionPlan,
  createVoiceKey,
  openVoiceFrame,
  sealVoiceFrame,
} from "./groupVoiceDistribution";

describe("site audio distribution", () => {
  it("uses one cross-site subscription for seven listeners with a common office", () => {
    const listeners = Array.from({ length: 7 }, (_, i) => ({
      device: String(i),
      hosts: ["east"],
    }));
    const plan = distributionPlan("west", listeners);
    expect(plan.direct).toEqual([]);
    expect(plan.branches).toEqual([
      { host: "east", delegate: "0", devices: listeners.map((x) => x.device) },
    ]);
  });
  it("keeps local listeners on their ingress and skips a cascade for one remote listener", () => {
    expect(
      distributionPlan("west", [
        { device: "a", hosts: ["west"] },
        { device: "b", hosts: ["east"] },
      ]),
    ).toEqual({ direct: ["a", "b"], branches: [] });
  });
  it("keeps a healthy ingress for other listeners while one needs its site office", () => {
    expect(
      distributionPlan("west", [
        { device: "a", hosts: ["west"] },
        { device: "b", hosts: ["west", "east"], failedHost: "west" },
      ]),
    ).toEqual({
      direct: ["a"],
      branches: [{ host: "east", delegate: "b", devices: ["b"] }],
    });
  });
  it("authenticates the track, frame number and bytes with an endpoint-only key", async () => {
    const k = await createVoiceKey();
    const data = new Uint8Array([219, 99]);
    const encrypted = await sealVoiceFrame(
      k.key,
      "group/meeting/track",
      17,
      data,
    );
    expect(
      new Uint8Array(
        await openVoiceFrame(k.key, "group/meeting/track", 17, encrypted),
      ),
    ).toEqual(data);
    await expect(
      openVoiceFrame(k.key, "other", 17, encrypted),
    ).rejects.toThrow();
    await expect(
      openVoiceFrame(k.key, "group/meeting/track", 18, encrypted),
    ).rejects.toThrow();
  });
});

it("rejects modified audio and a signature from a different speaker", async () => {
  const alice = await createVoiceKey(),
    bob = await createVoiceKey();
  const clear = Uint8Array.of(205),
    scope = "accepted room and source";
  const encrypted = await sealVoiceFrame(alice.key, scope, 7, clear);
  await expect(
    openVoiceFrame(
      { ...alice.key, verify: bob.key.verify },
      scope,
      7,
      encrypted,
    ),
  ).rejects.toThrow();
  encrypted[encrypted.length - 1] ^= 1;
  await expect(
    openVoiceFrame(alice.key, scope, 7, encrypted),
  ).rejects.toThrow();
});
