//! Exact target resolution reuses qualified membership only under an unchanged
//! completed local selection. Remote custody always requires its own fresh probe.
use super::*;

#[derive(Default)]
struct ConfirmationLookup {
    outer: Option<EventId>,
    // True only after a ready selection proved actual absence. Missing bodies,
    // unavailable views and permission failures never produce this evidence.
    unselected: bool,
}

impl Node {
    fn validate_opaque_confirmation_source(
        &self,
        p: &OpaqueMailboxProgress,
        expected: &HistorySyncStamp,
    ) -> Result<(), LogError> {
        let conversation = p.conversation.ok_or(LogError::StaleCursor)?;
        let owner = self.sync_store(&p.recipient);
        let current = owner
            .lock()
            .expect("projection")
            .history_sync_stamp(&conversation)?;
        if current.as_ref() != Some(expected) {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }

    /// A source dispatch watermark is not current relay custody. Repair only an
    /// explicitly selected target, preserving failure and authorization checks.
    pub(in crate::node) async fn ensure_opaque_confirmation_custody<
        IO: AsyncRead + AsyncWrite + Unpin,
        F: Fn() -> bool + Sync,
    >(
        &self,
        channel: &mut crate::transport::SecureChannel<IO>,
        p: &mut OpaqueMailboxProgress,
        target: (EventId, EventId),
        source: &HistorySyncStamp,
        current: &F,
    ) -> Result<EventId, session::SessionError> {
        if !matches!(p.incremental, Mode::Active(_)) || !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let (inner, outer) = target;
        self.validate_opaque_confirmation_source(p, source)?;
        let held = session::request_durable_have(channel, p.mailbox.id(), outer).await?;
        if !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        self.validate_opaque_confirmation_source(p, source)?;
        if held && !self.segmented_history(inner)? {
            return Ok(outer);
        }
        let _repair_view = self.prepare_opaque_confirmation(p, current).await?;
        self.validate_opaque_confirmation_source(p, source)?;
        let outer = self
            .upload_history_event(channel, p, inner, current)
            .await?
            .ok_or(LogError::RelayEventTooLarge)?;
        self.validate_opaque_confirmation_source(p, source)?;
        if !self.upload_permitted(p, current) {
            return Err(session::SessionError::UnexpectedMessage);
        }
        Ok(outer)
    }

    /// Recreate the existing selected export for a target absent from the
    /// completed proof's bounded qualified membership memo.
    /// A completed scope can borrow a view just for this request. Retire
    /// that view only after lookup and any repair, including cancellation.
    async fn prepare_opaque_confirmation<F: Fn() -> bool + Sync>(
        &self,
        p: &mut OpaqueMailboxProgress,
        current: &F,
    ) -> Result<Option<TransientReadyView>, session::SessionError> {
        if !matches!(p.incremental, Mode::Active(_)) {
            return Ok(None);
        }
        let generation = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let Some(conversation) = p.conversation else {
            return Ok(None);
        };
        let permitted = || {
            self.upload_permitted(p, current)
                && self
                    .privacy
                    .generation
                    .load(std::sync::atomic::Ordering::Acquire)
                    == generation
        };
        let mut temporary = false;
        loop {
            if !permitted() {
                return Err(session::SessionError::UnexpectedMessage);
            }
            let ready = {
                let owner = self.sync_store(&p.recipient);
                let store = owner.lock().expect("projection");
                let mut entry = state(p).lease.0.lock().expect("upload entry");
                if entry.view.is_none() {
                    temporary = state(p).history_done;
                    entry.view = Some(Arc::new(store.open_history_upload(&conversation)?));
                }
                let (step, advanced) = {
                    let view = entry.view.as_ref().expect("confirmation view");
                    let before = view.preparation_progress();
                    // Both consumers validate the live view before and after
                    // reading membership or a body. A ready export needs no
                    // additional selection or terminal cursor step.
                    if before.2 {
                        break;
                    }
                    let step = store.prepare_history_upload_step(
                        view,
                        crate::eventlog::sync::network::PreparationBudget::default(),
                    )?;
                    let advanced = step.rows != 0
                        || step.edges != 0
                        || step.bytes != 0
                        || view.preparation_progress() != before;
                    (step, advanced)
                };
                entry.note_progress(advanced, generation, std::time::Instant::now());
                #[cfg(test)]
                HISTORY_METADATA_ROWS.with(|rows| rows.set(rows.get() + step.rows));
                step.ready
            };
            if ready {
                break;
            }
            if !permitted() {
                return Err(session::SessionError::UnexpectedMessage);
            }
            tokio::task::yield_now().await;
        }
        // Retaining a lease reacquires the entry. Release all guards first.
        let cleanup = temporary.then(|| TransientReadyView {
            lease: state(p).lease.retain(),
            retire: true,
        });
        if !permitted() {
            return Err(session::SessionError::UnexpectedMessage);
        }
        Ok(cleanup)
    }
    fn local_confirmation_certificate(
        &self,
        p: &OpaqueMailboxProgress,
    ) -> Result<Option<CompletedUpload>, LogError> {
        let Mode::Active(s) = &p.incremental else {
            return Ok(None);
        };
        let (Some(certificate), Some(conversation)) =
            (s.receipt.completed.as_ref(), p.conversation)
        else {
            return Ok(None);
        };
        // Selected membership belongs to the exact local source and recipient,
        // even after relay replacement. This does not qualify remote completion
        // or custody: the caller still probes/repairs the exact current wrapper.
        // Keep the original receipt's remote binding unchanged.
        let current = self
            .sync_store(&p.recipient)
            .lock()
            .expect("projection")
            .history_sync_stamp(&conversation)?;
        Ok((current.as_ref() == Some(&certificate.local)).then(|| certificate.clone()))
    }

    pub(in crate::node) async fn resolve_opaque_confirmation<F: Fn() -> bool + Sync>(
        &self,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        current: &F,
    ) -> Result<Option<EventId>, session::SessionError> {
        Ok(self
            .resolve_opaque_confirmation_at(p, inner, None, current)
            .await?
            .0)
    }

    pub(in crate::node::opaque_relay) async fn resolve_opaque_confirmation_at<
        F: Fn() -> bool + Sync,
    >(
        &self,
        p: &mut OpaqueMailboxProgress,
        inner: EventId,
        source: Option<&HistorySyncStamp>,
        current: &F,
    ) -> Result<(Option<EventId>, Option<TransientReadyView>), session::SessionError> {
        let generation = self
            .privacy
            .generation
            .load(std::sync::atomic::Ordering::Acquire);
        let permitted = || {
            self.upload_permitted(p, current)
                && self
                    .privacy
                    .generation
                    .load(std::sync::atomic::Ordering::Acquire)
                    == generation
        };
        if !permitted() {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let target = |certificate: &CompletedUpload| {
            certificate
                .targets
                .iter()
                .find(|(id, _)| *id == inner)
                .map(|(_, outer)| *outer)
        };
        // Modern publication just captured the exact source for custody.
        // Only reuse it for a positive selection in this synchronous turn.
        // Misses and reconstruction keep their independent observations.
        let selected = match (&p.incremental, source) {
            (Mode::Active(active), Some(stamp))
                if p.intent == MailboxIntent::HistoryPublication =>
            {
                active
                    .receipt
                    .completed
                    .as_ref()
                    .filter(|certificate| &certificate.local == stamp)
                    .and_then(target)
            }
            _ => None,
        };
        let before = if selected.is_none() {
            self.local_confirmation_certificate(p)?
        } else {
            None
        };
        if let Some(outer) = selected.or_else(|| before.as_ref().and_then(target)) {
            if !permitted() {
                return Err(session::SessionError::UnexpectedMessage);
            }
            // A memo certifies selected membership, never current relay custody.
            // The caller still performs its exact durable-have exchange.
            return Ok((Some(outer), None));
        }
        if let Some(certificate) = &before {
            let absent = self
                .opaque_upload_cache
                .lock()
                .expect("upload cache")
                .unselected_target(&state(p).key, &certificate.local, inner);
            if absent {
                // A runtime memo skips reconstruction only. Current authority
                // and fallible source observation still run for this request.
                if !permitted() {
                    return Err(session::SessionError::UnexpectedMessage);
                }
                if self
                    .local_confirmation_certificate(p)?
                    .as_ref()
                    .is_some_and(|after| after.local == certificate.local)
                {
                    if !permitted() {
                        return Err(session::SessionError::UnexpectedMessage);
                    }
                    return Ok((None, None));
                }
            }
        }
        let temporary = self.prepare_opaque_confirmation(p, current).await?;
        let lookup = self.lookup_opaque_confirmation(p, inner)?;
        let outer = lookup.outer;
        if !self.upload_permitted(p, current)
            || self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::Acquire)
                != generation
        {
            return Err(session::SessionError::UnexpectedMessage);
        }
        let after = self.local_confirmation_certificate(p)?;
        let qualified = before
            .as_ref()
            .zip(after.as_ref())
            .is_some_and(|(before, after)| {
                before.local == after.local
                    && before.remote == after.remote
                    && before.upper == after.upper
                    && before.revision == after.revision
            });
        if let Some(outer) = outer
            && qualified
        {
            state_mut(p)
                .receipt
                .completed
                .as_mut()
                .expect("qualified completion")
                .remember_target(inner, outer);
            self.save_mailbox_receipt(p)?;
        }
        if !self.upload_permitted(p, current)
            || self
                .privacy
                .generation
                .load(std::sync::atomic::Ordering::Acquire)
                != generation
        {
            return Err(session::SessionError::UnexpectedMessage);
        }
        if lookup.unselected && qualified {
            self.opaque_upload_cache
                .lock()
                .expect("upload cache")
                .remember_unselected(
                    &state(p).key,
                    &before.as_ref().expect("qualified source").local,
                    inner,
                );
        }
        Ok((outer, temporary))
    }

    fn lookup_opaque_confirmation(
        &self,
        p: &OpaqueMailboxProgress,
        inner: EventId,
    ) -> Result<ConfirmationLookup, session::SessionError> {
        let Mode::Active(s) = &p.incremental else {
            return Ok(ConfirmationLookup {
                outer: p
                    .uploaded()
                    .iter()
                    .find(|(id, _)| *id == inner)
                    .map(|(_, outer)| *outer),
                unselected: false,
            });
        };
        if !self.relay_send_allowed(&p.relay) {
            return Ok(ConfirmationLookup::default());
        }
        let owner = self.sync_store(&p.recipient);
        {
            let store = owner.lock().expect("projection");
            let entry = s.lease.0.lock().expect("upload entry");
            let Some(view) = &entry.view else {
                return Ok(ConfirmationLookup::default());
            };
            if !store.history_upload_contains(view, inner)? {
                return Ok(ConfirmationLookup {
                    outer: None,
                    unselected: true,
                });
            }
        }
        // Admission takes the cache before the entry. Keep only the lease
        // while checking the shared mapping, after verifying membership.
        if let Some(outer) = self.known_upload_wrapper(p.mailbox.id(), inner) {
            return Ok(ConfirmationLookup {
                outer: Some(outer),
                unselected: false,
            });
        }
        let store = owner.lock().expect("projection");
        let entry = s.lease.0.lock().expect("upload entry");
        let view = entry.view.as_ref().ok_or(LogError::StaleCursor)?;
        let event = match store.history_upload_event(view, inner, crate::transport::MAX_PLAINTEXT) {
            Ok(Some(event)) => event,
            Ok(None) | Err(LogError::PageBudgetTooSmall { .. }) => {
                return Ok(ConfirmationLookup::default());
            }
            Err(error) => return Err(error.into()),
        };
        let wrapper = if crate::eventlog::sync::encoded_event_size(&event) > MAX_INNER_BYTES {
            p.mailbox.segment_event(&event).map(|[_, head]| head)
        } else {
            p.mailbox.wrap(&event)
        };
        let outer = wrapper
            .map_err(|error| session::SessionError::Serialization(error.to_string()))?
            .id;
        store.validate_history_upload(view)?;
        self.remember_wrapper_id(p.mailbox.id(), inner, outer);
        Ok(ConfirmationLookup {
            outer: Some(outer),
            unselected: false,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn stamp(byte: u8) -> HistorySyncStamp {
        bincode::deserialize(&[byte; 32]).expect("fixed-size history fingerprint")
    }
    #[test]
    fn unselected_membership_is_bounded_scoped_and_version_qualified() {
        let mut cache = UploadCache::default();
        let inner = EventId::new([7; 32]);
        for index in 0..=MAX_UNSELECTED_TARGETS {
            cache.remember_unselected(&(index as u16).to_le_bytes(), &stamp(1), inner);
        }
        assert_eq!(cache.unselected.len(), MAX_UNSELECTED_TARGETS);
        assert!(!cache.unselected_target(&0u16.to_le_bytes(), &stamp(1), inner));
        let scope = (MAX_UNSELECTED_TARGETS as u16).to_le_bytes();
        assert!(cache.unselected_target(&scope, &stamp(1), inner));
        assert!(!cache.unselected_target(&scope, &stamp(1), EventId::new([8; 32])));
        assert!(!cache.unselected_target(&scope, &stamp(2), inner));
        assert!(
            !cache.unselected_target(&scope, &stamp(1), inner),
            "new source retires old absence evidence"
        );
        let before = cache.unselected.len();
        cache.remember_unselected(&[1; 257], &stamp(1), inner);
        assert_eq!(
            cache.unselected.len(),
            before,
            "oversized scope must not become retained metadata"
        );
        cache.clear();
        assert!(cache.unselected.is_empty());
    }
}
