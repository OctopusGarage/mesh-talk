//! Scoped desktop reads and selection changes. No implicit peer requests.
use super::*;
use crate::node::{PostSelection, RelayChange, RelayEntry};

impl DiscussionSession<'_> {
    pub fn relay_enabled_for(&self, grant: Id) -> Result<bool, NodeError> {
        Ok(self
            .node
            .forum_store
            .relay_access(grant)?
            .is_some_and(|a| self.allows(a.view.grant.post.author) && a.automatic()))
    }

    pub fn relay_generation(&self) -> u64 {
        self.node.forum_store.relay_epoch()
    }

    pub fn review_post_bytes(&self, post: Post, choice: &PostSelection) -> Result<u64, NodeError> {
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        let bytes = self.node.forum_store.review_post_bytes(post, choice)?;
        if !self.allows(post.author) {
            return Err(unavailable());
        }
        Ok(bytes)
    }

    pub fn apply_relay_change(
        &self,
        post: Post,
        grant: Id,
        change: &RelayChange,
    ) -> Result<(), NodeError> {
        let n = self.node;
        if n.forum_store
            .apply_relay_change(post, grant, change, |actor| self.allows(actor))?
            && change.also_post.is_some()
        {
            n.forum_saved_changed.notify_one();
            n.note_forum_catalog_change();
        }
        Ok(())
    }

    pub fn relay_entries(
        &self,
        controls: bool,
        after: Option<(Id, Id)>,
    ) -> Result<(Vec<RelayEntry>, bool), NodeError> {
        if !self.current() {
            return Err(unavailable());
        }
        let mut rows = self
            .node
            .forum_store
            .relay_entries(controls, after, |actor| self.allows(actor))?;
        if !self.current() {
            return Err(unavailable());
        }
        let more = rows.len() > PAGE_SIZE;
        rows.truncate(PAGE_SIZE);
        Ok((rows, more))
    }

    pub fn retire_choice(
        &self,
        grant: Id,
        target: Option<Id>,
        generation: u64,
        forget: bool,
    ) -> Result<(), NodeError> {
        self.node
            .forum_store
            .retire_choice(grant, target, generation, forget, || self.current())?;
        if target.is_none() {
            self.node
                .forum_catalog
                .discussion_epoch
                .fetch_add(1, Ordering::AcqRel);
        }
        Ok(())
    }
}
