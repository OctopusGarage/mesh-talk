import { openContactLastSeen, openDeviceLastSeen } from "@/lib/contactLastSeen";
import { createRosterObservation } from "@/lib/rosterObservation";
import i18n, { i18nReady, prepareAccountLanguage } from "@/lib/i18n";
import type { PresenceMap } from "@/lib/types";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const { getPresence, groupsIfChanged, observations } = vi.hoisted(() => ({
  getPresence: vi.fn(),
  groupsIfChanged: vi.fn(),
  observations: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: (name: string, args: unknown) =>
    name === "contact_observations"
      ? observations(args)
      : Promise.reject(new Error(name)),
}));
vi.mock("@/lib/api", () => ({
  presence: { get: getPresence, groupsIfChanged },
}));

import { useAuth } from "./auth";
import {
  notifySyncInvalidation,
  setPushStateSupport,
} from "@/lib/syncInvalidation";
import {
  agePresence,
  ensureDeviceHistory,
  forgetContactLastSeen,
  hasReconnectingPresence,
  presenceStatus,
  presenceLabel,
  usePresence,
} from "./presence";

beforeEach(() => {
  vi.useFakeTimers();
  getPresence.mockReset();
  groupsIfChanged.mockReset();
  setPushStateSupport(null);
  usePresence.setState({ map: {} });
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 1,
  });
});
afterEach(() => vi.useRealTimers());

it("expires shared registration origin before the introducing route during IPC silence", async () => {
  const snapshot: PresenceMap = {
    duncan: {
      online: true,
      last_seen_secs: 0,
      devices: [
        {
          user_id: "duncan-device",
          evidence: [
            {
              source: "directory",
              last_seen_secs: 0,
              expires_in_secs: 10,
              post_office: { name: "Mac office", endpoint: "10.0.0.1:47479" },
              registration_origin: {
                user_id: "windows-office",
                name: "Windows 10 office",
                expires_in_secs: 1.5,
              },
            },
          ],
        },
      ],
    },
  };
  expect(
    agePresence(snapshot, 1).duncan.devices?.[0].evidence[0].registration_origin
      ?.expires_in_secs,
  ).toBe(0.5);
  getPresence
    .mockResolvedValueOnce(snapshot)
    .mockReturnValue(new Promise(() => {}));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(1500);
    const evidence = usePresence.getState().map.duncan.devices?.[0].evidence[0];
    expect(evidence?.registration_origin).toBeUndefined();
    expect(evidence?.post_office?.name).toBe("Mac office");
    expect(usePresence.getState().map.duncan.online).toBe(true);
  } finally {
    stop();
  }
});

it("refreshes online status within two seconds of discovery", async () => {
  getPresence
    .mockResolvedValueOnce({ bob: { online: false, last_seen_secs: 31 } })
    .mockResolvedValueOnce({ bob: { online: true, last_seen_secs: 0 } });
  const stop = usePresence.getState().start();
  try {
    await vi.waitFor(() =>
      expect(usePresence.getState().map.bob).toBeDefined(),
    );
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().map.bob.online).toBe(true);
  } finally {
    stop();
  }
});

it("keeps unchanged records stable and retains missing peers only as offline history", async () => {
  getPresence
    .mockResolvedValueOnce({ a: { online: true, last_seen_secs: 0 } })
    .mockResolvedValueOnce({
      a: { online: true, last_seen_secs: 0 },
      b: { online: false, last_seen_secs: 10 },
    })
    .mockResolvedValueOnce({ a: { online: true, last_seen_secs: 0 } });
  const stop = usePresence.getState().start();
  try {
    await vi.waitFor(() => expect(usePresence.getState().map.a).toBeDefined());
    const first = usePresence.getState().map.a;
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().map.a).toBe(first);
    expect(usePresence.getState().map.b).toBeDefined();
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().map.a).toBe(first);
    expect(usePresence.getState().map.b).toMatchObject({
      online: false,
      last_seen_secs: 12,
      devices: [],
    });
  } finally {
    stop();
  }
});

it("compares a renewed presence row once and expires it from the new observation", async () => {
  getPresence.mockResolvedValue({
    bob: {
      online: true,
      last_seen_secs: 0,
      devices: [
        {
          user_id: "device",
          evidence: [
            { source: "local", last_seen_secs: 0, expires_in_secs: 1 },
          ],
        },
      ],
    },
    group: { online: false, last_seen_secs: null, member_keys: ["bob"] },
  });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const first = usePresence.getState();
    expect(first.map.group.online_count).toBe(1);
    await vi.advanceTimersByTimeAsync(500);
    const serialize = vi.spyOn(JSON, "stringify");
    try {
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(
        serialize.mock.calls.filter(([value]) => value === first.map.bob)
          .length,
      ).toBeLessThanOrEqual(1);
    } finally {
      serialize.mockRestore();
    }
    expect(getPresence).toHaveBeenCalledTimes(2);
    expect(usePresence.getState()).toBe(first);
    await vi.advanceTimersByTimeAsync(500);
    expect(usePresence.getState()).toBe(first);
    await vi.advanceTimersByTimeAsync(500);
    expect(usePresence.getState().map.bob.online).toBe(false);
    expect(usePresence.getState().map.group.online_count).toBe(0);
    expect(first.map.bob.online).toBe(true);
    expect(first.map.group.online_count).toBe(1);
  } finally {
    stop();
  }
});

it("keeps a quiet recovery tick silent while continuing to refresh", async () => {
  getPresence.mockResolvedValue({
    bob: { online: false, last_seen_secs: null },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const changed = vi.fn();
    const unsubscribe = usePresence.subscribe(changed);
    try {
      await vi.advanceTimersByTimeAsync(4000);
      expect(getPresence).toHaveBeenCalledTimes(3);
      expect(changed).not.toHaveBeenCalled();
    } finally {
      unsubscribe();
    }
  } finally {
    stop();
  }
});

it("clears a failed observation even when the recovered map is still empty", async () => {
  getPresence.mockRejectedValueOnce(new Error("offline")).mockResolvedValue({});
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const failed = usePresence.getState();
    expect(failed.unavailable).toBe(true);
    expect(failed.failure?.kind).toBe("request");
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map).toBe(failed.map);
    expect(usePresence.getState().unavailable).toBe(false);
    expect(usePresence.getState().failure).toBeNull();
  } finally {
    stop();
  }
});

it("ignores a late poll after the account changes", async () => {
  let finish!: (snapshot: Record<string, unknown>) => void;
  getPresence.mockReturnValue(new Promise((resolve) => (finish = resolve)));
  const stop = usePresence.getState().start();
  useAuth.setState({ generation: 2 });
  finish({ a: { online: true, last_seen_secs: 0 } });
  await Promise.resolve();
  expect(usePresence.getState().map).toEqual({});
  stop();
});

it("does not let an older poll overwrite a newer presence snapshot", async () => {
  const pending: Array<(snapshot: Record<string, unknown>) => void> = [];
  getPresence.mockImplementation(
    () => new Promise((resolve) => pending.push(resolve)),
  );
  const stop = usePresence.getState().start();
  try {
    expect(pending).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(pending).toHaveLength(2);
    pending[1]({ bob: { online: true, last_seen_secs: 0 } });
    await Promise.resolve();
    pending[0]({ bob: { online: false, last_seen_secs: 60 } });
    await Promise.resolve();
    expect(usePresence.getState().map.bob.online).toBe(true);
  } finally {
    stop();
  }
});

it("keeps recent history secondary to the offline primary state", () => {
  expect(presenceStatus({ online: true, last_seen_secs: null })).toBe("online");
  expect(presenceStatus({ online: false, last_seen_secs: 299 })).toBe(
    "offline",
  );
  expect(presenceStatus({ online: false, last_seen_secs: 300 })).toBe(
    "offline",
  );
  expect(presenceStatus({ online: false, last_seen_secs: null })).toBe(
    "offline",
  );
});

