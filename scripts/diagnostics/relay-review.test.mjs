import assert from "node:assert/strict";
import test from "node:test";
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

test("federation keeps the original cause across retries and reads legacy classes", () => {
  for (const cause of [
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

test("client keeps only the documented inbound and consent removal counters", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=1 drain_success=2 drain_timeout=0 ${details}`;
  const { totals, windows } = client([
    row("12:00:30", "inbound_have=5 inbound_request=3 consent_pruned=9 inbound_unknown=42"),
    row("12:01:00", "inbound_have=1 inbound_chunk=2 inbound_probe=4 consent_evicted=1"),
  ]);
  assert.equal(windows, 2);
  assert.equal(totals.inbound_have, 6);
  assert.equal(totals.inbound_request, 3);
  assert.equal(totals.inbound_chunk, 2);
  assert.equal(totals.inbound_probe, 4);
  assert.equal(totals.consent_pruned, 9);
  assert.equal(totals.consent_evicted, 1);
  assert.equal(totals.inbound_unknown, undefined);
  assert.equal(totals.drain_failed, 2);
  assert.equal(totals.drain_success, 4);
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
    row("12:01:00", "drain_resource=1 drain_resource_lease=1 drain_transport=1"),
  ]);
  assert.equal(totals.drain_success, 2);
  assert.equal(totals.drain_failed, 4);
  assert.equal(totals.drain_stall_turn, 1);
  assert.equal(totals.drain_transport, 2);
  assert.equal(totals.drain_resource_lease, 1);
  assert.equal(totals.drain_resource, 1);
  assert.equal(totals.drain_stall_lease, 0);
  assert.ok(!Object.hasOwn(totals, "drain_stall_private"));
});

test("group failures keep legacy totals distinct from phase and retry evidence", () => {
  const row = (time, details) =>
    `[2026-12-20][${time}][INFO][mesh_talk::host_work] host_work_v1 host_window_ms=30000 skipped_windows=0 dropped=0 drain_failed=0 drain_success=0 drain_timeout=0 ${details}`;
  const current = row(
    "12:01:00",
    "group_transport_failed=6 group_dial_timeout=1 group_dial_io=2 group_exchange_failed=3 group_attempt_timeout=4 group_probe_retry=1 group_dial_busy=5 group_dial_deferred=7",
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
  assert.equal(totals.group_probe_retry, 1);
  assert.equal(totals.group_dial_busy, 5);
  assert.equal(totals.group_dial_deferred, 7);
});
