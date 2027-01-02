//! The public catalog is a projection of this device's choices. Page keys
//! never stand for a complete actor prefix or a durable receipt.
use super::*;
use mesh_talk_protocol::forum::discussion::selective::relay::{GrantRequest, Kind, PAGE_IDS, Page};

#[derive(Clone)]
pub(in crate::node) struct RelayAccess {
    pub view: SelectiveSnapshot,
    pub closure: Option<ForumSummary>,
    pub selected: bool,
}

impl RelayAccess {
    pub(in crate::node) fn automatic(&self) -> bool {
        !self.view.paused && (self.view.participate || self.selected)
    }
}

pub(in crate::node) struct RelayPage {
    pub page: Page,
    // The scan boundary can belong to a hidden actor. It stays local.
    pub next: Option<Id>,
}

// Pin the partial indexes. With cold statistics an account-only seek
// can otherwise walk every private save or body to prove an empty range.
pub(super) const RELAY_ENABLED: &str = "
WITH candidates AS (
SELECT grant_id FROM forum_selective_consent
WHERE account=?1 AND device=?2 AND participate=1
UNION ALL SELECT DISTINCT grant_id FROM forum_selective_pin INDEXED BY forum_selective_exports
WHERE account=?1 AND device=?2 AND relay=1)
SELECT EXISTS(SELECT 1 FROM candidates c CROSS JOIN forum_selective_grant g
  ON g.account=?1 AND g.grant_id=c.grant_id
WHERE g.conflict IS NULL AND NOT EXISTS(
  SELECT 1 FROM forum_selective_item i INDEXED BY forum_selective_holds
  WHERE i.account=?1 AND i.grant_id=c.grant_id AND held=1))";

pub(super) const RELAY_OFFERS: &str = "
SELECT c.grant_id,g.proof FROM forum_selective_consent c INDEXED BY forum_selective_advertised
JOIN forum_selective_grant g ON g.account=c.account AND g.grant_id=c.grant_id
WHERE c.account=?1 AND c.device=?2 AND c.advertise=1 AND g.conflict IS NULL
AND NOT EXISTS(SELECT 1 FROM forum_selective_item i INDEXED BY forum_selective_holds
  WHERE i.account=c.account AND i.grant_id=c.grant_id AND held=1)
AND (g.withdrawal IS NULL OR c.participate=1 OR EXISTS(
  SELECT 1 FROM forum_selective_pin p INDEXED BY forum_selective_exports WHERE p.account=c.account
  AND p.device=c.device AND p.grant_id=c.grant_id AND p.relay=1))
ORDER BY c.grant_id LIMIT ?3";

pub(super) const RELAY_PAGE: &str = "
SELECT id, actor, deletion IS NOT NULL FROM forum_selective_item INDEXED BY forum_selective_own
WHERE account=?1 AND grant_id=?2 AND actor=account AND ?4 AND id>?5
UNION ALL
SELECT p.id, i.actor, i.deletion IS NOT NULL FROM forum_selective_pin p INDEXED BY forum_selective_exports
CROSS JOIN forum_selective_item i ON i.account=p.account
  AND i.id=p.id AND i.grant_id=p.grant_id
WHERE p.account=?1 AND p.grant_id=?2 AND p.device=?3 AND p.relay=1 AND p.id>?5
ORDER BY 1 LIMIT ?6";

impl ForumStore {
    /// The participant queue may consult this before the forum has ever
    /// been opened. Advertising by itself never starts an exchange.
    pub(in crate::node) fn selective_enabled(&self) -> Result<bool> {
        if self.selective_paused.load(Ordering::Acquire) {
            return Ok(false);
        }
        self.storage.database().read(|db| {
            self.storage.check_participant_account_on(db)?;
            if !db.table_exists(None, "forum_selective_consent")? {
                return Ok(false);
            }
            Ok(
                db.query_row(RELAY_ENABLED, params![self.account, self.device], |r| {
                    r.get(0)
                })?,
            )
        })
    }

