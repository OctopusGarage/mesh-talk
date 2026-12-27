//! Fixed send-time deadlines, clock policy and local erasure on both sides.

use super::{DmEnvelope, Node, NodeError};
use crate::eventlog::event::EventId;

#[derive(PartialEq, Eq)]
struct ReceivedExpiryInputs {
    received: u64,
    files: u64,
    account: String,
    linked_devices: usize,
}

/// Successful unchanged scans retain only their authority/repository revisions
/// and earliest deadlines, never another per-message projection.
pub(super) struct ReceivedExpirySchedule {
    inputs: ReceivedExpiryInputs,
    wall: Option<u64>,
    monotonic: Option<std::time::Instant>,
}

impl ReceivedExpirySchedule {
    fn quiet(&self, inputs: &ReceivedExpiryInputs, wall: u64) -> bool {
        self.inputs == *inputs
            && self.wall.is_none_or(|at| wall < at)
            && self
                .monotonic
                .is_none_or(|at| std::time::Instant::now() < at)
    }

    fn retain(&mut self, deadline: u64, sent: u64, first_seen: std::time::Instant) {
        self.wall = Some(self.wall.map_or(deadline, |prior| prior.min(deadline)));
        let at = first_seen + recipient_lifetime(deadline, sent);
        self.monotonic = Some(self.monotonic.map_or(at, |prior| prior.min(at)));
    }
}

fn recipient_lifetime(deadline: u64, sent: u64) -> std::time::Duration {
    std::time::Duration::from_millis(deadline.saturating_sub(sent).min(30 * 24 * 60 * 60 * 1000))
}

/// Deadline authenticated inside either an account envelope or direct plaintext.
pub(in crate::node) fn plaintext_deadline(wire: &[u8]) -> Option<u64> {
    DmEnvelope::decode_ref(wire).map_or_else(
        || crate::expiry::deadline(wire),
        |envelope| crate::expiry::deadline(envelope.body),
    )
}

/// Sender-selected UTC deadline must still be in the future at acceptance.
pub(crate) fn validate_outgoing(deadline: Option<u64>) -> Result<(), NodeError> {
    if let Some(deadline) = deadline {
        let now = super::node::now_millis();
        if deadline <= now {
            return Err(NodeError::InvalidInput("expiration time has passed".into()));
        }
        if deadline > now.saturating_add(30 * 24 * 60 * 60 * 1000) {
            return Err(NodeError::InvalidInput(
                "expiration time is too far away".into(),
            ));
        }
    }
    Ok(())
}

impl Node {
    /// A read-only deadline projection must not start a new observation.
    pub(in crate::node) fn observed_recipient_deadline(
        &self,
        id: EventId,
        deadline: u64,
        sent: u64,
    ) -> Option<std::time::Instant> {
        self.expiry_first_seen
            .lock()
            .expect("expiry mutex")
            .get(&id)
            .map(|first| *first + recipient_lifetime(deadline, sent))
    }

    /// A backward clock change cannot make an observed message live forever.
    pub(in crate::node) fn recipient_expired(
        &self,
        wire: &[u8],
        id: EventId,
        sent_at_ms: u64,
    ) -> bool {
        let Some(deadline) = crate::expiry::deadline(wire) else {
            return false;
        };
        self.recipient_metadata_expired(deadline, id, sent_at_ms)
    }
    pub(in crate::node) fn recipient_metadata_expired(
        &self,
        deadline: u64,
        id: EventId,
        sent_at_ms: u64,
    ) -> bool {
        if deadline <= self.expiry_now() {
            return true;
        }
        let mut seen = self
            .expiry_first_seen
            .lock()
            .expect("expiry mutex not poisoned");
        seen.entry(id)
            .or_insert_with(std::time::Instant::now)
            .elapsed()
            >= recipient_lifetime(deadline, sent_at_ms)
    }
    pub(in crate::node) fn expired_received_file(
        &self,
        file_conv: crate::eventlog::event::ConversationId,
    ) -> Result<bool, crate::eventlog::LogError> {
        self.file_deadline_elapsed(file_conv, None)
    }

    // Local history limits apply to presentation and export, never to delivery or replication.
    pub(in crate::node) fn hidden_received_file(
        &self,
        file_conv: crate::eventlog::event::ConversationId,
    ) -> Result<bool, crate::eventlog::LogError> {
        self.file_deadline_elapsed(file_conv, self.history_hidden_through())
    }

