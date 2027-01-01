// One host per invocation. Never forward arbitrary log text to the report.
import { pathToFileURL } from "node:url";

const operations = new Set([
  "federation_sync",
  "ingest_write",
  "physical_cleanup",
  "archive_cleanup",
  "maintenance",
]);
const classes = new Set([
  "database",
  "storage",
  "access_denied",
  "storage_full",
  "io",
  "capacity",
  "inventory_capacity",
  "mailbox_capacity",
  "state_changed",
  "stale_cursor",
  "conversation_retiring",
  "mailbox_unavailable",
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
  "no_progress",
  "resource_unavailable",
  "reuse_closed",
  "conditional_closed",
  "exchange_timeout",
  "local_error",
  "session",
  "transport",
  "unsupported_version",
  "protocol",
  "checkpoint_pending",
  "database_busy",
]);
const fields = (line) =>
  Object.fromEntries(
    [...line.matchAll(/(?:^| )(\w+)=([a-z_]+|\d+)(?= |$)/g)].map(
      ([, key, value]) => [key, /^\d+$/.test(value) ? Number(value) : value],
    ),
  );

// One process owns the counters. A pressure selection and completion of
// an earlier retirement can occur in different observation intervals.
const activityFields = [
  "appended",
  "duplicate",
  "rejected",
  "unavailable",
  "failed",
  "fresh",
  "reused",
  "legacy",
  "expired",
  "pressure",
  "retired",
];

function observeActivity(run, f, line) {
  const { last } = run.activity;
  if (
    f.cumulative !== "true" ||
    f.approximate !== "true" ||
    !Number.isSafeInteger(f.unix_seconds) ||
    (run.start !== null && f.unix_seconds < run.start) ||
    (last && f.unix_seconds <= last.unix_seconds) ||
    activityFields.some(
      (k) =>
        !Number.isSafeInteger(f[k]) ||
        (last && f[k] < last[k]) ||
        line.indexOf(` ${k}=`) !== line.lastIndexOf(` ${k}=`),
    )
  ) {
    run.invalid++;
    run.activityInvalid = true;
    run.activity.delta = null;
    return;
  }
  const sample = { unix_seconds: f.unix_seconds };
  for (const k of activityFields) sample[k] = f[k];
  const activity = run.activity;
  activity.samples++;
  activity.first ??= sample;
  activity.last = sample;
  if (run.start !== null && last && !run.activityInvalid) {
    activity.delta = {
      seconds: sample.unix_seconds - activity.first.unix_seconds,
    };
    for (const k of activityFields)
      activity.delta[k] = sample[k] - activity.first[k];
  }
}

function summarize({
  start,
  activity,
  ready,
  exits,
  events,
  invalid,
  dropped,
  indexedMiB,
}) {
  // Allocation is serialized, emission is not. Sequence is process-wide.
  const episodes = new Map();
  const gaps = [];
  let sequence = 0;
  for (const event of [...events.values()].sort(
    (a, b) => a.sequence - b.sequence,
  )) {
    if (event.sequence > sequence + 1)
      gaps.push([sequence + 1, event.sequence - 1]);
    sequence = event.sequence;
    const key = event.operation + ":" + event.episode;
    const prior = episodes.get(key);
    if (
      prior &&
      (prior.state === "recovered" || prior.failures > event.failures)
    )
      invalid++;
    episodes.set(key, {
      ...event,
      first: prior?.first ?? event.sequence,
      initialClass: prior?.initialClass ?? event.class,
    });
  }
  return {
    start,
    indexedMiB,
    activity,
    ready,
    exits,
    invalid,
    dropped,
    sequence,
    gaps,
    episodes: [...episodes.values()],
  };
}

