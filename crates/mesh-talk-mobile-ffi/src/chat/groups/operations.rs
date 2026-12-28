use super::*;
use mesh_talk_core::node::{
    AccountGroupOperation as Action, AccountGroupOperationId as OperationId,
    AccountGroupOperationKind as Kind, AccountGroupOperationPhase as Phase,
    AccountGroupOperationQuery, AccountGroupOperationStatus as Status, AccountGroupTextInput,
};

#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum GroupAction {
    Accept,
    Decline,
    Rename,
    Invite,
    Remove,
    Transfer,
    Leave,
    Dissolve,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum OperationState {
    Waiting,
    Accepted,
    Reconciling,
    Attention,
    Committed,
    Cancelled,
    Rejected,
}

#[derive(uniffi::Record)]
pub struct GroupStatus {
    pub id: String,
    pub state: OperationState,
    pub primary_event: Option<String>,
}

impl From<Status> for GroupStatus {
    fn from(status: Status) -> Self {
        Self {
            id: status.id.to_hex(),
            state: match status.phase {
                Phase::WaitingForExecutor | Phase::AwaitingAcceptance => OperationState::Waiting,
                Phase::Accepted | Phase::Executing => OperationState::Accepted,
                Phase::Reconciling | Phase::CancellationRequested => OperationState::Reconciling,
                Phase::ActionRequired { .. } => OperationState::Attention,
                Phase::Rejected { .. } => OperationState::Rejected,
                Phase::Cancelled => OperationState::Cancelled,
                Phase::Committed => OperationState::Committed,
            },
            primary_event: status.primary_event.map(|id| hex::encode(id.as_bytes())),
        }
    }
}

impl State {
    pub(in crate::chat) fn pending_group_operations(
        &self,
        group: ConversationId,
    ) -> Result<Vec<GroupStatus>> {
        let query = AccountGroupOperationQuery {
            group: Some(group),
            pending_only: true,
            after: None,
            limit: 32,
        };
        Ok(self
            .node
            .list_account_group_operations(&self.node.account_id(), query)
            .map_err(unavailable)?
            .into_iter()
            .map(Into::into)
            .collect())
    }

    pub(crate) fn local_operation(&self, request: &str) -> Result<OperationId> {
        let id = OperationId::new(decode(request)?);
        if !self.node.is_local_account_group_operation(id) {
            return Err(MobileError::InvalidInput);
        }
        Ok(id)
    }

    pub(in crate::chat) fn group_text_accepted(
        &self,
        group: ConversationId,
        request: &str,
    ) -> Result<bool> {
        let id = self.local_operation(request)?;
        let Some(stored) = self
            .node
            .account_group_operation_status(&self.node.account_id(), id)
            .map_err(unavailable)?
        else {
            return Ok(false);
        };
        if stored.group != group || stored.kind != Kind::Text {
            return Err(MobileError::Conflict);
        }
        Ok(!matches!(
            stored.phase,
            Phase::Rejected { .. } | Phase::Cancelled
        ))
    }