it("expires each source during failed refreshes, updates group counts, and recovers normally", async () => {
  const snapshot: PresenceMap = {
    bob: {
      online: true,
      last_seen_secs: 0,
      devices: [
        {
          user_id: "b",
          evidence: [
            { source: "directory", last_seen_secs: 40, expires_in_secs: 4 },
            { source: "routed", last_seen_secs: 0, expires_in_secs: 8 },
          ],
        },
      ],
    },
    group: {
      online: false,
      last_seen_secs: null,
      member_count: 1,
      online_count: 1,
      member_keys: ["bob"],
    },
  };
  getPresence
    .mockResolvedValueOnce(snapshot)
    .mockRejectedValue(new Error("IPC offline"));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(4000);
    expect(usePresence.getState().unavailable).toBe(true);
    expect(usePresence.getState().failure).toEqual({
      kind: "request",
      message: "IPC offline",
    });
    expect(usePresence.getState().map.bob.online).toBe(true);
    expect(usePresence.getState().map.bob.devices?.[0].evidence).toHaveLength(
      1,
    );
    await vi.advanceTimersByTimeAsync(4000);
    expect(usePresence.getState().map.bob.online).toBe(false);
    expect(usePresence.getState().map.bob.last_seen_secs).toBe(8);
    expect(usePresence.getState().map.group.online_count).toBe(0);
    getPresence.mockResolvedValue(snapshot);
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().unavailable).toBe(false);
    expect(usePresence.getState().failure).toBeNull();
    expect(usePresence.getState().map.bob.online).toBe(true);
    expect(usePresence.getState().map.group.online_count).toBe(1);
  } finally {
    stop();
  }
});

it("does not treat a failed or malformed refresh as a successful empty snapshot", async () => {
  getPresence
    .mockResolvedValueOnce({ bob: { online: true, last_seen_secs: 2 } })
    .mockResolvedValueOnce(null);
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().unavailable).toBe(true);
    expect(usePresence.getState().failure).toEqual({ kind: "invalid" });
    expect(usePresence.getState().map.bob.online).toBe(true);
    expect(usePresence.getState().map.bob.last_seen_secs).toBe(4);
  } finally {
    stop();
  }
});

it("invalidates in-flight work on clear, stop and replacement polling sessions", async () => {
  const pending: Array<(snapshot: Record<string, unknown>) => void> = [];
  getPresence.mockImplementation(
    () => new Promise((resolve) => pending.push(resolve)),
  );
  const stopOld = usePresence.getState().start();
  usePresence.getState().clear();
  const stopNew = usePresence.getState().start();
  pending[1]({ bob: { online: true, last_seen_secs: 0 } });
  await Promise.resolve();
  pending[0]({ other: { online: true, last_seen_secs: 0 } });
  await Promise.resolve();
  expect(Object.keys(usePresence.getState().map)).toEqual(["bob"]);
  stopOld();
  stopNew();
});

it("bounds stalled overlapping polls and marks timeout without freezing evidence", async () => {
  getPresence
    .mockResolvedValueOnce({ bob: { online: true, last_seen_secs: 0 } })
    .mockImplementation(() => new Promise(() => {}));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(32000);
    // Expired watchdogs release frontend slots; the IPC adapter bounds native work.
    expect(getPresence.mock.calls.length).toBeGreaterThan(3);
    expect(getPresence.mock.calls.length).toBeLessThanOrEqual(9);
    expect(usePresence.getState().unavailable).toBe(true);
    expect(usePresence.getState().failure).toEqual({ kind: "timeout" });
    expect(usePresence.getState().map.bob.online).toBe(false);
  } finally {
    stop();
  }
});

it("keeps a newer failure authoritative over an older successful response", async () => {
  const pending: Array<{
    resolve: (value: unknown) => void;
    reject: (error: Error) => void;
  }> = [];
  getPresence.mockImplementation(
    () => new Promise((resolve, reject) => pending.push({ resolve, reject })),
  );
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(2000);
    pending[1].reject(new Error("failed"));
    await Promise.resolve();
    pending[0].resolve({ bob: { online: true, last_seen_secs: 0 } });
    await Promise.resolve();
    expect(usePresence.getState().unavailable).toBe(true);
    expect(usePresence.getState().failure).toEqual({
      kind: "request",
      message: "failed",
    });
    expect(usePresence.getState().map).toEqual({});
  } finally {
    stop();
  }
});

it("expires compatibility snapshots within the twenty-second logout budget", () => {
  expect(
    agePresence({ bob: { online: true, last_seen_secs: 0 } }, 20).bob.online,
  ).toBe(false);
});

it("shows reconnecting after fresh evidence expires and offline at the fixed 60-second bound", () => {
  const snapshot: PresenceMap = {
    bob: {
      online: true,
      last_seen_secs: 0,
      reconnect_expires_in_secs: 60,
      devices: [
        {
          user_id: "bob-device",
          evidence: [
            { source: "routed", last_seen_secs: 0, expires_in_secs: 15 },
          ],
        },
      ],
    },
  };
  expect(presenceStatus(agePresence(snapshot, 14).bob)).toBe("online");
  const expired = agePresence(snapshot, 15).bob;
  expect(expired.online).toBe(false);
  expect(presenceStatus(expired)).toBe("reconnecting");
  expect(presenceStatus(agePresence(snapshot, 59).bob)).toBe("reconnecting");
  expect(presenceStatus(agePresence(snapshot, 60).bob)).toBe("offline");
  expect(presenceStatus(agePresence({ bob: expired }, 45).bob)).toBe("offline");
});

