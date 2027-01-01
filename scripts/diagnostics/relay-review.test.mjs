import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { client, service } from "./relay-review.mjs";

const start =
  "unix_seconds=100 level=INFO operation=service_start state=listening";
const event = (sequence, state = "deferred", failures = 1, episode = 1) =>
  `unix_seconds=102 level=INFO operation=federation_sync state=${state} failures=${failures} elapsed_ms=10 class=transport episode=${episode} sequence=${sequence}`;

test("same-second restarts never close earlier failures; replay and delayed emission count once", () => {
  const [old, current] = service([
    start,
    event(1),
    start,
    event(3, "recovered", 7),
    event(1),
    event(2, "deferred", 5),
    event(2, "deferred", 5),
  ]);
  assert.equal(old.episodes[0].state, "deferred");
  assert.equal(current.episodes.length, 1);
  assert.equal(current.episodes[0].failures, 7);
  assert.equal(current.episodes[0].first, 1);
  assert.equal(current.invalid, 0);
  assert.deepEqual(current.gaps, []);
});

test("rotation, conflicts, loss and malformed transitions remain visible without leaking input", () => {
  const [run] = service([
    event(3, "recovered", 4).replace("transport", "private"),
    event(3),
    event(4).replace("episode=1", "episode=private"),
    "service log recovered: 8 records dropped",
    "operation=service_exit private",
  ]);
  assert.equal(run.start, null);
  assert.deepEqual(run.gaps, [[1, 2]]);
  assert.equal(run.invalid, 2);
  assert.equal(run.dropped, 8);
  assert.equal(run.exits, 1);
  assert.equal(run.episodes[0].first, 3);
  assert.ok(!JSON.stringify(run).includes("private"));
});

test("service capacity is per process, optional and limited to supported budgets", () => {
  const budget = (value) =>
    `unix_seconds=101 level=INFO operation=relay_budget indexed_mib=${value}`;
  const runs = service([
    start,
    budget(512),
    start,
    start,
    budget(1024),
    start,
    budget("private"),
    start,
    budget(512),
    budget(1024),
  ]);
  assert.deepEqual(
    runs.map((run) => [run.indexedMiB, run.invalid]),
    [
      [512, 0],
      [null, 0],
      [1024, 0],
      [null, 1],
      [null, 1],
    ],
  );
  assert.ok(!JSON.stringify(runs).includes("private"));
});

test("activity keeps pressure and expiry separate and only subtracts same-run snapshots", () => {
  const activity = (time, pressure) =>
    `unix_seconds=${time} level=INFO operation=relay_activity cumulative=true approximate=true appended=111 duplicate=2 rejected=3 unavailable=4 failed=5 fresh=6 reused=7 legacy=1 expired=8 pressure=${pressure} retired=9 private=42`;
  const [orphan, old, next, regression, malformed] = service([
    activity(95, 1),
    activity(99, 3),
    start,
    activity(400, 1),
    start,
    activity(400, 2),
    activity(4000, 21),
    start,
    activity(400, 2),
    activity(4000, 0),
    start,
    activity(400, "private"),
    activity(4000, 21),
  ]);
  for (const run of [orphan, old, regression, malformed]) {
    assert.equal(run.activity.delta, null);
  }
  assert.equal(old.activity.last.pressure, 1);
  assert.equal(next.activity.samples, 2);
  assert.equal(next.activity.delta.seconds, 3600);
  assert.equal(next.activity.delta.pressure, 19);
  assert.equal(next.activity.delta.expired, 0);
  assert.equal(next.activity.delta.retired, 0);
  assert.equal(regression.invalid, 1);
  assert.equal(malformed.invalid, 1);
  const [conflict] = service([start, activity(400, 2) + " pressure=3"]);
  assert.equal(conflict.invalid, 1);
  assert.equal(conflict.activity.first, null);
  assert.ok(!JSON.stringify(next).includes("private"));
});

test("a managed replacement preserves the running budget unless explicitly changed", () => {
  const budget = (value) =>
    `unix_seconds=101 level=INFO operation=relay_budget indexed_mib=${value}`;
  const help = (value) =>
    `private\r\n  --post-office\r\n      Run an office (indexed_mib=${value})\r\n`;
  const current = [start, budget(512), start, budget(1024)];
  const check = (lines, candidate, ...args) =>
    spawnSync(
      process.execPath,
      [
        fileURLToPath(new URL("./relay-review.mjs", import.meta.url)),
        "upgrade",
        ...args,
      ],
      {
        input: JSON.stringify({ service: lines.join("\n"), help: candidate }),
        encoding: "utf8",
      },
    );
  const same = check(current, help(1024));
  assert.equal(same.status, 0, same.stderr);
  assert.deepEqual(JSON.parse(same.stdout), {
    start: 100,
    runningMiB: 1024,
    expectedMiB: 1024,
    stagedMiB: 1024,
  });
  assert.equal(check(current, help(512), "512").status, 0);
  assert.equal(check([start, budget(512)], help(1024), "1024").status, 0);
  for (const result of [
    check(current, help(512)),
    check(current, help(1024), "512"),
    check(current, help(1024), "2048"),
    check(current, help("1024x")),
    check(current, help(1024) + help(512)),
    check(current, "private"),
    check([...current, start], help(1024)),
    check([budget(1024)], help(1024)),
    check([...current, "operation=service_exit"], help(1024)),
    check([...current, budget(1024)], help(1024), "1024"),
    check([start, budget(512) + " indexed_mib=1024"], help(1024)),
    check([start, budget("01024")], help(1024)),
    check([start, budget(1024).replace("101", "99")], help(1024)),
  ]) {
    assert.equal(result.status, 1);
    assert.equal(result.stdout, "");
    assert.doesNotMatch(result.stderr, /private/);
  }
});

test("federation keeps the original cause across retries and reads legacy classes", () => {
  for (const cause of [
    "capacity",
    "inventory_capacity",
    "mailbox_capacity",
    "state_changed",
    "stale_cursor",
    "conversation_retiring",
    "mailbox_unavailable",
    "no_progress",
    "resource_unavailable",
    "reuse_closed",
    "conditional_closed",
    "exchange_timeout",
  ]) {
    const [run] = service([
      start,
      event(1).replace("transport", cause),
      event(2, "recovered", 2),
    ]);
    assert.equal(run.episodes[0].initialClass, cause);
    assert.equal(run.episodes[0].class, "transport");
    assert.equal(run.episodes[0].failures, 2);
  }
});

