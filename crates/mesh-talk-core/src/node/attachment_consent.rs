//! Local, encrypted receive preferences and exact attachment decisions.
//! A manifest is an offer; chunk transfer is permitted only after this store says yes.

use crate::eventlog::EventId;
use crate::eventlog::{ConversationId, LogError};
use crate::identity::device::PublicIdentity;
use crate::node::{Node, NodeError};
#[cfg(test)]
use crate::storage::record_log::EncryptedRecordLog;
use serde::{Deserialize, Serialize};
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;

const MAGIC: &[u8; 6] = b"MTACPT";
#[cfg(test)]
const COMPACT_AFTER: usize = 8192;
mod indexed;
pub(crate) use indexed::IndexedAttachmentConsent;
pub(super) use indexed::PublicationPolicy;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub enum ReceiveDecision {
    Pending,
    Accepted,
    Declined,
}

/// Only a local user action can distinguish a paused download from an
/// unreviewed offer. Other devices receive the usual pending response.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AttachmentReceiveState {
    pub decision: Option<ReceiveDecision>,
    pub manual: bool,
    pub paused: bool,
}

impl ReceiveDecision {
    fn from_accept(accept: bool) -> Self {
        if accept {
            Self::Accepted
        } else {
            Self::Declined
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
enum Record {
    Global(bool),
    Contact { account: String, auto: Option<bool> },
    File { event: EventId, accept: bool },
}

/// Preferences apply to offers without exact decisions. Media is handled by the caller
/// before consulting this store. Every successful change is synced before publication.
#[cfg(test)]
pub struct AttachmentConsent {
    log: EncryptedRecordLog<Record>,
    global_auto: bool,
    contacts: HashMap<String, bool>,
    decisions: HashMap<EventId, (bool, u64)>,
    next_sequence: u64,
    writes: usize,
    generation: u64,
}

#[cfg(test)]
impl AttachmentConsent {
    /// Load the account-local encrypted preferences and exact offer decisions.
    pub fn open(path: &Path, password: &str) -> Result<Self, LogError> {
        let (log, records) = EncryptedRecordLog::open(path, password, MAGIC)?;
        let record_count = records.len();
        let mut store = Self {
            log,
            global_auto: false,
            contacts: HashMap::new(),
            decisions: HashMap::new(),
            next_sequence: 0,
            writes: 0,
            generation: 0,
        };
        for record in records {
            store.apply(record);
        }
        let live_records = 1 + store.contacts.len() + store.decisions.len();
        if record_count >= COMPACT_AFTER && record_count >= live_records.saturating_mul(2) {
            store.compact()?;
        }
        Ok(store)
    }

    fn apply(&mut self, record: Record) {
        self.generation = self.generation.wrapping_add(1);
        match record {
            Record::Global(auto) => self.global_auto = auto,
            Record::Contact { account, auto } => match auto {
                Some(auto) => {
                    self.contacts.insert(account, auto);
                }
                None => {
                    self.contacts.remove(&account);
                }
            },
            Record::File { event, accept } => {
                self.next_sequence += 1;
                self.decisions.insert(event, (accept, self.next_sequence));
            }
        }
    }

    fn write(&mut self, record: Record) -> Result<(), LogError> {
        self.log.append_durable(&record)?;
        self.apply(record);
        self.writes += 1;
        if self.writes >= COMPACT_AFTER {
            // The new decision is already durable. Compaction is maintenance; a
            // transient rewrite failure must not report the accepted action as failed.
            let _ = self.compact();
        }
        Ok(())
    }

    fn compact(&mut self) -> Result<(), LogError> {
        let mut records = vec![Record::Global(self.global_auto)];
        for (account, auto) in &self.contacts {
            records.push(Record::Contact {
                account: account.clone(),
                auto: Some(*auto),
            });
        }
        let mut decisions = self.decisions.iter().collect::<Vec<_>>();
        decisions.sort_unstable_by_key(|(_, (_, sequence))| *sequence);
        for (event, (accept, _)) in decisions {
            records.push(Record::File {
                event: *event,
                accept: *accept,
            });
        }
        self.log.rewrite(&records)?;
        // Count writes since the rewrite. The set of unique offers may itself
        // exceed COMPACT_AFTER; using its size here would rewrite on every send.
        self.writes = 0;
        Ok(())
    }

    /// Whether generic attachments are received automatically by default.
    pub fn global_auto(&self) -> bool {
        self.global_auto
    }

    /// Return a contact override, if one was set.
    pub fn contact_auto(&self, account: &str) -> Option<bool> {
        self.contacts.get(account).copied()
    }

    /// Durably set the account-wide default for generic attachments.
    pub fn set_global_auto(&mut self, auto: bool) -> Result<(), LogError> {
        self.write(Record::Global(auto))
    }

    /// Durably set or remove one contact's automatic receive override.
    pub fn set_contact_auto(&mut self, account: &str, auto: Option<bool>) -> Result<(), LogError> {
        if account.len() != 32 || !account.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Err(LogError::Serialization("invalid account id".into()));
        }
        self.write(Record::Contact {
            account: account.to_owned(),
            auto,
        })
    }

    /// Durably accept or decline one signed manifest event.
    pub fn decide(&mut self, event: EventId, accept: bool) -> Result<(), LogError> {
        self.write(Record::File { event, accept })
    }

    #[cfg(test)]
    pub fn status(&self, event: EventId, account: &str) -> ReceiveDecision {
        self.status_for_events(&[event], account)
    }

    /// Resolve exact decisions across equivalent signed offers before preferences.
    pub fn status_for_events(&self, events: &[EventId], account: &str) -> ReceiveDecision {
        let decision = events
            .iter()
            .filter_map(|event| self.decisions.get(event))
            .max_by_key(|(_, sequence)| sequence)
            .map(|(accept, _)| *accept);
        match decision {
            Some(true) => ReceiveDecision::Accepted,
            Some(false) => ReceiveDecision::Declined,
            None if self
                .contacts
                .get(account)
                .copied()
                .unwrap_or(self.global_auto) =>
            {
                ReceiveDecision::Accepted
            }
            None => ReceiveDecision::Pending,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ReceiveClass {
    Automatic,
    Video {
        group: Option<ConversationId>,
    },
    Attachment {
        group: Option<ConversationId>,
        size: u64,
    },
}

impl ReceiveClass {
    // Explicit decisions and unconditional media never need preference reads.
    fn resolve_with(
        self,
        explicit: Option<ReceiveDecision>,
        automatic: impl FnOnce() -> Result<bool, LogError>,
    ) -> Result<ReceiveDecision, LogError> {
        use ReceiveDecision::*;
        Ok(match (self, explicit) {
            (Self::Automatic, _) => Accepted,
            (_, Some(decision)) => decision,
            (_, None) if automatic()? => Accepted,
            _ => Pending,
        })
    }
}

type IncomingOffer = (ReceiveClass, String, EventId, PublicIdentity);

#[derive(Debug, Eq, PartialEq)]
pub(super) enum AttachmentPeerRole {
    Blocked,
    Replica,
    Sender(EventId),
}

impl Node {
    pub(in crate::node) fn queue_approved_incomplete_files(&self) {
        let book = self.files.lock().expect("files lock").clone();
        let schedule = self
            .attachment_consent
            .lock()
            .expect("consent lock")
            .request_download_scan(&book);
        if let Err(error) = schedule {
            log::warn!("file policy scan deferred: {error}");
        }
        self.file_pull_notify.notify_one();
        self.note_file_policy_change();
    }

    pub(in crate::node) fn incoming_offer(
        &self,
        file: ConversationId,
        event_id: Option<EventId>,
        sender: Option<&PublicIdentity>,
    ) -> Result<Option<IncomingOffer>, LogError> {
        self.incoming_offer_with_retained_event(file, event_id, sender, None)
            .map(|resolved| resolved.map(|(offer, _)| offer))
    }

    /// Reuse only an exact event already read and authenticated by the retained
    /// group-offer owner during this synchronous decision; never a wire event.
    pub(in crate::node) fn incoming_offer_with_retained_event(
        &self,
        file: ConversationId,
        event_id: Option<EventId>,
        sender: Option<&PublicIdentity>,
        retained: Option<&crate::eventlog::Event>,
    ) -> Result<Option<(IncomingOffer, crate::file::AnyManifest)>, LogError> {
        let book = self.files.lock().expect("files lock").clone();
        let retained = retained.filter(|event| Some(event.id) == event_id);
        let manifest = if let Some(event) = retained {
            let snapshot = {
                let log = self.log.lock().expect("log lock not poisoned");
                book.retained_offer_snapshot(file, event, &log)?
            };
            let Some(snapshot) = snapshot else {
                return Ok(None);
            };
            snapshot.validate()?
        } else {
            book.manifest_for_offer(file, event_id)?
        };
        let Some(manifest) = manifest else {
            return Ok(None);
        };
        let ids: Box<dyn Iterator<Item = Result<EventId, LogError>>> = match event_id {
            Some(id) => Box::new(std::iter::once(Ok(id))),
            None => Box::new(
                book.offers(Some(file), None)
                    .map(|offer| offer.map(|offer| offer.event)),
            ),
        };
        let mut selected = None;
        let own = self.identity.public();
        for id in ids {
            let id = id?;
            if event_id.is_some_and(|expected| expected != id) {
                continue;
            }
            let loaded;
            let event = if let Some(event) = retained {
                event
            } else {
                loaded = self.log.lock().expect("log lock not poisoned").get(&id)?;
                let Some(event) = loaded.as_ref() else {
                    continue;
                };
                event
            };
            if event.kind != crate::eventlog::EventKind::FileManifest
                || event.author.ed25519_pub() == &own.ed25519_pub
                || sender.is_some_and(|peer| event.author.ed25519_pub() != &peer.ed25519_pub)
            {
                continue;
            }
            let Some(proof) = self.historical_author(event.author.ed25519_pub()) else {
                continue;
            };
            if sender.is_some_and(|peer| proof.public() != *peer) {
                continue;
            }
            let direct = event.conversation_id
                == super::conversation::dm_conversation_id(&own, &proof.public());
            if direct
                && self.certified_sibling(&proof.public())
                && !self.device_sync_policy().attachments
            {
                continue;
            }
            // SDK/legacy device-only peers have no account certificate. Their
            // stable device fingerprint serves as the preference key.
            let account = proof
                .account_id()
                .unwrap_or_else(|| proof.public().user_id());
            if selected
                .as_ref()
                .is_none_or(|(_, _, previous, _)| id < *previous)
            {
                let class = if super::media_store::automatic_inline_image(&manifest)
                    || super::forwarding::inline_record(&manifest, super::forwarding::IMAGE_RECORD)
                    || super::media_store::inline_voice(&manifest)
                    || account == self.account_id()
                {
                    ReceiveClass::Automatic
                } else {
                    // A device-pair id can also carry channel membership. Only an
                    // unambiguous direct host may inherit a private auto grant.
                    let group = if direct && {
                        let log = self.log.lock().expect("log lock");
                        self.channel_checkpoints
                            .direct_offer_only(log.repository()?, event.conversation_id)?
                    } {
                        None
                    } else {
                        Some(event.conversation_id)
                    };
                    if super::media_store::inline_video(&manifest)
                        || (super::forwarding::inline_record(
                            &manifest,
                            super::forwarding::VIDEO_RECORD,
                        ) && manifest.size() <= super::media_store::INLINE_VIDEO_LIMIT)
                    {
                        ReceiveClass::Video { group }
                    } else {
                        ReceiveClass::Attachment {
                            group,
                            size: manifest.original_size(),
                        }
                    }
                };
                selected = Some((class, account, id, proof.public()));
            }
        }
        Ok(selected.map(|offer| (offer, manifest)))
    }

    /// A sender may query only its own exact manifest after the recipient has opened it.
    /// Unknown or not-yet-opened offers remain pending.
    pub(in crate::node) fn attachment_consent_for_peer(
        &self,
        file: ConversationId,
        manifest_event: EventId,
        peer: &PublicIdentity,
    ) -> Result<ReceiveDecision, crate::eventlog::LogError> {
        let Some((class, account, _, _)) =
            self.incoming_offer(file, Some(manifest_event), Some(peer))?
        else {
            return Ok(ReceiveDecision::Pending);
        };
        if class == ReceiveClass::Automatic {
            return Ok(ReceiveDecision::Accepted);
        }
        self.consent_for_file_account(class, self.equivalent_offer_decision(file)?, &account)
    }

    /// Status combines exact decisions across equivalent signed offers. Each
    /// traversal holds only one bounded metadata page.
    pub fn attachment_consent_status(
        &self,
        file: ConversationId,
    ) -> Result<Option<ReceiveDecision>, LogError> {
        Ok(self.attachment_receive_state(file)?.decision)
    }

    pub fn attachment_receive_state(
        &self,
        file: ConversationId,
    ) -> Result<AttachmentReceiveState, LogError> {
        self.check_attachment_offers(file, |_, _| {})
    }

    /// Collect routing hints while resolving each exact offer. A match does
    /// not end the scan: a later pending decision or read error must win.
    fn check_attachment_offers(
        &self,
        file: ConversationId,
        mut observe: impl FnMut(EventId, PublicIdentity),
    ) -> Result<AttachmentReceiveState, LogError> {
        let explicit = self.equivalent_offer_decision(file)?;
        let mut manual = false;
        let offers = self
            .files
            .lock()
            .expect("files lock")
            .offers(Some(file), None);
        let mut found = false;
        let mut pending = false;
        let mut accepted = false;
        for offer in offers {
            let Some((class, account, manifest, sender)) =
                self.incoming_offer(file, Some(offer?.event), None)?
            else {
                continue;
            };
            observe(manifest, sender);
            manual |= class != ReceiveClass::Automatic;
            found = true;
            match if class == ReceiveClass::Automatic {
                ReceiveDecision::Accepted
            } else {
                self.consent_for_file_account(class, explicit, &account)?
            } {
                ReceiveDecision::Pending => pending = true,
                ReceiveDecision::Accepted => accepted = true,
                ReceiveDecision::Declined => {}
            }
        }
        let decision = found.then_some(if pending {
            ReceiveDecision::Pending
        } else if accepted {
            ReceiveDecision::Accepted
        } else {
            ReceiveDecision::Declined
        });
        Ok(AttachmentReceiveState {
            decision,
            manual,
            paused: manual && explicit == Some(ReceiveDecision::Pending),
        })
    }

    /// Match incoming_offer's deterministic source across equivalent offers.
    /// This is a routing hint only. Dial completion requires a fresh decision.
    pub(super) fn accepted_download_source(
        &self,
        file: ConversationId,
    ) -> Result<Option<(EventId, PublicIdentity)>, LogError> {
        let mut source = None;
        let state = self.check_attachment_offers(file, |id, sender| {
            if source.as_ref().is_none_or(|(previous, _)| id < *previous) {
                source = Some((id, sender));
            }
        })?;
        Ok(source.filter(|_| state.decision == Some(ReceiveDecision::Accepted)))
    }

    /// Only the first exact sender match in offer order can identify the
    /// message to exchange with this authenticated peer. A replica has none.
    pub(super) fn attachment_peer_role(
        &self,
        file: ConversationId,
        peer: &PublicIdentity,
    ) -> Result<AttachmentPeerRole, LogError> {
        let mut role = AttachmentPeerRole::Replica;
        let state = self.check_attachment_offers(file, |id, sender| {
            if role == AttachmentPeerRole::Replica && sender == *peer {
                role = AttachmentPeerRole::Sender(id);
            }
        })?;
        Ok(if state.decision == Some(ReceiveDecision::Accepted) {
            role
        } else {
            AttachmentPeerRole::Blocked
        })
    }

    pub(in crate::node) fn attachment_chunk_author_allowed(
        &self,
        file: ConversationId,
        author: &[u8; 32],
    ) -> Result<bool, LogError> {
        let author = crate::eventlog::Author::from_ed25519(*author);
        let explicit = self.equivalent_offer_decision(file)?;
        let offers = self
            .files
            .lock()
            .expect("files lock")
            .offers(Some(file), Some(author));
        for offer in offers {
            if let Some((class, account, _, _)) =
                self.incoming_offer(file, Some(offer?.event), None)?
                && (class == ReceiveClass::Automatic
                    || self.consent_for_file_account(class, explicit, &account)?
                        == ReceiveDecision::Accepted)
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub(in crate::node) fn equivalent_offer_decision(
        &self,
        file: ConversationId,
    ) -> Result<Option<ReceiveDecision>, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .file_decision(file)
    }
    fn consent_for_file_account(
        &self,
        class: ReceiveClass,
        explicit: Option<ReceiveDecision>,
        account: &str,
    ) -> Result<ReceiveDecision, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .resolve(class, explicit, account)
    }

    pub fn video_auto(&self) -> Result<bool, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .video_auto()
    }

    pub fn set_video_auto(&self, auto: bool) -> Result<(), NodeError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .set_video_auto(auto)?;
        self.queue_approved_incomplete_files();
        Ok(())
    }

    pub fn decide_attachment(&self, file: ConversationId, accept: bool) -> Result<(), NodeError> {
        self.change_attachment_decision(file, ReceiveDecision::from_accept(accept))
    }

    /// Withdraw demand on this device without discarding committed ranges.
    /// Resuming uses the ordinary acceptance path and its capacity check.
    pub fn pause_attachment(&self, file: ConversationId) -> Result<(), NodeError> {
        let state = self.attachment_receive_state(file)?;
        if !state.manual
            || state.decision != Some(ReceiveDecision::Accepted)
            || self
                .attachment_card_status(file)?
                .is_none_or(|card| card.ready)
        {
            return Err(NodeError::InvalidInput(
                "attachment is not receiving".into(),
            ));
        }
        self.change_attachment_decision(file, ReceiveDecision::Pending)
    }

    fn change_attachment_decision(
        &self,
        file: ConversationId,
        decision: ReceiveDecision,
    ) -> Result<(), NodeError> {
        let accept = decision == ReceiveDecision::Accepted;
        let offers = self
            .files
            .lock()
            .expect("files lock")
            .offers(Some(file), None);
        let mut selected = None;
        for offer in offers {
            if let Some((
                ReceiveClass::Attachment { .. } | ReceiveClass::Video { .. },
                _,
                event,
                _,
            )) = self.incoming_offer(file, Some(offer?.event), None)?
            {
                selected = Some(event);
                break;
            }
        }
        let event = selected.ok_or_else(|| {
            NodeError::InvalidInput("attachment does not require approval or is unknown".into())
        })?;
        if accept {
            let manifest = self
                .files
                .lock()
                .expect("files lock")
                .manifest(file)?
                .ok_or_else(|| NodeError::InvalidInput("attachment no longer available".into()))?;
            self.check_attachment_space(&manifest)?;
        }
        // One durable decision covers all identical signed offer events for this file.
        let book = self.files.lock().expect("files lock").clone();
        {
            use crate::transport::diagnostics;
            let mut consent = self
                .attachment_consent
                .lock()
                .expect("consent lock not poisoned");
            let changed = decision != ReceiveDecision::Pending
                && diagnostics::observing_messages()
                && consent
                    .file_decision(file)
                    .is_ok_and(|current| current != Some(decision));
            consent.decide_download(&book, file, event, decision)?;
            if changed {
                diagnostics::record_message(|metrics| {
                    let counter = if accept {
                        &mut metrics.attachments_accepted
                    } else {
                        &mut metrics.attachments_declined
                    };
                    *counter = counter.saturating_add(1);
                });
            }
        }
        self.note_file_download_demand(file);
        self.note_file_progress_change();
        Ok(())
    }

    pub fn attachment_global_auto(&self) -> Result<bool, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock not poisoned")
            .global_auto()
    }

    pub fn attachment_contact_auto(&self, account: &str) -> Result<Option<bool>, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock not poisoned")
            .contact_auto(account)
    }

    pub fn attachment_group_auto(&self, group: ConversationId) -> Result<Option<bool>, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .group_auto(group)
    }

