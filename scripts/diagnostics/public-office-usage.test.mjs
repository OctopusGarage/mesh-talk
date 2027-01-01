import test from "node:test";
import assert from "node:assert/strict";
import { report } from "./public-office-usage.mjs";

function data(prefix, writes) {
  return {
    [prefix + "Workers"]: [
      {
        dimensions: { httpResponseStatus: 200 },
        sum: { requests: 12, errors: 0 },
      },
    ],
    [prefix + "Objects"]: [
      { dimensions: { type: "fetch" }, sum: { requests: 2, errors: 0 } },
      {
        dimensions: { type: "hibernation" },
        sum: { requests: 100, errors: 0 },
      },
    ],
    [prefix + "Storage"]: [
      {
        sum: {
          duration: 0.001,
          rowsRead: 100,
          rowsWritten: writes,
          exceededCpuErrors: 0,
          exceededMemoryErrors: 0,
          fatalInternalErrors: 0,
        },
      },
    ],
  };
}

function run(rows, time = "12:00:59", errors = []) {
  return report({
    account: "ab".repeat(16),
    token: "private",
    now: Date.parse("2026-12-30T" + time + "Z"),
    request: async (url, options) => {
      assert.equal(url, "https://api.cloudflare.com/client/v4/graphql");
      assert.equal(options.redirect, "error");
      assert.doesNotMatch(options.body, /private/);
      return Response.json({ data: { viewer: { accounts: [rows] } }, errors });
    },
  });
}

test("projects only remaining UTC hours, weights hibernation and reports pressure separately", async () => {
  const rows = { ...data("today", 20_000), ...data("recent", 5_000) };
  const result = await run(rows);
  assert.equal(result.budget.estimatedObjectRequests.used, 7);
  assert.equal(result.budget.rowsWritten.projection, 80_000);
  assert.deepEqual(result.warnings, ["rowsWritten"]);
  assert.equal(result.reset, "2026-12-31T00:00:00.000Z");
  assert.doesNotMatch(JSON.stringify(result), /private|abababab/);
  rows.recentWorkers[0].dimensions.httpResponseStatus = 503;
  assert.deepEqual((await run(rows)).warnings, ["rowsWritten", "unavailable"]);
});

test("do not invent zero usage or project from a partial reset minute", async () => {
  const rows = data("today", 100);
  assert.equal(
    (await run(rows, "00:05:00")).budget.rowsWritten.projection,
    null,
  );
  await assert.rejects(run(rows, "00:00:59"), /completed minute/);
  await assert.rejects(run(rows), /Missing/);
  await assert.rejects(run(rows, "00:05:00", [{}]), /unavailable/);
  rows.todayStorage[0].sum.rowsRead = null;
  await assert.rejects(run(rows, "00:05:00"), /Incomplete/);
});