it("ends reconnecting immediately on an authoritative withdrawal and restores online on fresh evidence", async () => {
  getPresence.mockResolvedValue({
    bob: { online: false, last_seen_secs: 17, reconnect_expires_in_secs: 13 },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    getPresence.mockResolvedValue({});
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
    getPresence.mockResolvedValue({
      bob: { online: true, last_seen_secs: 0, reconnect_expires_in_secs: 30 },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("online");
  } finally {
    stop();
  }
});

it("never extends reconnecting on failed refreshes or counts it as a known-online group member", async () => {
  getPresence
    .mockResolvedValueOnce({
      bob: { online: false, last_seen_secs: 20, reconnect_expires_in_secs: 10 },
      group: {
        online: false,
        last_seen_secs: null,
        member_count: 1,
        online_count: 0,
        member_keys: ["bob"],
      },
    })
    .mockRejectedValue(new Error("network unavailable"));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(6000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    expect(usePresence.getState().map.group.online_count).toBe(0);
    await vi.advanceTimersByTimeAsync(4000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
  } finally {
    stop();
  }
});

it("excludes self and groups from the reconnecting shell state", () => {
  const recovering = {
    online: false,
    last_seen_secs: 16,
    reconnect_expires_in_secs: 14,
  };
  expect(hasReconnectingPresence({ self: recovering }, "self")).toBe(false);
  expect(
    hasReconnectingPresence({ group: { ...recovering, member_keys: ["bob"] } }),
  ).toBe(false);
  expect(hasReconnectingPresence({ bob: recovering }, "self")).toBe(true);
});

it("expires reconnecting at its exact deadline between regular poll ticks", async () => {
  getPresence
    .mockResolvedValueOnce({
      bob: { online: false, last_seen_secs: 29, reconnect_expires_in_secs: 1 },
    })
    .mockRejectedValue(new Error("unavailable"));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(1000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
  } finally {
    stop();
  }
});

it("does not add subsecond IPC latency to the reconnect deadline", async () => {
  let finish!: (snapshot: Record<string, unknown>) => void;
  getPresence.mockImplementation(
    () => new Promise((resolve) => (finish = resolve)),
  );
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(800);
    finish({
      bob: { online: false, last_seen_secs: 29, reconnect_expires_in_secs: 1 },
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(200);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
  } finally {
    stop();
  }
});

it("waits for five seconds of sustained fresh presence after a reconnect without delaying first discovery", async () => {
  getPresence.mockResolvedValue({
    bob: { online: false, last_seen_secs: 35, reconnect_expires_in_secs: 25 },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    getPresence.mockResolvedValue({
      bob: {
        online: true,
        last_seen_secs: 0,
        reconnect_expires_in_secs: 60,
        devices: [
          {
            user_id: "bob-device",
            evidence: [
              { source: "routed", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
        ],
      },
      group: {
        online: false,
        last_seen_secs: null,
        member_keys: ["bob"],
        member_count: 1,
        online_count: 1,
      },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    expect(usePresence.getState().map.group.online_count).toBe(0);
    await vi.advanceTimersByTimeAsync(4000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("online");
    expect(usePresence.getState().map.group.online_count).toBe(1);
  } finally {
    stop();
  }
});

it("does not count failed refreshes as a stable recovery and still honors withdrawal", async () => {
  const recovering = {
    bob: { online: false, last_seen_secs: 35, reconnect_expires_in_secs: 25 },
  };
  getPresence.mockResolvedValue(recovering);
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    getPresence.mockResolvedValue({
      bob: { online: true, last_seen_secs: 0, reconnect_expires_in_secs: 60 },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    getPresence.mockRejectedValue(new Error("IPC unavailable"));
    await vi.advanceTimersByTimeAsync(6000);
    getPresence.mockResolvedValue({
      bob: { online: true, last_seen_secs: 0, reconnect_expires_in_secs: 60 },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    getPresence.mockResolvedValue({});
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
  } finally {
    stop();
  }
});

it("does not treat repeated polls of one old public observation as a stable recovery", async () => {
  getPresence.mockResolvedValue({
    bob: { online: false, last_seen_secs: 35, reconnect_expires_in_secs: 25 },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const observedAt = performance.now() + 2000;
    getPresence.mockImplementation(async () => {
      const age = Math.max(0, (performance.now() - observedAt) / 1000);
      return {
        bob: {
          online: true,
          last_seen_secs: age,
          reconnect_expires_in_secs: 60 - age,
        },
      };
    });
    await vi.advanceTimersByTimeAsync(8000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("reconnecting");
    getPresence.mockResolvedValue({
      bob: { online: true, last_seen_secs: 0, reconnect_expires_in_secs: 60 },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("online");
  } finally {
    stop();
  }
});

it.each([
  ["en", 3599, "Offline · Seen by this client 59m ago"],
  ["en", 3659, "Offline · Seen by this client 1h ago"],
  ["en", 3660, "Offline · Seen by this client 1h 1m ago"],
  ["en", 4980, "Offline · Seen by this client 1h 23m ago"],
  ["en", 7380, "Offline · Seen by this client 2h 3m ago"],
  ["zh-Hans", 4980, "离线 · 本机 1 小时 23 分钟前发现"],
] as const)(
  "formats %s last seen at %i seconds",
  async (language, seconds, label) => {
    await i18nReady;
    await prepareAccountLanguage(language);
    expect(
      presenceLabel(
        { online: false, last_seen_secs: seconds },
        i18n.getFixedT(language),
      ),
    ).toBe(label);
  },
);

it("keeps a latency-tolerant peer online with a weak label instead of re-entering recovery", async () => {
  getPresence.mockResolvedValue({
    bob: {
      online: true,
      connection_weak: true,
      last_seen_secs: 20,
      reconnect_expires_in_secs: 40,
      devices: [
        {
          user_id: "bob",
          evidence: [
            { source: "routed", last_seen_secs: 20, expires_in_secs: 40 },
          ],
        },
      ],
    },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    await vi.advanceTimersByTimeAsync(4000);
    expect(usePresence.getState().map.bob.online).toBe(true);
    expect(hasReconnectingPresence(usePresence.getState().map)).toBe(false);
    expect(
      presenceLabel(
        usePresence.getState().map.bob,
        ((key: string) => key) as never,
      ),
    ).toBe("presence.onlineWeak");
  } finally {
    stop();
  }
});

it("keeps weak quality steady until thirty seconds of healthy renewed observations", async () => {
  getPresence.mockResolvedValue({
    bob: {
      online: true,
      connection_weak: true,
      last_seen_secs: 35,
      reconnect_expires_in_secs: 25,
    },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    getPresence.mockResolvedValue({
      bob: {
        online: true,
        connection_weak: false,
        last_seen_secs: 0,
        reconnect_expires_in_secs: 60,
      },
    });
    await vi.advanceTimersByTimeAsync(28000);
    expect(usePresence.getState().map.bob.online).toBe(true);
    expect(usePresence.getState().map.bob.connection_weak).toBe(true);
    await vi.advanceTimersByTimeAsync(4000);
    expect(usePresence.getState().map.bob.connection_weak).toBe(false);
  } finally {
    stop();
  }
});

it("ages cross-network online tolerance independently of expired device evidence", () => {
  const snapshot = {
    bob: {
      online: true,
      connection_weak: false,
      last_seen_secs: 0,
      online_expires_in_secs: 120,
      reconnect_expires_in_secs: 120,
      devices: [
        {
          user_id: "bob-device",
          evidence: [
            {
              source: "routed" as const,
              last_seen_secs: 0,
              expires_in_secs: 15,
            },
          ],
        },
      ],
    },
    group: {
      online: false,
      last_seen_secs: null,
      member_keys: ["bob"],
      member_count: 1,
      online_count: 1,
    },
  };
  const tolerated = agePresence(snapshot, 119);
  expect(tolerated.bob.online).toBe(true);
  expect(tolerated.bob.connection_weak).toBe(true);
  expect(tolerated.bob.devices).toEqual([]);
  expect(tolerated.group.online_count).toBe(1);
  const expired = agePresence(snapshot, 120);
  expect(expired.bob.online).toBe(false);
  expect(expired.group.online_count).toBe(0);
});

it("expires cross-network tolerance exactly during IPC failure without extending the observation", async () => {
  getPresence
    .mockResolvedValueOnce({
      bob: {
        online: true,
        connection_weak: true,
        last_seen_secs: 119,
        online_expires_in_secs: 1,
        reconnect_expires_in_secs: 1,
        devices: [],
      },
    })
    .mockRejectedValue(new Error("IPC unavailable"));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.bob.online).toBe(true);
    await vi.advanceTimersByTimeAsync(999);
    expect(usePresence.getState().map.bob.online).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(usePresence.getState().map.bob.online).toBe(false);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("offline");
  } finally {
    stop();
  }
});

it("recovers after two presence IPCs remain unresolved past their deadlines", async () => {
  const releases: Array<(snapshot: Record<string, unknown>) => void> = [];
  getPresence
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockResolvedValue({ bob: { online: true, last_seen_secs: 0 } });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(14000);
    expect(usePresence.getState().map.bob?.online).toBe(true);
  } finally {
    stop();
    releases.forEach((resolve) => resolve({}));
  }
});

it("retains one push invalidation while both presence reads are occupied", async () => {
  const releases: Array<(snapshot: Record<string, unknown>) => void> = [];
  getPresence
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockResolvedValue({ bob: { online: true, last_seen_secs: 0 } });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    for (let i = 0; i < 8; i++)
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
    expect(getPresence).toHaveBeenCalledTimes(2);
    releases[0]({ bob: { online: false, last_seen_secs: 30 } });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(3);
    expect(usePresence.getState().map.bob.online).toBe(true);
    releases[1]({ bob: { online: false, last_seen_secs: 30 } });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(3);
    expect(usePresence.getState().map.bob.online).toBe(true);
  } finally {
    stop();
    releases.forEach((resolve) => resolve({}));
  }
});

it("does not retry a failed presence push follow-up without another invalidation", async () => {
  const releases: Array<(snapshot: Record<string, unknown>) => void> = [];
  getPresence
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockImplementationOnce(
      () => new Promise((resolve) => releases.push(resolve)),
    )
    .mockRejectedValue(new Error("read unavailable"));
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    releases[0]({});
    await vi.advanceTimersByTimeAsync(0);
    releases[1]({});
    await vi.advanceTimersByTimeAsync(5000);
    expect(getPresence).toHaveBeenCalledTimes(3);
  } finally {
    stop();
    releases.forEach((resolve) => resolve({}));
  }
});

it.each([
  [new Error("snapshot read failed"), "snapshot read failed"],
  [
    { kind: "internal", message: "discovery unavailable" },
    "discovery unavailable",
  ],
  ["IPC disconnected", "IPC disconnected"],
])(
  "retains the actual refresh rejection for diagnostics: %s",
  async (error, message) => {
    getPresence.mockRejectedValue(error);
    const stop = usePresence.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      expect(usePresence.getState().failure).toEqual({
        kind: "request",
        message,
      });
    } finally {
      stop();
    }
    expect(usePresence.getState().failure).toBeNull();
  },
);

it("clears diagnostic failures on replacement and ignores a retired owner's rejection", async () => {
  let rejectOld!: (error: Error) => void;
  getPresence
    .mockRejectedValueOnce(new Error("discovery stopped"))
    .mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectOld = reject;
        }),
    )
    .mockResolvedValue({});
  const stopOld = usePresence.getState().start();
  await vi.advanceTimersByTimeAsync(2000);
  expect(usePresence.getState().failure).not.toBeNull();
  useAuth.setState({ generation: 2 });
  const stopNew = usePresence.getState().start();
  try {
    expect(usePresence.getState().failure).toBeNull();
    rejectOld(new Error("retired failure"));
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().failure).toBeNull();
    expect(usePresence.getState().unavailable).toBe(false);
  } finally {
    stopOld();
    stopNew();
  }
});

it("fresh local observations clear a previous routed weak hint immediately", async () => {
  getPresence.mockResolvedValue({
    bob: {
      online: true,
      connection_weak: true,
      last_seen_secs: 20,
      online_expires_in_secs: 100,
      reconnect_expires_in_secs: 100,
      devices: [],
    },
  });
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.bob.connection_weak).toBe(true);
    getPresence.mockResolvedValue({
      bob: {
        online: true,
        connection_weak: false,
        last_seen_secs: 0,
        online_expires_in_secs: 120,
        reconnect_expires_in_secs: 120,
        devices: [
          {
            user_id: "bob-local",
            evidence: [
              { source: "local", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
        ],
      },
    });
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().map.bob.connection_weak).toBe(false);
    expect(presenceStatus(usePresence.getState().map.bob)).toBe("online");
  } finally {
    stop();
  }
});

it("a fresh local path outranks a weak routed hint but only while local evidence is fresh", () => {
  const snapshot: PresenceMap = {
    bob: {
      online: true,
      connection_weak: true,
      last_seen_secs: 0,
      online_expires_in_secs: 120,
      reconnect_expires_in_secs: 120,
      devices: [
        {
          user_id: "bob",
          evidence: [
            { source: "local", last_seen_secs: 0, expires_in_secs: 15 },
            { source: "routed", last_seen_secs: 20, expires_in_secs: 40 },
          ],
        },
      ],
    },
  };
  expect(agePresence(snapshot, 14).bob.connection_weak).toBe(false);
  expect(agePresence(snapshot, 15).bob.connection_weak).toBe(true);
});

it("fresh current-device evidence keeps the local account in group counts without a routed weak hint", () => {
  const snapshot: PresenceMap = {
    self: {
      online: true,
      connection_weak: true,
      last_seen_secs: 0,
      online_expires_in_secs: 15,
      reconnect_expires_in_secs: 15,
      devices: [
        {
          user_id: "current-device",
          evidence: [
            { source: "self", last_seen_secs: 0, expires_in_secs: 15 },
          ],
        },
      ],
    },
    group: {
      online: false,
      last_seen_secs: null,
      member_keys: ["self"],
      member_count: 1,
      online_count: 1,
    },
  };
  const fresh = agePresence(snapshot, 0);
  expect(fresh.self.online).toBe(true);
  expect(fresh.self.connection_weak).toBe(false);
  expect(fresh.group.online_count).toBe(1);
  expect(agePresence(snapshot, 14).group.online_count).toBe(1);
  expect(agePresence(snapshot, 15).group.online_count).toBe(0);
});

it("uses native pushes and a long recovery interval for a quiet modern host", async () => {
  getPresence.mockResolvedValue({});
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(60_000);
    expect(getPresence).toHaveBeenCalledOnce();
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(2);
  } finally {
    stop();
    setPushStateSupport(null);
  }
});

it("retains delta group metadata, recomputes counts, and honors full withdrawal", async () => {
  getPresence
    .mockResolvedValueOnce({
      people: { a: { online: true, last_seen_secs: 0 } },
      groups: {
        g: {
          online: false,
          last_seen_secs: null,
          member_keys: ["a"],
          member_count: 1,
        },
      },
      groups_revision: "a".repeat(64),
    })
    .mockResolvedValueOnce({
      people: { a: { online: false, last_seen_secs: 1 } },
      groups_revision: "a".repeat(64),
    })
    .mockResolvedValueOnce({
      people: {},
      groups: {},
      groups_revision: "b".repeat(64),
    });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.g.online_count).toBe(1);
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.g.online_count).toBe(0);
    expect(getPresence).toHaveBeenLastCalledWith("a".repeat(64));
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.g).toBeUndefined();
  } finally {
    stop();
  }
});

it("counts retained group members once per roster result and once at expiry", async () => {
  const revision = "a".repeat(64);
  const keys = Array.from({ length: 256 }, (_, i) => `member-${i}`);
  let visits = 0;
  const members = new Proxy(keys, {
    get(target, key, receiver) {
      // Equality checks serialize the row separately from counting its members.
      if (key === "toJSON") return () => target;
      if (typeof key === "string" && /^\d+$/.test(key)) visits++;
      return Reflect.get(target, key, receiver);
    },
  });
  const filter = vi.spyOn(members, "filter");
  getPresence.mockResolvedValue({
    people: {},
    groups: {
      team: { online: false, last_seen_secs: null, member_keys: members },
    },
    groups_revision: revision,
  });
  groupsIfChanged.mockResolvedValue({ unchanged: true });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const first = usePresence.getState().map.team;
    expect(first.online_count).toBe(0);
    visits = 0;
    filter.mockClear();
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: createRosterObservation("alice", async () => ({
        identity: { owner: "alice", account_id: "self", device_id: "device" },
        peers: [],
        people: {
          "member-1": {
            online: true,
            last_seen_secs: 0,
            online_expires_in_secs: 1,
          },
        },
      })),
    });
    await vi.advanceTimersByTimeAsync(0);
    const renewed = usePresence.getState().map.team;
    expect(renewed.online_count).toBe(1);
    expect(first.online_count).toBe(0);
    expect({ visits, filters: filter.mock.calls.length }).toEqual({
      visits: keys.length,
      filters: 0,
    });
    visits = 0;
    await vi.advanceTimersByTimeAsync(1000);
    expect(usePresence.getState().map.team.online_count).toBe(0);
    expect(renewed.online_count).toBe(1);
    expect(visits).toBe(keys.length);
    expect(filter).not.toHaveBeenCalled();
    expect(groupsIfChanged).toHaveBeenCalledExactlyOnceWith("alice", revision);
    expect(getPresence).toHaveBeenCalledOnce();
  } finally {
    filter.mockRestore();
    stop();
  }
});

it.each([true, false])(
  "late full withdrawal removes incomplete groups while retaining fresher people (replacement: %s)",
  async (replacement) => {
    const revision = "a".repeat(64);
    let complete!: (value: unknown) => void;
    getPresence
      .mockResolvedValueOnce({
        people: {},
        groups: { partial: { online: false, last_seen_secs: null } },
        groups_revision: revision,
      })
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            complete = resolve;
          }),
      )
      .mockResolvedValueOnce({
        people: {
          fresh: { online: true, last_seen_secs: 0, online_expires_in_secs: 2 },
        },
        groups_revision: revision,
      })
      .mockResolvedValue({ people: {}, groups_revision: "b".repeat(64) });
    setPushStateSupport("alice");
    const stop = usePresence.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      await vi.advanceTimersByTimeAsync(750);
      complete({
        people: {},
        groups: replacement
          ? {
              team: {
                online: false,
                last_seen_secs: null,
                member_keys: ["fresh", "absent"],
                online_count: 0,
              },
            }
          : {},
        groups_revision: "b".repeat(64),
      });
      await vi.advanceTimersByTimeAsync(0);
      expect(usePresence.getState().map.partial).toBeUndefined();
      expect(usePresence.getState().map.fresh.online).toBe(true);
      expect(usePresence.getState().map.team?.online_count).toBe(
        replacement ? 1 : undefined,
      );
      await vi.advanceTimersByTimeAsync(1249);
      expect(usePresence.getState().map.fresh.online).toBe(true);
      await vi.advanceTimersByTimeAsync(1);
      expect(usePresence.getState().map.fresh.online).toBe(false);
      expect(usePresence.getState().map.team?.online_count).toBe(
        replacement ? 0 : undefined,
      );
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(getPresence).toHaveBeenLastCalledWith("b".repeat(64));
    } finally {
      stop();
    }
  },
);

