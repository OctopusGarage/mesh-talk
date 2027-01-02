//! Reactions and recalls share Core's durable account controls. Network
//! attempts run under the participant after the synchronous host commit.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{AccountControlDispatch, Node};

const MAX_TARGETS: usize = 64;
const MAX_CURSOR: usize = 4096;
pub(super) const QUICK_REACTIONS: [&str; 8] = ["👍", "❤️", "😂", "🎉", "🙏", "🔥", "😮", "😢"];

#[derive(uniffi::Record)]
pub struct ReactionCount {
    pub id: String,
    pub emoji: String,
    pub count: u64,
    pub mine: bool,
}

#[derive(uniffi::Record)]
pub struct ReactionCounts {
    pub choices: Vec<String>,
    pub items: Vec<ReactionCount>,
    pub next: Option<String>,
    pub pending: bool,
}

impl State {
    fn control(
        &mut self,
        runtime: &Runtime,
        peer: &str,
        target: EventId,
        accept: impl FnOnce(
            &std::sync::Arc<Node>,
        ) -> std::result::Result<AccountControlDispatch, NodeError>,
    ) -> Result<()> {
        self.require_text(peer, target)?;
        if peer != self.node.account_id() && self.lan.is_none() {
            self.offline_routes()?;
        }
        self.accept_control(
            runtime,
            |node| accept(node).map_err(unavailable),
            AccountControlDispatch::flush,
        )
    }

    pub(super) fn accept_control<D, F>(
        &mut self,
        runtime: &Runtime,
        accept: impl FnOnce(&std::sync::Arc<Node>) -> Result<D>,
        flush: impl FnOnce(D) -> F,
    ) -> Result<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        // Never accept a new live control without room for its initial
        // best-effort flush. Offline admission starts no network work.
        let slot = self
            .lan
            .as_ref()
            .map(|_| {
                self.flush_slots
                    .clone()
                    .try_acquire_owned()
                    .map_err(|_| MobileError::Busy)
            })
            .transpose()?;
        let dispatch = accept(&self.node)?;
        if let (Some(lan), Some(slot)) = (&mut self.lan, slot) {
            let send = flush(dispatch);
            lan.register_host_task(runtime.spawn(async move {
                let _slot = slot;
                send.await;
            }));
        }
        Ok(())
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn reaction_counts(
        &self,
        account_id: String,
        targets: Vec<String>,
        cursor: Option<String>,
    ) -> Result<ReactionCounts> {
        key(&account_id)?;
        self.read_reactions(&account_id, false, targets, cursor)
    }

    pub fn group_reaction_counts(
        &self,
        group: String,
        targets: Vec<String>,
        cursor: Option<String>,
    ) -> Result<ReactionCounts> {
        self.read_reactions(&group, true, targets, cursor)
    }

    pub fn react_text(
        &self,
        account_id: String,
        message_id: String,
        emoji: String,
        remove: bool,
    ) -> Result<()> {
        if !QUICK_REACTIONS.contains(&emoji.as_str()) {
            return Err(MobileError::InvalidInput);
        }
        let id = EventId::new(decode(&message_id)?);
        self.access(|s, runtime| {
            s.control(runtime, &account_id, id, |node| {
                node.accept_account_reaction_if(&account_id, id, &emoji, remove, |commit| commit())
            })
        })
    }

    pub fn recall_text(&self, account_id: String, message_id: String) -> Result<()> {
        let id = EventId::new(decode(&message_id)?);
        self.access(|s, runtime| {
            s.control(runtime, &account_id, id, |node| {
                node.accept_account_recall_if(&account_id, id, |commit| commit())
            })
        })
    }
}

impl MobileSession {
    fn read_reactions(
        &self,
        account_id: &str,
        is_group: bool,
        targets: Vec<String>,
        cursor: Option<String>,
    ) -> Result<ReactionCounts> {
        if targets.is_empty()
            || targets.len() > MAX_TARGETS
            || cursor.as_ref().is_some_and(|c| c.len() > MAX_CURSOR)
        {
            return Err(MobileError::InvalidInput);
        }
        let selected = targets
            .iter()
            .map(|id| decode(id).map(EventId::new))
            .collect::<Result<Vec<_>>>()?;
        self.access(|s, _| {
            let page = match is_group {
                true => s.node.reaction_summaries(
                    s.active_group(account_id)?,
                    &selected,
                    cursor.as_deref(),
                ),
                false => {
                    s.node
                        .account_reaction_summaries(account_id, &selected, cursor.as_deref())
                }
            }
            .map_err(|error| match error {
                NodeError::Log(mesh_talk_core::eventlog::LogError::StaleCursor) => {
                    MobileError::Conflict
                }
                _ => MobileError::Unavailable,
            })?;
            let items = page
                .items
                .into_iter()
                .filter(|item| {
                    targets.contains(&item.target) && QUICK_REACTIONS.contains(&item.emoji.as_str())
                })
                .map(|item| ReactionCount {
                    id: item.target,
                    emoji: item.emoji,
                    count: item.count,
                    mine: item.from_me,
                })
                .collect();
            let choices = if cursor.is_none() {
                QUICK_REACTIONS.iter().map(|s| (*s).to_owned()).collect()
            } else {
                Vec::new()
            };
            Ok(ReactionCounts {
                choices,
                items,
                next: page.next,
                pending: page.pending,
            })
        })
    }
}