export function service(lines) {
  const runs = [];
  let run;
  for (const line of lines) {
    if (!line.trim()) continue;
    const f = fields(line);
    const start = f.operation === "service_start";
    if (start || !run) {
      run = {
        start:
          start &&
          f.state === "listening" &&
          Number.isSafeInteger(f.unix_seconds)
            ? f.unix_seconds
            : null,
        ready: false,
        indexedMiB: null,
        activity: { samples: 0, first: null, last: null, delta: null },
        budgetSeen: false,
        exits: 0,
        invalid: 0,
        dropped: 0,
        events: new Map(),
      };
      runs.push(run);
    }
    if (start) {
      if (run.start === null) run.invalid++;
      continue;
    }
    if (line.startsWith("post-office federation ready;")) run.ready = true;
    if (f.operation === "relay_activity") {
      observeActivity(run, f, line);
      continue;
    }
    if (f.operation === "relay_budget") {
      if (
        run.budgetSeen ||
        !Number.isSafeInteger(f.unix_seconds) ||
        (run.start !== null && f.unix_seconds < run.start) ||
        line.split("indexed_mib=").length !== 2 ||
        !/\bindexed_mib=(512|1024)(?: |$)/.test(line)
      ) {
        run.indexedMiB = null;
        run.invalid++;
      } else {
        run.indexedMiB = f.indexed_mib;
      }
      run.budgetSeen = true;
      continue;
    }
    const loss = line.match(/service log recovered: (\d+) records dropped/);
    if (loss) run.dropped += Number(loss[1]);
    if (f.operation === "service_exit") {
      run.exits++;
      continue;
    }
    if (!operations.has(f.operation) && f.sequence === undefined) {
      if (/level=(WARN|ERROR)/.test(line)) run.invalid++;
      continue;
    }
    const {
      operation,
      state,
      failures,
      elapsed_ms,
      episode,
      sequence,
      unix_seconds,
    } = f;
    if (
      !operations.has(operation) ||
      !["deferred", "recovered"].includes(state) ||
      ![failures, elapsed_ms, episode, sequence, unix_seconds].every(
        Number.isSafeInteger,
      ) ||
      !failures ||
      !episode ||
      episode > sequence
    ) {
      run.invalid++;
      continue;
    }
    const event = {
      operation,
      state,
      failures,
      elapsed_ms,
      episode,
      sequence,
      unix_seconds,
      class: classes.has(f.class) ? f.class : "unknown",
    };
    const previous = run.events.get(sequence);
    if (previous) {
      if (JSON.stringify(previous) !== JSON.stringify(event)) run.invalid++;
    } else run.events.set(sequence, event);
  }
  return runs.map(summarize);
}