    fn file_deadline_elapsed(
        &self,
        file_conv: crate::eventlog::event::ConversationId,
        cutoff: Option<u64>,
    ) -> Result<bool, crate::eventlog::LogError> {
        let files = self.received_files.lock().expect("files mutex");
        let mut after = None;
        loop {
            #[cfg(test)]
            tests::FILE_HEADER_PAGES.with(|calls| calls.set(calls.get() + 1));
            let page = files.file_headers(
                &file_conv,
                after,
                super::transcript_repository::TranscriptPageLimit::default(),
            )?;
            for h in page.rows {
                if self.temporary_hidden(h.conversation)?
                    || cutoff.is_some_and(|through| h.wall_clock <= through)
                {
                    return Ok(true);
                }
                let Some(deadline) = h.deadline else {
                    continue;
                };
                let id = EventId::new(h.key.as_slice().try_into().map_err(|_| {
                    crate::eventlog::LogError::CorruptFile("invalid file event key".into())
                })?);
                if self.recipient_metadata_expired(deadline, id, h.wall_clock) {
                    return Ok(true);
                }
            }
            // The bounded header query already looked ahead while we held
            // the file owner. Check every returned row before trusting EOF.
            let Some(next) = page.next else {
                return Ok(false);
            };
            after = Some(next);
        }
    }
    /// The process anchor prevents setting the wall clock backward from extending a deadline.
    /// Absolute time used by retained message expiry, with a monotonic floor.
    pub fn expiry_now(&self) -> u64 {
        let (start, wall) = self.expiry_clock_start;
        super::node::now_millis().max(wall.saturating_add(start.elapsed().as_millis() as u64))
    }

    pub(in crate::node) fn prune_expired_received(&self) -> Result<usize, NodeError> {
        self.clean_expiry().map(|(removed, _)| removed)
    }

    /// A successful cleanup reports whether any obligation still needs clock checks.
    pub(in crate::node) fn clean_expiry(&self) -> Result<(usize, bool), NodeError> {
        let (removed, message_deadlines) = self.prune_received_deadlines(false)?;
        let favorite_deadlines = self.prune_favorite_files()?;
        self.clean_temporary_chats()?;
        Ok((removed, message_deadlines || favorite_deadlines))
    }

    // After restart the previous monotonic anchor is gone. Fail closed for recipient
    // copies with deadlines: erasing early is preferable to extending their lifetime.
    pub(in crate::node) fn prune_expired_received_on_open(&self) -> Result<usize, NodeError> {
        self.prune_received_deadlines(true)
            .map(|(removed, _)| removed)
    }

