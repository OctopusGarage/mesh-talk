import { afterEach, expect, it, vi } from "vitest";
import {
  restoreReceptionSnapshot,
  saveReceptionSnapshot,
  type ReceptionSnapshot,
} from "./receptionSnapshot";
import type { ReceptionScope } from "./types";
const scope: ReceptionScope = {
  owner: "local",
  account_id: "account",
  device_id: "device",
  runtime_id: "session:ticket",
};
const state: ReceptionSnapshot = {
  cursor: {
    epoch: "0123456789abcdef0123456789abcdef",
    sequence: "18446744073709551615",
  },
  ledger: {
    "account:peer": { id: { seen: false, late: true, mentioned: true } },
  },
  overflowUnread: { "account:old": 3 },
  unread: { "account:peer": 1, "account:old": 3 },
  pendingUnknownUnread: { device: 2 },
  historyFullBaselines: ["account:peer"],
  reception: {
    "channel:team": {
      phase: "waiting",
      received: 3,
      batchId: "batch",
      processing: false,
    },
  },
};
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
afterEach(() => {
  vi.unstubAllGlobals();
  invoke.mockReset();
});
it("uses backend state even when the legacy WebView copy is stale", async () => {
  const removeItem = vi.fn();
  vi.stubGlobal("localStorage", { removeItem });
  invoke.mockResolvedValue(JSON.stringify(state));
  expect(await restoreReceptionSnapshot(scope)).toEqual(state);
  expect(invoke).toHaveBeenCalledWith("load_reception_snapshot", { scope });
  expect(removeItem).toHaveBeenCalledWith(
    "mesh-talk-reception-commit-v1:local:account:device",
  );
});
it("migrates the exact owner snapshot only after a successful disk commit", async () => {
  const removeItem = vi.fn();
  const encoded = JSON.stringify(state);
  vi.stubGlobal("localStorage", { getItem: () => encoded, removeItem });
  invoke
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("disk full"));
  await expect(restoreReceptionSnapshot(scope)).rejects.toThrow("disk full");
  expect(removeItem).not.toHaveBeenCalled();
  invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(undefined);
  expect(await restoreReceptionSnapshot(scope)).toEqual(state);
  expect(invoke).toHaveBeenLastCalledWith("save_reception_snapshot", {
    scope,
    encoded,
  });
  expect(removeItem).toHaveBeenCalledWith(
    "mesh-talk-reception-commit-v1:local:account:device",
  );
});
it("distinguishes missing, oversized and corrupted snapshots", async () => {
  invoke
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("{broken")
    .mockResolvedValueOnce("x".repeat(8_000_001));
  vi.stubGlobal("localStorage", { getItem: () => null });
  expect(await restoreReceptionSnapshot(scope)).toBeNull();
  await expect(restoreReceptionSnapshot(scope)).rejects.toThrow();
  await expect(restoreReceptionSnapshot(scope)).rejects.toThrow("budget");
  expect(() =>
    saveReceptionSnapshot(scope, {
      ...state,
      pendingUnknownUnread: { ["x".repeat(201)]: 1 },
    }),
  ).toThrow();
  invoke.mockResolvedValueOnce("{}");
  await expect(restoreReceptionSnapshot(scope)).rejects.toThrow("invalid");
});

it.each([
  { suppressed: "true" },
  { wallClock: "1" },
  { expiresAtMs: null },
  { receivedVia: null },
  { receivedVia: "other" },
  { receivedVia: "member", arrivalKind: ["live"] },
  { messageAliases: null },
  { mentioned: 1 },
  { receivedAt: "1" },
])("rejects invalid ledger metadata before calling native save", (fields) => {
  const encoded = {
    ...state,
    ledger: { peer: { row: { seen: true, late: false, ...fields } } },
  };
  expect(() =>
    saveReceptionSnapshot(scope, encoded as ReceptionSnapshot),
  ).toThrow("invalid");
  expect(invoke).not.toHaveBeenCalled();
});
it("restores complete ledger metadata when the browser cleanup is unavailable", async () => {
  const value = {
    ...state,
    ledger: {
      peer: {
        row: {
          seen: true,
          late: false,
          suppressed: true,
          expiresAtMs: 5000,
          receivedAt: 10,
          receivedVia: "linked_device",
          arrivalKind: "history_sync",
          messageAliases: ["other"],
        },
      },
    },
  };
  invoke.mockResolvedValue(JSON.stringify(value));
  vi.stubGlobal("localStorage", {
    removeItem() {
      throw new Error("disabled");
    },
  });
  expect(await restoreReceptionSnapshot(scope)).toEqual(value);
});