// Match the sparse work_summary.rs labels without forwarding arbitrary log keys.
const drainPhases = [
  "gate",
  "history",
  "foreground",
  "turn",
  "negotiate",
  "lease",
  "receipt",
  "delta",
  "entry",
  "retry",
  "control",
  "control_have",
  "control_have_send",
  "control_recheck",
  "control_upload",
  "legacy",
];
const fileProbes = [
  "probe_file", "probe_file_dm", "probe_file_dm_prior", "probe_file_chunks",
  "probe_file_group",
];
const clearCauses = [
  "file_clear_store", "file_clear_epoch", "file_clear_first_seen",
  "file_clear_upper", "file_clear_revision", "file_clear_reset", "file_clear_cursor",
];
// Historical skips and backoff do not dial. Failure phase, prior failures
// and scheduling are overlapping dimensions of a completed attempt.
const historicalDials = [
  "historical_skipped", "historical_backoff", "historical_spec_failed",
  "historical_standard_failed", "historical_evicted", "historical_changed",
  "historical_reset", "historical_network", "historical_second_failed",
  "historical_mature_failed", "historical_scheduled_failed",
  "historical_connect_failed", "historical_connect_expired", "historical_success",
];
const emptyChunkOutcomes = [
  "chunk_empty_first", "chunk_empty_file", "chunk_empty_range",
  "chunk_empty_repeat", "chunk_empty_limit",
];
const backgroundCounters = [
  "phone_pages", "phone_batches", "phone_keys", "phone_lookups", "phone_deferred",
  "phone_samples", "phone_capped", "phone_changed", "phone_expired", "phone_retries",
  "history_checks",
  "budget_cursor_reset",
  "budget_account_advanced",
  "budget_account_finished",
  "budget_replay_advanced",
  "budget_replay_finished",
  "probes",
  "probe_duplex",
  "probe_publication",
  "probe_account",
  "probe_account_budgeted",
  "probe_replay",
  "probe_profile",
  "misses",
  "miss_account",
  "miss_control",
  "miss_delivery",
  "miss_profile",
  "inbound_have",
  "inbound_request",
  "inbound_chunk",
  "inbound_chunk_map",
  "inbound_chunk_get",
  "inbound_probe",
  "frames_have",
  "frames_request",
  "frames_chunk",
  "frames_chunk_map",
  "frames_chunk_get",
  "chunk_reply_absent",
  "chunk_reply_empty",
  "chunk_reply_available",
  ...emptyChunkOutcomes,
  "frames_probe",
];
const counters = [
  ...historicalDials,
  "drains",
  "topology_cancel",
  "retries",
  "rejected",
  "ipc",
  "overflow",
  "unknown_pages",
  "window_ms",
  "slow_connect",
  "slow_cached_connect",
  "slow_handshake",
  "slow_cached_handshake",
  "dial_deadline",
  "slow_retry_expired",
  ...drainPhases.flatMap((phase) => [
    `drain_stall_${phase}`,
    `drain_resource_${phase}`,
    `drain_transport_${phase}`,
  ]),
  "drain_transport_dial",
  "drain_gate",
  "drain_membership",
  "drain_no_progress",
  "drain_transport",
  "drain_store",
  "drain_protocol",
  "drain_capacity",
  "drain_stale",
  "drain_yielded",
  "drain_timeout_exchange",
  "drain_timeout_dial",
  "drain_timeout_history",
  "drain_success",
  "drain_failed",
  "drain_timeout",
  "dropped",
  "skipped_windows",
  "drain_resource",
  "drain_lease_history_full",
  "drain_lease_receive_full",
  "drain_lease_locked",
  "drain_lease_active",
  "drain_lease_deadline",
  "drain_source_wake",
  "drain_dirty",
  "drain_watch_changed",
  "drain_watch_abort",
  "drain_restart",
  "drain_watch_error",
  "drain_delta",
  "drain_watch_paced",
  "drain_watch_covered",
  "drain_watch_consumed",
  "drain_dial_fresh",
  "drain_dial_reused",
  "drain_probe_closed_reused",
  "drain_probe_closed_fresh",
  "drain_probe_closed_replacement",
  "drain_probe_redial",
  "drain_probe_recovered",
  "drain_watch_revision",
  "drain_watch_repeat",
  "drain_watch_first_seen",
  "drain_watch_rewind",
  "drain_watch_epoch",
  "drain_watch_store",
  "group_empty",
  "group_applied",
  "group_complete_zero",
  "group_limited_zero",
  "group_rejected_zero",
  "group_more_zero",
  "group_more_remote_prepare",
  "group_more_local_prepare",
  "group_more_forward",
  "group_more_reverse",
  "group_more_both",
  "group_more_unknown",
  "group_transport_failed",
  "group_dial_timeout",
  "group_dial_io",
  "group_exchange_failed",
  "group_attempt_timeout",
  "group_wait_local",
  "group_wait_dial",
  "group_wait_probe",
  "group_wait_forward",
  "group_wait_reverse",
  "group_wait_finish",
  "group_wait_legacy",
  "group_probe_retry",
  "group_dial_busy",
  "group_dial_deferred",
  "replay_metadata",
  "replay_network",
  "replay_roster",
  "replay_availability",
  "replay_maintenance",
  "replay_paced",
  "replay_full",
  "proof_peer_display",
  "proof_peer_port",
  "proof_peer_other",
  "proof_snapshot_display",
  "proof_snapshot_port",
  "proof_snapshot_other",
  "relay_direct_name_kept",
  "relay_source_name_kept",
  "relay_signature_reused",
  "replay_full_startup",
  "replay_full_repair",
  "replay_full_network",
  "replay_full_metadata",
  "replay_full_authority",
  "replay_full_directory",
  "replay_full_sibling",
  "replay_full_office",
  "replay_full_coalesced",
  "replay_full_busy",
  "replay_full_overflow",
  "replay_scoped",
  "replay_retry",
  "replay_quiet",
  "replay_complete",
  "replay_more",
  "replay_limited",
  "replay_deferred",
  "control_history_limited",
  "fanout_account_complete",
  "fanout_account_more",
  "fanout_account_limited",
  "fanout_account_deferred",
  "fanout_account_prefix_skipped",
  "budget_cursor_empty",
  "budget_cursor_kept",
  "budget_reset_plan",
  "budget_reset_stale",
  "budget_reset_shared",
  "budget_reset_reopen",
  "budget_cursor_refreshed",
  "budget_account_empty",
  "budget_account_kept",
  "budget_account_reset",
  // File history is a subset of history. Report each series independently.
  "history_missing", "history_unknown", "history_local_changed",
  "history_remote_changed", "history_cleared", "history_skipped",
  "file_history_missing", "file_history_unknown", "file_history_local_changed",
  "file_history_remote_changed", "file_history_skipped",
  "range_source_ids", "range_receiver_ids", "range_starts",
  "range_extended_pages", "range_ends", "range_reset",
  "view_new", "view_absent", "view_scope_miss", "view_stamp_miss",
  "view_invalid", "view_reject_repository", "view_reject_policy",
  "view_changed_destructive", "view_changed_roster", "view_changed_proofs",
  "view_changed_files", "view_changed_controls", "view_changed_receipts",
  "view_directory_refresh", "meta_directory_refresh", "history_directory_refresh",
  "view_changed_members", "view_reused", "view_not_cached", "view_changed",
  "view_ineligible", "view_resume_miss", "view_resumed", "view_pressure",
  "view_displaced", "view_source_kept", "view_retained",
  "receive_due", "receive_signal", "receive_network", "receive_available",
  "receive_channel", "receive_route", "receive_repair", "receive_covered", "receive_partial",
  "dm_loaded", "dm_unresolved", "dm_held", "dm_receipt", "dm_unopened",
  "dm_receipt_held", "dm_receipt_no_proof", "dm_receipt_own",
  "dm_receipt_rejected", "dm_receipt_missing", "dm_receipt_mismatch",
  "custody_live_changes", "custody_migration_pages",
  "custody_gap_pages", "custody_repair_pages",
  ...backgroundCounters,
  ...fileProbes,
  // The reserve can accept a completed receipt refused by the primary
  // bucket. Neither result reports a remote delivery or a failed send.
  "publication_missing",
  "publication_rejected",
  "publication_read_error",
  "publication_accepted",
  "publication_refused",
  "publication_reserved",
  "publication_write_error",
  "publication_reject_envelope", "publication_reject_body",
  "publication_reject_epoch", "publication_reject_source",
  "publication_reject_session", "publication_reject_shape",
  // An interrupted prefix can be loaded before the remote binding is checked.
  "partial_saved", "partial_declined", "partial_loaded",
  "rejection_busy",
  "rejection_paused",
  "rejection_repeated",
  "profile_no_hint", "profile_original_missing", "profile_mismatch",
  "profile_reused", "profile_appended",
  "profile_scan_deferred", "profile_scan_stale", "profile_scan_headers",
  "profile_scan_staged", "profile_scan_dropped",
  "profile_relay_wakes",
  "profile_direct_kept",
  "profile_start", "profile_revision", "profile_binding", "profile_policy",
  "profile_revived", "profile_endpoint", "profile_relay", "profile_pair_kept",
  "file_history_cleared",
  ...clearCauses,
  "file_clear_kept",
  "consent_hit",
  "consent_absent",
  "consent_main_changed",
  "consent_policy_changed",
  "consent_remote_changed",
  "consent_floor_changed",
  "consent_expired",
  "consent_unscoped",
  "consent_learned",
  "consent_prepare_moved",
  "consent_pruned",
  "consent_evicted",
  "consent_rechecked",
  "consent_watch_coalesced",
  "cpu_ms",
  "host_window_ms",
  "disk_write_bytes",
];
// Compare observations offline. An offer invalidation is neither a remote
// mutation count nor evidence that the user was idle. Keep both clock owners.
function windowTotals() {
  return {
    windows: 0, hostMs: 0, workMs: 0, cpuMs: 0,
    guards: 0, mailboxGuards: 0, floorChanges: 0,
    watchChanges: 0, historyChecks: 0,
  };
}

