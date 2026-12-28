//! Issue separate audience-specific permissions under the current phone grant.
//! The caller holds the phone and privacy read gates and supplies verified rows.
use super::{Announce, BrowserAccess, PublicIdentity};
use crate::node::AccountDocumentKey;
use mesh_talk_protocol::mailbox::browser::availability::{availability_reference, grant_text};
use std::time::{SystemTime, UNIX_EPOCH};

impl BrowserAccess {
    pub(super) fn availability_grants(
        &self,
        device: &PublicIdentity,
        proofs: &[Announce],
    ) -> Option<String> {
        let grant = self
            .node
            .account_document_meta(&AccountDocumentKey::PhoneGrant {
                device_id: device.user_id(),
            })?;
        if grant.tombstone || proofs.is_empty() {
            return None;
        }
        let accounts: Vec<_> = proofs.iter().filter_map(Announce::account_id).collect();
        // Discovery alone cannot delegate tracking. Consult the bounded history
        // owner before acquiring privacy state, then apply current exclusions.
        let known = self
            .node
            .contact_history_lookup()
            .matching_accounts(&accounts)
            .ok()?;
        let eligible = {
            let guard = self.node.privacy.state.read().ok()?;
            let policy = guard.as_ref().map(|s| &s.policy);
            if policy.is_some_and(|p| p.invisible()) {
                return None;
            }
            accounts
                .iter()
                .map(|id| {
                    policy.is_none_or(|p| p.allows_personal(Some(id)))
                        && (known.contains(id) || policy.is_some_and(|p| p.allows(id)))
                })
                .collect::<Vec<_>>()
        };
        if !eligible.iter().any(|allowed| *allowed) {
            return None;
        }
        let now = SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs();
        // Keep unchanged projections stable across foreground refreshes.
        let through = (now / 43200 + 2) * 43200;
        let owner = hex::encode(self.node.account.public().ed25519_pub);
        let writer = hex::encode(device.ed25519_pub);
        let generation = grant.revision.to_string();
        let grants = proofs
            .iter()
            .zip(eligible)
            .map(|(peer, allowed)| {
                if !allowed {
                    return None;
                }
                let account = hex::encode(peer.account_cert.as_ref()?.account_ed25519_pub);
                let tag = availability_reference(&owner, &account, through);
                let text = grant_text(&owner, &writer, &generation, through, &tag, "ps");
                Some((tag, hex::encode(self.node.account.sign(text.as_bytes()))))
            })
            .collect::<Vec<_>>();
        let projection =
            serde_json::json!(["mesh-talk-availability-v1", generation, through, grants]);
        crate::dm::seal(
            &self.node.identity,
            &device.x25519_pub,
            projection.to_string().as_bytes(),
        )
        .ok()
        .map(hex::encode)
    }
}