it("forces group repair on the sparse recovery refresh and rejects cancelled owners", async () => {
  let complete!: (value: unknown) => void;
  getPresence
    .mockResolvedValueOnce({
      people: {},
      groups: {},
      groups_revision: "a".repeat(64),
    })
    .mockImplementation(
      () =>
        new Promise((resolve) => {
          complete = resolve;
        }),
    );
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  await vi.advanceTimersByTimeAsync(0);
  await vi.advanceTimersByTimeAsync(300000);
  expect(getPresence).toHaveBeenLastCalledWith("");
  stop();
  complete({
    people: {},
    groups: { g: { online: false, last_seen_secs: null } },
    groups_revision: "b".repeat(64),
  });
  await vi.advanceTimersByTimeAsync(0);
  expect(usePresence.getState().map).toEqual({});
});

it("malformed incremental groups cannot mutate the retained projection", async () => {
  const revision = "a".repeat(64);
  getPresence
    .mockResolvedValueOnce({
      people: {},
      groups: { g: { online: false, last_seen_secs: null, member_keys: [] } },
      groups_revision: revision,
    })
    .mockResolvedValueOnce({
      people: null,
      groups: {},
      groups_revision: "b".repeat(64),
    })
    .mockResolvedValueOnce({ people: {}, groups_revision: revision });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().failure).toEqual({ kind: "invalid" });
    expect(usePresence.getState().map.g).toBeDefined();
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenLastCalledWith(revision);
    expect(usePresence.getState().map.g).toBeDefined();
  } finally {
    stop();
  }
});