test("federation store classes survive deferral and recovery without forwarding private fields", () => {
  for (const cause of [
    "admission_rejected",
    "missing_parents",
    "author_equivocation",
    "invalid_event",
    "event_too_large",
    "page_budget",
    "counter_exhausted",
    "incompatible_schema",
    "serialization",
    "invalid_store",
  ]) {
    const [run] = service([
      start,
      event(1).replace("transport", cause),
      event(2, "recovered").replace("transport", cause) + " reason=private_detail",
    ]);
    assert.equal(run.invalid, 0);
    assert.equal(run.episodes[0].initialClass, cause);
    assert.equal(run.episodes[0].class, cause);
    assert.equal(run.episodes[0].state, "recovered");
    assert.ok(!JSON.stringify(run).includes("private"));
  }
});

test("federation flags conflicting store classes and redacts unknown variants", () => {
  const [run] = service([
    start,
    event(1).replace("transport", "admission_rejected"),
    event(1).replace("transport", "missing_parents"),
    event(2, "recovered").replace("transport", "admission_rejected_private"),
  ]);
  assert.equal(run.invalid, 1);
  assert.equal(run.episodes[0].initialClass, "admission_rejected");
  assert.equal(run.episodes[0].class, "unknown");
  assert.ok(!JSON.stringify(run).includes("private"));
});

test("interleaved peers and operations have independent lifetimes", () => {
  const [run] = service([
    start,
    "post-office federation ready; software integrity not attested",
    event(1),
    event(2, "deferred", 1, 2).replace("federation_sync", "ingest_write"),
    event(3, "recovered"),
  ]);
  assert.equal(run.ready, true);
  assert.deepEqual(
    run.episodes.map((e) => e.state),
    ["recovered", "deferred"],
  );
});

test("desktop windows use exclusive local cutoff, sparse phases, duplicates and independent queue evidence", () => {
  const row = (t) =>
    `[2026-12-20][${t}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=7 drain_failed=1 drain_success=3 drain_timeout=1`;
  const report = client(
    [
      row("12:00:00"),
      row("12:00:30") + " drain_timeout_exchange=1",
      row("12:00:30") + " drain_timeout_exchange=1",
      row("12:02:00") + " drain_timeout_dial=1",
      "[2026-12-20][12:02:01] outbound TCP capacity wait exhausted queue=Ordinary wait_ms=123 private",
      row("12:02:30").split(" dropped")[0],
    ],
    "2026-12-20T12:00:00",
  );
  assert.equal(report.windows, 2);
  assert.equal(report.invalid, 1);
  assert.equal(report.duplicates, 1);
  assert.equal(report.gaps.length, 1);
  assert.equal(report.totals.drain_timeout_exchange, 1);
  assert.equal(report.totals.drain_timeout_dial, 1);
  assert.equal(report.totals.drain_success, 6);
  assert.equal(report.totals.dropped, 14);
  assert.equal(report.missingCpu, 2);
  assert.equal(report.ordinary, 1);
  assert.equal(report.exhausted, 1);
  assert.equal(report.maxWait, 123);
  assert.ok(!JSON.stringify(report).includes("private"));
});

test("sibling history stalls stay separate from mailbox exchange timeouts", () => {
  const { totals } = client([
    "[2026-12-20][13:45:11][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30008 skipped_windows=0 dropped=9 drain_failed=3 drain_success=0 drain_timeout=3 drain_timeout_history=1 drain_timeout_exchange=2",
  ]);
  assert.equal(totals.drain_timeout, 3);
  assert.equal(totals.drain_timeout_history, 1);
  assert.equal(totals.drain_timeout_exchange, 2);
  assert.equal(totals.drain_timeout_dial, 0);
});

test("client distinguishes watch scheduling from completed drains across sparse windows", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=0 drain_timeout=0 ${details}`;
  const { totals, windows } = client([
    row("12:00:30", "drain_source_wake=1 drain_dirty=2 drain_watch_changed=3 drain_delta=4 drain_watch_paced=1 drain_watch_covered=5"),
    row("12:01:00", "drain_watch_paced=2 drain_watch_covered=1 drain_watch_private=7 drain_watch_changed=6 drain_watch_revision=1 drain_watch_repeat=1 drain_watch_first_seen=1 drain_watch_rewind=1 drain_watch_epoch=1 drain_watch_store=1"),
    row("12:01:30", ""),
  ]);
  assert.equal(windows, 3);
  assert.equal(totals.drain_source_wake, 1);
  assert.equal(totals.drain_dirty, 2);
  assert.equal(totals.drain_watch_changed, 9);
  for (const reason of ["revision", "repeat", "first_seen", "rewind", "epoch", "store"]) {
    assert.equal(totals[`drain_watch_${reason}`], 1);
  }
  assert.equal(totals.drain_delta, 4);
  assert.equal(totals.drain_watch_paced, 3);
  assert.equal(totals.drain_watch_covered, 6);
  assert.equal(totals.drain_watch_private, undefined);
  assert.equal(totals.drain_success, 0);
  assert.equal(totals.drain_failed, 0);
});

test("distinguishes local control work from custody probes and uploads", () => {
  const { totals } = client([
    "[2026-12-20][12:00:30][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=8 drain_success=0 drain_timeout=5 drain_stall_control=1 drain_stall_control_have=2 drain_stall_control_have_send=1 drain_stall_control_recheck=1 drain_resource_control_upload=3",
  ]);
  assert.equal(totals.drain_stall_control, 1);
  assert.equal(totals.drain_stall_control_have, 2);
  assert.equal(totals.drain_stall_control_have_send, 1);
  assert.equal(totals.drain_stall_control_recheck, 1);
  assert.equal(totals.drain_resource_control_upload, 3);
  assert.equal(totals.drain_stall_control_upload, 0);
});

test("client separates profile scheduling causes from retained payload counts", () => {
  const row = (time, counters) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=0 drain_timeout=0 ${counters}`;
  const { totals, windows } = client([
    row("12:00:30", "profile_start=2 profile_revision=3 profile_binding=4 profile_policy=5 profile_reused=6"),
    row("12:01:00", "profile_revived=7 profile_endpoint=8 profile_relay=9 profile_pair_kept=10 profile_unknown=99"),
    row("12:01:30", "profile_endpoint=1 profile_relay_wakes=2 profile_scan_deferred=3 profile_scan_stale=4 profile_scan_headers=12 profile_scan_staged=10 profile_scan_dropped=8"),
  ]);
  assert.equal(windows, 3);
  assert.equal(totals.profile_start, 2);
  assert.equal(totals.profile_revision, 3);
  assert.equal(totals.profile_binding, 4);
  assert.equal(totals.profile_policy, 5);
  assert.equal(totals.profile_reused, 6);
  assert.equal(totals.profile_revived, 7);
  assert.equal(totals.profile_endpoint, 9);
  assert.equal(totals.profile_relay, 9);
  assert.equal(totals.profile_pair_kept, 10);
  assert.equal(totals.profile_relay_wakes, 2);
  assert.equal(totals.profile_scan_deferred, 3);
  assert.equal(totals.profile_scan_stale, 4);
  assert.equal(totals.profile_scan_headers, 12);
  assert.equal(totals.profile_scan_staged, 10);
  assert.equal(totals.profile_scan_dropped, 8);
  assert.equal(totals.profile_unknown, undefined);
});

