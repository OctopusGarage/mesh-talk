//! Project Core's profile policy on demand. Neither Kotlin nor directory
//! presentation owns a second allow/block list.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::{Node, PermissionSource, PrivacySnapshot};
use std::io;

#[derive(Clone, Copy, Debug, PartialEq, Eq, uniffi::Enum)]
pub enum ReplyAccess {
    Manual,
    Initiated,
}

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct ContactAccess {
    pub account_id: String,
    pub name: String,
    pub reply: Option<ReplyAccess>,
    pub blocked: bool,
}

#[derive(Debug, PartialEq, Eq, uniffi::Record)]
pub struct PersonalPolicy {
    pub account_id: String,
    pub device_id: String,
    pub approved_only: bool,
    pub rules: Vec<ContactAccess>,
}

#[derive(uniffi::Enum)]
pub enum PermissionAction {
    ApprovedOnly,
    Reply,
    Block,
}

#[derive(uniffi::Record)]
pub struct PermissionReview {
    pub account_id: String,
    pub device_id: String,
    pub approved_only: bool,
    pub contact: Option<ContactAccess>,
}

fn rule(snapshot: &PrivacySnapshot, id: &str) -> ContactAccess {
    let grant = snapshot
        .allowed_accounts
        .binary_search_by(|r| r.id.as_str().cmp(id))
        .ok()
        .map(|i| &snapshot.allowed_accounts[i]);
    ContactAccess {
        account_id: id.to_owned(),
        name: grant.map(|r| r.name.clone()).unwrap_or_default(),
        reply: grant.map(|r| match r.source {
            PermissionSource::Initiated => ReplyAccess::Initiated,
            PermissionSource::Manual => ReplyAccess::Manual,
        }),
        blocked: snapshot
            .blocked_accounts
            .binary_search_by(|r| r.as_str().cmp(id))
            .is_ok(),
    }
}

fn project(node: &Node) -> PersonalPolicy {
    let snapshot = node.privacy_snapshot();
    let ids: std::collections::BTreeSet<_> = snapshot
        .allowed_accounts
        .iter()
        .map(|r| &r.id)
        .chain(&snapshot.blocked_accounts)
        .collect();
    PersonalPolicy {
        account_id: node.account_id(),
        device_id: node.user_id(),
        approved_only: snapshot.contacts_only,
        rules: ids.into_iter().map(|id| rule(&snapshot, id)).collect(),
    }
}

impl PermissionReview {
    fn matches(&self, node: &Node) -> bool {
        let snapshot = node.privacy_snapshot();
        self.account_id == node.account_id()
            && self.device_id == node.user_id()
            && self.approved_only == snapshot.contacts_only
            && self
                .contact
                .as_ref()
                .is_none_or(|peer| rule(&snapshot, &peer.account_id) == *peer)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn personal_policy(&self) -> Result<PersonalPolicy> {
        self.access(|s, _| {
            // Before the first connection there may be no policy store.
            // Never show the SDK's unconfigured defaults as saved choices.
            if s.lan.is_none() {
                s.offline_routes()?;
            }
            Ok(project(&s.node))
        })
    }

    pub fn update_personal_permission(
        &self,
        expected: PermissionReview,
        action: PermissionAction,
        enabled: bool,
    ) -> Result<PersonalPolicy> {
        self.access(|s, runtime| {
            if s.lan.is_none() {
                s.offline_routes()?;
            }
            if !expected.matches(&s.node) {
                return Err(MobileError::Conflict);
            }
            if let Some(peer) = &expected.contact {
                key(&peer.account_id)?;
                if peer.account_id == expected.account_id {
                    return Err(MobileError::InvalidInput);
                }
                if enabled
                    && peer.reply.is_none()
                    && !peer.blocked
                    && !s.listed_contact(&peer.account_id)?
                {
                    return Err(MobileError::Unavailable);
                }
            }
            let node = &s.node;
            // Core acquires the policy gate first. Recheck only the reviewed
            // fields under it, before the commit takes the state write lock.
            // The callback never tries to acquire the mobile session again.
            let mut stale = false;
            let authorize = |commit: &mut dyn FnMut() -> io::Result<()>| {
                if !expected.matches(node) {
                    stale = true;
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                commit()
            };
            let result = match (action, &expected.contact) {
                (PermissionAction::ApprovedOnly, None) => {
                    runtime.block_on(node.set_personal_privacy_guarded(None, enabled, authorize))
                }
                (PermissionAction::Block, Some(peer)) => runtime.block_on(
                    node.set_personal_privacy_guarded(Some(&peer.account_id), enabled, authorize),
                ),
                (PermissionAction::Reply, Some(peer)) => {
                    // A new manual grant publishes private return presence.
                    // Revocation is local and remains available offline.
                    if enabled && (peer.blocked || s.lan.is_none()) {
                        return Err(MobileError::Unavailable);
                    }
                    runtime.block_on(node.set_allowed_guarded(&peer.account_id, enabled, authorize))
                }
                _ => return Err(MobileError::InvalidInput),
            };
            if stale {
                return Err(MobileError::Conflict);
            }
            result.map_err(unavailable)?;
            Ok(project(node))
        })
    }
}