// Mirror work_summary::OWNER_NAMES. The site ranking can overflow, but the
// exclusive owner counts must still sum to the total. Never export input keys.
const owners = [
  "other", "inbound", "mailbox", "delivery", "recovery", "custody", "control",
  "target", "sweep", "retry", "maintenance", "account", "profile",
  "file_receive", "group_file", "expiry",
];

function ownerTotals() {
  return {
    windows: 0, workMs: 0, guards: 0,
    byOwner: Object.fromEntries(owners.map((key) => [key, 0])),
  };
}

function addOwners(group, calls, duration) {
  group.windows++;
  group.workMs += duration;
  group.guards += calls.get("sql");
  for (const key of owners) group.byOwner[key] += calls.get("db_" + key) ?? 0;
}

function backgroundTotals() {
  return {
    ...ownerTotals(),
    totals: Object.fromEntries(backgroundCounters.map((key) => [key, 0])),
  };
}

// Only lossless owner windows without IPC or outbound file probes reach
// this comparison. A reply, frame and its work may span different windows.
// Validate partitions produced from the same counters, never across phases.
function compareBackground(groups, f, invalid, calls) {
  const sum = (...keys) => keys.reduce((total, key) => total + (f[key] ?? 0), 0);
  const tracked = sum("chunk_empty_first", "chunk_empty_file", "chunk_empty_range");
  if (
    !["probes", "misses", "history_checks"].every((key) => Number.isSafeInteger(f[key])) ||
    backgroundCounters.some((key) => invalid.has(key)) ||
    sum("probe_duplex", "probe_publication") !== f.probes ||
    sum("probe_account", "probe_profile", "probe_replay") > (f.probe_publication ?? 0) ||
    (f.probe_account_budgeted ?? 0) > (f.probe_account ?? 0) ||
    sum("miss_account", "miss_control", "miss_delivery", "miss_profile") > f.misses ||
    sum("frames_chunk_map", "frames_chunk_get") !== (f.frames_chunk ?? 0) ||
    sum("inbound_chunk_map", "inbound_chunk_get") !== (f.inbound_chunk ?? 0) ||
    (emptyChunkOutcomes.some((key) => key in f) &&
      (!f.chunk_empty_first || sum(...emptyChunkOutcomes) !== f.chunk_reply_empty ||
       tracked > 64 || (f.chunk_empty_limit && tracked !== 64))) ||
    sum("inbound_have", "inbound_request", "inbound_chunk", "inbound_probe") >
      (calls.get("db_inbound") ?? 0)
  ) {
    groups.incomplete++;
    return;
  }
  const group = f.misses ? groups.withMiss
    : (f.probe_account || f.probe_replay) ? groups.accountOrReplayWithoutMiss : groups.other;
  addOwners(group, calls, f.window_ms);
  for (const key of backgroundCounters) group.totals[key] += f[key] ?? 0;
}