test("client keeps only the documented inbound and consent removal counters", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=1 drain_success=2 drain_timeout=0 ${details}`;
  const { totals, windows } = client([
    row("12:00:30", "inbound_have=5 inbound_request=3 frames_have=2 frames_request=1 frames_probe=1 consent_pruned=9 inbound_unknown=42 frames_unknown=7"),
    row("12:01:00", "inbound_have=1 inbound_chunk=2 inbound_probe=4 frames_have=1 frames_chunk=1 frames_probe=1 consent_evicted=1"),
    row("12:01:30", "inbound_chunk=15 inbound_chunk_map=11 inbound_chunk_get=4 frames_chunk=3 frames_chunk_map=1 frames_chunk_get=2 profile_relay_wakes=2 profile_direct_kept=7"),
  ]);
  assert.equal(windows, 3);
  assert.equal(totals.inbound_have, 6);
  assert.equal(totals.inbound_request, 3);
  assert.equal(totals.inbound_chunk, 17);
  assert.equal(totals.inbound_chunk_map, 11);
  assert.equal(totals.inbound_chunk_get, 4);
  assert.equal(totals.inbound_probe, 4);
  assert.equal(totals.frames_have, 3);
  assert.equal(totals.frames_request, 1);
  assert.equal(totals.frames_chunk, 4);
  assert.equal(totals.frames_chunk_map, 1);
  assert.equal(totals.frames_chunk_get, 2);
  assert.equal(totals.profile_relay_wakes, 2);
  assert.equal(totals.profile_direct_kept, 7);
  assert.equal(totals.frames_probe, 2);
  assert.equal(totals.frames_unknown, undefined);
  assert.equal(totals.consent_pruned, 9);
  assert.equal(totals.consent_evicted, 1);
  assert.equal(totals.inbound_unknown, undefined);
  assert.equal(totals.drain_failed, 3);
  assert.equal(totals.drain_success, 6);
});

test("client counts skipped account relay targets across sparse mixed windows", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=1 drain_success=2 drain_timeout=0 ${details}`;
  const first = row("12:00:30", "fanout_account_prefix_skipped=3 fanout_account_private=42");
  const { totals, windows } = client([
    first,
    first,
    row("12:01:00", "fanout_account_deferred=1"),
    row("12:01:30", "fanout_account_prefix_skipped=5"),
  ]);
  assert.equal(windows, 3);
  assert.equal(totals.fanout_account_prefix_skipped, 8);
  assert.equal(totals.fanout_account_private, undefined);
  assert.equal(totals.drain_success, 6);
  assert.equal(totals.drain_failed, 3);
});

test("client keeps custody misses separate from pager activity and probe admissions", () => {
  const { totals } = client([
    "[2026-12-20][12:00:30][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=1 drain_timeout=0 probes=18 misses=15 miss_account=1 miss_control=2 miss_delivery=3 miss_profile=4 miss_private=12 pager_misses=700",
  ]);
  assert.equal(totals.probes, 18);
  assert.equal(totals.misses, 15);
  assert.equal(totals.miss_account, 1);
  assert.equal(totals.miss_control, 2);
  assert.equal(totals.miss_delivery, 3);
  assert.equal(totals.miss_profile, 4);
  assert.equal(totals.miss_private, undefined);
});

test("client separates account and replay progress from cursor admissions", () => {
  const { totals } = client([
    "[2026-12-20][12:00:30][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=1 drain_timeout=0 budget_cursor_empty=7 budget_cursor_kept=10 budget_cursor_reset=4 budget_reset_plan=1 budget_reset_stale=1 budget_reset_shared=1 budget_reset_reopen=1 budget_cursor_refreshed=2 budget_reset_private=5 budget_account_empty=2 budget_account_kept=8 budget_account_reset=3 budget_account_advanced=9 budget_account_finished=1 budget_replay_advanced=11 budget_replay_finished=2 budget_replay_private=13 budget_account_private=12",
  ]);
  assert.equal(totals.budget_cursor_empty, 7);
  assert.equal(totals.budget_cursor_kept, 10);
  assert.equal(totals.budget_cursor_reset, 4);
  assert.equal(totals.budget_reset_plan, 1);
  assert.equal(totals.budget_reset_stale, 1);
  assert.equal(totals.budget_reset_shared, 1);
  assert.equal(totals.budget_reset_reopen, 1);
  assert.equal(totals.budget_cursor_refreshed, 2);
  assert.equal(totals.budget_reset_private, undefined);
  assert.equal(totals.budget_account_empty, 2);
  assert.equal(totals.budget_account_kept, 8);
  assert.equal(totals.budget_account_reset, 3);
  assert.equal(totals.budget_account_advanced, 9);
  assert.equal(totals.budget_account_finished, 1);
  assert.equal(totals.budget_account_private, undefined);
  assert.equal(totals.budget_replay_advanced, 11);
  assert.equal(totals.budget_replay_finished, 2);
  assert.equal(totals.budget_replay_private, undefined);
});