it("queues one forced repair behind two admitted reads without retrying failures", async () => {
  vi.stubGlobal("window", new EventTarget());
  const revision = "a".repeat(64);
  let release!: (value: unknown) => void;
  getPresence
    .mockResolvedValueOnce({
      people: {},
      groups: {},
      groups_revision: revision,
    })
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    )
    .mockImplementationOnce(() => new Promise(() => {}))
    .mockRejectedValue(new Error("offline"));
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(3);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(3);
    release({ people: {}, groups_revision: revision });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(4);
    expect(getPresence).toHaveBeenLastCalledWith("");
    await vi.advanceTimersByTimeAsync(1000);
    expect(getPresence).toHaveBeenCalledTimes(4);
  } finally {
    stop();
    vi.unstubAllGlobals();
  }
});

it.each([
  { people: {}, groups: { bad: null } },
  { people: { bad: { online: "false", last_seen_secs: null } }, groups: {} },
  {
    people: {
      bad: {
        online: false,
        last_seen_secs: null,
        devices: [{ user_id: "device", evidence: [null] }],
      },
    },
    groups: {},
  },
])(
  "does not acknowledge malformed payload entries before validating the whole delta: %j",
  async (malformed) => {
    const revision = "a".repeat(64);
    getPresence
      .mockResolvedValueOnce({
        people: {},
        groups: { g: { online: false, last_seen_secs: null, member_keys: [] } },
        groups_revision: revision,
      })
      .mockResolvedValueOnce({ ...malformed, groups_revision: "b".repeat(64) })
      .mockResolvedValueOnce({ people: {}, groups_revision: revision });
    setPushStateSupport("alice");
    const stop = usePresence.getState().start();
    try {
      await vi.advanceTimersByTimeAsync(0);
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(usePresence.getState().failure).toEqual({ kind: "invalid" });
      expect(usePresence.getState().map.g).toBeDefined();
      notifySyncInvalidation({ owner: "alice", kind: "roster" });
      await vi.advanceTimersByTimeAsync(0);
      expect(getPresence).toHaveBeenLastCalledWith(revision);
      expect(usePresence.getState().failure).toBeNull();
      expect(usePresence.getState().map.g).toBeDefined();
    } finally {
      stop();
    }
  },
);

it("an older omitted-groups reply cannot roll back a newer full revision", async () => {
  const revision = "a".repeat(64);
  let release!: (value: unknown) => void;
  getPresence
    .mockResolvedValueOnce({
      people: {},
      groups: {},
      groups_revision: revision,
    })
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    )
    .mockResolvedValueOnce({
      people: {},
      groups: {
        newer: { online: false, last_seen_secs: null, member_keys: [] },
      },
      groups_revision: "b".repeat(64),
    })
    .mockResolvedValue({ people: {}, groups_revision: "b".repeat(64) });
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    release({ people: {}, groups_revision: revision });
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenLastCalledWith("b".repeat(64));
    expect(usePresence.getState().map.newer).toBeDefined();
  } finally {
    stop();
  }
});

it("ignores pure sync status while preserving roster and document presence wakes", async () => {
  getPresence.mockResolvedValue({});
  setPushStateSupport("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    const baseline = getPresence.mock.calls.length;
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "sync_status",
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(getPresence).toHaveBeenCalledTimes(baseline);
    for (const change of [
      { owner: "alice", kind: "roster" as const },
      { owner: "alice", kind: "state" as const, scope: "documents" as const },
      { owner: "alice", kind: "state" as const },
    ]) {
      notifySyncInvalidation(change);
      await vi.advanceTimersByTimeAsync(0);
    }
    expect(getPresence).toHaveBeenCalledTimes(baseline + 3);
  } finally {
    stop();
  }
});

