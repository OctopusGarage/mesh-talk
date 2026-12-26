import { expect, it, vi } from "vitest";
import { createNearbyReader } from "./nearbyReader";

it("shows the local snapshot before requesting summaries and coalesces discovery", async () => {
  const order: string[] = [];
  const snapshot = vi.fn(async () => {
    order.push("local");
    return ["a", "a", "b"];
  });
  const refresh = vi.fn(async (peer: string) => {
    order.push(peer);
  });
  const reader = createNearbyReader(snapshot, refresh, () => true, vi.fn());
  await Promise.all([reader.run(true), reader.run(false), reader.run(false)]);
  expect(order[0]).toBe("local");
  expect(refresh.mock.calls.flat()).toEqual(["a", "b"]);
  snapshot.mockResolvedValue(["b", "c"]);
  await reader.run(false);
  expect(refresh.mock.calls.flat()).toEqual(["a", "b", "c"]);
  await reader.run(true);
  expect(refresh.mock.calls.flat()).toEqual(["a", "b", "c", "b", "c"]);
});

it("stops dispatching requests when a view retires during a fetch", async () => {
  let current = true;
  const snapshot = vi.fn(async () => ["a", "b"]);
  const refresh = vi.fn(async () => {
    current = false;
  });
  const reader = createNearbyReader(snapshot, refresh, () => current, vi.fn());
  await reader.run(true);
  expect(refresh).toHaveBeenCalledTimes(1);
  expect(snapshot).toHaveBeenCalledTimes(1);
});

it("revalidates a reconnected device even when its identity remains in the eligible set", async () => {
  const snapshot = vi.fn(async () => ["a", "b"]);
  const refresh = vi.fn(async (_device: string) => {});
  const reader = createNearbyReader(snapshot, refresh, () => true, vi.fn());
  await reader.run(true);
  reader.forget("a");
  await reader.run(false);
  expect(refresh.mock.calls.flat()).toEqual(["a", "b", "a"]);
});

it("continues after an unavailable author and recovers from a failed snapshot on explicit refresh", async () => {
  const unavailable = new Error("Unavailable");
  const snapshot = vi
    .fn(async () => ["a", "b"])
    .mockRejectedValueOnce(unavailable);
  const refresh = vi
    .fn(async (_device: string) => {})
    .mockRejectedValueOnce(unavailable);
  const onError = vi.fn();
  const reader = createNearbyReader(snapshot, refresh, () => true, onError);
  await reader.run(true);
  expect(refresh).not.toHaveBeenCalled();
  await reader.run(true);
  expect(refresh.mock.calls.flat()).toEqual(["a", "b"]);
  expect(onError.mock.calls).toEqual([[unavailable], [unavailable]]);
});

it("does not fetch after a snapshot completes for a retired view", async () => {
  let current = true;
  const snapshot = vi.fn(async () => {
    current = false;
    return ["a"];
  });
  const refresh = vi.fn();
  const reader = createNearbyReader(snapshot, refresh, () => current, vi.fn());
  await reader.run(true);
  await reader.run(true);
  expect(refresh).not.toHaveBeenCalled();
  expect(snapshot).toHaveBeenCalledTimes(1);
});

it("ignores failures delivered after retirement and coalesces a duplicate manual refresh", async () => {
  let current = true;
  const snapshot = vi.fn(async () => ["a"]);
  const refresh = vi.fn(async () => {
    current = false;
    throw new Error("Closed");
  });
  const onError = vi.fn();
  const reader = createNearbyReader(snapshot, refresh, () => current, onError);
  const first = reader.run(true);
  expect(reader.run(true)).toBe(first);
  await first;
  expect(refresh).toHaveBeenCalledOnce();
  expect(onError).not.toHaveBeenCalled();

  current = true;
  snapshot.mockImplementationOnce(async () => {
    current = false;
    throw new Error("Retired board");
  });
  await reader.run(true);
  expect(onError).not.toHaveBeenCalled();
});

it("projects a batch before waiting for the last author and stops on retirement", async () => {
  const order: string[] = [];
  let live = true;
  const snapshot = vi.fn(async () => {
    order.push("local");
    if (order.length > 3) live = false;
    return ["a", "b", "c", "d", "e"];
  });
  const reader = createNearbyReader(
    snapshot,
    async (device) => {
      order.push(device);
    },
    () => live,
    vi.fn(),
  );
  await reader.run(true);
  expect(order).toEqual(["local", "a", "local", "b", "c", "d", "local"]);
});

it("retries a failed source on the next reconciliation without refetching healthy peers", async () => {
  const refresh = vi
    .fn(async (_device: string) => {})
    .mockRejectedValueOnce(new Error("offline"));
  const reader = createNearbyReader(
    async () => ["cold", "ready"],
    refresh,
    () => true,
    vi.fn(),
  );
  await reader.run(true);
  await reader.run(false);
  await reader.run(false);
  expect(refresh.mock.calls.flat()).toEqual(["cold", "ready", "cold"]);
});

it("prioritizes new peers and bounds repeated failures until a route changes", async () => {
  let peers = ["slow"];
  const order: string[] = [];
  const reader = createNearbyReader(
    async () => peers,
    async (device) => {
      order.push(device);
      if (device === "slow") throw new Error("offline");
    },
    () => true,
    vi.fn(),
  );
  await reader.run(true);
  peers = ["slow", "new"];
  await reader.run(false);
  await reader.run(false);
  expect(order).toEqual(["slow", "new", "slow"]);
  reader.forget("slow");
  await reader.run(false);
  await reader.run(true);
  expect(order.slice(3)).toEqual(["slow", "new", "slow"]);
});

it("continues to later authors after an intermediate snapshot fails and queues a hidden final projection", async () => {
  let visible = true;
  const queue = vi.fn();
  const onError = vi.fn();
  const snapshot = vi
    .fn(async () => ["first", "last"])
    .mockResolvedValueOnce(["first", "last"])
    .mockRejectedValueOnce(Error("projection failed"));
  const refresh = vi.fn(async (device: string) => {
    if (device === "last") visible = false;
  });
  const reader = createNearbyReader(
    snapshot,
    refresh,
    () => true,
    onError,
    vi.fn(),
    { visible: () => visible, queue },
  );
  await reader.run(true);
  expect(refresh.mock.calls.flat()).toEqual(["first", "last"]);
  expect(onError).toHaveBeenCalledWith(
    expect.objectContaining({ message: "projection failed" }),
  );
  expect(queue).toHaveBeenCalledExactlyOnceWith(false);
  expect(snapshot).toHaveBeenCalledTimes(2);
  visible = true;
  await reader.run(false);
  expect(snapshot).toHaveBeenCalledTimes(3);
  expect(refresh).toHaveBeenCalledTimes(2);
});