    fn stage_group_draft(
        &mut self,
        group: &str,
        text: &str,
        reply: Option<String>,
        request: String,
        protection: Option<Protection>,
    ) -> Result<DocumentVersion> {
        let key = draft_key(group);
        let base = self.draft_version(group, &key)?;
        if let Some(doc) = self.node.account_document(&key).map_err(unavailable)? {
            let existing =
                Draft::read(doc.payload(), &doc.meta.writer_device, &self.node.user_id())?;
            if existing.text != text
                || existing.reply_to != reply
                || existing.protection != protection
            {
                return Err(MobileError::Conflict);
            }
        }
        self.draft_base = Some((group.into(), base));
        self.store(
            group,
            key,
            Draft {
                text: text.to_owned(),
                reply_to: reply,
                pending_request: Some(request),
                pending_expires_at_ms: None,
                protection,
            },
        )
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn group_operation_id(&self) -> Result<String> {
        self.access(|s, _| {
            s.node
                .new_account_group_operation_id(&s.node.account_id())
                .map(|id| id.to_hex())
                .map_err(unavailable)
        })
    }

    pub fn group_operation(&self, group: String, request: String) -> Result<GroupStatus> {
        let group = channel(&group)?;
        self.access(|s, _| {
            let id = s.local_operation(&request)?;
            s.node
                .account_group_operation_status(&s.node.account_id(), id)
                .map_err(unavailable)?
                .filter(|status| status.group == group)
                .map(Into::into)
                .ok_or(MobileError::Unavailable)
        })
    }

    /// Use the passive journal snapshot on refresh. Explicit status queries
    /// can schedule reconciliation and must not feed an invalidation loop.
    pub fn group_pending(&self, group: String) -> Result<Vec<GroupStatus>> {
        let group = channel(&group)?;
        self.access(|s, _| {
            s.group_role(group)?;
            s.pending_group_operations(group)
        })
    }

    pub fn group_text(
        &self,
        group: String,
        request: String,
        text: String,
        reply_to: Option<String>,
    ) -> Result<GroupStatus> {
        self.group_message(group, request, text, reply_to, None)
    }

    pub fn group_message(
        &self,
        group: String,
        request: String,
        text: String,
        reply_to: Option<String>,
        expires_at_ms: Option<u64>,
    ) -> Result<GroupStatus> {
        self.group_composed(group, request, text, reply_to, expires_at_ms, None)
    }

    pub fn group_composed(
        &self,
        group: String,
        request: String,
        text: String,
        reply_to: Option<String>,
        expires_at_ms: Option<u64>,
        protection: Option<Protection>,
    ) -> Result<GroupStatus> {
        self.submit_group_text(
            group,
            request,
            text,
            TextOrigin::Composer {
                reply_to,
                expires_at_ms,
                protection,
            },
        )
    }
}

impl MobileSession {
    pub(crate) fn submit_group_text(
        &self,
        group: String,
        request: String,
        text: String,
        origin: TextOrigin,
    ) -> Result<GroupStatus> {
        if text.trim().is_empty() || text.len() > MAX_TEXT {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            let channel = channel(&group)?;
            let id = s.local_operation(&request)?;
            let shared = matches!(origin, TextOrigin::Share);
            let (reply_to, expires_at_ms, protection) = match origin {
                TextOrigin::Composer {
                    reply_to,
                    expires_at_ms,
                    protection,
                } => (reply_to, expires_at_ms, protection),
                TextOrigin::Share => (None, None, None),
            };
            let parent = reply_to
                .as_deref()
                .map(decode)
                .transpose()?
                .map(EventId::new);
            let me = s.node.account_id();
            let existing = s
                .node
                .account_group_operation_status(&me, id)
                .map_err(unavailable)?;
            let stored = if existing.is_none() {
                // Only new admissions need a currently active membership.
                // A previously admitted ID is a receipt lookup. Core compares
                // its group and payload even while the UI projection catches up.
                s.active_group(&group)?;
                if let Some(target) = parent
                    && !s
                        .node
                        .channel_history_window(channel, target)
                        .map_err(unavailable)?
                        .is_some_and(|page| {
                            page.messages
                                .iter()
                                .any(|row| row.id == target && timeline::visible_text(row))
                        })
                {
                    return Err(MobileError::Unavailable);
                }
                // A synchronized account draft outlives a temporary chat.
                // Only ordinary groups stage the composer in that domain.
                let temporary = s.temporary_window(channel)?.is_some();
                if temporary && (shared || expires_at_ms.is_some()) {
                    return Err(MobileError::Unavailable);
                }
                if !shared && !temporary {
                    s.check_text_deadline(&group, expires_at_ms)?;
                }
                if temporary || shared {
                    None
                } else {
                    Some(s.stage_group_draft(&group, &text, reply_to, request, protection)?)
                }
            } else {
                None
            };
            let status = s
                .node
                .submit_account_group_text_if(
                    &me,
                    id,
                    channel,
                    AccountGroupTextInput {
                        text: text.into_bytes(),
                        reply_to: parent,
                        protection: protection.map(Into::into),
                        expires_at_ms,
                    },
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            if let Some(version) = stored
                && !matches!(status.phase, Phase::Cancelled | Phase::Rejected { .. })
            {
                // Admission owns the request now. On interrupted cleanup,
                // open_draft resolves this exact ID from the local journal.
                let _ = s.clear(&group, draft_key(&group), version);
            }
            Ok(status.into())
        })
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn group_react(
        &self,
        group: String,
        request: String,
        message: String,
        emoji: String,
        remove: bool,
    ) -> Result<GroupStatus> {
        if !super::super::actions::QUICK_REACTIONS.contains(&emoji.as_str()) {
            return Err(MobileError::InvalidInput);
        }
        let target = EventId::new(decode(&message)?);
        self.group_control(
            group,
            request,
            target,
            Action::React {
                target,
                emoji,
                remove,
            },
        )
    }

    pub fn group_recall(
        &self,
        group: String,
        request: String,
        message: String,
    ) -> Result<GroupStatus> {
        let target = EventId::new(decode(&message)?);
        self.group_control(group, request, target, Action::Recall { target })
    }

    pub fn group_action(
        &self,
        group: String,
        request: String,
        action: GroupAction,
        value: Option<String>,
    ) -> Result<GroupStatus> {
        let group = channel(&group)?;
        self.access(|s, _| {
            let id = s.local_operation(&request)?;
            let me = s.node.account_id();
            let role = s.group_role(group)?;
            let op = match (action, value) {
                (GroupAction::Accept, None) if role == GroupRole::Invited => {
                    Action::AcceptInvitation
                }
                (GroupAction::Decline, None) if role == GroupRole::Invited => {
                    Action::DeclineInvitation
                }
                (GroupAction::Leave, None) if role == GroupRole::Member => Action::LeaveAccount,
                (GroupAction::Dissolve, None) if role == GroupRole::Owner => Action::Dissolve,
                (GroupAction::Rename, Some(name)) if role == GroupRole::Owner => Action::Rename {
                    name: title(&name)?,
                },
                (kind, Some(target_account_id))
                    if role == GroupRole::Owner && target_account_id != me =>
                {
                    key(&target_account_id)?;
                    match kind {
                        GroupAction::Invite => Action::Invite { target_account_id },
                        GroupAction::Transfer => Action::TransferOwnership { target_account_id },
                        GroupAction::Remove => Action::RemoveAccount { target_account_id },
                        _ => return Err(MobileError::InvalidInput),
                    }
                }
                _ => return Err(MobileError::InvalidInput),
            };
            s.node
                .submit_account_group_operation_if(&me, id, group, op, |commit| commit())
                .map(Into::into)
                .map_err(unavailable)
        })
    }
}

impl MobileSession {
    fn group_control(
        &self,
        group: String,
        request: String,
        target: EventId,
        action: Action,
    ) -> Result<GroupStatus> {
        self.access(|s, _| {
            let group = s.active_group(&group)?;
            let id = s.local_operation(&request)?;
            let me = s.node.account_id();
            if s.node
                .account_group_operation_status(&me, id)
                .map_err(unavailable)?
                .is_none()
            {
                let mine = matches!(action, Action::Recall { .. });
                if !s
                    .node
                    .channel_history_window(group, target)
                    .map_err(unavailable)?
                    .is_some_and(|page| {
                        page.messages.iter().any(|row| {
                            row.id == target
                                && timeline::visible_text(row)
                                && (!mine || row.from_me)
                        })
                    })
                {
                    return Err(MobileError::Unavailable);
                }
            }
            s.node
                .submit_account_group_operation_if(&me, id, group, action, |commit| commit())
                .map(Into::into)
                .map_err(unavailable)
        })
    }
}