    pub fn set_attachment_group_auto(
        &self,
        group: ConversationId,
        auto: Option<bool>,
    ) -> Result<(), NodeError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .set_group_auto(group, auto)?;
        self.queue_approved_incomplete_files();
        Ok(())
    }

    /// Maximum original size in MiB for automatic ordinary file and folder receipt.
    pub fn attachment_auto_limit(&self) -> Result<Option<u32>, LogError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .auto_limit()
    }

    pub fn set_attachment_auto_limit(&self, mib: Option<u32>) -> Result<(), NodeError> {
        self.attachment_consent
            .lock()
            .expect("consent lock")
            .set_auto_limit(mib)?;
        self.queue_approved_incomplete_files();
        Ok(())
    }

    pub fn set_attachment_global_auto(&self, auto: bool) -> Result<(), NodeError> {
        self.attachment_consent
            .lock()
            .expect("consent lock not poisoned")
            .set_global_auto(auto)
            .map_err(NodeError::Log)?;
        self.queue_approved_incomplete_files();
        Ok(())
    }

    pub fn set_attachment_contact_auto(
        &self,
        account: &str,
        auto: Option<bool>,
    ) -> Result<(), NodeError> {
        self.attachment_consent
            .lock()
            .expect("consent lock not poisoned")
            .set_contact_auto(account, auto)
            .map_err(NodeError::Log)?;
        self.queue_approved_incomplete_files();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_implicit_receive_preferences_propagate_lookup_failures() {
        use ReceiveClass::{Attachment, Automatic, Video};
        use ReceiveDecision::{Accepted, Declined, Pending};
        let failed = || Err(LogError::StaleCursor);
        for class in [
            Attachment {
                group: None,
                size: 1,
            },
            Video { group: None },
        ] {
            assert!(matches!(
                class.resolve_with(None, failed),
                Err(LogError::StaleCursor)
            ));
            assert_eq!(
                class.resolve_with(Some(Declined), failed).unwrap(),
                Declined
            );
            assert_eq!(
                class.resolve_with(Some(Accepted), failed).unwrap(),
                Accepted
            );
            assert_eq!(class.resolve_with(Some(Pending), failed).unwrap(), Pending);
        }
        for explicit in [None, Some(Accepted), Some(Declined), Some(Pending)] {
            assert_eq!(Automatic.resolve_with(explicit, failed).unwrap(), Accepted);
        }
    }

    #[test]
    fn attachment_consent_warm_open_does_not_decode_retained_decisions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("attachment-consent.log");
        {
            let mut consent = AttachmentConsent::open(&path, "pw").unwrap();
            for sequence in 0u64..512 {
                let mut event = [0; 32];
                event[..8].copy_from_slice(&sequence.to_be_bytes());
                consent
                    .decide(EventId::new(event), sequence % 2 == 0)
                    .unwrap();
            }
        }
        let device = crate::identity::device::DeviceIdentity::generate();
        let account = crate::identity::account::Account::generate();
        let profile = indexed::tests::profile(root.path(), &device, &account);
        drop(IndexedAttachmentConsent::from_profile(profile.clone(), &path, "pw").unwrap());
        drop(profile);
        crate::storage::record_log::frame_observations::reset();
        let profile = indexed::tests::profile(root.path(), &device, &account);
        let consent = IndexedAttachmentConsent::from_profile(profile, &path, "pw").unwrap();
        assert_eq!(
            crate::storage::record_log::frame_observations::maximum_capacity(),
            0,
            "warm receive consent must read selected indexed facts, not replay every decision"
        );
        assert_eq!(
            consent
                .status(EventId::new([0; 32]), &"a".repeat(32))
                .unwrap(),
            ReceiveDecision::Accepted
        );
    }

    #[test]
    fn explicit_decline_survives_decision_limit_and_compaction() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("attachment-consent.log");
        let account = "a".repeat(32);
        let declined = EventId::new([1; 32]);
        let reapproved_alias = EventId::new([2; 32]);
        {
            let mut consent = AttachmentConsent::open(&path, "pw").unwrap();
            consent.set_global_auto(true).unwrap();
            consent.decide(declined, false).unwrap();
            consent.apply(Record::File {
                event: reapproved_alias,
                accept: true,
            });
            // Cross the previous 4096-decision eviction boundary.
            for index in 0..=4096 {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(index as u64 + 2).to_le_bytes());
                consent.apply(Record::File {
                    event: EventId::new(bytes),
                    accept: true,
                });
            }
            assert_eq!(
                consent.status(declined, &account),
                ReceiveDecision::Declined
            );
            assert_eq!(
                consent.status_for_events(&[declined, reapproved_alias], &account),
                ReceiveDecision::Accepted
            );
            consent.compact().unwrap();
        }
        let reopened = AttachmentConsent::open(&path, "pw").unwrap();
        assert_eq!(
            reopened.status(declined, &account),
            ReceiveDecision::Declined
        );
        assert_eq!(
            reopened.status_for_events(&[declined, reapproved_alias], &account),
            ReceiveDecision::Accepted
        );
    }

    #[test]
    fn reopening_many_unique_decisions_does_not_rewrite_the_encrypted_log() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("attachment-consent.log");
        {
            let mut consent = AttachmentConsent::open(&path, "pw").unwrap();
            for index in 0..COMPACT_AFTER {
                let mut bytes = [0; 32];
                bytes[..8].copy_from_slice(&(index as u64).to_le_bytes());
                consent.apply(Record::File {
                    event: EventId::new(bytes),
                    accept: true,
                });
            }
            consent.compact().unwrap();
        }
        let encrypted = std::fs::read(&path).unwrap();
        let reopened = AttachmentConsent::open(&path, "pw").unwrap();
        assert_eq!(reopened.decisions.len(), COMPACT_AFTER);
        assert_eq!(std::fs::read(&path).unwrap(), encrypted);
    }

    #[test]
    fn preferences_and_exact_decisions_survive_reopen() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("attachment-consent.log");
        let file = EventId::new([7; 32]);
        let account = "a".repeat(32);
        {
            let mut consent = AttachmentConsent::open(&path, "pw").unwrap();
            assert_eq!(consent.status(file, &account), ReceiveDecision::Pending);
            consent.set_global_auto(true).unwrap();
            assert_eq!(consent.status(file, &account), ReceiveDecision::Accepted);
            consent.set_contact_auto(&account, Some(false)).unwrap();
            assert_eq!(consent.status(file, &account), ReceiveDecision::Pending);
            consent.decide(file, true).unwrap();
            assert_eq!(consent.status(file, &account), ReceiveDecision::Accepted);
            consent.decide(file, false).unwrap();
            assert_eq!(consent.status(file, &account), ReceiveDecision::Declined);
        }
        let mut reopened = AttachmentConsent::open(&path, "pw").unwrap();
        assert!(reopened.global_auto());
        assert_eq!(reopened.contact_auto(&account), Some(false));
        assert_eq!(reopened.status(file, &account), ReceiveDecision::Declined);
        reopened.set_contact_auto(&account, None).unwrap();
        assert_eq!(reopened.contact_auto(&account), None);
        let later = EventId::new([8; 32]);
        assert_eq!(
            reopened.status_for_events(&[file, later], &account),
            ReceiveDecision::Declined
        );
        reopened.decide(later, true).unwrap();
        assert_eq!(
            reopened.status_for_events(&[file, later], &account),
            ReceiveDecision::Accepted
        );
    }
}