test("client separates route wakes from completed receive passes", () => {
  const { totals } = client([
    desktop("12:00:30", "receive_route=3 receive_covered=2 receive_id=999"),
    desktop("12:01:00", "receive_repair=2 receive_covered=1 receive_partial=2"),
  ]);
  assert.equal(totals.receive_route, 3);
  assert.equal(totals.receive_repair, 2);
  assert.equal(totals.receive_covered, 3);
  assert.equal(totals.receive_partial, 2);
  assert.equal(totals.receive_id, undefined);
});

test("client distinguishes retained DM attempts from skips without including event IDs", () => {
  const { totals } = client([
    desktop("12:00:30", "dm_loaded=57 dm_unresolved=1 dm_receipt=2 dm_unopened=54 dm_id=999"),
    desktop("12:01:00", "dm_held=171 dm_receipt_held=132 dm_receipt_no_proof=3 dm_receipt_own=4 dm_receipt_rejected=5 dm_receipt_missing=6 dm_receipt_mismatch=7"),
    desktop("12:01:30", "probes=1"),
  ]);
  assert.equal(totals.dm_loaded, 57);
  assert.equal(totals.dm_unresolved, 1);
  assert.equal(totals.dm_receipt, 2);
  assert.equal(totals.dm_unopened, 54);
  assert.equal(totals.dm_held, 171);
  assert.equal(totals.dm_receipt_held, 132);
  assert.equal(totals.dm_receipt_no_proof, 3);
  assert.equal(totals.dm_receipt_own, 4);
  assert.equal(totals.dm_receipt_rejected, 5);
  assert.equal(totals.dm_receipt_missing, 6);
  assert.equal(totals.dm_receipt_mismatch, 7);
  assert.equal(totals.dm_id, undefined);
});

test("client keeps earlier DM probes out of totals and records only aggregate chunk replies", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=1 drain_timeout=0 ${details}`;
  const current = row(
    "12:00:30",
    "probes=11 probe_file=7 probe_file_dm=5 probe_file_dm_prior=4 probe_file_chunks=2 chunk_reply_absent=1 chunk_reply_empty=2 chunk_reply_available=3 chunk_reply_peer=98 probe_file_id=65",
  );
  const { windows, totals } = client([
    current,
    current,
    row("12:01:00", "probes=4 probe_file=3 probe_file_dm=2 probe_file_group=1"),
  ]);
  assert.equal(windows, 2);
  assert.equal(totals.probes, 15);
  assert.equal(totals.probe_file, 10);
  assert.equal(totals.probe_file_dm, 7);
  assert.equal(totals.probe_file_dm_prior, 4);
  assert.equal(totals.probe_file_chunks, 2);
  assert.equal(totals.probe_file_group, 1);
  assert.equal(totals.chunk_reply_absent, 1);
  assert.equal(totals.chunk_reply_empty, 2);
  assert.equal(totals.chunk_reply_available, 3);
  assert.equal(totals.chunk_reply_peer, undefined);
  assert.equal(totals.probe_file_id, undefined);
});

test("client keeps file clear causes and the overlapping retained cursor count", () => {
  const { totals } = client([
    "[2026-12-20][12:00:30][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=1 drain_timeout=0 file_history_cleared=8 file_clear_store=2 file_clear_epoch=1 file_clear_first_seen=1 file_clear_upper=1 file_clear_revision=1 file_clear_reset=1 file_clear_cursor=1 file_clear_kept=1 file_clear_unknown=99",
  ]);
  assert.equal(totals.file_history_cleared, 8);
  assert.equal(totals.file_clear_store, 2);
  for (const key of ["epoch", "first_seen", "upper", "revision", "reset", "cursor", "kept"]) {
    assert.equal(totals[`file_clear_${key}`], 1);
  }
  assert.equal(totals.file_clear_unknown, undefined);
});

test("successful windows retain concurrent failures and allowlisted phase evidence", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=4 drain_failed=2 drain_success=1 drain_timeout=1 ${details}`;
  const first = row(
    "12:00:30",
    "drain_timeout_exchange=1 drain_stall_turn=1 drain_transport=1 drain_stall_private=1",
  );
  const { totals } = client([
    first,
    first,
    row("12:01:00", "drain_resource=1 drain_resource_lease=1 drain_lease_active=1 drain_transport=1"),
  ]);
  assert.equal(totals.drain_success, 2);
  assert.equal(totals.drain_failed, 4);
  assert.equal(totals.drain_stall_turn, 1);
  assert.equal(totals.drain_transport, 2);
  assert.equal(totals.drain_resource_lease, 1);
  assert.equal(totals.drain_lease_active, 1);
  assert.equal(totals.drain_lease_locked, 0);
  assert.equal(totals.drain_lease_deadline, 0);
  assert.equal(totals.drain_resource, 1);
  assert.equal(totals.drain_stall_lease, 0);
  assert.ok(!Object.hasOwn(totals, "drain_stall_private"));
});

test("mailbox transport phases preserve older totals and discard unknown labels", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=4 drain_success=1 drain_timeout=0 ${details}`;
  const current = row(
    "12:01:00",
    "drain_transport=4 drain_transport_dial=1 drain_transport_history=1 drain_transport_control_have=2 drain_transport_private=9",
  );
  const { totals } = client([
    row("12:00:30", "drain_transport=3"),
    current,
    current,
  ]);
  assert.equal(totals.drain_transport, 7);
  assert.equal(totals.drain_transport_dial, 1);
  assert.equal(totals.drain_transport_history, 1);
  assert.equal(totals.drain_transport_control_have, 2);
  assert.equal(totals.drain_transport_control_have_send, 0);
  assert.ok(!Object.hasOwn(totals, "drain_transport_private"));
});

test("group failures keep legacy totals distinct from phase and retry evidence", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=0 drain_timeout=0 ${details}`;
  const current = row(
    "12:01:00",
    "group_transport_failed=6 group_dial_timeout=1 group_dial_io=2 group_exchange_failed=3 group_attempt_timeout=4 group_wait_forward=1 group_wait_finish=3 group_probe_retry=1 group_dial_busy=5 group_dial_deferred=7",
  );
  const { totals } = client([
    row("12:00:30", "group_transport_failed=2"),
    current,
    current,
  ]);
  assert.equal(totals.group_transport_failed, 8);
  assert.equal(totals.group_dial_timeout, 1);
  assert.equal(totals.group_dial_io, 2);
  assert.equal(totals.group_exchange_failed, 3);
  assert.equal(totals.group_attempt_timeout, 4);
  assert.equal(totals.group_wait_forward, 1);
  assert.equal(totals.group_wait_finish, 3);
  assert.equal(totals.group_wait_dial, 0);
  assert.equal(totals.group_probe_retry, 1);
  assert.equal(totals.group_dial_busy, 5);
  assert.equal(totals.group_dial_deferred, 7);
});

