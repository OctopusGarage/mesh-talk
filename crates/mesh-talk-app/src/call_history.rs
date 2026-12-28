//! Both native hosts project the same private account documents into a
//! personal timeline. The Core query applies the conversation deletion floor.
use mesh_talk_core::node::{AccountDocumentKey, CallOutcome, CallSummary, Node, NodeError};
use std::collections::BTreeMap;

/// Select a single observation per call. A failed sibling pickup must not
/// hide a completed connection, even when the failure arrived later.
pub fn recent_direct_calls(
    node: &Node,
    peer: &str,
    limit: usize,
    since_ms: u64,
) -> Result<Vec<(u64, CallSummary)>, NodeError> {
    let mut calls = BTreeMap::<String, (u8, u64, CallSummary)>::new();
    for doc in node.recent_call_documents(peer, limit, since_ms)? {
        let AccountDocumentKey::CallHistory {
            started_ms,
            call_id,
            ..
        } = &doc.meta.key
        else {
            continue;
        };
        let Ok(mut call) = serde_json::from_slice::<CallSummary>(doc.payload()) else {
            continue;
        };
        let priority = match call.outcome {
            CallOutcome::Completed => 3,
            CallOutcome::Interrupted if call.seconds.is_some() => 2,
            CallOutcome::Interrupted => 1,
            CallOutcome::Failed => 0,
        };
        if calls
            .get(call_id)
            .is_none_or(|previous| priority > previous.0)
        {
            call.call_id.clone_from(call_id);
            calls.insert(call_id.clone(), (priority, *started_ms, call));
        }
    }
    let mut rows: Vec<_> = calls
        .into_values()
        .map(|(_, time, call)| (time, call))
        .collect();
    rows.sort_by_key(|(time, _)| *time);
    Ok(rows)
}
