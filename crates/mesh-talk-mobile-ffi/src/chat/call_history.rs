//! Call summaries are private account documents. The transient checkpoint
//! handle owns neither the node nor a second copy of the transcript.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{AccountDocumentMeta, CallOutcome, Node};
use std::sync::{Arc, Weak};

#[derive(uniffi::Record)]
pub struct CallDetails {
    pub account: String,
    pub device: String,
    pub call_id: String,
    pub started_ms: u64,
    pub outgoing: bool,
    pub video: bool,
}

#[derive(uniffi::Object)]
pub struct CallCheckpoint {
    owner: Weak<Node>,
    document: AccountDocumentMeta,
    outgoing: bool,
    video: bool,
}

#[derive(uniffi::Enum)]
pub enum CallResult {
    Completed,
    Interrupted,
    Failed,
}

#[derive(uniffi::Record)]
pub struct CallLine {
    pub call_id: String,
    pub started_ms: u64,
    pub outgoing: bool,
    pub video: bool,
    pub result: CallResult,
    pub seconds: Option<u64>,
}

fn payload(
    outgoing: bool,
    video: bool,
    outcome: CallOutcome,
    seconds: Option<u64>,
) -> Result<Vec<u8>> {
    // call_id belongs to the document key, not the serialized payload.
    serde_json::to_vec(&serde_json::json!({ "outgoing": outgoing, "video": video,
        "outcome": outcome, "seconds": seconds }))
    .map_err(unavailable)
}

impl State {
    fn begin_call_record(&self, call: CallDetails, outcome: CallOutcome) -> Result<CallCheckpoint> {
        key(&call.account)?;
        key(&call.device)?;
        if !self
            .call_peers()?
            .get(&call.device)
            .is_some_and(|(account, _)| *account == call.account)
        {
            return Err(MobileError::Unavailable);
        }
        let document = self
            .node
            .put_account_document_if(
                AccountDocumentKey::CallHistory {
                    peer_account: call.account,
                    call_id: call.call_id,
                    started_ms: call.started_ms,
                    floor: None,
                },
                payload(call.outgoing, call.video, outcome, None)?,
                None,
                |commit| commit(),
            )
            .map_err(unavailable)?;
        Ok(CallCheckpoint {
            owner: Arc::downgrade(&self.node),
            document,
            outgoing: call.outgoing,
            video: call.video,
        })
    }

    pub(super) fn call_lines(&self, account: &str, limit: usize) -> Result<Vec<CallLine>> {
        if self.node.account_id() == account {
            return Ok(Vec::new());
        }
        Ok(
            mesh_talk_app::recent_direct_calls(&self.node, account, limit, 0)
                .map_err(unavailable)?
                .into_iter()
                .map(|(started_ms, call)| CallLine {
                    call_id: call.call_id,
                    started_ms,
                    outgoing: call.outgoing,
                    video: call.video,
                    result: match call.outcome {
                        CallOutcome::Interrupted => CallResult::Interrupted,
                        CallOutcome::Completed => CallResult::Completed,
                        CallOutcome::Failed => CallResult::Failed,
                    },
                    seconds: call.seconds,
                })
                .collect(),
        )
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn checkpoint_call(&self, call: CallDetails) -> Result<Arc<CallCheckpoint>> {
        self.access(|s, _| {
            s.begin_call_record(call, CallOutcome::Interrupted)
                .map(Arc::new)
        })
    }

    pub fn failed_call(&self, call: CallDetails) -> Result<()> {
        self.access(|s, _| s.begin_call_record(call, CallOutcome::Failed).map(drop))
    }

    pub fn finish_call(
        &self,
        call: Arc<CallCheckpoint>,
        seconds: u64,
        interrupted: bool,
    ) -> Result<()> {
        self.access(|s, _| {
            if !call.owner.ptr_eq(&Arc::downgrade(&s.node)) {
                return Err(MobileError::Unavailable);
            }
            let outcome = if interrupted {
                CallOutcome::Interrupted
            } else {
                CallOutcome::Completed
            };
            // Use the exact key (including deletion floor) and CAS version.
            // A stale completion must never retry as a new record.
            s.node
                .put_account_document_if(
                    call.document.key.clone(),
                    payload(call.outgoing, call.video, outcome, Some(seconds))?,
                    Some(call.document.version()),
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            Ok(())
        })
    }
}