const desktop = (time, details) =>
  `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 cpu_ms=300 skipped_windows=0 window_ms=30000 sql=[calls=40 rows=0 pages=0 us=45 max_us=9] overflow=0 dropped=0 drain_failed=0 drain_success=1 drain_timeout=0 ipc=0 history_checks=3 db_mailbox=[calls=30 rows=0 pages=0 us=35 max_us=8 wait_us=0 wait_max_us=0] db_other=[calls=10 rows=0 pages=0 us=10 max_us=9 wait_us=0 wait_max_us=0] ${details}`;

test("desktop review preserves the historical dial outcomes emitted by the host", () => {
  const source = readFileSync(new URL(
    "../../crates/mesh-talk-core/src/storage/work_summary.rs", import.meta.url,
  ), "utf8");
  const labels = [...source.matchAll(/\(Activity::Historical\w+,\s*"([a-z_]+)"\)/g)]
    .map(([, label]) => `historical_${label}`);
  assert.ok(labels.includes("historical_connect_failed"));
  const row = desktop("12:00:30", labels.map((key, i) => `${key}=${i + 1}`).join(" "));
  const { totals, duplicates } = client([
    row, row,
    desktop("12:01:00", "historical_skipped=50 historical_private=72 slow_hold=[historical_success=88]"),
  ]);
  assert.equal(duplicates, 1);
  assert.equal(totals.historical_private, undefined);
  for (const [i, key] of labels.entries())
    assert.equal(totals[key], i + 1 + (key === "historical_skipped" ? 50 : 0), key);
});

test("client counts phone history work without exposing unrelated directory fields", () => {
  const { totals } = client([
    desktop("12:00:30", "phone_pages=1 phone_batches=3 phone_keys=384 phone_lookups=2 phone_samples=1"),
    desktop("12:01:00", "phone_pages=2 phone_deferred=2 phone_changed=1 phone_expired=1 phone_retries=1 phone_device=12"),
  ]);
  assert.equal(totals.phone_pages, 3);
  assert.equal(totals.phone_keys, 384);
  assert.equal(totals.phone_samples, 1);
  assert.equal(totals.phone_capped, 0);
  assert.equal(totals.phone_device, undefined);
});

test("client retains additive host counters and separates partial progress from completion", () => {
  const source = readFileSync(new URL(
    "../../crates/mesh-talk-core/src/storage/work_summary.rs", import.meta.url,
  ), "utf8");
  // Keep log input on a fixed allowlist. Read the emitter only in this test.
  const sparse = source.match(/for \(label, count\) in \[([\s\S]*?)\] \{/);
  const reasons = source.match(/const REJECTION_LABELS:[^=]+=\s*\[([^\]]+)\]/);
  assert.ok(sparse && reasons);
  const names = (body) => [...body.matchAll(/"([a-z_0-9]+)"/g)].map((m) => m[1]);
  const labels = [
    ...names(sparse[1]).filter((key) => !key.endsWith("_max_us")),
    ...names(reasons[1]).map((key) => "publication_reject_" + key),
  ];
  for (const key of ["partial_loaded", "history_skipped", "fanout_account_deferred", "publication_reject_session"])
    assert.ok(labels.includes(key), key);
  for (const key of ["relay_direct_name_kept", "relay_source_name_kept", "relay_signature_reused"])
    assert.ok(labels.includes(key), key);
  const line = desktop("12:00:30", labels.map((key, i) => key + "=" + (i + 1)).join(" "));
  const { totals, duplicates } = client([
    line, line,
    desktop("12:01:00", "partial_saved=3 partial_secret=6 view_address=12 slow_hold=[partial_loaded=123] commit_max_us=55"),
  ]);
  assert.equal(duplicates, 1);
  assert.equal(totals.partial_secret, undefined);
  assert.equal(totals.view_address, undefined);
  assert.equal(totals.commit_max_us, undefined);
  for (const [i, key] of labels.entries())
    assert.equal(totals[key], i + 1 + (key === "partial_saved" ? 3 : 0), key);
  assert.equal(totals.window_ms, 60000);
  const legacy = client([desktop("12:01:30", "publication_accepted=4 drains=5 topology_cancel=2")]);
  assert.equal(legacy.totals.drains, 5);
  assert.equal(legacy.totals.topology_cancel, 2);
  assert.equal(legacy.totals.partial_saved, 0);
  assert.equal(legacy.totals.publication_accepted, 4);
});

test("desktop review separates slow dials, history probes and optional receipt saves", () => {
  const counts = {
    slow_connect: 1, slow_cached_connect: 2, slow_handshake: 3,
    slow_cached_handshake: 4, dial_deadline: 5, slow_retry_expired: 6,
    drain_restart: 1, drain_watch_consumed: 7, control_history_limited: 2,
    probes: 40, probe_publication: 32, probe_duplex: 8,
    probe_account: 21, probe_account_budgeted: 16, probe_replay: 11,
    publication_missing: 4, publication_rejected: 1, publication_read_error: 2,
    publication_accepted: 8, publication_refused: 5, publication_reserved: 4,
    publication_write_error: 1,
  };
  const { totals } = client([
    desktop("12:00:30", Object.entries(counts).map(([k, v]) => `${k}=${v}`).join(" ")),
    desktop("12:01:00", "probes=2 publication_private=1 slow_address=23"),
  ]);
  assert.equal(totals.history_checks, 6);
  assert.equal(totals.publication_private, undefined);
  assert.equal(totals.slow_address, undefined);
  for (const [key, n] of Object.entries(counts))
    assert.equal(totals[key], n + (key === "probes" ? 2 : 0), key);
});