it("ages a shared roster ticket from its original start and retains applied groups", async () => {
  const revision = "a".repeat(64);
  getPresence.mockResolvedValue({
    people: {},
    groups: {
      team: {
        online: false,
        last_seen_secs: null,
        member_keys: ["friend"],
        member_count: 1,
      },
    },
    groups_revision: revision,
  });
  groupsIfChanged.mockResolvedValue({ unchanged: true });
  const ticket = createRosterObservation("alice", async () => ({
    identity: { owner: "alice", account_id: "self", device_id: "device" },
    peers: [],
    people: {
      friend: { online: true, last_seen_secs: 0, online_expires_in_secs: 15 },
    },
  }));
  await ticket.read("alice");
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(16000);
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket,
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.friend.online).toBe(false);
    expect(usePresence.getState().map.team.member_count).toBe(1);
    expect(groupsIfChanged).toHaveBeenCalledWith("alice", revision);
  } finally {
    stop();
  }
});

it("uses changed group response people instead of an older ticket snapshot", async () => {
  getPresence.mockResolvedValue({
    people: {},
    groups: { old: { online: false, last_seen_secs: null } },
    groups_revision: "a".repeat(64),
  });
  groupsIfChanged.mockResolvedValue({
    people: {
      fresh: { online: true, last_seen_secs: 0, online_expires_in_secs: 15 },
    },
    groups: {
      new: {
        online: false,
        last_seen_secs: null,
        member_count: 0,
        member_keys: [],
      },
    },
    groups_revision: "b".repeat(64),
  });
  const ticket = createRosterObservation("alice", async () => ({
    identity: { owner: "alice", account_id: "self", device_id: "device" },
    peers: [],
    people: { stale: { online: true, last_seen_secs: 0 } },
  }));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket,
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.fresh.online).toBe(true);
    expect(usePresence.getState().map.stale).toBeUndefined();
    expect(usePresence.getState().map.old).toBeUndefined();
    expect(usePresence.getState().map.new.member_count).toBe(0);
  } finally {
    stop();
  }
});

it("coalesces busy roster heartbeats to the latest lazy ticket", async () => {
  let finishStartup!: (value: PresenceMap) => void;
  let finishGroup!: (value: unknown) => void;
  getPresence.mockReturnValue(
    new Promise((resolve) => {
      finishStartup = resolve;
    }),
  );
  groupsIfChanged
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finishGroup = resolve;
      }),
    )
    .mockResolvedValue({ unchanged: true });
  const reads: number[] = [];
  const ticket = (id: number) =>
    createRosterObservation("alice", async () => {
      reads.push(id);
      return {
        identity: { owner: "alice", account_id: "self", device_id: "device" },
        peers: [],
        people: {},
      };
    });
  const stop = usePresence.getState().start();
  try {
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket(1),
    });
    await vi.advanceTimersByTimeAsync(0);
    for (let n = 2; n <= 1000; n++)
      notifySyncInvalidation({
        owner: "alice",
        kind: "roster",
        rosterObservation: ticket(n),
      });
    expect(reads).toEqual([1]);
    expect(groupsIfChanged).toHaveBeenCalledTimes(1);
    finishGroup({ people: {}, groups: {}, groups_revision: "a".repeat(64) });
    await vi.advanceTimersByTimeAsync(0);
    expect(reads).toEqual([1, 1000]);
    expect(groupsIfChanged).toHaveBeenLastCalledWith("alice", "a".repeat(64));
  } finally {
    stop();
    finishStartup({});
    await vi.advanceTimersByTimeAsync(0);
  }
});

it("does not start queued ticket or group work after its presence consumer is cancelled", async () => {
  const releases: ((value: PresenceMap) => void)[] = [];
  getPresence.mockImplementation(
    () =>
      new Promise((resolve) => {
        releases.push(resolve);
      }),
  );
  const read = vi.fn(async () => ({
    identity: { owner: "alice", account_id: "self", device_id: "device" },
    peers: [],
    people: {},
  }));
  const stop = usePresence.getState().start();
  notifySyncInvalidation({ owner: "alice", kind: "state" });
  notifySyncInvalidation({
    owner: "alice",
    kind: "roster",
    rosterObservation: createRosterObservation("alice", read),
  });
  stop();
  for (const release of releases) release({});
  await vi.advanceTimersByTimeAsync(0);
  expect(read).not.toHaveBeenCalled();
  expect(groupsIfChanged).not.toHaveBeenCalled();
});

it("keeps the newest applied groups and revision when an older unchanged ticket completes", async () => {
  getPresence.mockResolvedValue({
    people: {},
    groups: { old: { online: false, last_seen_secs: null, member_count: 0 } },
    groups_revision: "a".repeat(64),
  });
  let finishOld!: (value: { unchanged: true }) => void;
  groupsIfChanged
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finishOld = resolve;
      }),
    )
    .mockResolvedValueOnce({
      people: {},
      groups: { new: { online: false, last_seen_secs: null, member_count: 0 } },
      groups_revision: "b".repeat(64),
    })
    .mockResolvedValue({ unchanged: true });
  const ticket = () =>
    createRosterObservation("alice", async () => ({
      identity: { owner: "alice", account_id: "self", device_id: "device" },
      peers: [],
      people: {},
    }));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket(),
    });
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket(),
    });
    await vi.advanceTimersByTimeAsync(0);
    finishOld({ unchanged: true });
    await vi.advanceTimersByTimeAsync(0);
    notifySyncInvalidation({
      owner: "alice",
      kind: "roster",
      rosterObservation: ticket(),
    });
    await vi.advanceTimersByTimeAsync(0);
    expect(groupsIfChanged).toHaveBeenLastCalledWith("alice", "b".repeat(64));
    expect(usePresence.getState().map.new.member_count).toBe(0);
    expect(usePresence.getState().map.old).toBeUndefined();
  } finally {
    stop();
  }
});

it("restores only offline observation age after restart and isolates local accounts", async () => {
  const data = new Map<string, string>();
  vi.stubGlobal("localStorage", {
    getItem: (key: string) => data.get(key) ?? null,
    setItem: (key: string, value: string) => data.set(key, value),
    removeItem: (key: string) => data.delete(key),
  });
  const native = new Map<string, [string, number][]>();
  observations.mockImplementation(async ({ account, operation }) => {
    if (operation.kind === "load") return native.get(account) ?? null;
    if (operation.kind === "import" || operation.kind === "observe") {
      native.set(account, operation.rows);
      return operation.rows;
    }
    native.set(
      account,
      (native.get(account) ?? []).filter(([id]) => id !== operation.id),
    );
    return null;
  });
  const contact = "a".repeat(32);
  const self = "b".repeat(32);
  const contacts = () => [{ account_id: contact, device_count: 1, names: [] }];
  const scope = { account: self, contacts };
  getPresence
    .mockResolvedValueOnce({
      [contact]: { online: true, last_seen_secs: 12 },
    })
    .mockResolvedValue({});
  let stop = usePresence.getState().start(scope);
  try {
    await vi.advanceTimersByTimeAsync(0);
    expect(native.get(self)?.[0]?.[0]).toBe(contact);
    expect(data.size).toBe(0);
    await vi.advanceTimersByTimeAsync(2000);
    expect(usePresence.getState().map[contact].online).toBe(false);
    stop();
    vi.setSystemTime(Date.now() + 3_600_000);
    stop = usePresence.getState().start({ ...scope, account: "c".repeat(32) });
    expect(usePresence.getState().map[contact]).toBeUndefined();
    stop();
    stop = usePresence.getState().start(scope);
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map[contact]).toMatchObject({
      online: false,
      devices: [],
      last_seen_secs: 3614,
    });
    // Native delete_contact has already reclaimed this observation.
    native.set(self, []);
    forgetContactLastSeen("alice", self, contact);
    stop();
    stop = usePresence.getState().start(scope);
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map[contact]).toBeUndefined();
  } finally {
    stop();
    vi.unstubAllGlobals();
  }
});

