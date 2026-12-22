//! Bounded receiver-local missing-byte handoff; it never requests source history.
use super::*;
use std::collections::{BTreeMap, VecDeque};

const PAGE: usize = MAX_UNAVAILABLE_ATTACHMENTS;
pub(super) struct AttachmentPage {
    pub files: VecDeque<(ConversationId, bool)>,
    pub total: usize,
    pub after: Option<ConversationId>,
}
pub(super) struct AttachmentSelection {
    pub peer: PeerRecord,
    pub page: AttachmentPage,
    pub version: AccountSyncVersion,
    pub favorites_supported: bool,
    pub generation: u64,
    pub refill: bool,
    pub retry_at: Option<std::time::Instant>,
    pub read_failures: u8,
}
impl Node {
    pub(super) fn select_sibling_attachment_page(
        &self,
        after: Option<ConversationId>,
        excluded: HashSet<ConversationId>,
        favorites: bool,
    ) -> Result<AttachmentPage, NodeError> {
        #[cfg(test)]
        self.trace_account_client(&self.identity.public(), || {
            "attachment_selection_begin".into()
        });
        let mut forward = BTreeMap::new();
        let mut wrapped = BTreeMap::new();
        let mut total = 0;
        let mut offer = |file: ConversationId, favorite| {
            total += 1;
            if excluded.contains(&file) {
                return;
            }
            let page = if after.is_none_or(|after| file.as_bytes() > after.as_bytes()) {
                &mut forward
            } else {
                &mut wrapped
            };
            page.insert(*file.as_bytes(), (file, favorite));
            if page.len() > PAGE {
                page.pop_last();
            }
        };
        let mut files = self.files.lock().expect("files mutex not poisoned").files();
        let (limit, requests) = {
            let policy = self.account_sync_policy.lock().unwrap();
            (
                policy.transfer.current.automatic_mib,
                policy.transfer.requests.clone(),
            )
        };
        let own = self.account_id();
        let personal = account_conversation_id(&own, &own);
        let mut recall_context = None;
        loop {
            let batch = files
                .by_ref()
                .take(super::super::media_store::PRESENCE_BATCH)
                .collect::<Result<Vec<_>, _>>()?;
            if batch.is_empty() {
                break;
            }
            let present = self.media.present_files(&batch);
            for file in batch {
                if present.contains(&file) {
                    continue;
                }
                if let Some(mib) = limit
                    && !requests.contains(file.as_bytes())
                {
                    let headers = self.received_files.lock().unwrap().file_headers(
                        &file,
                        None,
                        super::super::transcript_repository::TranscriptPageLimit::default(),
                    )?;
                    if headers.rows.iter().any(|h| h.conversation == personal)
                        && (mib == 0
                            || self
                                .files
                                .lock()
                                .unwrap()
                                .manifest(file)?
                                .is_some_and(|m| m.size() > u64::from(mib) * 1024 * 1024))
                    {
                        continue;
                    }
                }
                if recall_context.is_none() {
                    recall_context = Some(self.account_file_recall_context()?);
                }
                let context = recall_context.as_ref().expect("recall context initialized");
                if !self.account_file_recalled_with(file, context)? {
                    offer(file, false);
                }
            }
        }
        if favorites && self.device_sync_policy().history {
            for file in self.missing_favorite_files() {
                offer(file, true);
            }
        }
        if forward.is_empty() {
            forward = wrapped;
        }
        let files: VecDeque<_> = forward.into_values().collect();
        let after = files.back().map(|(file, _)| *file);
        Ok(AttachmentPage {
            files,
            total,
            after,
        })
    }
}