    fn prune_received_deadlines(&self, restart: bool) -> Result<(usize, bool), NodeError> {
        let own_account = self.account_id();
        let own_devices: std::collections::HashSet<_> = self
            .linked_devices()
            .into_iter()
            .map(|device| device.public.user_id())
            .collect();
        let inputs = ReceivedExpiryInputs {
            received: self.received.lock().expect("received mutex").revision(),
            files: self.received_files.lock().expect("files mutex").revision(),
            account: own_account.clone(),
            linked_devices: own_devices.len(),
        };
        let scan = restart
            || !self
                .received_expiry_schedule
                .lock()
                .expect("expiry schedule mutex")
                .as_ref()
                .is_some_and(|schedule| schedule.quiet(&inputs, self.expiry_now()));
        let mut schedule = ReceivedExpirySchedule {
            inputs,
            wall: None,
            monotonic: None,
        };
        let mut removed = 0;
        for file in [false, true].into_iter().filter(|_| scan) {
            let mut after = None;
            loop {
                let page = if file {
                    self.received_files
                        .lock()
                        .expect("files mutex")
                        .deadline_page(None, after, 128)?
                } else {
                    self.received
                        .lock()
                        .expect("received mutex")
                        .deadline_page(None, after, 128)?
                };
                if page.is_empty() {
                    break;
                }
                for row in page {
                    after = Some(row.cursor);
                    let event_id = row.event_id.ok_or_else(|| {
                        crate::eventlog::LogError::CorruptFile(
                            "missing received deadline identity".into(),
                        )
                    })?;
                    let recipient = row.sender != own_account && !own_devices.contains(&row.sender);
                    if (restart && recipient)
                        || self.recipient_metadata_expired(
                            row.cursor.deadline,
                            event_id,
                            row.wall_clock,
                        )
                    {
                        removed += self.delete_message(
                            row.conversation,
                            row.logical_id.unwrap_or(event_id),
                            file || row.logical_id.is_some(),
                        )?;
                        self.expiry_first_seen
                            .lock()
                            .expect("expiry mutex")
                            .remove(&event_id);
                    } else if let Some(first_seen) = self
                        .expiry_first_seen
                        .lock()
                        .expect("expiry mutex")
                        .get(&event_id)
                        .copied()
                    {
                        schedule.retain(row.cursor.deadline, row.wall_clock, first_seen);
                    } else {
                        // Another cleanup may have retired this observation
                        // after classification. Recheck instead of certifying
                        // a deadline whose monotonic anchor disappeared.
                        schedule.wall = Some(0);
                    }
                }
            }
        }
        let mut after = None;
        loop {
            let page = self.sentlog.lock().expect("sent mutex").deadline_page(
                Some(self.expiry_now()),
                after,
                128,
            )?;
            if page.is_empty() {
                break;
            }
            for row in page {
                after = Some(row.cursor);
                let id = if let Some(id) = row.logical_id {
                    id
                } else {
                    let header = self
                        .sentlog
                        .lock()
                        .expect("sent mutex")
                        .header_by_ordinal(row.cursor.ordinal)?
                        .ok_or_else(|| {
                            crate::eventlog::LogError::CorruptFile(
                                "selected expiry row disappeared".into(),
                            )
                        })?;
                    self.sent_header_identity(&header)?
                };
                removed += self.delete_message(row.conversation, id, row.logical_id.is_some())?;
            }
        }
        let mut targets = Vec::new();
        let mut pending_deadlines = false;
        {
            let delivery = self.delivery.lock().expect("delivery lock not poisoned");
            for transaction in delivery.pending_transactions() {
                if let Some((message, deadline, account)) = transaction.outgoing_expiry() {
                    if deadline <= self.expiry_now() {
                        targets.push((
                            message.conversation,
                            message.logical_id,
                            account,
                            message.logical_id,
                        ));
                    } else {
                        pending_deadlines = true;
                    }
                }
            }
        }
        let mut seen = std::collections::HashSet::new();
        targets.retain(|target| seen.insert(*target));
        for (conv, id, account, event_id) in targets {
            removed += self.delete_message(conv, id, account)?;
            self.expiry_first_seen
                .lock()
                .expect("expiry mutex not poisoned")
                .remove(&event_id);
        }
        if removed > 0 {
            self.note_account_history_change();
        }
        let mut received_schedule = self
            .received_expiry_schedule
            .lock()
            .expect("expiry schedule mutex");
        if scan {
            // Stamp the inputs read BEFORE scanning. Concurrent appends or
            // authority changes then force another pass rather than being
            // certified by work that may not have visited them. Errors above
            // retain the previous schedule and remain retryable.
            *received_schedule = Some(schedule);
        }
        let received_deadlines = received_schedule
            .as_ref()
            .is_none_or(|entry| entry.wall.is_some());
        drop(received_schedule);
        let has_deadlines = received_deadlines
            || pending_deadlines
            || self.sentlog.lock().expect("sent mutex").has_deadlines()?;
        Ok((removed, has_deadlines))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    thread_local! {
        pub(super) static FILE_HEADER_PAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[test]
    fn file_deadlines_check_the_last_header_without_an_empty_tail_read() {
        use crate::{
            discovery::Announce,
            eventlog::ConversationId,
            identity::{account::Account, device::DeviceIdentity},
            node::{
                received_log::ReceivedEntry, test_support, transcript_repository::MAX_PAGE_ROWS,
            },
        };
        let dir = tempfile::tempdir().unwrap();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let (node, _, _) = test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let file = ConversationId::new([9; 32]);
        let manifest = crate::file::FileManifest {
            name: "sample.bin".into(),
            size: 1,
            mime: "application/octet-stream".into(),
            checksum: [1; 32],
            file_key: [2; 32],
            file_conv: file,
            chunk_count: 1,
        }
        .encode();
        let insert = |index: usize, deadline| {
            let mut key = [7; 32];
            key[..8].copy_from_slice(&(index as u64).to_be_bytes());
            node.received_files
                .lock()
                .unwrap()
                .record_durable(&ReceivedEntry {
                    event_id: EventId::new(key),
                    conversation: ConversationId::new([8; 32]),
                    from: "Peer".into(),
                    wall_clock: 1,
                    plaintext: crate::expiry::wrap(&manifest, deadline),
                })
                .unwrap();
        };
        let check = |expired, pages| {
            FILE_HEADER_PAGES.with(|calls| calls.set(0));
            assert_eq!(node.expired_received_file(file).unwrap(), expired);
            assert_eq!(FILE_HEADER_PAGES.with(|calls| calls.get()), pages);
        };
        check(false, 1);
        insert(0, None);
        check(false, 1);
        for i in 1..MAX_PAGE_ROWS {
            insert(i, None);
        }
        check(false, 1);
        insert(MAX_PAGE_ROWS, None);
        check(false, 2);
        insert(MAX_PAGE_ROWS + 1, Some(2));
        check(true, 2);
        assert_eq!(node.received_files.lock().unwrap().body_reads(), 0);
    }

    #[test]
    fn received_expiry_schedule_keeps_monotonic_and_authority_invalidations() {
        let inputs = || ReceivedExpiryInputs {
            received: 1,
            files: 2,
            account: "account".into(),
            linked_devices: 1,
        };
        let mut schedule = ReceivedExpirySchedule {
            inputs: inputs(),
            wall: None,
            monotonic: None,
        };
        let future = super::super::node::now_millis() + 3_600_000;
        schedule.retain(
            future,
            future - 10,
            std::time::Instant::now() - std::time::Duration::from_millis(20),
        );
        assert!(
            !schedule.quiet(&inputs(), future - 1000),
            "a future wall deadline cannot hide the already elapsed monotonic lifetime"
        );
        schedule.monotonic = None;
        assert!(schedule.quiet(&inputs(), future - 1000));
        assert!(!schedule.quiet(&inputs(), future));
        let mut changed = inputs();
        changed.linked_devices += 1;
        assert!(!schedule.quiet(&changed, future - 1000));
        changed = inputs();
        changed.received += 1;
        assert!(!schedule.quiet(&changed, future - 1000));
        changed = inputs();
        changed.files += 1;
        assert!(!schedule.quiet(&changed, future - 1000));
        changed = inputs();
        changed.account = "replacement".into();
        assert!(!schedule.quiet(&changed, future - 1000));
    }
}