    pub(super) fn relaying_on(&self, db: &Connection, id: Id) -> Result<bool> {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM forum_selective_pin INDEXED BY forum_selective_exports
             WHERE account=?1 AND device=?2 AND grant_id=?3 AND relay=1)",
            params![self.account, self.device, id],
            |r| r.get(0),
        )?)
    }

    pub(in crate::node) fn relay_access(&self, id: Id) -> Result<Option<RelayAccess>> {
        self.read(|db| {
            let Some((post, raw)) = db
                .query_row(
                    "SELECT author,post,withdrawal FROM forum_selective_grant
                 WHERE account=?1 AND grant_id=?2 AND conflict IS NULL",
                    params![self.account, id],
                    |r| {
                        Ok((
                            Post {
                                author: r.get(0)?,
                                id: r.get(1)?,
                            },
                            r.get::<_, Option<Vec<u8>>>(2)?,
                        ))
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            let view = self.selective_on(db, post)?.ok_or(LogError::CorruptId)?;
            let closure = raw.as_deref().map(decode).transpose()?;
            if let Some(proof) = &closure {
                Self::verify_selective_closure(&view.grant, proof)?;
            }
            let selected = self.relaying_on(db, id)?;
            Ok(Some(RelayAccess {
                view,
                closure,
                selected,
            }))
        })
    }

    pub(in crate::node) fn selective_offers(
        &self,
        offset: usize,
        allowed: impl Fn(Id, Audience) -> bool,
    ) -> Result<exchange::Offers> {
        self.read(|db| {
            let mut page = exchange::Offers {
                ids: Vec::new(),
                more: false,
            };
            if self.selective_paused.load(Ordering::Acquire) {
                return Ok(page);
            }
            let mut q = db.prepare_cached(RELAY_OFFERS)?;
            let mut rows = q.query(params![self.account, self.device, exchange::MAX_OFFERS])?;
            let mut skip = offset;
            while let Some(r) = rows.next()? {
                let grant: SelectiveGrant = unpack(&r.get::<_, Vec<u8>>(1)?)?;
                if !allowed(grant.post.author, grant.audience) {
                    continue;
                }
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let id: Id = r.get(0)?;
                if grant.id() != id || !grant.valid() {
                    return Err(LogError::BadSignature);
                }
                if page.ids.len() == PAGE_SIZE {
                    page.more = true;
                    break;
                }
                page.ids.push(id);
            }
            Ok(page)
        })
    }

    pub(in crate::node) fn join_exact_selective(
        &self,
        request: GrantRequest,
        grant: &SelectiveGrant,
        allowed: impl Fn() -> bool,
    ) -> Result<DiscussionState> {
        self.write(|db| {
            let live = self.verified_post_on(db, request.post)?;
            current(GrantRequest::for_post(&live) == Some(request))?;
            let state = self.install_selective(db, grant, &live)?;
            current(allowed())?;
            Ok(state)
        })
    }

    pub(in crate::node) fn accept_selective_closure(
        &self,
        grant: &SelectiveGrant,
        proof: &ForumSummary,
        automatic: bool,
        allowed: impl Fn() -> bool,
    ) -> Result<()> {
        self.write(|db| {
            let view = self
                .selective_on(db, grant.post)?
                .ok_or(LogError::CorruptId)?;
            current(view.grant == *grant && view.state != DiscussionState::Conflict)?;
            current(
                !automatic
                    || (!view.paused && (view.participate || self.relaying_on(db, grant.id())?)),
            )?;
            if view.state == DiscussionState::Closed {
                // Two devices of the same author can sign different withdrawals.
                Self::verify_selective_closure(grant, proof)?;
            } else {
                current(grant.closes(proof))?;
                // The store verifies the signature when closing the joined grant.
                self.observe_saved(db, proof, None)?;
            }
            current(allowed())
        })
    }

    /// Two ordered index ranges. Cap work even when every candidate is
    /// filtered out. Only the local supplier sees the last examined key.
    pub(in crate::node) fn relay_page(
        &self,
        grant: &SelectiveGrant,
        kind: Option<Kind>,
        after: Option<Id>,
        limit: usize,
        allowed: impl Fn(Id) -> bool,
    ) -> Result<RelayPage> {
        current((1..=PAGE_IDS).contains(&limit))?;
        self.read(|db| {
            let g = grant.id();
            let view = self.active_selective(db, grant.post, g)?;
            current(!view.paused)?;
            let mut q = db.prepare_cached(RELAY_PAGE)?;
            let mut rows = q.query(params![
                self.account,
                g,
                self.device,
                view.participate,
                after.unwrap_or_default(),
                (2 * PAGE_IDS + 1) as i64
            ])?;
            let mut ids = Vec::new();
            let mut last = None;
            let mut scanned = 0;
            let mut next = None;
            while let Some(row) = rows.next()? {
                if scanned == 2 * PAGE_IDS || ids.len() == limit {
                    next = last;
                    break;
                }
                let id: Id = row.get(0)?;
                last = Some(id);
                scanned += 1;
                let removed: bool = row.get(2)?;
                if kind.is_none_or(|k| (k != Kind::Live) == removed) && allowed(row.get(1)?) {
                    ids.push(id);
                }
            }
            Ok(RelayPage {
                page: Page {
                    ids,
                    kind: kind.unwrap_or_default(),
                },
                next,
            })
        })
    }

    pub(in crate::node) fn relay_items(
        &self,
        grant: &SelectiveGrant,
        page: &Page,
        indices: &[u8],
        allowed: impl Fn(Id) -> bool,
    ) -> Result<Vec<Evidence>> {
        current(page.accepts(indices))?;
        self.read(|db| {
            let g = grant.id();
            let view = self.active_selective(db, grant.post, g)?;
            current(!view.paused)?;
            let mut items = Vec::new();
            for &i in indices {
                let id = page.ids[i as usize];
                let item = self.retained_on(db, g, id)?;
                let actor = item.header().signer.account_ed25519_pub;
                let selected = if actor == self.account {
                    view.participate
                } else {
                    self.retention_on(db, g, id)? == Retention::Relay
                };
                current(selected && allowed(actor))?;
                items.push(item);
            }
            current(page.matches(&view.grant, indices, &items))?;
            Ok(items)
        })
    }

    pub(in crate::node) fn relay_need(
        &self,
        grant: &SelectiveGrant,
        page: &Page,
        batch: bool,
    ) -> Result<Vec<u8>> {
        current(page.ids.len() <= PAGE_IDS)?;
        self.read(|db| {
            let g = grant.id();
            self.active_selective(db, grant.post, g)?;
            let mut q = db.prepare_cached(
                "SELECT deletion IS NOT NULL FROM forum_selective_item
                 WHERE account=?1 AND grant_id=?2 AND id=?3",
            )?;
            let mut indices = vec![];
            for (index, id) in page.ids.iter().enumerate() {
                let deleted = q
                    .query_row(params![self.account, g, id], |r| r.get::<_, bool>(0))
                    .optional()?;
                let needed = match page.kind {
                    Kind::Replacements => deleted == Some(false),
                    Kind::Removals => deleted != Some(true),
                    Kind::Live => deleted.is_none(),
                };
                if needed {
                    indices.push(index as u8)
                }
                if indices.len() == page.request_limit(batch) {
                    break;
                }
            }
            Ok(indices)
        })
    }
}
