//! Account-authenticated witnesses of an exact authenticated durable-have exchange.
//! The holder's claim was session authenticated; it is not a transferable holder
//! signature and does not establish recipient delivery or reading.
use super::*;
use crate::{
    eventlog::{ConversationId, EventId},
    identity::device::PublicIdentity,
    node::account_devices::AccountDevice,
};

#[derive(Serialize, Deserialize)]
struct Observation {
    observer: AccountDevice,
    holder: PublicIdentity,
    holder_certificate: Option<crate::identity::account::DeviceCertificate>,
    post_office: bool,
}

pub(super) fn valid_payload(meta: &AccountDocumentMeta, payload: &[u8]) -> bool {
    let AccountDocumentKey::ChannelCustody { holder, .. } = &meta.key else {
        return false;
    };
    if meta.tombstone {
        return payload.is_empty();
    }
    let Ok(value) = serde_json::from_slice::<Observation>(payload) else {
        return false;
    };
    value.observer.public.user_id() == meta.writer_device
        && value.observer.certificate.verify()
        && value.observer.certificate.device_ed25519_pub == value.observer.public.ed25519_pub
        && value.observer.certificate.account_ed25519_pub == meta.account_public
        && value.holder.user_id() == holder.strip_prefix("relay:").unwrap_or(holder)
        && value
            .holder_certificate
            .as_ref()
            .is_none_or(|certificate| certificate.verify_for_device(&value.holder.ed25519_pub))
        && value.post_office == holder.starts_with("relay:")
}