test("control replay distinguishes changed inputs, coalescing, sweeps and outcomes", () => {
  const counts = {
    replay_metadata: 1, replay_network: 2, replay_roster: 3, replay_availability: 4,
    replay_maintenance: 5, replay_paced: 6, replay_complete: 7, replay_more: 8,
    replay_limited: 9, replay_deferred: 10, replay_full: 11, replay_quiet: 12,
    replay_retry: 13, replay_scoped: 14,
    view_directory_refresh: 2, meta_directory_refresh: 3, history_directory_refresh: 4,
    proof_peer_display: 2, proof_peer_port: 3, proof_peer_other: 5,
    proof_snapshot_display: 7, proof_snapshot_port: 11, proof_snapshot_other: 13,
    relay_direct_name_kept: 4,
    replay_full_startup: 1, replay_full_repair: 1, replay_full_network: 1,
    replay_full_metadata: 1, replay_full_authority: 1, replay_full_directory: 1,
    replay_full_sibling: 1, replay_full_office: 1, replay_full_coalesced: 1,
    replay_full_busy: 1, replay_full_overflow: 1,
  };
  const row = desktop("12:00:30", Object.entries(counts).map(([k, v]) => k + "=" + v).join(" "));
  const { totals } = client([row, row, desktop("12:01:00", "replay_full=1 replay_private=99")]);
  for (const [key, n] of Object.entries(counts))
    assert.equal(totals[key], n + (key === "replay_full" ? 1 : 0), key);
  assert.equal(totals.replay_private, undefined);
  const legacy = client([desktop("12:00:30", "replay_roster=4 replay_full=3")]);
  assert.equal(legacy.totals.replay_paced, 0);
  assert.equal(legacy.totals.replay_full, 3);
  assert.equal(legacy.totals.replay_full_directory, 0);
  assert.equal(legacy.totals.proof_snapshot_port, 0);
  assert.equal(legacy.totals.relay_direct_name_kept, 0);
});

test("relay staging counts stay separate from committed proofs across host versions", () => {
  const prior = desktop("12:00:30", "relay_direct_name_kept=2 proof_snapshot_display=3");
  const legacy = client([prior]);
  assert.equal(legacy.totals.relay_source_name_kept, 0);
  assert.equal(legacy.totals.relay_signature_reused, 0);
  const staged = desktop("12:01:00", "relay_source_name_kept=5 relay_signature_reused=7 relay_address=11 relay_name=13");
  const { totals, duplicates } = client([prior, staged, staged]);
  assert.equal(duplicates, 1);
  assert.equal(totals.relay_direct_name_kept, 2);
  assert.equal(totals.relay_source_name_kept, 5);
  assert.equal(totals.relay_signature_reused, 7);
  assert.equal(totals.proof_snapshot_display, 3);
  assert.equal(totals.proof_peer_display, 0);
  assert.equal(totals.relay_address, undefined);
  assert.equal(totals.relay_name, undefined);
});

test("desktop group continuations retain measured phases without inferring older samples", () => {
  const counts = {
    group_empty: 27,
    group_applied: 4,
    group_complete_zero: 2,
    group_limited_zero: 3,
    group_rejected_zero: 1,
    group_more_zero: 21,
    group_more_remote_prepare: 6,
    group_more_local_prepare: 5,
    group_more_forward: 4,
    group_more_reverse: 3,
    group_more_both: 2,
    group_more_unknown: 1,
  };
  const fields = Object.entries(counts).map(([key, n]) => key + "=" + n).join(" ");
  const row = desktop("12:01:00", fields + " group_more_peer=123");
  const { totals } = client([row, row]);
  for (const [key, n] of Object.entries(counts)) assert.equal(totals[key], n);
  assert.equal(totals.group_more_peer, undefined);
  const old = client([desktop("12:00:30", "group_empty=8 group_more_zero=8")]);
  assert.equal(old.totals.group_more_zero, 8);
  assert.equal(old.totals.group_more_unknown, 0);
});

test("desktop watch and probe totals retain sparse outcomes once per window", () => {
  const counts = {
    drain_watch_consumed: 8,
    drain_dial_fresh: 5,
    drain_dial_reused: 21,
    drain_probe_closed_reused: 4,
    drain_probe_closed_fresh: 1,
    drain_probe_closed_replacement: 2,
    drain_probe_redial: 3,
    drain_probe_recovered: 1,
    consent_watch_coalesced: 17,
  };
  const fields = Object.entries(counts).map(([key, n]) => key + "=" + n).join(" ");
  const row = desktop("12:00:30", fields + " drain_probe_private=99");
  const { totals, duplicates } = client([row, row, desktop("12:01:00", "")]);
  assert.equal(duplicates, 1);
  for (const [key, n] of Object.entries(counts)) assert.equal(totals[key], n);
  assert.equal(totals.drain_probe_private, undefined);
});

test("desktop consent comparison weights complete windows and separates mailbox guards", () => {
  const first = desktop("12:00:30", "consent_hit=8 consent_absent=3 consent_floor_changed=5 consent_learned=2 consent_rechecked=4 drain_watch_changed=1 by_task=[other=1 ipc=7]");
  const longer = desktop("12:01:30", "consent_floor_changed=1 consent_main_changed=4 consent_policy_changed=5 consent_remote_changed=6 consent_expired=2 consent_prepare_moved=3 consent_unscoped=1 consent_private=77")
    .replace("host_window_ms=30000", "host_window_ms=60000")
    .replace(" window_ms=30000", " window_ms=50000");
  const { totals, consentWindows, duplicates } = client([
    first, first, longer,
    desktop("12:02:00", "consent_hit=2").replace("db_mailbox=", "db_delivery="),
  ]);
  assert.equal(duplicates, 1);
  assert.equal(totals.consent_hit, 10);
  assert.equal(totals.consent_floor_changed, 6);
  assert.equal(totals.consent_main_changed, 4);
  assert.equal(totals.consent_policy_changed, 5);
  assert.equal(totals.consent_remote_changed, 6);
  assert.equal(totals.consent_expired, 2);
  assert.equal(totals.consent_absent, 3);
  assert.equal(totals.consent_learned, 2);
  assert.equal(totals.consent_rechecked, 4);
  assert.equal(totals.consent_prepare_moved, 3);
  assert.equal(totals.consent_unscoped, 1);
  assert.equal(totals.consent_private, undefined);
  assert.deepEqual(consentWindows.withFloorChange, {
    windows: 2, hostMs: 90000, workMs: 80000, cpuMs: 600,
    guards: 80, mailboxGuards: 60, floorChanges: 6,
    watchChanges: 1, historyChecks: 6,
  });
  assert.equal(consentWindows.withoutFloorChange.windows, 1);
  assert.equal(consentWindows.withoutFloorChange.mailboxGuards, 0);
  assert.equal(consentWindows.withoutFloorChange.guards, 40);
  assert.ok(!JSON.stringify(consentWindows).includes("private"));
});

