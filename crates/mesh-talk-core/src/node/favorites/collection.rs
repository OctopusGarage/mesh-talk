//! Canonical snapshot capture and account-local favorites queries.
use super::*;

impl Node {
    /// Coalesced invalidation for the account-owned collection. Consumers
    /// re-read a bounded page and never receive snapshots through the watch.
    pub fn subscribe_message_favorite_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.favorites
            .lock()
            .expect("favorites mutex")
            .subscribe_changes()
    }

    /// Favorite snapshots have no reveal policy. Reject a retained canonical
    /// protected source rather than turning that snapshot into another reveal path.
    /// A failed canonical read is logged and denies local snapshot access too.
    pub(in crate::node) fn favorite_has_protected_content(
        &self,
        favorite: &MessageFavorite,
    ) -> bool {
        self.favorite_protection(favorite).unwrap_or_else(|error| {
            log::warn!("favorite content eligibility denied: {error}");
            true
        })
    }

    /// Export must distinguish protected content from an unfinished or failed
    /// read: the latter aborts publication instead of silently losing a favorite.
    pub(in crate::node) fn favorite_protection(
        &self,
        favorite: &MessageFavorite,
    ) -> Result<bool, NodeError> {
        for file in favorite
            .messages
            .iter()
            .filter_map(|message| message.file.as_ref())
        {
            if let Some(conv) = conversation(&file.file_conv)
                && self
                    .files
                    .lock()
                    .expect("files mutex")
                    .manifest(conv)?
                    .is_some_and(|manifest| manifest.protection().is_some())
            {
                return Ok(true);
            }
        }
        let source = &favorite.source;
        let selected: Vec<_> = source
            .message_ids
            .iter()
            .filter_map(|id| {
                conversation(id).map(|conv| crate::eventlog::EventId::new(*conv.as_bytes()))
            })
            .collect();
        let (conv, account) = if source.kind == "account" {
            (
                crate::node::conversation::account_conversation_id(
                    &self.account_id(),
                    &source.target,
                ),
                Some(source.target.as_str()),
            )
        } else {
            let Some(conv) = conversation(&source.target) else {
                return Ok(true);
            };
            (conv, None)
        };
        let context = self.project_history(
            conv,
            account,
            crate::node::queries::HistorySelection::Selected(&selected),
        )?;
        Ok(context.is_some_and(|context| {
            context
                .messages
                .iter()
                .any(|entry| entry.protection.is_some())
        }))
    }

    pub fn list_message_favorites(
        &self,
        query: &str,
        offset: usize,
        limit: usize,
    ) -> Result<MessageFavoriteList, NodeError> {
        if query.chars().count() > 200 || limit == 0 || limit > 100 || offset > MAX_FAVORITES {
            return Err(invalid("invalid favorites page or query"));
        }
        let query = query.trim().to_lowercase();
        let store = self.favorites.lock().expect("favorites mutex");
        let now = self.expiry_now();
        let mut items: Vec<_> = store
            .current
            .values()
            .filter(|r| !r.removed)
            .map(|r| &r.favorite)
            .filter(|favorite| !self.favorite_has_protected_content(favorite))
            .filter(|f| {
                query.is_empty()
                    || [&f.metadata.title, &f.metadata.description, &f.source_label]
                        .into_iter()
                        .chain(f.metadata.notes.values())
                        .any(|s| s.to_lowercase().contains(&query))
                    || f.messages.iter().any(|m| {
                        m.sender_name.to_lowercase().contains(&query)
                            || (m.expires_at_ms.is_none_or(|end| end > now)
                                && (m.text.to_lowercase().contains(&query)
                                    || m.file.as_ref().is_some_and(|file| {
                                        if crate::file::sticker::valid_manifest(
                                            &file.name, &file.mime, file.size, file.media,
                                        ) && let Some(metadata) =
                                            crate::file::sticker::from_name(&file.name)
                                        {
                                            metadata.fallback.to_lowercase().contains(&query)
                                                || metadata.label.is_some_and(|label| {
                                                    label.to_lowercase().contains(&query)
                                                })
                                        } else {
                                            file.name.to_lowercase().contains(&query)
                                        }
                                    })))
                    })
            })
            .collect();
        items.sort_by(|a, b| (b.saved_at_ms, &b.id).cmp(&(a.saved_at_ms, &a.id)));
        let mut page = Vec::new();
        let mut used = 0;
        let remaining = items.len().saturating_sub(offset);
        for item in items.into_iter().skip(offset).take(limit) {
            let size =
                bincode::serialized_size(&item).unwrap_or(MAX_FAVORITE_BYTES as u64) as usize;
            if used + size > 1024 * 1024 {
                break;
            }
            used += size;
            page.push(project(item.clone(), now));
        }
        Ok(MessageFavoriteList {
            has_more: remaining > page.len(),
            items: page,
        })
    }
    pub fn inspect_message_favorites(
        &self,
        source: &FavoriteSource,
    ) -> Result<FavoriteInspection, NodeError> {
        if !((source.kind == "account" && hex_valid(&source.target, 32))
            || (source.kind == "channel" && hex_valid(&source.target, 64)))
            || source.message_ids.len() > 500
            || source
                .message_ids
                .iter()
                .any(|id| !hex_valid(id, 64) || id == &"0".repeat(64))
        {
            return Err(invalid("invalid favorite inspection source"));
        }
        let requested: BTreeSet<_> = source.message_ids.iter().cloned().collect();
        let mut saved = BTreeSet::new();
        let mut existing = None;
        let now = self.expiry_now();
        let store = self.favorites.lock().expect("favorites mutex");
        for record in store.current.values().filter(|r| {
            !r.removed
                && r.favorite.source.kind == source.kind
                && r.favorite.source.target == source.target
                && !self.favorite_has_protected_content(&r.favorite)
        }) {
            if record
                .favorite
                .source
                .message_ids
                .iter()
                .cloned()
                .collect::<BTreeSet<_>>()
                == requested
            {
                existing = Some(project(record.favorite.clone(), now));
            }
            for message in &record.favorite.messages {
                if requested.contains(&message.id)
                    && message.expires_at_ms.is_none_or(|end| end > now)
                {
                    saved.insert(message.id.clone());
                }
            }
        }
        Ok(FavoriteInspection {
            existing,
            saved_message_ids: saved.into_iter().collect(),
        })
    }
    fn favorite_name(&self, who: &str) -> String {
        let live_name = {
            let roster = self.roster.lock().expect("roster mutex");
            roster
                .peers()
                .into_iter()
                .find(|p| p.public.user_id() == who || p.account_id.as_deref() == Some(who))
                .map(|p| p.name)
        };
        live_name
            .or_else(|| {
                self.historical_dm_peers()
                    .into_iter()
                    .find(|p| p.user_id == who || p.account_id().as_deref() == Some(who))
                    .map(|p| p.name)
            })
            .unwrap_or_else(|| who.into())
    }

    fn project_selected_source(
        &self,
        source: &FavoriteSource,
    ) -> Result<Vec<HistoryEntry>, NodeError> {
        let selected_ids: Vec<_> = source
            .message_ids
            .iter()
            .map(|id| {
                conversation(id)
                    .map(|c| crate::eventlog::event::EventId::new(*c.as_bytes()))
                    .ok_or_else(|| invalid("invalid message"))
            })
            .collect::<Result<_, _>>()?;
        let (conv, account) = if source.kind == "account" {
            (
                crate::node::conversation::account_conversation_id(
                    &self.account_id(),
                    &source.target,
                ),
                Some(source.target.as_str()),
            )
        } else {
            let conv = conversation(&source.target).ok_or_else(|| invalid("invalid channel"))?;
            if !self.list_channels()?.iter().any(|c| c.id == conv) {
                return Err(invalid("unknown channel"));
            }
            (conv, None)
        };
        Ok(self
            .project_history(
                conv,
                account,
                crate::node::queries::HistorySelection::Selected(&selected_ids),
            )?
            .map(|c| c.messages)
            .unwrap_or_default())
    }

    /// Capture the committed source version before projecting a LAN review item.
    pub fn lan_review_source_epoch(&self) -> u64 {
        self.storage.database().source_epoch()
    }

    /// Source writes wake an active review even when no guest requests are pending.
    pub fn subscribe_lan_review_source_changes(&self) -> tokio::sync::watch::Receiver<u64> {
        self.storage.database().subscribe_source_changes()
    }

    /// Publish or disclose only while the projected source is still current.
    /// The bounded callback never reads storage or performs network I/O.
    pub fn with_lan_review_source<T>(&self, epoch: u64, handoff: impl FnOnce() -> T) -> Option<T> {
        self.storage.database().with_source_epoch(epoch, handoff)
    }

    /// Read one current ordinary text item without including conversation metadata.
    /// The caller must validate its current desktop session before disclosing it.
    pub fn inspect_lan_review_text(
        &self,
        source: &FavoriteSource,
    ) -> Result<LanReviewText, NodeError> {
        if source.message_ids.len() != 1 || !valid_source(source) {
            return Err(invalid("Select exactly one message for LAN review"));
        }
        let message = self
            .project_selected_source(source)?
            .into_iter()
            .find(|entry| entry.id.to_hex() == source.message_ids[0])
            .ok_or_else(|| invalid("Selected message is no longer available"))?;
        if message.protection.is_some()
            || message.recalled
            || message
                .expires_at_ms
                .is_some_and(|end| end <= self.expiry_now())
            || message.file.is_some()
            || message.sticker.is_some()
            || message.text.is_empty()
            || message.text.len() > 16 * 1024
        {
            return Err(invalid("Selected message is not eligible for LAN review"));
        }
        let text = String::from_utf8(message.text)
            .map_err(|_| invalid("Selected message is not valid UTF-8"))?;
        let recipient_expires_at = message.expires_at_ms.and_then(|deadline| {
            self.observed_recipient_deadline(message.id, deadline, message.wall_clock)
        });
        Ok(LanReviewText {
            text,
            expires_at_ms: message.expires_at_ms,
            recipient_expires_at,
        })
    }

    pub(in crate::node) fn capture_favorite(
        &self,
        mut source: FavoriteSource,
        metadata: FavoriteMetadata,
    ) -> Result<MessageFavorite, NodeError> {
        if !valid_source(&source) || !valid_metadata(&metadata, &source) {
            return Err(invalid("invalid favorite source or metadata"));
        }
        if source.kind == "channel"
            && conversation(&source.target).is_some_and(crate::node::temporary::marked)
        {
            return Err(invalid("temporary messages cannot be saved to Favorites"));
        }
        let history = self.project_selected_source(&source)?;
        let selected: BTreeSet<_> = source.message_ids.iter().cloned().collect();
        let mut messages = Vec::new();
        for e in history {
            let id = e.id.to_hex();
            if !selected.contains(&id) {
                continue;
            }
            // FavoriteMessage has no field for a typed collection. Projecting it
            // would silently turn the entire record into an empty text message.
            if e.forwarded.is_some() {
                return Err(invalid(
                    "Chat record collections cannot be saved or forwarded",
                ));
            }
            if e.protection.is_some() {
                return Err(invalid("Protected messages cannot be saved to Favorites"));
            }
            if e.recalled || e.expires_at_ms.is_some_and(|end| end <= self.expiry_now()) {
                let position = source
                    .message_ids
                    .iter()
                    .position(|selected| selected == &id)
                    .unwrap_or(0)
                    + 1;
                return Err(invalid(&format!(
                    "Selected message {position} is no longer available"
                )));
            }
            let file = e.file.map(|f| FavoriteFile {
                file_conv: hex::encode(f.file_conv.as_bytes()),
                name: f.name,
                size: f.size,
                mime: f.mime,
                media: f.media,
            });
            messages.push(FavoriteMessage {
                id,
                sender_name: self.favorite_name(&e.who),
                who: e.who,
                text: String::from_utf8_lossy(&e.text).into_owned(),
                wall_clock: e.wall_clock,
                expires_at_ms: e.expires_at_ms,
                sticker: e.sticker,
                file,
            });
        }
        if messages.len() != selected.len() {
            let position = source
                .message_ids
                .iter()
                .position(|id| !messages.iter().any(|message| &message.id == id))
                .unwrap_or(0)
                + 1;
            return Err(invalid(&format!(
                "Selected message {position} is no longer available"
            )));
        }
        source.message_ids = messages.iter().map(|m| m.id.clone()).collect();
        let source_label = if source.kind == "channel" {
            self.list_channels()?
                .into_iter()
                .find(|c| hex::encode(c.id.as_bytes()) == source.target)
                .map(|c| c.name)
                .unwrap_or_else(|| source.target.clone())
        } else {
            self.favorite_name(&source.target)
        };
        Ok(MessageFavorite {
            id: super::recovery::canonical_id(&self.account_id(), &source)?,
            source,
            source_label,
            metadata,
            messages,
            saved_at_ms: now_millis(),
            revision: 1,
            device_id: self.user_id(),
        })
    }
    /// Authority must call the supplied synchronous commit once and propagate its result.
    pub fn save_message_favorite_guarded(
        &self,
        source: FavoriteSource,
        metadata: FavoriteMetadata,
        guard: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<MessageFavorite, NodeError> {
        if !valid_source(&source) || !valid_metadata(&metadata, &source) {
            return Err(invalid("invalid favorite source or metadata"));
        }
        let existing = self.inspect_message_favorites(&source)?.existing;
        let mut favorite = match &existing {
            Some(item) => item.clone(),
            None => self.capture_favorite(source.clone(), metadata.clone())?,
        };
        // Stage encrypted data without holding journal or session locks.
        let mut prepared = Vec::new();
        if existing.is_none() {
            for file in favorite.messages.iter().filter_map(|m| m.file.as_ref()) {
                let id =
                    conversation(&file.file_conv).ok_or_else(|| invalid("invalid attachment"))?;
                if !self.favorite_media.contains(id)
                    && !prepared.iter().any(|(key, _, _)| *key == id)
                    && let Some(write) = self.prepare_favorite(file, None)?
                {
                    prepared.push((id, write, file.size));
                }
            }
        }
        let mut result = None;
        guard(&mut || {
            if result.is_some() {
                return Err(invalid("favorite commit already executed"));
            }
            let mut store = self.favorites.lock().expect("favorites mutex");
            if let Some(existing) = store.current.get(&favorite.id).filter(|r| !r.removed) {
                result = Some(project(existing.favorite.clone(), self.expiry_now()));
                return Ok(());
            }
            if existing.is_some() {
                return Err(invalid("favorite removed during save"));
            }
            favorite.revision = store.next_revision()?;
            let generation = store.current.get(&favorite.id).map_or(Ok(1), |old| {
                old.generation
                    .checked_add(1)
                    .filter(|next| *next <= MAX_SAFE_REVISION)
                    .ok_or_else(|| invalid("favorite generation exhausted"))
            })?;
            let record = FavoriteRecord {
                generation,
                favorite: favorite.clone(),
                removed: false,
            };
            store.validate(&record).map_err(NodeError::Log)?;
            // Re-resolve current visibility after potentially slow attachment copies.
            // The authority callback still encloses this check and the journal commit.
            let current = self.capture_favorite(source.clone(), metadata.clone())?;
            if current.source != favorite.source || current.messages != favorite.messages {
                return Err(invalid("selected messages changed while saving"));
            }
            if favorite
                .messages
                .iter()
                .any(|m| m.expires_at_ms.is_some_and(|end| end <= self.expiry_now()))
            {
                return Err(invalid("selected message expired"));
            }
            self.check_favorite_budget(prepared.iter().map(|(id, _, size)| (*id, *size)))?;
            for file in favorite.messages.iter().filter_map(|m| m.file.as_ref()) {
                let id = conversation(&file.file_conv).ok_or_else(|| invalid("invalid file"))?;
                if let Some(m) = self.active_attachment_manifest(id)? {
                    self.favorite_media
                        .remember_expected(id, m.original_checksum())
                        .map_err(|e| NodeError::File(e.to_string()))?;
                }
            }
            for (_, write, _) in prepared.drain(..) {
                self.favorite_media
                    .publish_retained(write)
                    .map_err(|e| NodeError::File(e.to_string()))?;
            }
            store.merge(record).map_err(NodeError::Log)?;
            result = Some(favorite.clone());
            drop(store);
            self.note_account_local_change();
            Ok(())
        })?;
        result.ok_or_else(|| NodeError::Authorization("favorite commit not authorized".into()))
    }
    pub fn edit_message_favorite_guarded(
        &self,
        id: &str,
        expected_revision: u64,
        expected_device_id: &str,
        metadata: FavoriteMetadata,
        guard: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<MessageFavorite, NodeError> {
        let mut result = None;
        guard(&mut || {
            if result.is_some() {
                return Err(invalid("favorite commit already executed"));
            }
            let mut store = self.favorites.lock().expect("favorites mutex");
            let mut record = store
                .current
                .get(id)
                .filter(|r| !r.removed)
                .cloned()
                .ok_or_else(|| invalid("favorite unavailable"))?;
            if self.favorite_has_protected_content(&record.favorite) {
                return Err(invalid("Protected messages cannot be saved to Favorites"));
            }
            if record.favorite.revision != expected_revision
                || record.favorite.device_id != expected_device_id
            {
                return Err(invalid("favorite was modified; refresh and retry"));
            }
            if !valid_metadata(&metadata, &record.favorite.source) {
                return Err(invalid("invalid favorite metadata"));
            }
            record.favorite.metadata = metadata.clone();
            record.favorite.revision = store.next_revision()?;
            record.favorite.device_id = self.user_id();
            store.merge(record.clone()).map_err(NodeError::Log)?;
            result = Some(project(record.favorite, self.expiry_now()));
            drop(store);
            self.note_account_local_change();
            Ok(())
        })?;
        result.ok_or_else(|| NodeError::Authorization("favorite commit not authorized".into()))
    }
    pub fn remove_message_favorite_guarded(
        &self,
        id: &str,
        expected_revision: u64,
        expected_device_id: &str,
        guard: impl FnOnce(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<(), NodeError> {
        let mut executed = false;
        guard(&mut || {
            if executed {
                return Err(invalid("favorite commit already executed"));
            }
            let mut store = self.favorites.lock().expect("favorites mutex");
            let mut record = store
                .current
                .get(id)
                .filter(|r| !r.removed)
                .cloned()
                .ok_or_else(|| invalid("favorite unavailable"))?;
            if record.favorite.revision != expected_revision
                || record.favorite.device_id != expected_device_id
            {
                return Err(invalid("favorite was modified; refresh and retry"));
            }
            record.removed = true;
            record.favorite.revision = store.next_revision()?;
            record.favorite.device_id = self.user_id();
            store.merge(record).map_err(NodeError::Log)?;
            // The tombstone is already durable. An unplugged volume cannot
            // undo it or authorize erasing a locator on a replacement disk.
            if self.favorite_media.online() {
                self.favorite_media
                    .prune_unreferenced(&store.live_files(self.expiry_now()))
                    .map_err(|e| NodeError::File(e.to_string()))?;
            } else {
                self.favorite_media
                    .schedule_gc()
                    .map_err(|e| NodeError::File(e.to_string()))?;
            }
            executed = true;
            drop(store);
            self.note_account_local_change();
            Ok(())
        })?;
        if !executed {
            return Err(NodeError::Authorization(
                "favorite commit not authorized".into(),
            ));
        }
        Ok(())
    }
    pub(in crate::node) fn prune_favorite_files(&self) -> Result<bool, NodeError> {
        let mut store = self.favorites.lock().expect("favorites mutex");
        if !self
            .favorite_media
            .ready_for_prune()
            .map_err(|e| NodeError::File(e.to_string()))?
        {
            store.media_prune = None;
            return Ok(false);
        }
        let favorites_revision = *store.changes.borrow();
        let now = self.expiry_now();
        let media = self
            .favorite_media
            .inventory_revision()
            .map_err(|e| NodeError::File(e.to_string()))?;
        if let Some(prior) = &store.media_prune
            && media == Some(prior.media)
            && prior.favorites == favorites_revision
            && prior.next_expiry.is_none_or(|deadline| now < deadline)
        {
            return Ok(prior.next_expiry.is_some());
        }
        // An unsuccessful pass must never certify an unchanged namespace.
        store.media_prune = None;
        self.favorite_media
            .prune_unreferenced(&store.live_files(now))
            .map_err(|e| NodeError::File(e.to_string()))?;
        if let Some(media) = media {
            // Retain the INPUT namespace revision. Cleanup's own removals or a
            // concurrent media arrival then require another successful pass.
            let next_expiry = store
                .current
                .values()
                .filter(|record| !record.removed)
                .flat_map(|record| &record.favorite.messages)
                .filter_map(|message| message.expires_at_ms)
                .filter(|deadline| *deadline > now)
                .min();
            store.media_prune = Some(FavoriteMediaPrune {
                favorites: favorites_revision,
                media,
                next_expiry,
            });
        }
        Ok(store
            .media_prune
            .as_ref()
            .is_none_or(|prior| prior.next_expiry.is_some()))
    }
    pub(in crate::node) fn missing_favorite_files(&self) -> Vec<ConversationId> {
        if !self.favorite_media.online() {
            return Vec::new();
        }
        let store = self.favorites.lock().expect("favorites mutex");
        let mut files: Vec<_> = store
            .current
            .values()
            .filter(|r| !r.removed)
            .filter(|r| {
                r.favorite.messages.iter().any(|message| {
                    message
                        .expires_at_ms
                        .is_none_or(|end| end > self.expiry_now())
                        && message.file.as_ref().is_some_and(|file| {
                            file.size <= MAX_FAVORITE_FILE_BYTES
                                && conversation(&file.file_conv)
                                    .is_some_and(|file| !self.favorite_media.contains(file))
                        })
                })
            })
            .filter(|r| !self.favorite_has_protected_content(&r.favorite))
            .flat_map(|r| &r.favorite.messages)
            .filter(|m| m.expires_at_ms.is_none_or(|end| end > self.expiry_now()))
            .filter_map(|m| m.file.as_ref())
            .filter(|f| f.size <= MAX_FAVORITE_FILE_BYTES)
            .filter_map(|f| conversation(&f.file_conv))
            .filter(|file| !self.favorite_media.contains(*file))
            .collect();
        files.sort_by_key(|file| *file.as_bytes());
        files.dedup();
        files
    }
    pub(in crate::node) fn preserve_favorite_file(
        &self,
        file: ConversationId,
        revision: u64,
    ) -> Result<bool, NodeError> {
        let Some(metadata) = self.favorite_file_metadata(file) else {
            return Ok(false);
        };
        let Some(write) = self.prepare_favorite(&metadata, None)? else {
            return Ok(false);
        };
        let _commit = self.account_sync_commit.lock().expect("sync commit mutex");
        let (policy, current) = self.device_sync_policy_snapshot();
        if current != revision || !policy.history || !policy.attachments {
            return Err(NodeError::Authorization(
                "favorite attachment policy changed".into(),
            ));
        }
        self.commit_favorite_retry(file, write, metadata.size)?;
        Ok(true)
    }
    pub(in crate::node) fn favorite_file_metadata(
        &self,
        file_conv: ConversationId,
    ) -> Option<FavoriteFile> {
        let requested = hex::encode(file_conv.as_bytes());
        self.favorites
            .lock()
            .expect("favorites mutex")
            .current
            .values()
            .filter(|r| !r.removed)
            .filter(|r| {
                r.favorite.messages.iter().any(|message| {
                    message
                        .expires_at_ms
                        .is_none_or(|end| end > self.expiry_now())
                        && message
                            .file
                            .as_ref()
                            .is_some_and(|file| file.file_conv == requested)
                })
            })
            .filter(|r| !self.favorite_has_protected_content(&r.favorite))
            .flat_map(|r| &r.favorite.messages)
            .filter(|m| m.expires_at_ms.is_none_or(|end| end > self.expiry_now()))
            .filter_map(|m| m.file.as_ref())
            .find(|f| f.file_conv == requested)
            .cloned()
    }
    pub(in crate::node) fn favorite_file_size(&self, file_conv: ConversationId) -> Option<u64> {
        self.favorite_file_metadata(file_conv).map(|file| file.size)
    }
    pub fn favorite_file_available(&self, file_conv: ConversationId) -> bool {
        self.favorite_file_metadata(file_conv).is_some() && self.favorite_media.contains(file_conv)
    }
    pub fn save_favorite_file(
        &self,
        file_conv: ConversationId,
        dest: &Path,
    ) -> Result<(), NodeError> {
        let file = self
            .favorite_file_metadata(file_conv)
            .ok_or_else(|| NodeError::File("favorite attachment unavailable".into()))?;
        let parent = dest
            .parent()
            .ok_or_else(|| invalid("invalid favorite destination"))?;
        let mut temp =
            tempfile::NamedTempFile::new_in(parent).map_err(|e| NodeError::File(e.to_string()))?;
        let count = self
            .favorite_media
            .copy_decrypted(file_conv, &mut temp)
            .map_err(|e| NodeError::File(e.to_string()))?;
        if count != file.size {
            return Err(invalid("favorite attachment size mismatch"));
        }
        temp.as_file()
            .sync_all()
            .map_err(|e| NodeError::File(e.to_string()))?;
        if !self.favorite_file_available(file_conv) {
            return Err(NodeError::File("favorite attachment unavailable".into()));
        }
        temp.persist(dest)
            .map_err(|e| NodeError::File(e.to_string()))?;
        crate::node::media_store::sync_parent(dest).map_err(|e| NodeError::File(e.to_string()))?;
        Ok(())
    }
    pub fn save_favorite_file_into_dir(
        &self,
        file_conv: ConversationId,
        dir: &Path,
    ) -> Result<std::path::PathBuf, NodeError> {
        let file = self
            .favorite_file_metadata(file_conv)
            .ok_or_else(|| NodeError::File("favorite attachment unavailable".into()))?;
        if file.mime == crate::file::directory::MIME {
            return crate::file::directory::save_retained(dir, &file.name, file.size, |dest| {
                self.save_favorite_file(file_conv, dest)
            });
        }
        let dest = crate::util::savename::safe_save_path(dir, &file.name)
            .ok_or_else(|| invalid("could not place favorite attachment safely"))?;
        self.save_favorite_file(file_conv, &dest)?;
        Ok(dest)
    }
    pub fn read_favorite_file(&self, file_conv: ConversationId) -> Option<Vec<u8>> {
        self.favorite_file_metadata(file_conv)?;
        self.favorite_media.read(file_conv)
    }
}