function fileTotals() {
  return {
    windows: 0, workMs: 0, priorWindows: 0, dmProbes: 0,
    priorProbes: 0, epochClears: 0, deliveryGuards: 0,
  };
}

function guardCounts(summary) {
  const calls = new Map();
  let sum = 0;
  // Consume whole brackets, including site detail that can resemble a field.
  for (const [, name, body] of summary.matchAll(/(?:^| )(\w+)=(?:\[([^\[\]]*)\](?= |$))?/g)) {
    if (name !== "sql" && !name.startsWith("db_")) continue;
    const count = Number(body?.match(/^calls=(\d+)(?: |$)/)?.[1]);
    if (!Number.isSafeInteger(count) || calls.has(name) || body.includes(" calls=")) return;
    if (name !== "sql") {
      if (!owners.includes(name.slice(3))) return;
      sum += count;
    }
    calls.set(name, count);
  }
  if (sum === calls.get("sql")) return calls;
}

function compareWork(result, f, details, calls) {
  const owner = result.ownerWindows;
  const file = result.fileDispatchWindows;
  const loss = f.skipped_windows || f.dropped;
  // A malformed or duplicated sparse value cannot establish absence.
  const seen = new Set();
  const invalid = new Set();
  for (const [, key] of details.matchAll(/(?:^| )(\w+)=/g)) {
    if (seen.has(key) || !Number.isSafeInteger(f[key])) invalid.add(key);
    seen.add(key);
  }
  const incomplete = !calls || !f.window_ms || invalid.has("window_ms") ||
    invalid.has("dropped") || invalid.has("skipped_windows");
  const dm = f.probe_file_dm ?? 0;
  const prior = f.probe_file_dm_prior ?? 0;
  const probes = dm + (f.probe_file_chunks ?? 0) + (f.probe_file_group ?? 0);
  const badProbes = fileProbes.some((key) => invalid.has(key)) ||
    prior > dm || probes !== (f.probe_file ?? 0);
  compareConsent(result.consentWindows, f, invalid, incomplete || badProbes ? undefined : calls);
  if (loss) owner.loss++;
  else if (incomplete || badProbes || !seen.has("ipc") || invalid.has("ipc")) {
    owner.incomplete++;
  } else {
    const group = f.ipc
      ? (probes ? owner.both : owner.ipcOnly)
      : (probes ? owner.fileProbeOnly : owner.noIpcOrFileProbe);
    addOwners(group, calls, f.window_ms);
    if (group === owner.noIpcOrFileProbe) {
      compareBackground(result.backgroundWindows, f, invalid, calls);
    }
  }

  // Earlier DM probes and retained cursors are subsets. Neither belongs in
  // the sum of its parent's disjoint categories. Compare windows, never IDs.
  const clears = f.file_history_cleared ?? 0;
  if (incomplete || badProbes || invalid.has("file_history_cleared") ||
      invalid.has("file_clear_kept") || clearCauses.some((key) => invalid.has(key)) ||
      clearCauses.reduce((sum, key) => sum + (f[key] ?? 0), 0) !== clears ||
      (f.file_clear_kept ?? 0) > clears) {
    file.incomplete++;
    return;
  }
  const group = f.file_clear_epoch
    ? (loss ? file.lossWithEpoch : file.withEpoch)
    : (loss ? file.lossWithoutEpoch : file.withoutEpoch);
  group.windows++;
  group.workMs += f.window_ms;
  if (prior) group.priorWindows++;
  group.dmProbes += dm;
  group.priorProbes += prior;
  group.epochClears += f.file_clear_epoch ?? 0;
  group.deliveryGuards += calls.get("db_delivery") ?? 0;
}