test("loss, activity and missing desktop evidence cannot look like a quiet mailbox", () => {
  const row = desktop("12:00:30", "consent_floor_changed=2");
  const { windows, consentWindows } = client([
    row.replace("dropped=0", "dropped=1"),
    row.replace("skipped_windows=0", "skipped_windows=1"),
    row.replace("ipc=0", "ipc=2"),
    row + " probe_file=1",
    row.replace("cpu_ms=300", "cpu_ms=unknown"),
    row.replace("sql=[calls=40", "sql=[calls=41"),
    row.replace("db_mailbox=", "db_other="),
    row.replace("ipc=0", ""),
    row.replace("consent_floor_changed=2", "consent_floor_changed=unknown"),
    row.replace("consent_floor_changed=2", "consent_floor_changed=-1"),
    row.replace("db_mailbox=[calls=30", "db_mailbox=[calls=oops"),
  ]);
  assert.equal(windows, 11);
  assert.equal(consentWindows.loss, 2);
  assert.equal(consentWindows.activity, 2);
  assert.equal(consentWindows.incomplete, 7);
  assert.equal(consentWindows.withFloorChange.windows, 0);
  assert.equal(consentWindows.withoutFloorChange.windows, 0);
});

test("desktop review follows the database owner's fixed labels", () => {
  const source = readFileSync(new URL(
    "../../crates/mesh-talk-core/src/storage/work_summary.rs", import.meta.url,
  ), "utf8");
  const names = source.match(/const OWNER_NAMES:[^=]+= \[([^\]]+)\]/)?.[1];
  assert.ok(names);
  assert.deepEqual(
    Object.keys(client([]).ownerWindows.noIpcOrFileProbe.byOwner),
    [...names.matchAll(/"([a-z_]+)"/g)].map((match) => match[1]),
  );
});

test("owner windows separate IPC and file probes from other background work", () => {
  const quiet = desktop("12:00:30", "site=[calls=1 db_delivery=99 ipc=5]")
    .replace("db_other", "db_maintenance").replace("overflow=0", "overflow=2");
  const ipc = desktop("12:01:00", "").replace("ipc=0", "ipc=9");
  const file = desktop("12:01:30", "probe_file=1 probe_file_chunks=1");
  const both = file.replace("ipc=0", "ipc=1");
  const { ownerWindows: groups, duplicates } = client([
    quiet, quiet, ipc, file, both,
    quiet.replace("dropped=0", "dropped=1"),
    both.replace("skipped_windows=0", "skipped_windows=1"),
    quiet.replace("db_maintenance", "db_private"),
    quiet.replace("db_maintenance", "db_mailbox"),
    quiet.replace("calls=40", "calls=41"),
    quiet.replace("ipc=0", "ipc=unknown"),
    quiet + " probe_file=-2",
    quiet + " db_delivery=[calls=unknown]",
    quiet + " ipc=2",
    quiet.replace("calls=30", "calls=30 calls=0"),
  ]);
  assert.equal(duplicates, 1);
  assert.equal(groups.loss, 2);
  assert.equal(groups.incomplete, 8);
  for (const key of ["noIpcOrFileProbe", "ipcOnly", "fileProbeOnly", "both"]) {
    const group = groups[key];
    assert.equal(group.windows, 1);
    assert.equal(group.workMs, 30000);
    assert.equal(group.guards, 40);
    assert.equal(Object.values(group.byOwner).reduce((a, b) => a + b), 40);
    assert.equal(group.byOwner.mailbox, 30);
  }
  assert.equal(groups.noIpcOrFileProbe.byOwner.maintenance, 10);
  assert.equal(groups.noIpcOrFileProbe.byOwner.delivery, 0);
  assert.equal(groups.ipcOnly.byOwner.other, 10);
  assert.ok(!JSON.stringify(groups).includes("private"));
});

test("file history compares earlier probes to epoch changes without attributing loss or counting subsets twice", () => {
  const row = desktop("12:00:30", "probe_file=7 probe_file_dm=5 probe_file_dm_prior=4 probe_file_chunks=2")
    .replace("db_mailbox", "db_delivery");
  const epoch = row + " file_history_cleared=3 file_clear_epoch=2 file_clear_store=1 file_clear_kept=1";
  const { fileDispatchWindows: groups } = client([
    epoch, epoch, row, desktop("12:01:00", ""),
    epoch.replace("dropped=0", "dropped=3"),
    row.replace("skipped_windows=0", "skipped_windows=1"),
    row.replace("probe_file=7", "probe_file=6"),
    row.replace("prior=4", "prior=6"),
    row.replace("prior=4", "prior=unknown"),
    row.replace("prior=4", "prior=4 probe_file_dm_prior=0"),
    row + " file_clear_epoch=1",
    row + " file_history_cleared=2",
    epoch.replace("epoch=2", "epoch=-2"),
    epoch.replace("kept=1", "kept=4"),
    epoch.replace("calls=30", "calls=3"),
  ]);
  assert.equal(groups.incomplete, 9);
  assert.deepEqual(groups.withEpoch, {
    windows: 1, workMs: 30000, priorWindows: 1, dmProbes: 5,
    priorProbes: 4, epochClears: 2, deliveryGuards: 30,
  });
  assert.equal(groups.withoutEpoch.windows, 2);
  assert.equal(groups.withoutEpoch.priorWindows, 1);
  assert.equal(groups.withoutEpoch.priorProbes, 4);
  assert.equal(groups.withoutEpoch.epochClears, 0);
  assert.deepEqual(groups.lossWithEpoch, groups.withEpoch);
  assert.equal(groups.lossWithoutEpoch.priorProbes, 4);
  assert.equal(groups.lossWithoutEpoch.windows, 1);
});