#[cfg(test)]
thread_local! {
    static CUSTODY_CERTIFICATES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
/// One synchronous journal page. Event and holder authority stay per row.
/// Different signed event keys can reference the same immutable media object.
#[derive(Default)]
struct CustodyPage {
    observer: std::cell::OnceCell<AccountDevice>,
    verified: std::collections::BTreeSet<([u8; 32], usize)>,
}

fn custody_holder(holder: &PublicIdentity, post_office: bool) -> String {
    if post_office {
        format!("relay:{}", holder.user_id())
    } else {
        holder.user_id()
    }
}

impl Node {
    #[cfg(test)]
    pub(in crate::node) fn custody_certificate_builds(&self) -> usize {
        CUSTODY_CERTIFICATES.with(std::cell::Cell::get)
    }

    /// Publish or verify the signed head before updating the compatibility
    /// journal. Neither owner lock crosses the other write or notification.
    pub(in crate::node) fn publish_and_record_channel_custody(
        &self,
        channel: ConversationId,
        event: EventId,
        holder: &PublicIdentity,
        held: bool,
        post_office: bool,
    ) -> Result<bool, NodeError> {
        self.publish_custody_observation(channel, event, holder, held, post_office, None)?;
        let changed = self
            .channel_custody
            .lock()
            .expect("channel custody mutex")
            .record_published(event, &custody_holder(holder, post_office), held)?;
        if changed {
            use crate::storage::work_summary::{Activity, activity};
            activity(Activity::CustodyLiveChange);
            self.note_delivery_change();
        }
        Ok(changed)
    }

    #[cfg(test)]
    pub(in crate::node) fn publish_channel_custody(
        &self,
        channel: ConversationId,
        event: EventId,
        holder: &PublicIdentity,
        held: bool,
        migration: bool,
        post_office: bool,
    ) -> Result<(), NodeError> {
        self.publish_custody_observation(
            channel,
            event,
            holder,
            held,
            post_office,
            migration.then_some(&mut CustodyPage::default()),
        )
    }

    fn publish_custody_observation(
        &self,
        channel: ConversationId,
        event: EventId,
        holder: &PublicIdentity,
        held: bool,
        post_office: bool,
        mut page: Option<&mut CustodyPage>,
    ) -> Result<(), NodeError> {
        {
            let book = self.channels.lock().expect("channels mutex");
            if !book
                .state(&channel)
                .is_some_and(|state| self.channel_identity_matches_account(state))
            {
                return Err(invalid());
            }
        }
        let key = AccountDocumentKey::ChannelCustody {
            channel: hex::encode(channel.as_bytes()),
            event: hex::encode(event.as_bytes()),
            holder: custody_holder(holder, post_office),
        };
        let holder_certificate = self
            .historical_author(&holder.ed25519_pub)
            .filter(|proof| proof.public() == *holder)
            .and_then(|proof| proof.account_cert);
        let payload = if held {
            let observer = || {
                #[cfg(test)]
                CUSTODY_CERTIFICATES.with(|count| count.set(count.get() + 1));
                AccountDevice {
                    public: self.identity.public(),
                    certificate: self.account.certify(&self.identity.public().ed25519_pub),
                }
            };
            let observer = match &page {
                Some(page) => page.observer.get_or_init(observer).clone(),
                None => observer(),
            };
            serde_json::to_vec(&Observation {
                observer,
                holder: holder.clone(),
                holder_certificate,
                post_office,
            })
            .map_err(|_| invalid())?
        } else {
            Vec::new()
        };
        let migration = page.is_some();
        let mut recheck_scope = migration;
        let changed = loop {
            let mut store = self.account_documents.lock().expect("documents mutex");
            let previous = store.meta(&key);
            let identical = previous.as_ref().is_some_and(|meta| {
                meta.tombstone != held && (!held || meta.content_hash == content_hash(&payload))
            });
            // Replaying a legacy journal must not replace a newer observation,
            // but an identical record may repair its interrupted/missing blob.
            if migration && previous.is_some() && !identical {
                return Ok(());
            }
            if identical
                && held
                && let Some(meta) = &previous
            {
                let blob = (meta.content_hash, payload.len());
                // A hit cannot cover an incomplete row. Only a successful
                // read under this store lock can seed the page.
                if page
                    .as_ref()
                    .is_some_and(|page| page.verified.contains(&blob))
                    && meta.content_len as usize == payload.len()
                    && store.custody_migrated(&key)
                {
                    return Ok(());
                }
                if store.has_readable_custody_payload(&key, &payload) {
                    if let Some(page) = &mut page {
                        page.verified.insert(blob);
                    }
                    return Ok(());
                }
            }
            if recheck_scope {
                // Selection is only a hint. Never nest documents -> log, and
                // reconsider a concurrent replacement after reacquiring documents.
                drop(store);
                if self
                    .log
                    .lock()
                    .expect("log mutex")
                    .event_conversation(&event)?
                    != Some(channel)
                {
                    return Err(crate::eventlog::LogError::StaleCursor.into());
                }
                recheck_scope = false;
                continue;
            }
            let meta = if identical {
                previous.expect("identical observation exists")
            } else {
                let revision = previous
                    .map_or(0, |meta| meta.revision)
                    .checked_add(1)
                    .ok_or_else(invalid)?
                    .max(super::super::node::now_millis());
                AccountDocumentMeta::new(
                    &self.account,
                    self.user_id(),
                    key,
                    revision,
                    &payload,
                    !held,
                )
            };
            break store.merge(meta, &payload).map_err(|error| {
                // The bounded custody retry/migration owners retry this write;
                // no journal confirmation is fabricated after a failed commit.
                log::debug!(target: "mesh_talk::channel", "custody observation persistence failed: {error}");
                NodeError::Log(error)
            })?;
        };
        if changed {
            self.documents_changed_domain(Some(AccountDocumentDomain::ChannelCustody));
            self.note_delivery_change();
        }
        Ok(())
    }

    /// One bounded page: true is an observed end, false retains continuation.
    /// Errors preserve the last successfully published/skipped observation.
    pub(in crate::node) fn migrate_channel_custody(
        &self,
        after: &mut Option<(EventId, String)>,
    ) -> Result<bool, NodeError> {
        let mut unresolved = false;
        self.migrate_channel_custody_page(after, false, &mut unresolved)
    }

    /// On a projection-only change, revisit gaps without republishing signed
    /// observations. Journal changes and the rotating repair still check bytes.
    pub(in crate::node) fn migrate_channel_custody_page(
        &self,
        after: &mut Option<(EventId, String)>,
        projection_only: bool,
        unresolved: &mut bool,
    ) -> Result<bool, NodeError> {
        let rows = self
            .channel_custody
            .lock()
            .expect("custody mutex")
            .observations_after(after.as_ref())?;
        if rows.is_empty() {
            *after = None;
            return Ok(true);
        }
        let ids: Vec<_> = rows.iter().map(|((event, _), _)| *event).collect();
        let scopes = self
            .log
            .lock()
            .expect("log mutex")
            .event_conversation_page(&ids)?;
        let mut page = CustodyPage::default();
        for (((event, holder), held), channel) in rows.into_iter().zip(scopes) {
            if let Some(channel) = channel {
                let key = AccountDocumentKey::ChannelCustody {
                    channel: hex::encode(channel.as_bytes()),
                    event: hex::encode(event.as_bytes()),
                    holder: holder.clone(),
                };
                let migrated = || {
                    self.account_documents
                        .lock()
                        .expect("documents mutex")
                        .custody_migrated(&key)
                };
                if projection_only && migrated() {
                    *after = Some((event, holder));
                    continue;
                }
                let current = self
                    .channels
                    .lock()
                    .expect("channels mutex")
                    .state(&channel)
                    .is_some_and(|state| self.channel_identity_matches_account(state));
                if current {
                    let post_office = holder.starts_with("relay:");
                    let public = if let Some(device) = holder.strip_prefix("relay:") {
                        self.historical_identity_proof(device)
                            .filter(|proof| proof.post_office && proof.verify())
                            .map(|proof| proof.public())
                    } else {
                        self.channels
                            .lock()
                            .expect("channels mutex")
                            .state(&channel)
                            .and_then(|state| {
                                state
                                    .members()
                                    .iter()
                                    .find(|member| member.user_id() == holder)
                                    .cloned()
                            })
                    };
                    if let Some(public) = public {
                        self.publish_custody_observation(
                            channel,
                            event,
                            &public,
                            held,
                            post_office,
                            Some(&mut page),
                        )?;
                    }
                }
                if !*unresolved && !migrated() {
                    *unresolved = true;
                }
            } else {
                *unresolved = true;
            }
            *after = Some((event, holder));
        }
        Ok(false)
    }

    #[cfg(test)]
    pub(in crate::node) fn channel_custody_holder_binding(
        &self,
        key: &AccountDocumentKey,
    ) -> Option<(PublicIdentity, Option<String>)> {
        self.channel_custody_holder_binding_with_verifier(
            key,
            &mut super::super::channels::CustodyCertificateVerifier::default(),
            None,
        )
    }

    pub(in crate::node) fn channel_custody_holder_binding_with_verifier(
        &self,
        key: &AccountDocumentKey,
        verifier: &mut super::super::channels::CustodyCertificateVerifier,
        locators: Option<&crate::node::media_store::LocatorPage>,
    ) -> Option<(PublicIdentity, Option<String>)> {
        let document = {
            let store = self.account_documents.lock().expect("documents mutex");
            if let Some(bindings) = &verifier.repair_bindings {
                let current = store.meta(key).filter(|meta| !meta.tombstone)?;
                if let Some(binding) = bindings.get(&(current.content_hash, current.content_len)) {
                    return Some(binding.clone());
                }
            }
            store.get_with_locators(key, locators).ok()??
        };
        let value: Observation = serde_json::from_slice(document.payload()).ok()?;
        let account = value
            .holder_certificate
            .filter(|certificate| {
                verifier.verify(self, &value.holder, certificate)
                    && certificate.device_ed25519_pub == value.holder.ed25519_pub
            })
            .map(|certificate| certificate.account_id());
        let binding = (value.holder, account);
        if let Some(bindings) = &mut verifier.repair_bindings
            && bindings.len() < 256
        {
            bindings.insert(
                (document.meta.content_hash, document.meta.content_len),
                binding.clone(),
            );
        }
        Some(binding)
    }

    pub(in crate::node) fn channel_custody_observations(
        &self,
        channel: ConversationId,
        event: EventId,
    ) -> Vec<AccountDocumentMeta> {
        let channel = hex::encode(channel.as_bytes());
        let event = hex::encode(event.as_bytes());
        let start = AccountDocumentKey::ChannelCustody {
            channel: channel.clone(),
            event: event.clone(),
            holder: String::new(),
        };
        self.account_documents
            .lock()
            .expect("documents mutex")
            .list_custody(&start, &channel, &event)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custody_reopen_shares_verified_bytes_but_not_live_readability() {
        let dir = tempfile::tempdir().unwrap();
        let account = Account::generate();
        let observer = DeviceIdentity::generate().public();
        let holder = DeviceIdentity::generate().public();
        let payload = serde_json::to_vec(&Observation {
            observer: AccountDevice {
                public: observer.clone(),
                certificate: account.certify(&observer.ed25519_pub),
            },
            holder: holder.clone(),
            holder_certificate: None,
            post_office: false,
        })
        .unwrap();
        let open = || {
            store::AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub)
                .unwrap()
        };
        let mut store = open();
        let rows: Vec<_> = (0..32)
            .map(|event| {
                let key = AccountDocumentKey::ChannelCustody {
                    channel: "1".repeat(64),
                    event: format!("{event:064x}"),
                    holder: holder.user_id(),
                };
                let meta =
                    AccountDocumentMeta::new(&account, observer.user_id(), key, 1, &payload, false);
                assert!(store.merge(meta.clone(), &payload).unwrap());
                meta
            })
            .collect();
        let domain = AccountDocumentDomain::ChannelCustody;
        let digest = store.digest(domain);
        assert_ne!(digest, [0; 32]);
        drop(store);
        let store = open();
        assert_eq!(store.digest(domain), digest);
        assert_eq!(store.body_read_count(), 1);
        store.remove_blob_for_test(rows[0].content_hash);
        assert!(store.get(&rows[1].key).is_err());
        drop(store);
        let mut store = open();
        assert_eq!(store.digest(domain), [0; 32]);
        assert_eq!(store.body_read_count(), rows.len());
        assert!(store.merge(rows[0].clone(), &payload).unwrap());
        drop(store);
        let store = open();
        assert_eq!(store.body_read_count(), 1);
        assert_eq!(store.digest(domain), digest);
        assert!(store.get(&rows[1].key).unwrap().is_some());
    }

    #[test]
    fn channel_custody_witness_binds_observer_holder_account_and_role() {
        let account = Account::generate();
        let observer = DeviceIdentity::generate();
        let holder = DeviceIdentity::generate();
        let holder_account = Account::generate();
        let mut value = Observation {
            observer: AccountDevice {
                public: observer.public(),
                certificate: account.certify(&observer.public().ed25519_pub),
            },
            holder: holder.public(),
            holder_certificate: Some(holder_account.certify(&holder.public().ed25519_pub)),
            post_office: false,
        };
        let key = AccountDocumentKey::ChannelCustody {
            channel: "1".repeat(64),
            event: "2".repeat(64),
            holder: holder.public().user_id(),
        };
        let payload = serde_json::to_vec(&value).unwrap();
        let meta = AccountDocumentMeta::new(
            &account,
            observer.public().user_id(),
            key.clone(),
            1,
            &payload,
            false,
        );
        assert!(valid_payload(&meta, &payload));
        let foreign = Account::generate();
        let foreign_meta = AccountDocumentMeta::new(
            &foreign,
            observer.public().user_id(),
            key.clone(),
            1,
            &payload,
            false,
        );
        assert!(!valid_payload(&foreign_meta, &payload));
        value.holder_certificate = Some(holder_account.certify(&observer.public().ed25519_pub));
        assert!(!valid_payload(&meta, &serde_json::to_vec(&value).unwrap()));
        value.holder_certificate = None;
        value.post_office = true;
        assert!(
            !valid_payload(&meta, &serde_json::to_vec(&value).unwrap()),
            "member and relay namespaces cannot be confused"
        );
        let relay = AccountDocumentKey::ChannelCustody {
            channel: "1".repeat(64),
            event: "2".repeat(64),
            holder: format!("relay:{}", holder.public().user_id()),
        };
        let payload = serde_json::to_vec(&value).unwrap();
        let relay_meta = AccountDocumentMeta::new(
            &account,
            observer.public().user_id(),
            relay.clone(),
            2,
            &payload,
            false,
        );
        assert!(valid_payload(&relay_meta, &payload));
        let tombstone =
            AccountDocumentMeta::new(&account, observer.public().user_id(), relay, 3, &[], true);
        assert!(valid_payload(&tombstone, &[]));
        let dir = tempfile::tempdir().unwrap();
        let mut store =
            store::AccountDocumentStore::open(dir.path(), "pw", &account.public().ed25519_pub)
                .unwrap();
        assert!(store.merge(relay_meta.clone(), &payload).unwrap());
        assert!(store.merge(tombstone.clone(), &[]).unwrap());
        assert!(
            !store.merge(relay_meta, &payload).unwrap(),
            "relay tombstones also reject stale positive replay"
        );
        assert_eq!(store.meta(&tombstone.key).unwrap(), tombstone);
    }
}
