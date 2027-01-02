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
        nonce: [u8; 32],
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
        let projection = serde_json::json!([
            "mesh-talk-availability-v1",
            generation,
            through,
            grants,
            hex::encode(nonce)
        ]);
        crate::dm::seal(
            &self.node.identity,
            &device.x25519_pub,
            projection.to_string().as_bytes(),
        )
        .ok()
        .map(hex::encode)
    }
}

impl BrowserAccess {
    // The caller owns the current enrollment read guard. Never grant alias
    // synchronization when the owner's optional Contacts category is off.
    pub(super) fn note_links(&self, device: &PublicIdentity, nonce: [u8; 32]) -> Option<String> {
        if !self.node.device_sync_policy().contacts {
            return None;
        }
        let epoch = |p: &PublicIdentity| {
            self.node
                .account_document_meta(&AccountDocumentKey::PhoneGrant {
                    device_id: p.user_id(),
                })
                .filter(|m| !m.tombstone && self.node.phone_grant_matches(p, m.content_hash))
                .map(|m| {
                    format!(
                        "{}\n{}\n{}",
                        hex::encode(p.ed25519_pub),
                        hex::encode(p.x25519_pub),
                        m.revision
                    )
                })
        };
        let local = epoch(device)?;
        let through =
            (SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_secs() / 43200 + 2) * 43200;
        let owner = hex::encode(self.node.account.public().ed25519_pub);
        let mut links = Vec::new();
        use mesh_talk_protocol::mailbox::browser::notes::{DOMAIN, notes_slot};
        for peer in self.node.linked_devices() {
            if peer.public == *device {
                continue;
            }
            let Some(sibling) = epoch(&peer.public) else {
                continue;
            };
            for (from, to) in [(&local, &sibling), (&sibling, &local)] {
                let scope = format!("{DOMAIN}\n{owner}\n{from}\n{to}");
                let permit = format!("{scope}\n{through}");
                let signature = hex::encode(self.node.account.sign(permit.as_bytes()));
                links.push((notes_slot(&scope), permit, signature));
            }
        }
        if links.is_empty() {
            return None;
        }
        let data = serde_json::json!([DOMAIN, hex::encode(nonce), links]);
        crate::dm::seal(
            &self.node.identity,
            &device.x25519_pub,
            data.to_string().as_bytes(),
        )
        .ok()
        .map(hex::encode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::{account::Account, device::DeviceIdentity},
        node::{SyncCategory, account_devices::AccountDevice, account_documents::tests::node},
    };

    #[tokio::test]
    async fn note_links_require_current_siblings_and_explicit_contact_sync() {
        let folder = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let desktop = node(&folder.path().join("desktop"), &account);
        let first = DeviceIdentity::generate();
        let second = DeviceIdentity::generate();
        for phone in [&first, &second] {
            desktop
                .account_devices
                .lock()
                .unwrap()
                .insert(AccountDevice {
                    public: phone.public(),
                    certificate: account.certify(&phone.public().ed25519_pub),
                })
                .unwrap();
            desktop.grant_phone(&phone.public()).unwrap();
        }
        let access = BrowserAccess::open(desktop.clone(), "https://desktop.local").unwrap();
        let links = || access.note_links(&first.public(), [4; 32]);
        assert!(links().is_none());
        desktop
            .set_device_sync_category(SyncCategory::Contacts, true)
            .unwrap();
        let cipher = hex::decode(links().unwrap()).unwrap();
        let source = desktop.identity.public().x25519_pub;
        assert!(crate::dm::open(&second, &source, &cipher).is_err());
        let bytes = crate::dm::open(&first, &source, &cipher).unwrap();
        let data: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(data[1], hex::encode([4; 32]));
        let rows = data[2].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        for (i, row) in rows.iter().enumerate() {
            let writer = mesh_talk_protocol::mailbox::browser::notes::notes_writer(
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_secs(),
                &hex::encode(account.public().ed25519_pub),
                &hex::encode(first.public().ed25519_pub),
                row[0].as_str().unwrap(),
                i == 0,
                row[1].as_str().unwrap(),
                row[2].as_str().unwrap(),
            );
            assert_eq!(
                writer,
                Some(hex::encode([&first, &second][i].public().ed25519_pub))
            );
        }
        desktop
            .set_device_sync_category(SyncCategory::Contacts, false)
            .unwrap();
        assert!(links().is_none());
        desktop
            .set_device_sync_category(SyncCategory::Contacts, true)
            .unwrap();
        desktop.revoke_phone(&second.public().user_id()).unwrap();
        assert!(links().is_none());
    }
}