test("background windows separate negative replies from quiet probes and inbound work", () => {
  const row = desktop("12:00:30", "probes=24 probe_publication=24 probe_account=16 probe_account_budgeted=16 probe_replay=8 misses=0 budget_account_advanced=1 frames_chunk=2 frames_chunk_map=2 inbound_chunk=24 inbound_chunk_map=24 chunk_reply_empty=2 inbound_request=3 private=7 site=[misses=1]")
    .replace("db_mailbox", "db_inbound");
  // Dispatch can precede a different window's database work and response.
  const other = desktop("12:01:00", "probes=0 misses=0 inbound_chunk=1 inbound_chunk_get=1 chunk_reply_empty=1")
    .replace("db_other", "db_inbound");
  const reply = desktop("12:01:30", "probes=0 misses=3 miss_account=2 miss_control=1");
  const { backgroundWindows: groups, ownerWindows, duplicates } = client([
    row, row, other, reply, row.replace("ipc=0", "ipc=1"),
    desktop("12:02:00", "probes=1 probe_file=1 probe_file_dm=1 misses=0"),
    row.replace("dropped=0", "dropped=1"), row.replace("skipped_windows=0", "skipped_windows=1"),
    row.replace("calls=40", "calls=41"),
  ]);
  assert.equal(duplicates, 1);
  assert.equal(ownerWindows.loss, 2);
  assert.equal(ownerWindows.incomplete, 1);
  assert.equal(ownerWindows.noIpcOrFileProbe.windows, 3);
  assert.equal(groups.incomplete, 0);
  const { withMiss, accountOrReplayWithoutMiss: quiet, other: inbound } = groups;
  assert.equal(withMiss.totals.miss_account, 2);
  assert.equal(withMiss.totals.miss_control, 1);
  assert.equal(quiet.totals.probe_account_budgeted, 16);
  assert.equal(quiet.totals.probe_replay, 8);
  assert.equal(quiet.totals.budget_account_advanced, 1);
  assert.equal(quiet.totals.frames_chunk_map, 2);
  assert.equal(quiet.totals.chunk_reply_empty, 2);
  assert.equal(quiet.totals.inbound_chunk_map, 24);
  assert.equal(quiet.totals.inbound_request, 3);
  assert.equal(quiet.byOwner.inbound, 30);
  assert.equal(inbound.totals.inbound_chunk_get, 1);
  assert.equal(inbound.totals.frames_chunk_get, 0);
  assert.equal(inbound.totals.chunk_reply_empty, 1);
  assert.ok(!JSON.stringify(groups).includes("private"));
  for (const group of [quiet, withMiss, inbound]) {
    assert.equal(group.windows, 1);
    assert.equal(group.guards, 40);
    assert.equal(group.workMs, 30000);
  }
});

test("empty availability replies distinguish repeated slots from different files within each window", () => {
  const replies = (time, detail) => desktop(time, "probes=0 misses=0 chunk_reply_empty=7 " + detail);
  const sample = replies("12:00:30",
    "chunk_empty_first=1 chunk_empty_file=1 chunk_empty_range=1 chunk_empty_repeat=4 chunk_empty_id=777");
  const full = desktop("12:02:00", "probes=0 misses=0 chunk_reply_empty=65 chunk_empty_first=64 chunk_empty_limit=1");
  const { backgroundWindows: groups, totals } = client([
    sample, sample, replies("12:01:00", ""), full,
  ]);
  assert.equal(groups.other.windows, 3);
  assert.equal(groups.other.totals.chunk_reply_empty, 79);
  assert.equal(groups.other.totals.chunk_empty_first, 65);
  assert.equal(groups.other.totals.chunk_empty_file, 1);
  assert.equal(groups.other.totals.chunk_empty_range, 1);
  assert.equal(groups.other.totals.chunk_empty_repeat, 4);
  assert.equal(groups.other.totals.chunk_empty_limit, 1);
  assert.equal(totals.chunk_empty_repeat, 4);
  assert.equal(totals.chunk_empty_id, undefined);
  const bad = [
    "chunk_empty_first=1 chunk_empty_repeat=7",
    "chunk_empty_repeat=7",
    "chunk_empty_first=1 chunk_empty_file=-1",
    "chunk_empty_first=1 chunk_empty_repeat=6 chunk_empty_repeat=6",
    "chunk_empty_first=2",
    "chunk_empty_first=1 chunk_empty_limit=6",
  ];
  const rejected = client(bad.map((row, i) => replies("12:02:0" + i, row)));
  assert.equal(rejected.backgroundWindows.incomplete, bad.length);
  assert.equal(rejected.ownerWindows.noIpcOrFileProbe.windows, bad.length);
});

test("background windows exclude ambiguous counters without changing owner coverage", () => {
  const row = desktop("12:00:30", "probes=1 probe_publication=1 probe_account=1 misses=0");
  const rows = [
    row.replace("misses=0", ""), row + " misses=0", row + " probe_account_budgeted=2",
    row + " probe_replay=1", row + " miss_control=1", row + " frames_chunk_map=1",
    row + " inbound_probe=1", row + " inbound_chunk=1", row + " chunk_reply_empty=-1",
    row + " probe_duplex=1", row.replace("probes=1", "probes=unknown"),
    row + " budget_cursor_reset=1 budget_cursor_reset=1",
  ];
  const { backgroundWindows: groups, ownerWindows } = client(rows);
  assert.equal(ownerWindows.noIpcOrFileProbe.windows, rows.length);
  assert.equal(groups.incomplete, rows.length);
  assert.equal(groups.withMiss.windows + groups.accountOrReplayWithoutMiss.windows + groups.other.windows, 0);
});