function compareConsent(groups, f, invalid, calls) {
  if (f.skipped_windows || f.dropped) {
    groups.loss++;
    return;
  }
  if (f.ipc > 0 || f.probe_file > 0) {
    groups.activity++;
    return;
  }
  if (
    !calls || !f.host_window_ms ||
    !["ipc", "cpu_ms", "history_checks"].every((k) => Number.isSafeInteger(f[k])) ||
    ["ipc", "cpu_ms", "host_window_ms", "history_checks", "consent_floor_changed",
      "drain_watch_changed"].some((k) => invalid.has(k))
  ) {
    groups.incomplete++;
    return;
  }
  const bucket = f.consent_floor_changed
    ? groups.withFloorChange
    : groups.withoutFloorChange;
  bucket.windows++;
  bucket.hostMs += f.host_window_ms;
  bucket.workMs += f.window_ms;
  bucket.cpuMs += f.cpu_ms;
  bucket.guards += calls.get("sql");
  bucket.mailboxGuards += calls.get("db_mailbox") ?? 0;
  bucket.floorChanges += f.consent_floor_changed ?? 0;
  bucket.watchChanges += f.drain_watch_changed ?? 0;
  bucket.historyChecks += f.history_checks;
}

export function client(lines, after = "") {
  const totals = Object.fromEntries(counters.map((k) => [k, 0]));
  const seen = new Set();
  const result = {
    duplicates: 0,
    ownerWindows: {
      noIpcOrFileProbe: ownerTotals(), ipcOnly: ownerTotals(),
      fileProbeOnly: ownerTotals(), both: ownerTotals(), incomplete: 0, loss: 0,
    },
    backgroundWindows: {
      withMiss: backgroundTotals(), accountOrReplayWithoutMiss: backgroundTotals(),
      other: backgroundTotals(), incomplete: 0,
    },
    fileDispatchWindows: {
      withEpoch: fileTotals(), withoutEpoch: fileTotals(),
      lossWithEpoch: fileTotals(), lossWithoutEpoch: fileTotals(), incomplete: 0,
    },
    consentWindows: {
      withFloorChange: windowTotals(),
      withoutFloorChange: windowTotals(),
      incomplete: 0,
      activity: 0,
      loss: 0,
    },
    missingCpu: 0,
    missingDisk: 0,
    first: null,
    last: null,
    windows: 0,
    invalid: 0,
    gaps: [],
    ordinary: 0,
    exhausted: 0,
    maxWait: 0,
    totals,
  };
  for (const line of lines) {
    const stamp = line.match(/^\[(\d{4}-\d\d-\d\d)\]\[(\d\d:\d\d:\d\d)\]/);
    if (!stamp) continue;
    const end = stamp[1] + "T" + stamp[2];
    if (end <= after) continue;
    if (seen.has(line)) {
      result.duplicates++;
      continue;
    }
    seen.add(line);
    if (/outbound TCP .*queue=Ordinary\b/.test(line)) {
      result.ordinary++;
      if (line.includes("wait exhausted")) result.exhausted++;
      result.maxWait = Math.max(
        result.maxWait,
        Number(line.match(/\bwait_ms=(\d+)/)?.[1] ?? 0),
      );
    }
    const marker = "[mesh_talk::host_work] host_work_v1 ";
    const offset = line.indexOf(marker);
    if (offset < 0) continue;
    const summary = line.slice(offset + marker.length);
    const details = summary.replace(/\[[^\[\]]*\]/g, "");
    const f = fields(details);
    if (
      ![
        "host_window_ms",
        "dropped",
        "drain_success",
        "drain_timeout",
        "drain_failed",
        "skipped_windows",
      ].every((k) => Number.isSafeInteger(f[k]))
    ) {
      result.invalid++;
      continue;
    }
    const prior = result.last || after;
    if (
      prior &&
      Math.abs(Date.parse(end) - Date.parse(prior) - f.host_window_ms) > 2000
    )
      result.gaps.push([prior, end]);
    result.first ??= end;
    result.last = end;
    result.windows++;
    compareWork(result, f, details, guardCounts(summary));
    if (!Number.isSafeInteger(f.cpu_ms)) result.missingCpu++;
    if (!Number.isSafeInteger(f.disk_write_bytes)) result.missingDisk++;
    for (const k of counters) if (Number.isSafeInteger(f[k])) totals[k] += f[k];
  }
  return result;
}

