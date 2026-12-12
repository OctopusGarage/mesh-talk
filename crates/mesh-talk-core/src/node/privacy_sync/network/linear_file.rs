//! Exact original file-chain export under the selected parent manifest.
use super::*;
use crate::eventlog::Author;
use crate::node::session::linear_file::{Cursor, Source};

pub(in crate::node) struct FileGrant {
    file: ParticipantView,
    parent: ParticipantView,
    pub(in crate::node) tail: EventId,
    author: Author,
    offer: EventId,
    group: bool,
    row: EventId,
    host: ConversationId,
    expires: Option<(u64, u64)>,
}

impl GuardedSyncStore<'_> {
    pub(in crate::node) fn file_prefix(
        &self,
        file: ConversationId,
        include_saved: bool,
    ) -> Result<Option<Cursor>, LogError> {
        if self.denied {
            return Ok(None);
        }
        let manifest = self.node.files.lock().expect("files lock").manifest(file)?;
        let Some(manifest) = manifest
            .filter(|m| m.protection().is_none() && m.kind() == Some(crate::file::FileKind::File))
        else {
            return Ok(None);
        };
        let Some((_, _, offer, _)) = self.node.incoming_offer(file, None, Some(&self.peer))? else {
            return Ok(None);
        };
        if self
            .node
            .attachment_consent_for_peer(file, offer, &self.peer)?
            != crate::node::attachment_consent::ReceiveDecision::Accepted
        {
            return Ok(None);
        }
        if include_saved {
            let saved = self
                .node
                .delivery
                .lock()
                .expect("delivery lock")
                .file_completion(offer);
            if let Some(id) = saved
                && self.node.historical_file_completion(file, id, &self.peer)?
            {
                return Ok(Some(Cursor {
                    offer,
                    total: manifest.chunk_count(),
                    next: manifest.chunk_count(),
                    last: Some(id),
                }));
            }
        }
        let total = manifest.chunk_count();
        self.node
            .signed_attachment_prefix(file, Author::from_ed25519(self.peer.ed25519_pub), total)
            .map(|prefix| {
                prefix.map(|(next, last)| Cursor {
                    offer,
                    total,
                    next,
                    last,
                })
            })
    }

    pub(in crate::node) fn original_file_page(
        &mut self,
        file: ConversationId,
        c: Cursor,
    ) -> Result<Source<FileGrant>, LogError> {
        if self.denied
            || self.pull_only
            || c.next > c.total
            || c.total == 0
            || (c.next == 0) != c.last.is_none()
        {
            return Ok(Source::Fallback);
        }
        if self.node.certified_sibling(&self.peer) && !self.node.device_sync_policy().attachments {
            return Ok(Source::Fallback);
        }
        let own = self.node.identity.public();
        let author = Author::from_ed25519(own.ed25519_pub);
        // The ordinary file projection restricts all parents. Bound aliases
        // before choosing the one signed manifest named by this receiver.
        let mut selected_scope = None;
        let paused = self.node.group_file_sharing_status().paused;
        for (index, scope) in self.node.manifest_scopes(file).enumerate() {
            if index == 64 {
                return Ok(Source::Fallback);
            }
            let scope = scope?;
            {
                let channels = self.node.channels.lock().expect("channels lock");
                if channels.state(&file).is_some()
                    || (channels.state(&scope.parent).is_some()
                        && (paused
                            || !channels.replica_enabled(scope.parent, &self.node.user_id())))
                {
                    return Ok(Source::Fallback);
                }
            }
            if scope.event == c.offer && scope.author == author && scope.parent != file {
                selected_scope = Some(scope)
            }
        }
        let Some(scope) = selected_scope else {
            return Ok(Source::Fallback);
        };
        if self.node.has_file_scope(scope.parent)? {
            return Ok(Source::Fallback);
        }
        let direct =
            scope.parent == crate::node::conversation::dm_conversation_id(&own, &self.peer);
        if !direct
            && (self.node.group_file_sharing_status().paused
                || self
                    .node
                    .group_file_offer_in(scope.parent, file, c.offer, &self.peer)?
                    .is_none())
        {
            return Ok(Source::Fallback);
        }
        let original = {
            let delivery = self.node.delivery.lock().expect("delivery lock");
            if delivery.manifest_event_erased(c.offer) {
                return Ok(Source::Fallback);
            }
            if direct {
                delivery
                    .cards_for_file(file)
                    .into_iter()
                    .find(|f| {
                        f.chunk_count == c.total
                            && (f.id == c.offer
                                || f.destinations.iter().any(|d| d.binding.event_id == c.offer))
                    })
                    .and_then(|f| f.final_chunk.map(|id| (id, f.id)))
            } else {
                let log = self.node.log.lock().expect("log lock");
                let (count, head) = log.count_and_last_id(&file)?;
                match head {
                    Some(id)
                        if count == u64::from(c.total)
                            && (delivery.staged_chain_current(&log, file, author, count)?
                                || log.repository()?.original_file_head_known(id)?) =>
                    {
                        Some((id, c.offer))
                    }
                    _ => None,
                }
            }
        };
        let Some((tail, row_id)) = original else {
            return Ok(Source::Fallback);
        };
        let Some(row) = self
            .node
            .received_files
            .lock()
            .expect("file rows lock")
            .entry(row_id)?
        else {
            return Ok(Source::Fallback);
        };
        let manifest = crate::node::files::validated_manifest(&row.plaintext);
        if row.from != own.user_id()
            || manifest.is_none_or(|m| {
                m.file_conv() != file
                    || m.protection().is_some()
                    || m.kind() != Some(crate::file::FileKind::File)
                    || m.chunk_count() != c.total
            })
            || self
                .node
                .recipient_expired(&row.plaintext, row_id, row.wall_clock)
            || self
                .node
                .recalls
                .lock()
                .expect("recall lock")
                .contains(row.conversation, row_id)?
            || self
                .node
                .account_suppression
                .lock()
                .expect("suppression lock")
                .contains(row.conversation, row_id)?
        {
            return Ok(Source::Fallback);
        }
        let expires =
            crate::expiry::deadline(&row.plaintext).map(|deadline| (deadline, row.wall_clock));
        let view = self.open_view(&file)?;
        {
            let log = self.node.log.lock().expect("log lock");
            let repo = log.repository()?;
            // The accepted local card binds the validated chain head. A fresh
            // append-only scope, its exact length and signed head survive restart.
            if !repo
                .history_sync_binding(&file)?
                .fresh_appends(u64::from(c.total))
                || log.count_and_last_id(&file)? != (u64::from(c.total), Some(tail))
                || repo
                    .authored_header(&file, author, c.total.into())?
                    .is_none_or(|h| h.id != tail || h.kind != EventKind::Message)
                || (c.next > 0
                    && repo
                        .authored_header(&file, author, c.next.into())?
                        .is_none_or(|h| Some(h.id) != c.last))
            {
                return Ok(Source::Fallback);
            }
        }
        let parent = match self.take_legacy_view(&scope.parent)? {
            Some(v) => v,
            None => self.open_view(&scope.parent)?,
        };
        let mut rows = 0usize;
        for _ in 0..64 {
            let step = self.prepare_view_step(&parent, PreparationBudget::default())?;
            rows += step.rows;
            if step.ready {
                let selected = {
                    let state = parent.preparation.lock().expect("preparation");
                    self.node
                        .log
                        .lock()
                        .expect("log lock")
                        .repository()?
                        .selected_contains(state.selection()?, scope.event)?
                };
                if !selected || !self.linear_file_principal(file)? {
                    return Ok(Source::Fallback);
                }
                self.validate_view(&parent)?;
                self.validate_view(&view)?;
                return Ok(Source::Ready(FileGrant {
                    file: view,
                    parent,
                    tail,
                    author,
                    offer: c.offer,
                    group: !direct,
                    row: row_id,
                    host: row.conversation,
                    expires,
                }));
            }
            if rows >= 128 {
                break;
            }
        }
        if self.retain_legacy_preparation(parent)?.is_some() {
            return Ok(Source::Fallback);
        }
        Ok(Source::Preparing)
    }

    pub(in crate::node) fn original_file_chunk(
        &self,
        g: &FileGrant,
        c: Cursor,
    ) -> Result<Event, LogError> {
        self.validate_view(&g.parent)?;
        self.validate_view(&g.file)?;
        if g.expires.is_some_and(|(deadline, wall)| {
            self.node.recipient_metadata_expired(deadline, g.row, wall)
        }) || self
            .node
            .recalls
            .lock()
            .expect("recall lock")
            .contains(g.host, g.row)?
            || self
                .node
                .account_suppression
                .lock()
                .expect("suppression lock")
                .contains(g.host, g.row)?
            || self
                .node
                .delivery
                .lock()
                .expect("delivery lock")
                .manifest_event_erased(g.offer)
            || (g.group
                && self
                    .node
                    .group_file_offer_in(
                        g.parent.conversation,
                        g.file.conversation,
                        g.offer,
                        &self.peer,
                    )?
                    .is_none())
        {
            return Err(LogError::StaleCursor);
        }
        let log = self.node.log.lock().expect("log lock");
        let repo = log.repository()?;
        if !repo
            .history_sync_binding(&g.file.conversation)?
            .fresh_appends(c.total.into())
        {
            return Err(LogError::StaleCursor);
        }
        // Repository allocation charges include the stored row, decoded event
        // and verification scratch. Wire serialization separately caps its frame.
        let event = repo
            .authored_file_chunk(&g.file.conversation, g.author, c.next, 4 * 57 * 1024)?
            .ok_or(LogError::StaleCursor)?;
        if event.parents.as_slice() != c.last.as_slice()
            || (c.next + 1 == c.total && event.id != g.tail)
        {
            return Err(LogError::StaleCursor);
        }
        Ok(event)
    }

    pub(in crate::node) fn finish_file_page(
        &mut self,
        g: FileGrant,
        confirmed: u32,
    ) -> Result<(), LogError> {
        self.validate_view(&g.file)?;
        self.validate_view(&g.parent)?;
        drop(self.retain_legacy_preparation(g.parent)?);
        if !g.group {
            let delivery = self.node.delivery.lock().expect("delivery lock");
            if delivery.file_card(g.row).is_some_and(|card| {
                card.destinations.iter().any(|d| {
                    d.active && d.binding.device == self.peer && d.binding.event_id == g.offer
                })
            }) {
                let old = self
                    .node
                    .outgoing_file_acks
                    .lock()
                    .expect("file progress lock")
                    .insert((g.row, g.offer), confirmed);
                if old != Some(confirmed) {
                    self.node.note_file_progress_change();
                }
            }
        }
        Ok(())
    }

    pub(in crate::node) fn accept_file_page(
        &mut self,
        file: ConversationId,
        cursor: &mut Cursor,
        events: Vec<Event>,
    ) -> Result<(), LogError> {
        let Some(first) = events.first() else {
            return Ok(());
        };
        let exact_prefix = first.conversation_id == file
            && first.author.ed25519_pub() == &self.peer.ed25519_pub
            && first.seq == u64::from(cursor.next) + 1
            && first.parents.as_slice() == cursor.last.as_slice();
        if exact_prefix
            && events.len() > 1
            && self
                .node
                .attachment_consent_for_peer(file, cursor.offer, &self.peer)?
                == crate::node::attachment_consent::ReceiveDecision::Accepted
        {
            match self.try_ingest_file_window(&events) {
                Ok(true) => {
                    cursor.next += events.len() as u32;
                    cursor.last = events.last().map(|event| event.id);
                    self.node.remember_direct_attachment_chunks(
                        events.iter().map(|event| (event.author, event.id)),
                    );
                    return Ok(());
                }
                Ok(false) => {}
                // A rejected record must not discard the valid prefix.
                Err(error) if error.is_peer_rejection() => {}
                Err(error) => return Err(error),
            }
        }
        for event in events {
            let id = event.id;
            self.accept_file_chunk(file, *cursor, event)?;
            cursor.next += 1;
            cursor.last = Some(id);
        }
        Ok(())
    }

    pub(in crate::node) fn accept_file_chunk(
        &mut self,
        file: ConversationId,
        c: Cursor,
        event: Event,
    ) -> Result<(), LogError> {
        if self.denied
            || self
                .node
                .attachment_consent_for_peer(file, c.offer, &self.peer)?
                != crate::node::attachment_consent::ReceiveDecision::Accepted
            || event.kind != EventKind::Message
            || event.conversation_id != file
            || event.author.ed25519_pub() != &self.peer.ed25519_pub
            || event.seq != u64::from(c.next) + 1
            || event.parents.as_slice() != c.last.as_slice()
        {
            return Err(LogError::StaleCursor);
        }
        NetworkSyncStore::ingest(self, event)?;
        Ok(())
    }
}
