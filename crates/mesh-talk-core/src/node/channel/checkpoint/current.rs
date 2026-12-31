//! Current metadata access never materializes historical applied/authorized IDs.
pub(super) const CURRENT_STATE_SQL: &str =
    "SELECT source_job,source_revision,state FROM channel_current
    WHERE channel=CAST(?1 AS BLOB) AND owner_account=CAST(?2 AS BLOB) AND known_local=1";
const LOCAL_CHECKPOINT_SQL: &str =
    "SELECT EXISTS(SELECT 1 FROM channel_current WHERE channel=?1 AND known_local=1)";
pub(super) const VISIBLE_STATE_SQL: &str = "SELECT state,known_local FROM channel_current
    WHERE channel=CAST(?1 AS BLOB) AND owner_account=CAST(?2 AS BLOB)";
pub(super) const VISIBLE_PUBLICATION_SQL: &str =
    "SELECT state,known_local,next_rank FROM channel_current
    WHERE channel=CAST(?1 AS BLOB) AND owner_account=CAST(?2 AS BLOB)
    AND source_job=CAST(?3 AS BLOB) AND source_revision=CAST(?4 AS INTEGER)";
pub(crate) const PUBLISHED_PROJECTION_SQL: &str = "SELECT source_job,source_revision,next_rank FROM channel_current WHERE channel=CAST(?1 AS BLOB) AND owner_account=CAST(?2 AS BLOB)";
pub(super) const CHECK_SOURCE_SQL: &str = "SELECT EXISTS(SELECT 1 FROM channel_current WHERE channel=CAST(?1 AS BLOB) AND source_job=CAST(?2 AS BLOB) AND source_revision=CAST(?3 AS INTEGER) AND owner_account=CAST(?4 AS BLOB))";
// A shared Rust guard alone still releases and reacquires the WAL read
// lock between autocommit statements. Use a fixed set of covering seeks in
// one statement. A range over all controls would grow with channel history.
pub(super) const CONTROL_RANK_SQL: &str = "WITH requested(k, replica) AS (
    VALUES (?3,0),(?4,0),(?5,0),(?6,0),(?7,0),
           (?8,0),(?9,0),(?10,0),(?11,0),(?12,0),(?13,1)
)
SELECT replica, (
    SELECT rank FROM channel_event_authority INDEXED BY channel_authority_kind
    WHERE job=CAST(?1 AS BLOB) AND channel=CAST(?2 AS BLOB) AND kind=requested.k
    ORDER BY rank DESC LIMIT 1
)
FROM requested WHERE k IS NOT NULL";
use super::*;
use crate::identity::device::PublicIdentity;
use std::collections::HashMap;
#[cfg(test)]
thread_local! {
    static STATE_HYDRATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static PROJECTION_HYDRATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
enum HistoryReadScope {
    Unrestricted,
    Blocked,
    Current(ChannelSource),
}

type MemberDeviceKey = ([u8; 32], [u8; 32]);

/// Only exact, in-memory device comparisons may run under the log and
/// profile guards. Caller metadata on unresolved devices stays opaque.
pub(in crate::node) enum MembershipQuery<'a, V: Copy = ()> {
    Device(&'a PublicIdentity),
    Remaining(&'a mut HashMap<MemberDeviceKey, V>),
}

impl<V: Copy> MembershipQuery<'_, V> {
    fn resolve(&mut self, members: &[PublicIdentity]) -> bool {
        match self {
            Self::Device(peer) => members.contains(peer),
            Self::Remaining(keys) => {
                for member in members {
                    keys.remove(&(member.ed25519_pub, member.x25519_pub));
                }
                keys.is_empty()
            }
        }
    }
}

/// A membership query stops before preparing a stale group. The caller
/// releases log and database guards, prepares that group and queries it again.
pub(in crate::node) enum MembershipPage {
    Resolved,
    Checked(usize),
    Prepare(usize),
}

struct ContentVisibility {
    visible: bool,
    local_state: Option<VisibleLocalState>,
}

pub(in crate::node) struct VisibleLocalState {
    pub(in crate::node) state: ChannelState,
    pub(in crate::node) source: ChannelSource,
    pub(in crate::node) projection: Option<PublishedProjection>,
}

pub(in crate::node) struct PublishedProjection {
    source: ChannelSource,
    count: i64,
    snapshot: super::super::projection_facts::ProjectionSnapshot,
}

/// A routing decision for one retained offer. This never authorizes receipt.
pub(in crate::node) struct FileOfferScope {
    pub(in crate::node) parent: ConversationId,
    pub(in crate::node) possible_group: bool,
}

impl ChannelCheckpointStore {
    #[cfg(test)]
    pub(in crate::node) fn projection_hydrations(&self) -> usize {
        PROJECTION_HYDRATIONS.with(std::cell::Cell::get)
    }

    #[cfg(test)]
    pub(in crate::node) fn state_hydrations(&self) -> usize {
        STATE_HYDRATIONS.with(std::cell::Cell::get)
    }

    /// Scheduling evidence only. A stale or previous-account checkpoint may
    /// need replay, but can never supply current membership through this read.
    pub(in crate::node) fn has_local_channel_checkpoint(
        &self,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            self.has_local_channel_checkpoint_on(c, channel)
        })
    }

    /// Read just the requested parent. In particular, selecting the next
    /// control must not reread all remaining offers after every network wait.
    pub(in crate::node) fn file_offer_scope(
        &self,
        log: &crate::eventlog::PersistentEventLog,
        manifest: &EventId,
    ) -> Result<Option<FileOfferScope>, LogError> {
        let repository = log.repository_for_read(manifest)?;
        let database = self.profile.database();
        if !repository.uses_database(database) {
            return Err(LogError::StaleCursor);
        }
        database.read(|c| {
            let Some(parent) = repository.active_event_conversation_on(c, manifest)? else {
                return Ok(None);
            };
            self.file_offer_scope_on(c, repository, parent).map(Some)
        })
    }

    /// A page or a linear file transfer has already selected this parent.
    pub(in crate::node) fn file_offer_scope_in(
        &self,
        repository: &crate::eventlog::repository::EventRepository,
        parent: ConversationId,
    ) -> Result<FileOfferScope, LogError> {
        let database = self.profile.database();
        if !repository.uses_database(database) {
            return Err(LogError::StaleCursor);
        }
        database.read(|c| self.file_offer_scope_on(c, repository, parent))
    }

    fn file_offer_scope_on(
        &self,
        c: &Connection,
        repository: &crate::eventlog::repository::EventRepository,
        parent: ConversationId,
    ) -> Result<FileOfferScope, LogError> {
        self.check_account_on(c)?;
        // A membership event can precede the first checkpoint. A known
        // checkpoint already requires full group authorization.
        let possible_group = self.has_local_channel_checkpoint_on(c, parent)?
            || repository.has_kind_on(c, &parent, crate::eventlog::EventKind::MembershipChange)?;
        Ok(FileOfferScope {
            parent,
            possible_group,
        })
    }

    /// A DM identifier can also name a group. Only classify a direct offer
    /// after both negative observations on the same participant connection.
    /// This is a routing hint, never a grant of receive permission.
    pub(in crate::node) fn direct_offer_only(
        &self,
        repository: &crate::eventlog::repository::EventRepository,
        scope: ConversationId,
    ) -> Result<bool, LogError> {
        let database = self.profile.database();
        if !repository.uses_database(database) {
            return Err(LogError::StaleCursor);
        }
        database.read(|c| {
            if repository.has_kind_on(c, &scope, crate::eventlog::EventKind::MembershipChange)? {
                return Ok(false);
            }
            self.check_account_on(c)?;
            Ok(!self.has_local_channel_checkpoint_on(c, scope)?)
        })
    }

    pub(super) fn has_local_channel_checkpoint_on(
        &self,
        c: &Connection,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        Ok(c.prepare_cached(LOCAL_CHECKPOINT_SQL)?
            .query_row([channel.as_bytes().as_slice()], |r| r.get(0))?)
    }

    /// Frozen history copies do not consume a sender chain. Their validated
    /// release identity still commits with transcript/effect installation.
    pub(in crate::node) fn install_history_receive_on(
        &self,
        c: &Connection,
        source: &ChannelSource,
        event: EventId,
    ) -> Result<bool, LogError> {
        self.check_source_on(c, source)?;
        if Self::processed_on(c, source.channel, event)? {
            return Ok(false);
        }
        c.execute(
            "INSERT INTO channel_processed VALUES(?1,?2,4)",
            params![
                source.channel.as_bytes().as_slice(),
                event.as_bytes().as_slice()
            ],
        )?;
        c.execute(
            "DELETE FROM channel_pending WHERE channel=?1 AND event=?2",
            params![
                source.channel.as_bytes().as_slice(),
                event.as_bytes().as_slice()
            ],
        )?;
        Ok(true)
    }
    pub(in crate::node) fn current_state(
        &self,
        channel: ConversationId,
    ) -> Result<Option<ChannelState>, LogError> {
        Ok(self
            .current_state_with_source(channel)?
            .map(|(state, _)| state))
    }

    /// Bind local metadata to the exact publication that supplied it. Callers
    /// still validate the source at completion after releasing this guard.
    pub(in crate::node) fn current_state_with_source(
        &self,
        channel: ConversationId,
    ) -> Result<Option<(ChannelState, ChannelSource)>, LogError> {
        Ok(self
            .current_state_and_idle(channel, false)?
            .map(|(state, source, _)| (state, source)))
    }

    /// Only fresh message turns without a history continuation may finish
    /// here. Keep the current row live through all indexed queue probes so
    /// the account, publication and replay checks cover the same snapshot.
    pub(in crate::node) fn current_state_and_idle(
        &self,
        channel: ConversationId,
        check_idle: bool,
    ) -> Result<Option<(ChannelState, ChannelSource, bool)>, LogError> {
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            self.current_state_and_idle_on(c, channel, check_idle)
        })
    }

    // The caller checked the account under this guard. Keep source validation
    // and decoding next to the row for both reception and membership reads.
    fn current_state_and_idle_on(
        &self,
        c: &Connection,
        channel: ConversationId,
        check_idle: bool,
    ) -> Result<Option<(ChannelState, ChannelSource, bool)>, LogError> {
        let mut statement = c.prepare_cached(CURRENT_STATE_SQL)?;
        let mut rows = statement.query(params![
            channel.as_bytes().as_slice(),
            self.account.as_slice()
        ])?;
        let Some(row) = rows.next()? else {
            return Ok(None);
        };
        let job = row
            .get(0)
            .map_err(|_| invalid("invalid current channel job"))?;
        let revision = row.get(1)?;
        replay::require_source_on(c, channel, job, revision)?;
        // Decode directly from the live row. Only the compiled query survives this read.
        let bytes = row
            .get_ref(2)?
            .as_blob()
            .map_err(|_| invalid("invalid current channel state"))?;
        #[cfg(test)]
        STATE_HYDRATIONS.with(|count| count.set(count.get() + 1));
        let state = ChannelState::decode_current(bytes).map_err(|e| invalid(&e.to_string()))?;
        let source = self.channel_source(channel, job, revision);
        let idle = check_idle && self.message_reception_idle_on(c, &source)?;
        Ok(Some((state, source, idle)))
    }

    /// Share the account check across at most eight groups, with only one
    /// decoded state live. Inspect only the two device keys in memory.
    /// Stop immediately on a match, error or missing authority.
    pub(in crate::node) fn visit_membership_page<V: Copy>(
        &self,
        repository: &crate::eventlog::repository::EventRepository,
        channels: &[ConversationId],
        me: &PublicIdentity,
        query: &mut MembershipQuery<'_, V>,
    ) -> Result<MembershipPage, LogError> {
        const PAGE: usize = 8;
        let database = self.profile.database();
        if !repository.uses_database(database) {
            return Err(LogError::StaleCursor);
        }
        let page = &channels[..channels.len().min(PAGE)];
        database.read(|c| {
            self.check_account_on(c)?;
            for (index, &id) in page.iter().enumerate() {
                match self.membership_state_on(c, repository, id) {
                    Ok(Some(state)) => {
                        if state.members().contains(me) && query.resolve(state.members()) {
                            return Ok(MembershipPage::Resolved);
                        }
                    }
                    Ok(None) => {}
                    Err(LogError::StaleCursor) => return Ok(MembershipPage::Prepare(index)),
                    Err(error) => return Err(error),
                }
            }
            Ok(MembershipPage::Checked(page.len()))
        })
    }

    fn membership_state_on(
        &self,
        c: &Connection,
        repository: &crate::eventlog::repository::EventRepository,
        id: ConversationId,
    ) -> Result<Option<ChannelState>, LogError> {
        if let Some((state, _, _)) = self.current_state_and_idle_on(c, id, false)? {
            return Ok(Some(state));
        }
        // A current non-local state cannot grant membership. A missing
        // checkpoint with retained controls still needs bounded preparation.
        if self.current_source_on(c, id)?.is_some()
            || !repository.has_kind_on(c, &id, crate::eventlog::EventKind::MembershipChange)?
        {
            return Ok(None);
        }
        Err(LogError::StaleCursor)
    }

    /// Canonical prefix membership is distinct from causal ancestry. These
    /// selected snapshots preserve that distinction without replaying controls.
    pub(in crate::node) fn canonical_state(
        &self,
        channel: ConversationId,
        event: EventId,
        include_event: bool,
    ) -> Result<Option<ChannelState>, LogError> {
        Ok(self
            .canonical_state_budgeted(channel, event, include_event, usize::MAX)?
            .0)
    }
    pub(in crate::node) fn canonical_state_budgeted(
        &self,
        channel: ConversationId,
        event: EventId,
        include_event: bool,
        budget: usize,
    ) -> Result<(Option<ChannelState>, usize), LogError> {
        if budget < 64 {
            return Err(LogError::PageBudgetTooSmall { required: 64 });
        }
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            let binding: Option<(Vec<u8>, i64)> = c.query_row(
                "SELECT source_job,source_revision FROM channel_current WHERE channel=?1 AND owner_account=?2",
                params![channel.as_bytes().as_slice(),self.account.as_slice()],
                |row|Ok((row.get(0)?,row.get(1)?))).optional()?;
            let Some((job,revision)) = binding else { return Ok((None,0)); };
            let job: [u8;16] = job.try_into().map_err(|_|invalid("invalid channel current job"))?;
            replay::require_source_on(c, channel, job, revision)?;
            let rank: Option<i64> = c.query_row(
                "SELECT rank FROM channel_event_authority WHERE job=?1 AND channel=?2 AND event=?3",
                params![job.as_slice(),channel.as_bytes().as_slice(),event.as_bytes().as_slice()],
                |row| row.get(0)).optional()?;
            let Some(rank) = rank else { return Ok((None,0)); };
            let through = if include_event { rank } else { rank - 1 };
            let selected:Option<(i64,i64)>=c.query_row("SELECT rank,length(state) FROM channel_membership_snapshots WHERE job=?1 AND channel=?2 AND rank<=?3 ORDER BY rank DESC LIMIT 1",params![job.as_slice(),channel.as_bytes().as_slice(),through],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            let Some((rank,length))=selected else{return Ok((None,64));};
            let required=usize::try_from(length).ok().and_then(|n|n.checked_mul(3)).and_then(|n|n.checked_add(64)).ok_or(LogError::RepositoryCounterExhausted)?;
            if required>budget {return Err(LogError::PageBudgetTooSmall {required});}
            let bytes:Vec<u8>=c.query_row("SELECT state FROM channel_membership_snapshots WHERE job=?1 AND channel=?2 AND rank=?3",params![job.as_slice(),channel.as_bytes().as_slice(),rank],|r|r.get(0))?;
            let state=ChannelState::decode_current(&bytes).map_err(|error|invalid(&error.to_string()))?;
            Ok((Some(state),required))
        })
    }
    pub(in crate::node) fn published_projection(
        &self,
        channel: ConversationId,
    ) -> Result<Option<super::super::ChannelMembershipProjection>, LogError> {
        self.published_projection_at(channel, None)
    }

    /// When visibility already selected a source, never pair its state with a
    /// later publication or an empty fallback. Check in the existing read.
    pub(in crate::node) fn published_projection_at(
        &self,
        channel: ConversationId,
        expected: Option<ChannelSource>,
    ) -> Result<Option<super::super::ChannelMembershipProjection>, LogError> {
        let binding = self.profile.database().read(|c| {
            self.check_account_on(c)?;
            let Some((job, revision, count)) = c
                .prepare_cached(PUBLISHED_PROJECTION_SQL)?
                .query_row(
                    params![channel.as_bytes().as_slice(), self.account.as_slice()],
                    |r| {
                        Ok((
                            r.get::<_, Vec<u8>>(0)?,
                            r.get::<_, i64>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    },
                )
                .optional()?
            else {
                return Ok(None);
            };
            let job: [u8; 16] = job
                .try_into()
                .map_err(|_| invalid("invalid channel current job"))?;
            if expected.is_some_and(|source| source != self.channel_source(channel, job, revision))
            {
                return Err(LogError::StaleCursor);
            }
            let source = self.channel_source(channel, job, revision);
            self.capture_publication_on(c, source, count).map(Some)
        })?;
        let Some(binding) = binding else {
            return if expected.is_some() {
                Err(LogError::StaleCursor)
            } else {
                Ok(None)
            };
        };
        self.restore_publication(binding, expected).map(Some)
    }

    fn capture_publication_on(
        &self,
        c: &Connection,
        source: ChannelSource,
        count: i64,
    ) -> Result<PublishedProjection, LogError> {
        let snapshot = super::super::projection_facts::ProjectionFacts::capture_on(
            c,
            self.profile.clone(),
            source.job,
            source.job,
            source.channel,
            Some(source.revision),
        )?;
        Ok(PublishedProjection {
            source,
            count,
            snapshot,
        })
    }

    /// Restore only after the visibility read released the connection.
    pub(in crate::node) fn restore_visible_projection(
        &self,
        captured: PublishedProjection,
    ) -> Result<super::super::ChannelMembershipProjection, LogError> {
        let source = captured.source;
        self.restore_publication(captured, Some(source))
    }

    fn restore_publication(
        &self,
        binding: PublishedProjection,
        expected: Option<ChannelSource>,
    ) -> Result<super::super::ChannelMembershipProjection, LogError> {
        let PublishedProjection {
            count, snapshot, ..
        } = binding;
        #[cfg(test)]
        PROJECTION_HYDRATIONS.with(|count| count.set(count.get() + 1));
        // The final member page checks the exact canonical source captured
        // with this snapshot. Supply the independent owner and visibility
        // checks on that same connection, including for an empty projection.
        let (reducer, next) = snapshot.restore(Some(&|profile, c| {
            if !std::ptr::eq(self.profile.database(), profile.database()) {
                return Err(LogError::StaleCursor);
            }
            if let Some(source) = expected {
                return self.check_publication_on(c, &source);
            }
            self.check_account_on(c)
        }))?;
        if next != count {
            return Err(LogError::StaleCursor);
        }
        Ok(reducer.finish())
    }

    /// A network-only prepared prefix is not a published current channel.
    /// Its owner validates unchanged raw controls/destructive state each turn.
    pub(in crate::node) fn network_prefix_projection(
        &self,
        channel: ConversationId,
        target: crate::eventlog::repository::order::OrderGeneration,
    ) -> Result<Option<super::super::ChannelMembershipProjection>, LogError> {
        let count =
            i64::try_from(target.count).map_err(|_| LogError::RepositoryCounterExhausted)?;
        let covered:bool=self.profile.database().read(|c| {
            self.check_account_on(c)?;
            super::super::graph::require_source_prefix_on(c,channel,target.job,target.source_revision)?;
            c.query_row("SELECT COALESCE((SELECT next_rank FROM channel_projection_work WHERE job=?1 AND channel=?2),0)>=?3",params![target.job.as_slice(),channel.as_bytes().as_slice(),count],|r|r.get(0)).map_err(Into::into)
        })?;
        if !covered {
            return Ok(None);
        }
        let (reducer, next) = super::super::projection_facts::ProjectionFacts::load(
            self.profile.clone(),
            target.job,
            channel,
        )?;
        if next < count {
            return Err(LogError::StaleCursor);
        }
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            super::super::graph::require_source_prefix_on(
                c,
                channel,
                target.job,
                target.source_revision,
            )
        })?;
        let mut projection = reducer.finish();
        projection.allow_network_prefix();
        Ok(Some(projection))
    }
    /// Per-source work remains on disk; only one current conversation is held
    /// while the scheduler advances its canonical reducer.
    #[cfg(test)]
    pub(in crate::node) fn next_dirty(&self) -> Result<Option<ConversationId>, LogError> {
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            let id: Option<Vec<u8>> = c
                .query_row(
                    "SELECT d.channel FROM channel_dirty d JOIN event_conversations e ON e.domain=?1 AND e.conversation=d.channel AND e.lifecycle=0 ORDER BY d.channel LIMIT 1",
                    [b"MeshPartEventsV1".as_slice()],
                    |r| r.get(0),
                )
                .optional()?;
            id.map(|id| {
                Ok(ConversationId::new(
                    id.try_into()
                        .map_err(|_| invalid("invalid dirty channel"))?,
                ))
            })
            .transpose()
        })
    }
    pub(in crate::node) fn content_visible(
        &self,
        channel: ConversationId,
        event: EventId,
    ) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            Ok(self
                .visible_content_on(c, channel, event, |_| false)?
                .visible)
        })
    }

    pub(in crate::node) fn visible_local_state_on(
        &self,
        c: &Connection,
        channel: ConversationId,
        event: EventId,
        needs_projection: impl FnOnce(ChannelSource) -> bool,
    ) -> Result<Option<VisibleLocalState>, LogError> {
        Ok(self
            .visible_content_on(c, channel, event, needs_projection)?
            .local_state)
    }

    fn visible_content_on(
        &self,
        c: &Connection,
        channel: ConversationId,
        event: EventId,
        needs_projection: impl FnOnce(ChannelSource) -> bool,
    ) -> Result<ContentVisibility, LogError> {
        let source = match self.history_read_scope_on(c, channel)? {
            HistoryReadScope::Unrestricted => {
                return Ok(ContentVisibility {
                    visible: true,
                    local_state: None,
                });
            }
            HistoryReadScope::Blocked => return Err(LogError::StaleCursor),
            HistoryReadScope::Current(source) => source,
        };
        // The caller can consult only the in-memory page here. Avoid extra
        // rank and binding columns for presentation reads and page hits.
        let capture = needs_projection(source);
        let sql = if capture {
            VISIBLE_PUBLICATION_SQL
        } else {
            VISIBLE_STATE_SQL
        };
        let mut statement = c.prepare_cached(sql)?;
        let key = channel.as_bytes().as_slice();
        let account = self.account.as_slice();
        let mut rows = if capture {
            statement.query(params![
                key,
                account,
                source.job.as_slice(),
                source.revision
            ])?
        } else {
            statement.query([key, account])?
        };
        let row = rows.next()?.ok_or(LogError::StaleCursor)?;
        let bytes = row
            .get_ref(0)?
            .as_blob()
            .map_err(|_| invalid("invalid current channel state"))?;
        let known_local: bool = row.get(1)?;
        #[cfg(test)]
        STATE_HYDRATIONS.with(|count| count.set(count.get() + 1));
        let state =
            ChannelState::decode_current(bytes).map_err(|error| invalid(&error.to_string()))?;
        let visible = if state.pending_invite() {
            false
        } else if let Some(accept) = state.accepted_event_id() {
            c.prepare_cached(
                    "SELECT EXISTS(SELECT 1 FROM channel_event_authority
                     WHERE job=?1 AND channel=?2 AND event=?3 AND accept_root=?4 AND after_accept=1)",
                )?.query_row(
                    params![source.job.as_slice(), channel.as_bytes().as_slice(),
                            event.as_bytes().as_slice(), accept.as_bytes().as_slice()],
                    |row| row.get(0),
                )?
        } else {
            true
        };
        let local_state = if visible && known_local {
            // Page hits and presentation reads need no reducer rows. If a
            // requested capture is stale, the caller schedules recovery after
            // releasing this guard. Database faults must reach the read owner.
            let projection = if capture {
                match self.capture_publication_on(c, source, row.get(2)?) {
                    Ok(binding) => Some(binding),
                    Err(LogError::StaleCursor) => None,
                    Err(error) => return Err(error),
                }
            } else {
                None
            };
            Some(VisibleLocalState {
                state,
                source,
                projection,
            })
        } else {
            None
        };
        Ok(ContentVisibility {
            visible,
            local_state,
        })
    }

    /// A completed membership projection is not yet safe for plaintext reads
    /// while newly admitted recalls still await their first attempt. Dormant
    /// missing-prerequisite retries remain nonblocking until their exact wake.
    pub(in crate::node) fn history_read_ready(
        &self,
        channel: ConversationId,
    ) -> Result<bool, LogError> {
        self.profile.database().read(|c| {
            Ok(!matches!(
                self.history_read_scope_on(c, channel)?,
                HistoryReadScope::Blocked
            ))
        })
    }

    fn history_read_scope_on(
        &self,
        c: &Connection,
        channel: ConversationId,
    ) -> Result<HistoryReadScope, LogError> {
        self.check_account_on(c)?;
        let binding = match self.current_source_on(c, channel) {
            Ok(binding) => binding,
            Err(LogError::StaleCursor) => return Ok(HistoryReadScope::Blocked),
            Err(error) => return Err(error),
        };
        let Some(source) = binding else {
            // Retained signed metadata identifies a channel even before its
            // first checkpoint. A presentation cache cannot classify it as DM.
            let unrestricted: bool = c.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM retained_events INDEXED BY retained_events_kind_author WHERE domain=?1 AND conversation=?2 AND kind=?3)",
                params![b"MeshPartEventsV1".as_slice(),channel.as_bytes().as_slice(),crate::eventlog::EventKind::MembershipChange as i64],
                |row| row.get(0),
            )?;
            return Ok(if unrestricted {
                HistoryReadScope::Unrestricted
            } else {
                HistoryReadScope::Blocked
            });
        };
        let ready: bool = c.prepare_cached(
            "SELECT NOT EXISTS(SELECT 1 FROM channel_pending INDEXED BY channel_pending_new WHERE channel=?1 AND kind=?2 AND reason=0 AND admitted=1) AND NOT EXISTS(SELECT 1 FROM channel_recall_wakes WHERE channel=?1)"
        )?.query_row(
            params![channel.as_bytes().as_slice(),crate::eventlog::EventKind::Delete as i64],
            |row| row.get(0),
        )?;
        Ok(if ready {
            HistoryReadScope::Current(source)
        } else {
            HistoryReadScope::Blocked
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::node) struct ChannelSource {
    pub(in crate::node) channel: ConversationId,
    pub(in crate::node) job: [u8; 16],
    pub(in crate::node) revision: i64,
    account: [u8; 32],
    generation: i64,
}
impl ChannelCheckpointStore {
    pub(in crate::node) fn source_binding(
        &self,
        channel: ConversationId,
    ) -> Result<Option<ChannelSource>, LogError> {
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            self.current_source_on(c, channel)
        })
    }

    /// The caller checked this account under the same guard. The selected row
    /// already proves the current binding. Independently check its log revision.
    pub(super) fn current_source_on(
        &self,
        c: &Connection,
        channel: ConversationId,
    ) -> Result<Option<ChannelSource>, LogError> {
        let Some((job, revision)) = c
            .prepare_cached(PUBLISHED_PROJECTION_SQL)?
            .query_row(
                params![channel.as_bytes().as_slice(), self.account.as_slice()],
                |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let job = job
            .try_into()
            .map_err(|_| invalid("invalid channel source generation"))?;
        replay::require_source_on(c, channel, job, revision)?;
        Ok(Some(self.channel_source(channel, job, revision)))
    }

    fn channel_source(
        &self,
        channel: ConversationId,
        job: [u8; 16],
        revision: i64,
    ) -> ChannelSource {
        ChannelSource {
            channel,
            job,
            revision,
            account: self.account,
            generation: self.generation,
        }
    }

    pub(in crate::node) fn check_source_on(
        &self,
        c: &Connection,
        source: &ChannelSource,
    ) -> Result<(), LogError> {
        self.check_publication_on(c, source)?;
        replay::require_source_on(c, source.channel, source.job, source.revision)
    }

    fn check_publication_on(&self, c: &Connection, source: &ChannelSource) -> Result<(), LogError> {
        self.check_account_on(c)?;
        if source.account != self.account || source.generation != self.generation {
            return Err(LogError::StaleCursor);
        }
        let current: bool = c.prepare_cached(CHECK_SOURCE_SQL)?.query_row(
            params![
                source.channel.as_bytes().as_slice(),
                source.job.as_slice(),
                source.revision,
                self.account.as_slice()
            ],
            |r| r.get(0),
        )?;
        if !current {
            return Err(LogError::StaleCursor);
        }
        Ok(())
    }
    pub(in crate::node) fn check_source(&self, source: &ChannelSource) -> Result<(), LogError> {
        self.profile
            .database()
            .read(|c| self.check_source_on(c, source))
    }
    /// Return the send scan only for the current account, published order
    /// and control prefix. A miss still needs a fresh scan and checked commit.
    pub(in crate::node) fn history_send_status(
        &self,
        channel: ConversationId,
    ) -> Result<(ChannelSource, i64, Option<bool>), LogError> {
        self.profile.database().read(|c| {
            self.check_account_on(c)?;
            let source = self
                .current_source_on(c, channel)?
                .ok_or(LogError::StaleCursor)?;
            let stamp = Self::control_rank_on(c, &source)?;
            let ready = c
                .prepare_cached(
                    "SELECT ready FROM channel_history_send_scan
                 WHERE job=?1 AND channel=?2 AND stamp=?3",
                )?
                .query_row(
                    params![source.job.as_slice(), channel.as_bytes().as_slice(), stamp],
                    |row| row.get(0),
                )
                .optional()?;
            Ok((source, stamp, ready))
        })
    }

    /// Ordinary messages do not invalidate current policy/permission summaries.
    /// Every control that can change membership or history does invalidate them.
    pub(in crate::node) fn control_stamp(&self, source: &ChannelSource) -> Result<i64, LogError> {
        self.profile.database().read(|c| {
            self.check_source_on(c, source)?;
            Self::control_rank_on(c, source)
        })
    }

    /// Use only for a source established or revalidated under this guard.
    pub(super) fn control_rank_on(c: &Connection, source: &ChannelSource) -> Result<i64, LogError> {
        Ok(Self::channel_ranks_on(c, source, false)?.0)
    }

    pub(super) fn channel_ranks_on(
        c: &Connection,
        source: &ChannelSource,
        include_replica: bool,
    ) -> Result<(i64, i64), LogError> {
        use crate::eventlog::event::EventKind::*;
        let mut query = c.prepare_cached(CONTROL_RANK_SQL)?;
        let mut rows = query.query(params![
            source.job.as_slice(),
            source.channel.as_bytes().as_slice(),
            MembershipChange as i64,
            ChannelRename as i64,
            ChannelDissolve as i64,
            ChannelOwnerTransfer as i64,
            ChannelLeave as i64,
            ChannelAccept as i64,
            ChannelHistoryPolicy as i64,
            ChannelJoinHistory as i64,
            ChannelAccountAuthority as i64,
            ChannelDeviceInheritance as i64,
            include_replica.then_some(ChannelReplica as i64),
        ])?;
        let (mut control, mut replica) = (-1, -1);
        while let Some(row) = rows.next()? {
            let rank = row.get::<_, Option<i64>>(1)?.unwrap_or(-1);
            if row.get::<_, bool>(0)? {
                replica = rank;
            } else {
                control = control.max(rank);
            }
        }
        Ok((control, replica))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::StatementStatus;

    #[test]
    fn local_checkpoint_reuses_statement_and_observes_changes() {
        let fixture = super::super::tests::Fixture::new(0);
        fixture.project();
        let db = fixture.store.profile.database();
        let runs = || {
            db.read(|c| {
                Ok(c.prepare_cached(LOCAL_CHECKPOINT_SQL)?
                    .reset_status(StatementStatus::Run))
            })
            .unwrap()
        };
        runs();
        let lookup = |id| fixture.store.has_local_channel_checkpoint(id).unwrap();
        assert!(lookup(fixture.channel));
        assert!(!lookup(ConversationId::new([18; 32])));
        assert!(lookup(fixture.channel));
        assert_eq!(runs(), 3);
        db.transaction(|c| {
            c.execute(
                "UPDATE channel_current SET known_local=0 WHERE channel=?1",
                [fixture.channel.as_bytes().as_slice()],
            )?;
            Ok(())
        })
        .unwrap();
        assert!(!lookup(fixture.channel));
    }
}