// Run before stopping an office, including direct executable swaps. Read
// captured help from the target platform. This tool never runs an input path.
function upgrade(input, expected) {
  let snapshot;
  try {
    snapshot = JSON.parse(input);
  } catch {
    // JSON.parse errors can quote arbitrary input.
    throw Error("Expected JSON containing service and help strings");
  }
  if (
    typeof snapshot?.service !== "string" ||
    typeof snapshot.help !== "string"
  )
    throw Error("Expected JSON containing service and help strings");
  const run = service(snapshot.service.split(/\r?\n/)).at(-1);
  if (!run?.start || run.exits || run.invalid || !run.indexedMiB)
    throw Error("Cannot verify the latest running office budget");
  const matches = [...snapshot.help.matchAll(/\(indexed_mib=(512|1024)\)/g)];
  if (matches.length !== 1 || snapshot.help.split("indexed_mib=").length !== 2)
    throw Error("Expected one supported indexed budget in staged --help");
  const runningMiB = run.indexedMiB;
  const expectedMiB = expected === undefined ? runningMiB : Number(expected);
  const stagedMiB = Number(matches[0][1]);
  if (stagedMiB !== expectedMiB)
    throw Error(
      `Expected ${expectedMiB} MiB, staged ${stagedMiB} MiB. Check MESH_TALK_INDEXED_RELAY_MIB before replacing the office.`,
    );
  return { start: run.start, runningMiB, expectedMiB, stagedMiB };
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  const [mode, option, ...extra] = process.argv.slice(2);
  if (
    extra.length ||
    !["service", "client", "upgrade"].includes(mode) ||
    (option !== undefined &&
      !(mode === "upgrade" && ["512", "1024"].includes(option)) &&
      !(mode === "client" && /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d$/.test(option)))
  )
    throw Error(
      "Expected service, client [YYYY-MM-DDTHH:MM:SS] or upgrade [512|1024]",
    );
  let input = "";
  process.stdin.setEncoding("utf8");
  for await (const chunk of process.stdin) {
    input += chunk;
    if (input.length > 1024 * 1024)
      throw Error("Expected one host's retained volumes");
  }
  if (mode === "upgrade") {
    try {
      console.log(JSON.stringify(upgrade(input, option)));
    } catch (error) {
      console.error(error.message);
      process.exitCode = 1;
    }
  } else {
    const lines = input.split(/\r?\n/);
    console.log(
      JSON.stringify(
        mode === "service" ? service(lines) : client(lines, option),
      ),
    );
  }
}
