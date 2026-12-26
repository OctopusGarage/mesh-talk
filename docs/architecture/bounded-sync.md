# Bounded group synchronization

The production entrypoint is `request_sync_turn_paged`. New group peers use an
authorized outgoing range index, bounded exact body requests and reverse-role
exchange. Old peers use a separately bounded legacy compatibility turn. Explicit
`request_round_paged` remains a legacy drain API for callers that request it.

A new-profile turn admits at most 200 records and 1 MiB encoded bodies across both
directions, with eight synchronization RPCs. Exact durable-custody confirmation
is a separate bounded request. Source and receiver work each admit four pages,
32 insertions and 250 examined rows per page. Charged ready authorization/export
preparation reserves one of those four operation slots, leaving at most three
index pages; its aggregate allowance remains 64 rows, 512 edges and 8 MiB.
Operation counts are ceilings, not wall-clock latency guarantees.

A cold authorization pass can examine O(N) headers across bounded turns.
Ordinary appends reuse qualified prefixes. The full-history range index uses
the encrypted participant scratch pager. After restart, the node rebuilds
derived permission selections before using them.

`More` preserves local commit reports and uses fair continuation without failure
backoff. `Limited` parks without equality or custody claims. Interrupted legacy
exchanges retire their channel and retain the existing transport retry policy.

Explicit direct DM control and attachment-manifest exchanges use the bounded
legacy turn. Attachment bytes have a separate requester.

## Recent history

A foreground request makes at most four exchanges. A page admits up to 200
messages, 60 KiB of encoded event bodies and 1,000 examined rows, subject to
the transport frame limit. Older pages use an opaque continuation bound to
the source snapshot. Missing parents block causal admission. The continuation
allows the reader to request older records while the child remains uncommitted.
Once the parents arrive, a fresh page can commit the child. See the
[group history dialog](../help/topics/history.md#load-older-group-messages) for user actions and its
local display limit.

After sending a ready page with no continuation, release its selection to
the existing bounded range cache before waiting for another frame. This lets
a range request reuse an already prepared index while the connection stays
open. Keep the original snapshot for older-page cursors, including gaps.
A new first page still rechecks the current history and authorization.

## Stored ranges and repair

The derived range tree now uses the encrypted scratch SQLite pager. Retained
heap has a hard 32 MiB budget; derived SQL storage has a 512 MiB soft LRU quota
with one oversized plan admitted for progress. Per-selection conservative charge
counters make cache admission O(1), without scanning the cached tree each turn.
Failed builds reuse their namespace after bounded retirement. Navigation and
blocked frontiers stop at 4,096 entries rather than growing without bound.

An exact body request names content IDs in range order. On receipt, the node
orders the validated page by its included parent edges before submitting each
record to the existing admission gate. A parent outside the page still requires
retained ancestry or repair. This work is local to the received body budget.

Negotiated v2 ordered repair seeks ascending source-rank windows near at most
32 missing-parent anchors, preserving strict admission and ordinary turn limits.
An exhausted repair page resets Merkle verification; it cannot directly claim
whole-group equality. The existing protocol remains available to older peers.

During ordered forward repair, reverse preparation waits for the forward
dependencies to settle. Qualified SQL views and completed receiver snapshots
can survive ordinary appends. The node checks policy and destructive-change
fences before reuse. If the old principal cannot be reconstructed for append
reuse, qualification starts again. Storage errors propagate to the caller.

## Verification

Run a focused core regression from the checkout root, substituting a filter
from the table for `TEST_FILTER`:

```sh
make test-focused TEST_PACKAGE=mesh-talk-core TEST_FILTER=range_production_group_turns_converge_both_directions_and_refresh_pooled_view
```

| Test filter | Behavior exercised |
| --- | --- |
| `range_production_group_turns_converge_both_directions_and_refresh_pooled_view` | Two peers repair a 201-message chain, accept concurrent appends and resume synchronization on a reused connection. |
| `exhausted_recent_page_returns_warm_range_before_disconnect` | After the final page, an independent range checkout returns the original ready token on the open connection. |
| `recent_production_pages_stop_before_full_history_and_backfill_pinned_snapshot` | The foreground request stops after one page and an explicit continuation reads older records from the pinned snapshot. |
| `saturated_blocked_frontier_never_claims_completion_or_exceeds_bounds` | Saturating the blocked frontier keeps navigation bounded and leaves repair incomplete. |
| `sql_range_rebind_with_live_snapshot_preserves_binding_and_summary` | Rebinding the same index preserves its live snapshot and rejects a conflicting binding. |
| `pressure_retirement_is_oldest_first_and_updates_byte_accounting` | Cache pressure retires older entries and updates byte totals. |
| `late_initial_receive_keys_repair_an_already_present_message_through_history` | Later signed keys allow authorized repair of previously received ciphertext. |