it("preserves malformed legacy data and retries a failed native checkpoint", async () => {
  const self = "b".repeat(32),
    contact = "a".repeat(32);
  const getItem = vi.fn().mockReturnValueOnce("bad json").mockReturnValue(null);
  const removeItem = vi.fn();
  vi.stubGlobal("localStorage", { getItem, removeItem });
  let attempts = 0;
  observations.mockImplementation(async ({ operation }) => {
    if (operation.kind === "load") return null;
    if (operation.kind === "import") return [];
    if (++attempts === 1) throw new Error("disk full");
    return null;
  });
  try {
    const journal = openContactLastSeen("alice", self);
    await expect(journal.load()).rejects.toThrow();
    expect(removeItem).not.toHaveBeenCalled();
    for (const [id, at] of [
      [self, 100],
      ["bad", 100],
      [contact, 0],
    ] as const)
      expect(journal.observe(id, at)).toBe(false);
    expect(journal.observe(contact, 100)).toBe(true);
    await expect(journal.checkpoint(100, true)).rejects.toThrow("disk full");
    await journal.checkpoint(160, false);
    expect(attempts).toBe(2);
    expect(journal.observe(contact, 90)).toBe(false);
    journal.observe(contact, 161);
    await journal.checkpoint(161, false);
    expect(attempts).toBe(2);
    await journal.checkpoint(220, false);
    expect(observations.mock.lastCall![0].operation.rows).toEqual([
      [contact, 161],
    ]);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("reclaims the least recently updated timestamp at the history limit", () => {
  vi.stubGlobal("localStorage", { getItem: () => null });
  try {
    const journal = openContactLastSeen("alice", "a".repeat(32));
    const id = (i: number) => i.toString(16).padStart(32, "0");
    for (let i = 0; i < 1024; i++) journal.observe(id(i), 1);
    journal.observe(id(0), 2);
    journal.observe(id(1024), 3);
    expect(journal.entries.size).toBe(1024);
    expect(journal.entries.has(id(1))).toBe(false);
    expect(journal.entries.get(id(0))).toBe(2);
    expect(journal.entries.get(id(1024))).toBe(3);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("imports the scoped last-seen rows once and keeps observations made during hydration", async () => {
  const account = "e".repeat(32),
    contact = "a".repeat(32);
  const old = JSON.stringify([[account, 4], [contact, 9], ["bad", 3], false]);
  vi.stubGlobal("localStorage", { getItem: () => old, removeItem: vi.fn() });
  observations
    .mockReset()
    .mockResolvedValueOnce(null)
    .mockImplementationOnce(async ({ operation }) => operation.rows);
  try {
    const journal = openContactLastSeen("alice", account);
    journal.observe(contact, 20);
    await journal.load();
    expect(journal.entries.get(contact)).toBe(20);
    expect(observations).toHaveBeenCalledWith({
      owner: "alice",
      account,
      operation: { kind: "import", rows: [[contact, 9]] },
    });
    await journal.load();
    expect(observations).toHaveBeenCalledTimes(2);
  } finally {
    vi.unstubAllGlobals();
  }
});

it.each(["x".repeat(65537), "{}", JSON.stringify(Array(1025).fill([]))])(
  "retains out-of-budget or malformed legacy observations",
  async (encoded) => {
    const removeItem = vi.fn();
    vi.stubGlobal("localStorage", { getItem: () => encoded, removeItem });
    observations.mockReset().mockResolvedValueOnce(null);
    try {
      await expect(
        openContactLastSeen("alice", "b".repeat(32)).load(),
      ).rejects.toThrow();
      expect(removeItem).not.toHaveBeenCalled();
      expect(observations).toHaveBeenCalledTimes(1);
    } finally {
      vi.unstubAllGlobals();
    }
  },
);

it("retiring an account during a read does not import or publish its rows", async () => {
  let active = true;
  observations.mockReset().mockImplementation(async () => {
    active = false;
    return null;
  });
  const journal = openContactLastSeen("alice", "b".repeat(32), () => active);
  journal.observe("c".repeat(32), 1);
  await journal.checkpoint(30, true);
  expect(observations).toHaveBeenCalledTimes(1);
});

it("keeps updates arriving behind an outstanding checkpoint for the next flush", async () => {
  const account = "b".repeat(32),
    contact = "d".repeat(32);
  const journal = openContactLastSeen("alice", account);
  observations
    .mockReset()
    .mockResolvedValueOnce([[contact, 200]])
    .mockImplementationOnce(async () => {
      journal.observe(contact, 400);
      expect(journal.checkpoint(400, true)).toBeUndefined();
    })
    .mockResolvedValueOnce(null);
  journal.observe(contact, 100);
  await journal.load();
  expect(journal.entries.get(contact)).toBe(200);
  await journal.checkpoint(200, true);
  await journal.checkpoint(400, true);
  expect(observations.mock.lastCall![0].operation.rows).toEqual([
    [contact, 400],
  ]);
});

it("discards stale native rows when deletion overtakes a load reply", async () => {
  const contact = "c".repeat(32);
  const journal = openContactLastSeen("alice", "a".repeat(32));
  observations
    .mockReset()
    .mockImplementationOnce(async () => {
      journal.forget(contact);
      return [[contact, 200]];
    })
    .mockResolvedValueOnce([]);
  await journal.load();
  expect(journal.entries.has(contact)).toBe(false);
  expect(observations).toHaveBeenCalledTimes(2);
});

it("publishes the first second past ten minutes during IPC silence without another read", async () => {
  getPresence
    .mockResolvedValueOnce({ bob: { online: false, last_seen_secs: 600 } })
    .mockReturnValue(new Promise(() => {}));
  const stop = usePresence.getState().start();
  try {
    await vi.advanceTimersByTimeAsync(999);
    expect(usePresence.getState().map.bob.last_seen_secs).toBe(600);
    await vi.advanceTimersByTimeAsync(1);
    expect(usePresence.getState().map.bob.last_seen_secs).toBe(601);
    expect(getPresence).toHaveBeenCalledTimes(1);
  } finally {
    stop();
  }
});

it("persists returning siblings outside the device panel without renewing offline or self rows", async () => {
  const account = "a".repeat(32),
    sibling = "b".repeat(32),
    self = "c".repeat(32),
    offline = "d".repeat(32);
  const now = Math.floor(Date.now() / 1000);
  const saved = new Map([
    [sibling, now - 300000],
    [offline, now - 300000],
  ]);
  const writes: [string, number][][] = [];
  observations.mockReset().mockImplementation(async ({ operation }) => {
    if (operation.kind !== "devices") return [];
    if (operation.rows.length) writes.push(operation.rows);
    for (const [id, at] of operation.rows) saved.set(id, at);
    return [...saved];
  });
  getPresence
    .mockResolvedValueOnce({
      [account]: {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: self,
            evidence: [
              { source: "self", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
          {
            user_id: sibling,
            evidence: [
              {
                source: "authenticated",
                last_seen_secs: 3,
                expires_in_secs: 12,
              },
            ],
          },
          {
            user_id: offline,
            evidence: [
              { source: "local", last_seen_secs: 30, expires_in_secs: 0 },
            ],
          },
        ],
      },
    })
    .mockResolvedValue({});
  const scope = { account, contacts: () => [] };
  let stop = usePresence.getState().start(scope);
  try {
    await vi.advanceTimersByTimeAsync(4000);
    expect(writes).toEqual([[[sibling, now - 3]]]);
    stop();
    expect(usePresence.getState().deviceHistory).toBeUndefined();
    stop = usePresence.getState().start(scope);
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().deviceHistory?.entries).toEqual(
      new Map([
        [sibling, now - 3],
        [offline, now - 300000],
      ]),
    );
    expect(writes).toHaveLength(1);
  } finally {
    stop();
  }
});

it("retries unavailable device history on existing refreshes and retires stale replies", async () => {
  const publish = vi.fn();
  let current = true;
  const history = openDeviceLastSeen(
    "alice",
    "a".repeat(32),
    () => current,
    publish,
  );
  observations
    .mockReset()
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValueOnce([["b".repeat(32), 10]]);
  history.checkpoint(100);
  await vi.advanceTimersByTimeAsync(0);
  history.observe([], 159, 0);
  expect(publish).not.toHaveBeenCalled();
  expect(observations).toHaveBeenCalledTimes(1);
  history.observe([], 160, 0);
  await vi.advanceTimersByTimeAsync(0);
  expect(publish).toHaveBeenCalledWith(new Map([["b".repeat(32), 10]]));
  observations.mockImplementationOnce(async () => {
    current = false;
    return [];
  });
  history.ensureRoster(["c".repeat(32)]);
  await vi.advanceTimersByTimeAsync(0);
  expect(observations).toHaveBeenCalledTimes(3);
  expect(publish).toHaveBeenCalledTimes(1);
});

it("refreshes only missing siblings in the current owner's roster", async () => {
  const account = "a".repeat(32),
    known = "b".repeat(32),
    added = "c".repeat(32);
  const devices = vi
    .fn()
    .mockResolvedValueOnce([[known, 15]])
    .mockResolvedValueOnce([
      [known, 15],
      [added, 42],
    ]);
  observations
    .mockReset()
    .mockImplementation(async ({ operation }) =>
      operation.kind === "devices" ? devices() : [],
    );
  getPresence.mockResolvedValue({});
  const stop = usePresence.getState().start({ account, contacts: () => [] });
  try {
    await vi.advanceTimersByTimeAsync(0);
    ensureDeviceHistory("other", account, [added]);
    ensureDeviceHistory("alice", "f".repeat(32), [added]);
    ensureDeviceHistory("alice", account, [known]);
    await vi.advanceTimersByTimeAsync(0);
    expect(devices).toHaveBeenCalledTimes(1);
    ensureDeviceHistory("alice", account, [known, added]);
    await vi.advanceTimersByTimeAsync(0);
    expect(devices).toHaveBeenCalledTimes(2);
    expect(usePresence.getState().deviceHistory?.entries.get(added)).toBe(42);
  } finally {
    stop();
  }
});

it("skips invalid, duplicate and older device evidence without checkpoint churn", async () => {
  const account = "a".repeat(32),
    id = "b".repeat(32);
  const publish = vi.fn();
  const history = openDeviceLastSeen("alice", account, () => true, publish);
  observations.mockReset().mockResolvedValue([[id, 100]]);
  history.checkpoint(100);
  await vi.advanceTimersByTimeAsync(0);
  const evidence = [
    { source: "local" as const, last_seen_secs: 0, expires_in_secs: 15 },
  ];
  history.observe(
    [
      { user_id: account, evidence },
      { user_id: "invalid", evidence },
    ],
    160,
    0,
  );
  history.observe([{ user_id: id, evidence }], 100, 0);
  history.observe([{ user_id: id, evidence }], 101, 2);
  history.checkpoint(170);
  await vi.advanceTimersByTimeAsync(0);
  expect(observations).toHaveBeenCalledTimes(1);
  expect(publish).toHaveBeenCalledExactlyOnceWith(new Map([[id, 100]]));
});

it.each(["same", "insert", "failure", "timeout"] as const)(
  "keeps the contact layout stable across foreground recovery until %s",
  async (outcome) => {
    const { selectContactGroups, conversationList } =
      await import("@/features/chat/sidebar/conversationList");
    const page = Object.assign(new EventTarget(), {
      visibilityState: "visible",
    });
    vi.stubGlobal("document", page);
    vi.stubGlobal("window", new EventTarget());
    setPushStateSupport("alice");
    const ids = ["d", "r", "c", "a", "b"];
    const { accountRows } = conversationList(
      ids.map((account_id) => ({
        account_id,
        names: [account_id],
        device_count: 1,
      })),
      [],
      {},
      i18n.getFixedT("en"),
    );
    const select = selectContactGroups(accountRows);
    const online = {
      online: true,
      last_seen_secs: 0,
      online_expires_in_secs: 15,
    };
    const offline = { online: false, last_seen_secs: 900 };
    const first = { r: online, c: online, d: offline, a: offline, b: offline };
    let resolve!: (result: PresenceMap) => void;
    let reject!: (error: Error) => void;
    getPresence.mockResolvedValueOnce(first).mockImplementationOnce(
      () =>
        new Promise<PresenceMap>((ok, fail) => {
          resolve = ok;
          reject = fail;
        }),
    );
    const stop = usePresence.getState().start();
    await vi.advanceTimersByTimeAsync(0);
    const groups = () => select(usePresence.getState());
    const initial = groups();
    const seen = new Set([initial]);
    const unsubscribe = usePresence.subscribe(() => seen.add(groups()));
    try {
      expect(initial.folded).toHaveLength(3);
      page.visibilityState = "hidden";
      page.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(620_000);
      expect(usePresence.getState().map.r.online).toBe(false);
      page.visibilityState = "visible";
      page.dispatchEvent(new Event("visibilitychange"));
      window.dispatchEvent(new Event("focus"));
      await vi.advanceTimersByTimeAsync(80);
      expect(getPresence).toHaveBeenCalledTimes(2);
      expect(groups()).toBe(initial);
      if (outcome === "failure") reject(new Error("offline"));
      else if (outcome === "timeout") await vi.advanceTimersByTimeAsync(420);
      else resolve(outcome === "same" ? first : { ...first, d: online });
      await vi.advanceTimersByTimeAsync(0);
      expect(groups().folded).toHaveLength(
        outcome === "same" ? 3 : outcome === "insert" ? 2 : 5,
      );
      expect(seen.size).toBe(outcome === "same" ? 1 : 2);
      if (outcome === "timeout") {
        resolve(first);
        await vi.advanceTimersByTimeAsync(0);
        expect(groups().folded).toHaveLength(3);
      }
    } finally {
      unsubscribe();
      stop();
      vi.unstubAllGlobals();
    }
  },
);

it("keeps a focus-only repair ahead of older reads and retires the layout with its owner", async () => {
  vi.stubGlobal("window", new EventTarget());
  setPushStateSupport("alice");
  const first = {
    r: { online: true, last_seen_secs: 0, online_expires_in_secs: 15 },
  };
  let older!: (result: PresenceMap) => void;
  let repair!: (result: PresenceMap) => void;
  getPresence
    .mockResolvedValueOnce(first)
    .mockImplementationOnce(
      () =>
        new Promise<PresenceMap>((resolve) => {
          older = resolve;
        }),
    )
    .mockImplementationOnce(
      () =>
        new Promise<PresenceMap>((resolve) => {
          repair = resolve;
        }),
    );
  const stop = usePresence.getState().start();
  const now = vi.spyOn(performance, "now");
  try {
    await vi.advanceTimersByTimeAsync(0);
    const original = usePresence.getState().map;
    notifySyncInvalidation({ owner: "alice", kind: "roster" });
    await vi.advanceTimersByTimeAsync(0);
    // A suspended renderer resumes on focus before overdue timers have run.
    now.mockReturnValue(performance.now() + 620_000);
    window.dispatchEvent(new Event("focus"));
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map.r.online).toBe(false);
    older({});
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().contactLayout).toBe(original);
    stop();
    repair(first);
    await vi.advanceTimersByTimeAsync(0);
    expect(usePresence.getState().map).toEqual({});
    expect(usePresence.getState().contactLayout).toBeUndefined();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    now.mockRestore();
    stop();
    vi.unstubAllGlobals();
  }
});
