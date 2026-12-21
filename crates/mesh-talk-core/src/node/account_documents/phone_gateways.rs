//! Private, account-signed device directory. A certificate alone never grants browser access.
use super::*;
use crate::node::browser_access::{GatewayOffer, OfficeHint, merge_offices};
use crate::{identity::device::PublicIdentity, node::account_devices::AccountDevice};

fn certified_phone(meta: &AccountDocumentMeta, payload: &[u8]) -> Option<PublicIdentity> {
    let AccountDocumentKey::PhoneGrant { device_id } = &meta.key else {
        return None;
    };
    if meta.tombstone || payload.len() > 2048 {
        return None;
    }
    let device: AccountDevice = serde_json::from_slice(payload).ok()?;
    (device.public.user_id() == *device_id
        && device.certificate.account_ed25519_pub == meta.account_public
        && device
            .certificate
            .verify_for_device(&device.public.ed25519_pub))
    .then_some(device.public)
}

pub(super) fn valid_payload(meta: &AccountDocumentMeta, payload: &[u8]) -> bool {
    if meta.tombstone {
        return payload.is_empty();
    }
    match &meta.key {
        AccountDocumentKey::PhoneGrant { .. } => certified_phone(meta, payload).is_some(),
        AccountDocumentKey::PhoneGateway { device_id } => {
            device_id == &meta.writer_device
                && serde_json::from_slice::<GatewayOffer>(payload).is_ok_and(|offer| offer.valid())
        }
        _ => false,
    }
}

impl Node {
    fn publish_phone_record(
        &self,
        key: AccountDocumentKey,
        payload: &[u8],
    ) -> Result<bool, NodeError> {
        let removed = payload.is_empty();
        let changed = {
            let mut store = self.account_documents.lock().expect("documents mutex");
            let prior = store.meta(&key);
            if removed && prior.as_ref().is_none_or(|m| m.tombstone) {
                return Ok(false);
            }
            // Logical revisions avoid wall-clock skew. Re-enrollment advances
            // beyond the last observed withdrawal. Reopening a listener never
            // refreshes the phone's grant.
            let revision = prior.as_ref().map_or(1, |m| m.revision + 1);
            let meta = if let Some(old) = prior
                .filter(|m| !removed && !m.tombstone && m.content_hash == content_hash(payload))
            {
                old
            } else {
                AccountDocumentMeta::new(
                    &self.account,
                    self.user_id(),
                    key,
                    revision,
                    payload,
                    removed,
                )
            };
            store.merge(meta, payload)?
        };
        if changed {
            self.documents_changed_domain(Some(AccountDocumentDomain::DeviceHostname));
        }
        Ok(changed)
    }

    pub(in crate::node) fn publish_phone_gateway(
        &self,
        gateway: &GatewayOffer,
    ) -> Result<(), NodeError> {
        if !gateway.valid() {
            return Err(invalid());
        }
        self.publish_phone_record(
            AccountDocumentKey::PhoneGateway {
                device_id: self.user_id(),
            },
            &serde_json::to_vec(gateway).map_err(|_| invalid())?,
        )?;
        Ok(())
    }
    pub(in crate::node) fn grant_phone(&self, device: &PublicIdentity) -> Result<(), NodeError> {
        let certified = self
            .account_devices
            .lock()
            .expect("account devices")
            .certified_device(device)
            .cloned()
            .ok_or_else(invalid)?;
        let payload = serde_json::to_vec(&certified).map_err(|_| invalid())?;
        self.publish_phone_record(
            AccountDocumentKey::PhoneGrant {
                device_id: device.user_id(),
            },
            &payload,
        )?;
        Ok(())
    }
    pub(in crate::node) fn revoke_phone(&self, device_id: &str) -> Result<bool, NodeError> {
        self.publish_phone_record(
            AccountDocumentKey::PhoneGrant {
                device_id: device_id.to_owned(),
            },
            &[],
        )
    }
    // Authorization always reads the current signed head. Cache only
    // successful verification of the immutable payload under that hash.
    pub(in crate::node) fn phone_grant_hash(&self, device: &PublicIdentity) -> Option<[u8; 32]> {
        self.account_document_meta(&AccountDocumentKey::PhoneGrant {
            device_id: device.user_id(),
        })
        .filter(|m| !m.tombstone)
        .map(|m| m.content_hash)
    }
    pub(in crate::node) fn phone_grant_matches(
        &self,
        device: &PublicIdentity,
        hash: [u8; 32],
    ) -> bool {
        let Ok(Some(doc)) = self.account_document(&AccountDocumentKey::PhoneGrant {
            device_id: device.user_id(),
        }) else {
            return false;
        };
        doc.meta.content_hash == hash
            && certified_phone(&doc.meta, doc.payload()).as_ref() == Some(device)
    }

    pub(in crate::node) fn phone_gateways(
        &self,
        offices: &mut Vec<OfficeHint>,
    ) -> Vec<serde_json::Value> {
        let mut devices = self.linked_devices();
        devices.sort_by_key(|d| d.public.user_id());
        devices
            .into_iter()
            .filter_map(|d| {
                let device_id = d.public.user_id();
                if device_id == self.user_id() {
                    return None;
                }
                let doc = self
                    .account_document(&AccountDocumentKey::PhoneGateway { device_id })
                    .ok()??;
                let offer: GatewayOffer = serde_json::from_slice(doc.payload()).ok()?;
                merge_offices(offices, offer.offices);
                Some(serde_json::json!([
                    offer.origin,
                    hex::encode(d.public.ed25519_pub),
                    hex::encode(d.public.x25519_pub),
                    offer.root
                ]))
            })
            .take(64)
            .collect()
    }
}
