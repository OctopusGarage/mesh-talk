//! Historical authority decisions are exact indexed facts, separate from the
//! bounded current role snapshot. Candidate changes publish with its replay
//! cursor; a failed transaction cannot partially install authority.
use super::*;
use crate::{eventlog::LogError, storage::profile::context::ProfileStorage};
use bincode::Options;
use rusqlite::{Connection, OptionalExtension, params};
use std::sync::Arc;

const CONTROL: i64 = 1;
const REVOKED: i64 = 2;
const ADDED: i64 = 3;
const PIN: i64 = 4;
const ORIGINAL: i64 = 5;
const ORIGIN: i64 = 6;
const KNOWN_PUBLIC: i64 = 7;
const LEGACY_SEEN: i64 = 8;
const ACCEPTANCE: i64 = 9;
const GET_FACT_SQL: &str =
    "SELECT value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?4";
// Keep the cursor a range constraint. An optional OR makes SQLite walk the
// account's earlier keys, and the primary key alone also visits other accounts.
const FIRST_GRANTS_SQL: &str = "SELECT key,value FROM channel_authority_facts
    INDEXED BY channel_authority_account
    WHERE job=?1 AND channel=?2 AND kind=?3 AND account=?4 ORDER BY key LIMIT ?5";
const MORE_GRANTS_SQL: &str = "SELECT key,value FROM channel_authority_facts
    INDEXED BY channel_authority_account
    WHERE job=?1 AND channel=?2 AND kind=?3 AND account=?4 AND key>?5 ORDER BY key LIMIT ?6";
// Four independent primary-key seeks. Return only matches, with the slot
// identifying the grant even when some keys are absent.
const REVOKED_BATCH_SQL: &str = "
    SELECT 0,value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?4
    UNION ALL
    SELECT 1,value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?5
    UNION ALL
    SELECT 2,value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?6
    UNION ALL
    SELECT 3,value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?7";
const SCHEMA: &str = "
CREATE TABLE channel_authority_facts(
 job BLOB NOT NULL CHECK(length(job)=16),channel BLOB NOT NULL CHECK(length(channel)=32),
 kind INTEGER NOT NULL,key BLOB NOT NULL,account BLOB,value BLOB NOT NULL,
 PRIMARY KEY(job,channel,kind,key)
) WITHOUT ROWID;
CREATE INDEX channel_authority_account ON channel_authority_facts(job,channel,kind,account,key);
CREATE TABLE channel_authority_current(
 job BLOB NOT NULL CHECK(length(job)=16), channel BLOB NOT NULL CHECK(length(channel)=32),
 state BLOB NOT NULL, PRIMARY KEY(job,channel)
) WITHOUT ROWID;
CREATE TABLE channel_legacy_candidates(
 job BLOB NOT NULL,channel BLOB NOT NULL,event BLOB NOT NULL,lifetime BLOB NOT NULL,member BLOB NOT NULL,
 PRIMARY KEY(job,channel,event)
) WITHOUT ROWID;
CREATE INDEX channel_legacy_lifetime ON channel_legacy_candidates(job,channel,lifetime,event);
CREATE TABLE channel_legacy_scan(job BLOB NOT NULL,channel BLOB NOT NULL,next_rank INTEGER NOT NULL,rebuilding INTEGER NOT NULL CHECK(rebuilding IN(0,1)),PRIMARY KEY(job,channel)) WITHOUT ROWID;";
fn invalid(message: &str) -> LogError {
    LogError::CorruptFile(message.into())
}
fn encode<T: Serialize>(value: &T) -> Result<Vec<u8>, LogError> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize(value)
        .map_err(|e| invalid(&e.to_string()))
}
fn decode<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T, LogError> {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(bytes.len() as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|e| invalid(&e.to_string()))
}
/// Extra owner and publication checks for a freshly captured projection.
/// Only SQL on the supplied connection is allowed here.
pub(in crate::node) type PublicationCheck<'a> =
    &'a dyn Fn(&ProfileStorage, &Connection) -> Result<(), LogError>;

#[derive(Clone)]
pub(in crate::node) struct AuthorityHistory {
    profile: Arc<ProfileStorage>,
    job: [u8; 16],
    channel: ConversationId,
    source_revision: i64,
    source_job: [u8; 16],
    append_only_network: bool,
    _query_lease: Option<Arc<crate::node::channel::checkpoint::causal::Query>>,
}
pub(in crate::node) struct AuthoritySnapshot {
    history: AuthorityHistory,
    bytes: Option<Vec<u8>>,
}
impl AuthoritySnapshot {
    pub(in crate::node) fn source_revision(&self) -> i64 {
        self.history.source_revision
    }
    pub(in crate::node) fn restore(self) -> Result<AccountAuthority, LogError> {
        let mut authority: AccountAuthority = self
            .bytes
            .as_deref()
            .map(decode)
            .transpose()?
            .unwrap_or_default();
        authority.history = Some(Arc::new(self.history));
        Ok(authority)
    }
}
impl AuthorityHistory {
    pub(in crate::node) fn initialize(c: &Connection, fresh: bool) -> Result<(), LogError> {
        if fresh {
            c.execute_batch(SCHEMA)?;
        }
        crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
    }
    #[cfg(test)]
    pub(in crate::node) fn load(
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        channel: ConversationId,
    ) -> Result<AccountAuthority, LogError> {
        Self::load_bound(profile, job, job, channel)
    }
    #[cfg(test)]
    pub(in crate::node) fn load_bound(
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        source_job: [u8; 16],
        channel: ConversationId,
    ) -> Result<AccountAuthority, LogError> {
        profile
            .database()
            .read(|c| Self::capture_on(c, profile.clone(), job, source_job, channel, None))?
            .restore()
    }

    pub(in crate::node) const SOURCE_REVISION_SQL: &str = "SELECT source_revision FROM event_order_current WHERE domain=CAST(?1 AS BLOB) AND conversation=CAST(?2 AS BLOB) AND order_kind=0 AND job=CAST(?3 AS BLOB)";

    pub(in crate::node) fn capture_on(
        c: &Connection,
        profile: Arc<ProfileStorage>,
        job: [u8; 16],
        source_job: [u8; 16],
        channel: ConversationId,
        published_revision: Option<i64>,
    ) -> Result<AuthoritySnapshot, LogError> {
        let source_revision = match published_revision {
            Some(revision) => revision,
            None => c.prepare_cached(Self::SOURCE_REVISION_SQL)?.query_row(
                params![
                    b"MeshPartEventsV1".as_slice(),
                    channel.as_bytes().as_slice(),
                    source_job.as_slice()
                ],
                |r| r.get(0),
            )?,
        };
        crate::node::channel::graph::require_source_on(c, channel, source_job, source_revision)?;
        let bytes: Option<Vec<u8>> = c
            .prepare_cached(
                "SELECT state FROM channel_authority_current WHERE job=?1 AND channel=?2",
            )?
            .query_row(
                params![job.as_slice(), channel.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(AuthoritySnapshot {
            bytes,
            history: Self {
                profile,
                job,
                channel,
                source_revision,
                source_job,
                append_only_network: false,
                _query_lease: None,
            },
        })
    }
    fn guard_on(&self, c: &Connection) -> Result<(), LogError> {
        if self.append_only_network {
            return crate::node::channel::graph::require_source_prefix_on(
                c,
                self.channel,
                self.source_job,
                self.source_revision,
            );
        }
        crate::node::channel::graph::require_source_on(
            c,
            self.channel,
            self.source_job,
            self.source_revision,
        )
    }
    #[track_caller]
    fn read_current<T>(
        &self,
        read: impl FnOnce(&Connection) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        self.profile.database().read(|c| {
            self.guard_on(c)?;
            read(c)
        })
    }
    // Reject a stale source before reading any fact. On a publication's
    // last page the owner and published row are checked after the read.
    // Only an unchanged MAIN on this leased connection can share the entry
    // source check. No version or permission survives the guard.
    #[track_caller]
    fn read_member_page<T>(
        &self,
        publication: Option<PublicationCheck<'_>>,
        read: impl FnOnce(&Connection) -> Result<T, LogError>,
    ) -> Result<T, LogError> {
        let Some(check) = publication else {
            return self.read_current(read);
        };
        let database = self.profile.database();
        database.read(|c| {
            let before = database.committed_source_on(c)?;
            self.guard_on(c)?;
            let value = read(c)?;
            check(&self.profile, c)?;
            if before.is_none() || before != database.committed_source_on(c)? {
                self.guard_on(c)?;
            }
            Ok(value)
        })
    }

    #[track_caller]
    fn get<T: serde::de::DeserializeOwned>(
        &self,
        kind: i64,
        key: Vec<u8>,
    ) -> Result<Option<T>, LogError> {
        self.read_current(|c| self.get_on(c, kind, key))
    }
    // The caller validates the source on this connection before reading any facts.
    fn get_on<T: serde::de::DeserializeOwned>(
        &self,
        c: &Connection,
        kind: i64,
        key: Vec<u8>,
    ) -> Result<Option<T>, LogError> {
        let bytes: Option<Vec<u8>> = c
            .prepare_cached(GET_FACT_SQL)?
            .query_row(
                params![
                    self.job.as_slice(),
                    self.channel.as_bytes().as_slice(),
                    kind,
                    key
                ],
                |r| r.get(0),
            )
            .optional()?;
        bytes.as_deref().map(decode).transpose()
    }
    fn put_on<T: Serialize>(
        &self,
        c: &Connection,
        kind: i64,
        key: Vec<u8>,
        account: Option<[u8; 32]>,
        value: &T,
    ) -> Result<bool, LogError> {
        Ok(c.execute(
            "INSERT OR IGNORE INTO channel_authority_facts VALUES(?1,?2,?3,?4,?5,?6)",
            params![
                self.job.as_slice(),
                self.channel.as_bytes().as_slice(),
                kind,
                key,
                account.as_ref().map(|v| v.as_slice()),
                encode(value)?
            ],
        )? != 0)
    }
    #[track_caller]
    fn grant_page(
        &self,
        kind: i64,
        account: &[u8; 32],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<GrantFactPage, LogError> {
        self.read_current(|c| {
            let scan = crate::eventlog::sync::network::scan_limit(limit)?;
            let job = self.job.as_slice();
            let channel = self.channel.as_bytes().as_slice();
            let account = account.as_slice();
            let mut query = c.prepare_cached(if after.is_some() {
                MORE_GRANTS_SQL
            } else {
                FIRST_GRANTS_SQL
            })?;
            let mut rows = match after {
                Some(key) => query.query(params![job, channel, kind, account, key, scan])?,
                None => query.query(params![job, channel, kind, account, scan])?,
            };
            let mut grants = Vec::new();
            let mut next = None;
            while let Some(row) = rows.next()? {
                let key: Vec<u8> = row.get(0)?;
                let bytes: Vec<u8> = row.get(1)?;
                grants.push((decode(&key)?, decode(&bytes)?));
                if grants.len() == limit {
                    // Only inspect existence, never decode or consume the next grant.
                    if rows.next()?.is_some() {
                        next = Some(key);
                    }
                    break;
                }
            }
            Ok(GrantFactPage { grants, next })
        })
    }
    fn all_revocations_observed(
        &self,
        account: [u8; 32],
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, LogError> {
        let mut key = vec![1];
        key.extend_from_slice(&account);
        Ok(!crate::node::channel::graph::any_fact(
            graph,
            &key,
            |after| {
                // The graph charges and checkpoints one fact at a time. Preserve
                // its empty initial cursor and release storage before descends.
                self.read_current(|c| {
                    let row: Option<(Vec<u8>, Vec<u8>)> = c
                        .prepare_cached(MORE_GRANTS_SQL)?
                        .query_row(
                            params![
                                self.job.as_slice(),
                                self.channel.as_bytes().as_slice(),
                                REVOKED,
                                account.as_slice(),
                                after.unwrap_or_default(),
                                1
                            ],
                            |r| Ok((r.get(0)?, r.get(1)?)),
                        )
                        .optional()?;
                    row.map(|(key, value)| Ok((key, decode::<EventId>(&value)?)))
                        .transpose()
                })
            },
            |removed| Ok(!graph.descends(event, removed)?),
        )?)
    }
}

impl AccountAuthority {
    pub(in crate::node) fn allow_network_prefix(&mut self) {
        if let Some(history) = self.history.as_mut() {
            Arc::make_mut(history).append_only_network = true;
        }
    }
}
impl AccountAuthority {
    #[track_caller]
    fn check_fact_source(&self) -> Result<(), LogError> {
        if let Some(history) = &self.history {
            history.profile.database().read(|c| history.guard_on(c))?;
        }
        Ok(())
    }
    pub(in crate::node) fn try_knows_authority(&self, event: EventId) -> Result<bool, LogError> {
        if self.valid_controls.contains(&event) {
            self.check_fact_source()?;
            return Ok(true);
        }
        Ok(self
            .history
            .as_ref()
            .map(|h| h.get::<()>(CONTROL, event.as_bytes().to_vec()))
            .transpose()?
            .flatten()
            .is_some())
    }
    pub(super) fn known_control(&self, event: EventId) -> Result<bool, AuthorityError> {
        Ok(self.valid_controls.contains(&event)
            || self
                .history
                .as_ref()
                .map(|h| h.get::<()>(CONTROL, event.as_bytes().to_vec()))
                .transpose()?
                .flatten()
                .is_some())
    }
    pub(super) fn revoked_event(
        &self,
        id: AccountGrantId,
    ) -> Result<Option<EventId>, AuthorityError> {
        if let Some(event) = self.revoked.get(&id) {
            return Ok(Some(*event));
        }
        self.history
            .as_ref()
            .map(|h| h.get(REVOKED, encode(&id)?))
            .transpose()
            .map(|v| v.flatten())
            .map_err(Into::into)
    }
    pub(super) fn previous_pin(
        &self,
        key: LegacyBindingKey,
    ) -> Result<Option<[u8; 32]>, AuthorityError> {
        if let Some(account) = self.pinned.get(&key) {
            return Ok(Some(*account));
        }
        self.history
            .as_ref()
            .map(|h| h.get(PIN, encode(&key)?))
            .transpose()
            .map(|v| v.flatten())
            .map_err(Into::into)
    }
    pub(super) fn had_added(&self, id: AccountGrantId) -> Result<bool, AuthorityError> {
        Ok(self.added_grants.contains(&id)
            || self
                .history
                .as_ref()
                .map(|h| h.get::<()>(ADDED, encode(&id)?))
                .transpose()?
                .flatten()
                .is_some())
    }
    pub(super) fn conflicting_original(
        &self,
        public: &PublicIdentity,
    ) -> Result<bool, AuthorityError> {
        let Some(history) = &self.history else {
            return Ok(false);
        };
        let lower = encode(&(public.ed25519_pub, [0u8; 32]))?;
        let upper = encode(&(public.ed25519_pub, [255u8; 32]))?;
        let exact = encode(&(public.ed25519_pub, public.x25519_pub))?;
        Ok(history.profile.database().read(|c| {
            history.guard_on(c)?;
            c.query_row("SELECT EXISTS(SELECT 1 FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=7 AND key>=?3 AND key<=?4 AND key<>?5)",
                params![history.job.as_slice(),history.channel.as_bytes().as_slice(),lower,upper,exact],|r|r.get(0)).map_err(Into::into)
        })?)
    }
    pub(super) fn observed_revocations(
        &self,
        account: [u8; 32],
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, AuthorityError> {
        for (id, removed) in &self.revoked {
            if id.account_pub == account && !graph.descends(event, *removed)? {
                return Ok(false);
            }
        }
        Ok(self
            .history
            .as_ref()
            .map(|h| h.all_revocations_observed(account, event, graph))
            .transpose()?
            .unwrap_or(true))
    }
    /// Call inside the channel projection transaction. This only mutates the
    /// private candidate; callers install it in RAM after COMMIT succeeds.
    pub(in crate::node) fn checkpoint_on(&mut self, c: &Connection) -> Result<(), LogError> {
        let Some(history) = self.history.clone() else {
            return Err(invalid("authority checkpoint lacks indexed owner"));
        };
        history.guard_on(c)?;
        for (lifetime, event) in &self.legacy_seen {
            let key = encode(lifetime)?;
            // Canonical evidence is the smallest exact event identity even
            // when concurrent branches are projected in a different order.
            let existing:Option<Vec<u8>>=c.query_row("SELECT value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?4",params![history.job.as_slice(),history.channel.as_bytes().as_slice(),LEGACY_SEEN,&key],|r|r.get(0)).optional()?;
            let selected = existing
                .as_deref()
                .map(decode::<EventId>)
                .transpose()?
                .map_or(*event, |old| old.min(*event));
            c.execute("INSERT INTO channel_authority_facts VALUES(?1,?2,?3,?4,NULL,?5) ON CONFLICT(job,channel,kind,key) DO UPDATE SET value=excluded.value",params![history.job.as_slice(),history.channel.as_bytes().as_slice(),LEGACY_SEEN,key,encode(&selected)?])?;
        }
        for event in &self.valid_controls {
            history.put_on(c, CONTROL, event.as_bytes().to_vec(), None, &())?;
        }
        for (id, event) in &self.revoked {
            if history.put_on(c, REVOKED, encode(id)?, Some(id.account_pub), event)? {
                self.historical_revoked = self
                    .historical_revoked
                    .checked_add(1)
                    .ok_or(LogError::RepositoryCounterExhausted)?;
            }
        }
        for (id, events) in &self.acceptance_events {
            for event in events {
                history.put_on(
                    c,
                    ACCEPTANCE,
                    encode(&(id, event))?,
                    Some(id.account_pub),
                    event,
                )?;
            }
        }
        for id in self.added_grants.union(&self.declined_epoch_reservations) {
            if history.put_on(c, ADDED, encode(id)?, Some(id.account_pub), &())? {
                self.historical_added = self
                    .historical_added
                    .checked_add(1)
                    .ok_or(LogError::RepositoryCounterExhausted)?;
            }
        }
        for (key, account) in &self.pinned {
            history.put_on(c, PIN, encode(key)?, Some(*account), account)?;
        }
        for proof in &self.originals {
            let account = proof
                .account_cert
                .as_ref()
                .ok_or_else(|| invalid("original device proof has no account certificate"))?
                .account_ed25519_pub;
            history.put_on(
                c,
                ORIGINAL,
                encode(&(proof.ed25519_pub, proof.x25519_pub, account))?,
                Some(account),
                proof,
            )?;
            history.put_on(
                c,
                KNOWN_PUBLIC,
                encode(&(proof.ed25519_pub, proof.x25519_pub))?,
                None,
                &(),
            )?;
        }
        for (id, event) in &self.origins {
            history.put_on(c, ORIGIN, encode(id)?, Some(id.account_pub), event)?;
        }
        self.legacy_revoked.extend(
            self.revoked
                .keys()
                .filter(|id| self.initial_legacy.contains_key(id))
                .copied(),
        );
        let initial_keys: HashSet<_> = self
            .initial_legacy
            .values()
            .flat_map(|cohort| cohort.originals.iter().map(lifetime_key))
            .collect();
        self.legacy_base.retain(|key| initial_keys.contains(key));
        self.valid_controls.clear();
        self.revoked.clear();
        self.added_grants.clear();
        self.declined_epoch_reservations.clear();
        self.acceptance_events.clear();
        self.pinned.clear();
        let current: HashSet<_> = self.grants.values().filter_map(AccountGrant::id).collect();
        self.device_grants.retain(|_, id| current.contains(id));
        self.originals.retain(|proof| {
            self.device_grants
                .contains_key(&(proof.ed25519_pub, proof.x25519_pub))
        });
        self.origins.retain(|id, _| current.contains(id));
        self.activated.retain(|id| current.contains(id));
        self.inherited.retain(|_, (id, _)| current.contains(id));
        c.execute("INSERT INTO channel_authority_current VALUES(?1,?2,?3) ON CONFLICT(job,channel) DO UPDATE SET state=excluded.state",
            params![history.job.as_slice(),history.channel.as_bytes().as_slice(),encode(self)?])?;
        Ok(())
    }
}

struct GrantFactPage {
    grants: Vec<(AccountGrantId, EventId)>,
    next: Option<Vec<u8>>,
}

/// Bounded historical revocation page. The encoded grant key is a local cursor,
/// never a wire identifier; its owner binds every read to the current source.
pub(in crate::node) struct RevocationPage {
    pub(in crate::node) events: Vec<EventId>,
    pub(in crate::node) grants: Vec<(AccountGrantId, EventId)>,
    pub(in crate::node) next: Option<Vec<u8>>,
}
impl AccountAuthority {
    pub(in crate::node) fn try_registered_account(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Option<[u8; 32]>, LogError> {
        if proof.public() != *public || !proof.valid_presence() {
            self.check_fact_source()?;
            return Ok(None);
        }
        let Some(account) = proof.account_cert.as_ref().map(|c| c.account_ed25519_pub) else {
            self.check_fact_source()?;
            return Ok(None);
        };
        if self.has_original(public, account) {
            self.check_fact_source()?;
            return Ok(Some(account));
        }
        let original: Option<Announce> = self
            .history
            .as_ref()
            .map(|h| {
                h.get(
                    ORIGINAL,
                    encode(&(public.ed25519_pub, public.x25519_pub, account))?,
                )
            })
            .transpose()?
            .flatten();
        Ok(original
            .filter(|p| Self::matches_original(p, public, account))
            .map(|_| account))
    }
    pub(in crate::node) fn has_revocation(&self, account: &[u8; 32]) -> Result<bool, LogError> {
        if self.revoked.keys().any(|id| &id.account_pub == account) {
            self.check_fact_source()?;
            return Ok(true);
        }
        let Some(history) = &self.history else {
            return Ok(false);
        };
        history.read_current(|c| {
            Ok(c.prepare_cached("SELECT EXISTS(SELECT 1 FROM channel_authority_facts
                INDEXED BY channel_authority_account WHERE job=?1 AND channel=?2 AND kind=?3 AND account=?4)")?
                .query_row(params![history.job.as_slice(),history.channel.as_bytes().as_slice(),REVOKED,account.as_slice()],|r|r.get(0))?)
        })
    }
    pub(in crate::node) fn revocation_page(
        &self,
        account: &[u8; 32],
        after: Option<&[u8]>,
    ) -> Result<RevocationPage, LogError> {
        self.revocation_page_with_limit(account, after, 64)
    }
    pub(in crate::node) fn revocation_page_with_limit(
        &self,
        account: &[u8; 32],
        after: Option<&[u8]>,
        limit: usize,
    ) -> Result<RevocationPage, LogError> {
        let limit = limit.min(64);
        let GrantFactPage { grants, next } = if let Some(history) = &self.history {
            history.grant_page(REVOKED, account, after, limit)?
        } else {
            if limit == 0 {
                return Err(LogError::InvalidPageBudget);
            }
            let mut selected = std::collections::BTreeMap::new();
            let mut has_more = false;
            for (id, event) in &self.revoked {
                if &id.account_pub != account {
                    continue;
                }
                let key = encode(id)?;
                if after.is_some_and(|after| key.as_slice() <= after) {
                    continue;
                }
                selected.insert(key, (*id, *event));
                if selected.len() > limit {
                    has_more = true;
                    selected.pop_last();
                }
            }
            let next = selected
                .last_key_value()
                .filter(|_| has_more)
                .map(|(key, _)| key.clone());
            GrantFactPage {
                grants: selected.into_values().collect(),
                next,
            }
        };
        let events = grants.iter().map(|(_, event)| *event).collect();
        Ok(RevocationPage {
            events,
            grants,
            next,
        })
    }
}

impl AccountAuthority {
    pub(in crate::node) fn legacy_candidate(
        &self,
        event: EventId,
    ) -> Result<Option<LegacyDeparture>, LogError> {
        if let Some(candidate) = self
            .legacy_candidates
            .iter()
            .find(|candidate| candidate.event == event)
        {
            return Ok(Some(candidate.clone()));
        }
        let Some(history) = &self.history else {
            return Ok(None);
        };
        history.profile.database().read(|c| {
            history.guard_on(c)?;
            let bytes: Option<Vec<u8>> = c.query_row("SELECT member FROM channel_legacy_candidates WHERE job=?1 AND channel=?2 AND event=?3",params![history.source_job.as_slice(),history.channel.as_bytes().as_slice(),event.as_bytes().as_slice()],|r|r.get(0)).optional()?;
            bytes.map(|bytes| Ok(LegacyDeparture {event,member:decode(&bytes)?})).transpose()
        })
    }
}

impl AccountAuthority {
    /// Load only the member lifetimes affecting the current bounded context.
    /// Historical candidates and observed departures stay in the fact tables.
    pub(in crate::node) fn prepare_legacy_members<'a>(
        &mut self,
        members: impl Iterator<Item = &'a LegacyAccountMember>,
        enabled: bool,
    ) -> Result<(), LogError> {
        self.prepare_legacy_members_checked(members, enabled, None)
    }

    pub(in crate::node) fn prepare_legacy_members_checked<'a>(
        &mut self,
        members: impl Iterator<Item = &'a LegacyAccountMember>,
        enabled: bool,
        publication: Option<PublicationCheck<'_>>,
    ) -> Result<(), LogError> {
        let Some(history) = &self.history else {
            return if publication.is_some() {
                Err(LogError::StaleCursor)
            } else {
                Ok(())
            };
        };
        let mut keys: HashSet<_> = members.map(lifetime_key).collect();
        keys.extend(
            self.initial_legacy
                .values()
                .flat_map(|cohort| cohort.originals.iter().map(lifetime_key)),
        );
        keys.extend(self.legacy_omitted.iter().map(lifetime_key));
        self.legacy_seen.retain(|key, _| keys.contains(key));
        self.legacy_candidate_lifetimes.clear();
        self.legacy_revoked.clear();
        // Grants and lifetimes have different cardinalities. Advance both
        // independently under one source check per page, even for empty cohorts.
        const PAGE: usize = 8;
        let mut grants = self.initial_legacy.keys();
        // A publication with no members still needs a final checked read.
        let pages = grants
            .len()
            .max(keys.len())
            .div_ceil(PAGE)
            .max(usize::from(publication.is_some()));
        let mut read_revocations = |c: &Connection| -> Result<(), LogError> {
            let mut page = grants.by_ref().take(PAGE);
            if page.len() >= 4 {
                let mut query = c.prepare_cached(REVOKED_BATCH_SQL)?;
                while page.len() >= 4 {
                    let ids: [_; 4] =
                        std::array::from_fn(|_| page.next().expect("four remaining grants"));
                    let mut rows = query.query(params![
                        history.job.as_slice(),
                        history.channel.as_bytes().as_slice(),
                        REVOKED,
                        encode(ids[0])?,
                        encode(ids[1])?,
                        encode(ids[2])?,
                        encode(ids[3])?,
                    ])?;
                    while let Some(row) = rows.next()? {
                        let slot = usize::from(row.get::<_, u8>(0)?);
                        // A malformed revocation must still fail the entire read.
                        let _: EventId = decode(&row.get::<_, Vec<u8>>(1)?)?;
                        self.legacy_revoked.insert(*ids[slot]);
                    }
                }
            }
            for id in page {
                if history
                    .get_on::<EventId>(c, REVOKED, encode(id)?)?
                    .is_some()
                {
                    self.legacy_revoked.insert(*id);
                }
            }
            Ok(())
        };
        // Bound the connection hold and recheck the source between pages.
        // Explicit slots preserve the identity of sparse facts in any row order.
        let mut remaining = keys.into_iter();
        for index in 0..pages {
            let check = publication.filter(|_| index + 1 == pages);
            if remaining.len() > 1 {
                let page: Vec<_> = remaining.by_ref().take(PAGE).collect();
                let encoded = page.iter().map(encode).collect::<Result<Vec<_>, _>>()?;
                let facts = history.read_member_page(check, |c| {
                    read_revocations(c)?;
                    let mut query = c.prepare_cached(
                        "WITH requested(slot,lifetime) AS (VALUES
                       (0,?5),(1,?6),(2,?7),(3,?8),(4,?9),(5,?10),(6,?11),(7,?12))
                     SELECT slot,
                       (SELECT value FROM channel_authority_facts
                        WHERE job=?1 AND channel=?2 AND kind=?3 AND key=r.lifetime),
                       CASE WHEN ?4 THEN EXISTS(SELECT 1 FROM channel_legacy_candidates
                        WHERE job=?13 AND channel=?2 AND lifetime=r.lifetime) ELSE 0 END
                     FROM requested r WHERE lifetime IS NOT NULL",
                    )?;
                    let mut rows = query.query(params![
                        history.job.as_slice(),
                        history.channel.as_bytes().as_slice(),
                        LEGACY_SEEN,
                        enabled,
                        encoded.first(),
                        encoded.get(1),
                        encoded.get(2),
                        encoded.get(3),
                        encoded.get(4),
                        encoded.get(5),
                        encoded.get(6),
                        encoded.get(7),
                        history.source_job.as_slice()
                    ])?;
                    let mut result = Vec::with_capacity(page.len());
                    while let Some(row) = rows.next()? {
                        let slot = usize::from(row.get::<_, u8>(0)?);
                        let value: Option<Vec<u8>> = row.get(1)?;
                        result.push((page[slot], value, row.get::<_, bool>(2)?));
                    }
                    Ok(result)
                })?;
                for (key, value, candidate) in facts {
                    if let Some(bytes) = value {
                        self.legacy_seen.insert(key, decode(&bytes)?);
                    }
                    if candidate {
                        self.legacy_candidate_lifetimes.insert(key);
                    }
                }
            } else if let Some(key) = remaining.next() {
                // A single lifetime needs neither page allocation nor padded slots.
                let (seen, candidate) = history.read_member_page(check, |c| {
                    read_revocations(c)?;
                    let mut query = c.prepare_cached(
                        "SELECT (SELECT value FROM channel_authority_facts
                               WHERE job=?1 AND channel=?2 AND kind=?3 AND key=?4),
                            CASE WHEN ?5 THEN EXISTS(SELECT 1 FROM channel_legacy_candidates
                               WHERE job=?6 AND channel=?2 AND lifetime=?4) ELSE 0 END",
                    )?;
                    let (value, candidate): (Option<Vec<u8>>, bool) = query.query_row(
                        params![
                            history.job.as_slice(),
                            history.channel.as_bytes().as_slice(),
                            LEGACY_SEEN,
                            encode(&key)?,
                            enabled,
                            history.source_job.as_slice()
                        ],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )?;
                    Ok((value.as_deref().map(decode).transpose()?, candidate))
                })?;
                if let Some(event) = seen {
                    self.legacy_seen.insert(key, event);
                }
                if candidate {
                    self.legacy_candidate_lifetimes.insert(key);
                }
            } else {
                history.read_member_page(check, &mut read_revocations)?;
            }
        }
        Ok(())
    }
    pub(super) fn legacy_candidate_observed(
        &self,
        member: &LegacyAccountMember,
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, AuthorityError> {
        let key = lifetime_key(member);
        for candidate in &self.legacy_candidates {
            if lifetime_key(&candidate.member) == key && graph.descends(event, candidate.event)? {
                return Ok(true);
            }
        }
        let Some(history) = &self.history else {
            return Ok(false);
        };
        let lifetime = encode(&key)?;
        let mut predicate = vec![3];
        predicate.extend_from_slice(&lifetime);
        Ok(crate::node::channel::graph::any_fact(
            graph,
            &predicate,
            |after| {
                history.profile.database().read(|c| {
                history.guard_on(c)?;
                let row:Option<Vec<u8>>=c.query_row("SELECT event FROM channel_legacy_candidates WHERE job=?1 AND channel=?2 AND lifetime=?3 AND event>COALESCE(?4,x'') ORDER BY event LIMIT 1",params![history.source_job.as_slice(),history.channel.as_bytes().as_slice(),&lifetime,after],|r|r.get(0)).optional()?;
                row.map(|bytes| {let id=EventId::new(bytes.as_slice().try_into().map_err(|_|invalid("invalid legacy candidate identity"))?);Ok((bytes,id))}).transpose()
            })
            },
            |id| graph.descends(event, id),
        )?)
    }
}

impl AccountAuthority {
    pub(super) fn observed_acceptance(
        &self,
        id: AccountGrantId,
        event: EventId,
        graph: &impl AuthorityGraph,
    ) -> Result<bool, AuthorityError> {
        if let Some(accepted) = self.acceptance_events.get(&id) {
            for accepted in accepted {
                if graph.descends(event, *accepted)? {
                    return Ok(true);
                }
            }
        }
        let Some(history) = &self.history else {
            return Ok(false);
        };
        let mut predicate = vec![4];
        predicate.extend_from_slice(&encode(&id)?);
        Ok(crate::node::channel::graph::any_fact(
            graph,
            &predicate,
            |after| {
                history.profile.database().read(|c| {
                history.guard_on(c)?;
                let row:Option<(Vec<u8>,Vec<u8>)>=c.query_row("SELECT key,value FROM channel_authority_facts WHERE job=?1 AND channel=?2 AND kind=?3 AND account=?4 AND key>COALESCE(?5,x'') ORDER BY key LIMIT 1",params![history.job.as_slice(),history.channel.as_bytes().as_slice(),ACCEPTANCE,id.account_pub.as_slice(),after],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
                row.map(|(key,bytes)| {let (stored,_):(AccountGrantId,EventId)=decode(&key)?;let event=if stored==id {Some(decode::<EventId>(&bytes)?)}else{None};Ok((key,event))}).transpose()
            })
            },
            |accepted| match accepted {
                Some(accepted) => graph.descends(event, accepted),
                None => Ok(false),
            },
        )?)
    }
}

impl AccountAuthority {
    pub(in crate::node) fn try_grant_origin(
        &self,
        id: AccountGrantId,
    ) -> Result<Option<EventId>, LogError> {
        if let Some(origin) = self.origins.get(&id) {
            self.check_fact_source()?;
            return Ok(Some(*origin));
        }
        self.history
            .as_ref()
            .map(|h| h.get(ORIGIN, encode(&id)?))
            .transpose()
            .map(Option::flatten)
    }
    fn historical_origin_matches(
        &self,
        account: [u8; 32],
        mut matches: impl FnMut(AccountGrantId, EventId) -> bool,
    ) -> Result<bool, LogError> {
        if self
            .origins
            .iter()
            .any(|(id, event)| id.account_pub == account && matches(*id, *event))
        {
            return Ok(true);
        }
        let Some(history) = &self.history else {
            return Ok(false);
        };
        let mut after = None;
        loop {
            let page = history.grant_page(ORIGIN, &account, after.as_deref(), 64)?;
            if page
                .grants
                .into_iter()
                .any(|(id, event)| matches(id, event))
            {
                return Ok(true);
            }
            after = page.next;
            if after.is_none() {
                return Ok(false);
            }
        }
    }
    pub(in crate::node) fn try_legacy_retired_source(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Option<(AccountGrant, LegacyAccountMember, EventId)>, LogError> {
        self.check_fact_source()?;
        self.retired_source_for_current(public, proof)
    }
    fn retired_source_for_current(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Option<(AccountGrant, LegacyAccountMember, EventId)>, LogError> {
        if self.initial_legacy.is_empty() {
            return Ok(None);
        }
        let Some(value) = self.legacy_retired_source(public, proof) else {
            return Ok(None);
        };
        let Some(id) = value.0.id() else {
            return Ok(None);
        };
        if self.historical_origin_matches(id.account_pub, |other, _| other != id)? {
            return Ok(None);
        }
        Ok(Some(value))
    }
    pub(in crate::node) fn try_omitted_legacy_departure(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Option<EventId>, LogError> {
        self.check_fact_source()?;
        Ok(self
            .omitted_departure_for_current(public, proof)?
            .map(|(event, _)| event))
    }
    // A valid omission may still have a genesis origin. Remember that distinction
    // during the existing scan so closing the cohort never scans it twice.
    fn omitted_departure_for_current(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Option<(EventId, bool)>, LogError> {
        if self.legacy_omitted.is_empty() {
            return Ok(None);
        }
        let Some(event) = self.omitted_legacy_departure(public, proof) else {
            return Ok(None);
        };
        let Some(account) = proof
            .account_cert
            .as_ref()
            .map(|cert| cert.account_ed25519_pub)
        else {
            return Ok(None);
        };
        let mut has_origin = false;
        if self.historical_origin_matches(account, |_, origin| {
            has_origin = true;
            Some(origin) != self.genesis
        })? {
            return Ok(None);
        }
        Ok(Some((event, has_origin)))
    }
    /// The immutable initial signed cohort bounds this selected terminal basis;
    /// repeated later grant history is tested through indexed origin facts.
    pub(in crate::node) fn try_legacy_closing_basis(
        &self,
        public: &PublicIdentity,
        proof: &Announce,
    ) -> Result<Vec<EventId>, LogError> {
        self.check_fact_source()?;
        let retired = self
            .retired_source_for_current(public, proof)?
            .and_then(|(grant, _, _)| grant.id());
        let omitted = self.omitted_departure_for_current(public, proof)?;
        if retired.is_none() && omitted.is_none() {
            return Ok(Vec::new());
        }
        let account = proof
            .account_cert
            .as_ref()
            .map(|cert| cert.account_ed25519_pub);
        let mut events = Vec::new();
        for (id, cohort) in &self.initial_legacy {
            if retired == Some(*id)
                || omitted.is_some()
                    && account == Some(id.account_pub)
                    && self.cohort_closed(*id, false)
            {
                events.extend(
                    cohort
                        .originals
                        .iter()
                        .filter_map(|member| self.legacy_seen.get(&lifetime_key(member)).copied()),
                );
            }
        }
        if let Some((event, has_origin)) = omitted
            && (!events.is_empty() || !has_origin)
        {
            events.push(event);
        }
        if !events.is_empty() {
            events.extend(self.genesis);
        }
        events.sort_unstable();
        events.dedup();
        Ok(events)
    }
}

impl AccountAuthority {
    pub(in crate::node) fn retain_query_lease(
        &mut self,
        lease: Arc<crate::node::channel::checkpoint::causal::Query>,
    ) -> Result<(), LogError> {
        let history = self
            .history
            .as_mut()
            .and_then(Arc::get_mut)
            .ok_or_else(|| invalid("causal authority lease already shared"))?;
        history._query_lease = Some(lease);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        eventlog::{
            persist::PersistentEventLog,
            repository::order::{CausalOrder, OrderReadiness, OrderWorkBudget},
        },
        identity::{account::Account, device::DeviceIdentity},
        storage::profile::ProfileStorageLease,
    };
    fn indexed_profile(
        dir: &tempfile::TempDir,
        device: &DeviceIdentity,
        first: &Account,
    ) -> (Arc<ProfileStorage>, [u8; 16], ConversationId) {
        let profile = ProfileStorage::open_participant(
            ProfileStorageLease::acquire(dir.path()).unwrap(),
            &device.public(),
            &first.public(),
            &dir.path().join("messages.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        profile.complete_participant("pw", None).unwrap();
        let log = PersistentEventLog::open_profile(profile.clone(), "pw").unwrap();
        let channel = ConversationId::new([37; 32]);
        let root = Event::new(
            device,
            channel,
            1,
            vec![],
            1,
            1,
            EventKind::MembershipChange,
            crate::channel::ChannelMeta {
                name: "binding".into(),
                members: vec![device.public()],
                owner: device.user_id(),
                epoch: 0,
            }
            .encode(),
        );
        let repository = log.repository().unwrap();
        repository.append(&root).unwrap();
        while repository
            .order_step(&channel, CausalOrder::Logical, OrderWorkBudget::default())
            .unwrap()
            .readiness
            != OrderReadiness::Ready
        {}
        let job = repository
            .order_generation(&channel, CausalOrder::Logical)
            .unwrap()
            .unwrap()
            .job;
        profile
            .database()
            .transaction(|c| AuthorityHistory::initialize(c, true))
            .unwrap();
        (profile, job, channel)
    }

    #[test]
    fn authority_probes_validate_once_and_reject_stale_memory_and_indexed_answers() {
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "member", 1);
        let (profile, job, channel) = indexed_profile(&dir, &device, &account);
        let mut authority = AuthorityHistory::load(profile.clone(), job, channel).unwrap();
        let id = AccountGrantId {
            account_pub: proof.account_cert.as_ref().unwrap().account_ed25519_pub,
            incarnation: [1; 16],
        };
        let event = EventId::new([2; 32]);
        let source_runs = || {
            profile
                .database()
                .read(|c| {
                    Ok(
                        c.prepare_cached(crate::node::channel::graph::REQUIRE_SOURCE_SQL)?
                            .reset_status(rusqlite::StatementStatus::Run),
                    )
                })
                .unwrap()
        };
        let probe = |authority: &AccountAuthority, hit: bool| {
            let _ = source_runs();
            let before = READ_GUARDS.get();
            assert_eq!(authority.try_knows_authority(event).unwrap(), hit);
            assert_eq!(authority.has_revocation(&id.account_pub).unwrap(), hit);
            assert_eq!(
                authority.try_grant_origin(id).unwrap(),
                hit.then_some(event)
            );
            assert_eq!(
                authority
                    .try_registered_account(&device.public(), &proof)
                    .unwrap(),
                hit.then_some(id.account_pub)
            );
            assert!(
                authority
                    .try_legacy_closing_basis(&device.public(), &proof)
                    .unwrap()
                    .is_empty()
            );
            assert_eq!(READ_GUARDS.get() - before, 5);
            assert_eq!(source_runs(), 5);
        };
        probe(&authority, false);
        profile
            .database()
            .transaction(|c| {
                let history = authority.history.as_ref().unwrap();
                history.put_on(c, CONTROL, event.as_bytes().to_vec(), None, &())?;
                for kind in [ORIGIN, REVOKED] {
                    history.put_on(c, kind, encode(&id)?, Some(id.account_pub), &event)?;
                }
                let key = (proof.ed25519_pub, proof.x25519_pub, id.account_pub);
                history.put_on(c, ORIGINAL, encode(&key)?, Some(id.account_pub), &proof)?;
                Ok(())
            })
            .unwrap();
        probe(&authority, true);
        authority.valid_controls.insert(event);
        authority.revoked.insert(id, event);
        authority.origins.insert(id, event);
        authority.originals.push(proof.clone());
        probe(&authority, true);

        Arc::get_mut(authority.history.as_mut().unwrap())
            .unwrap()
            .source_revision += 1;
        let other = DeviceIdentity::generate().public();
        let mut indexed_only = authority.clone();
        indexed_only.valid_controls.clear();
        indexed_only.revoked.clear();
        indexed_only.origins.clear();
        indexed_only.originals.clear();
        for authority in [&authority, &indexed_only] {
            assert!(matches!(
                authority.try_knows_authority(event),
                Err(LogError::StaleCursor)
            ));
            assert!(matches!(
                authority.has_revocation(&id.account_pub),
                Err(LogError::StaleCursor)
            ));
            assert!(matches!(
                authority.try_grant_origin(id),
                Err(LogError::StaleCursor)
            ));
            for public in [device.public(), other.clone()] {
                assert!(matches!(
                    authority.try_registered_account(&public, &proof),
                    Err(LogError::StaleCursor)
                ));
                assert!(matches!(
                    authority.try_legacy_closing_basis(&public, &proof),
                    Err(LogError::StaleCursor)
                ));
            }
        }
    }

    #[test]
    fn omitted_departure_distinguishes_absent_genesis_and_later_origins_in_one_pass() {
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let account = Account::generate();
        let proof = Announce::new_with_account(&device, &account, "member", 1);
        let (profile, job, channel) = indexed_profile(&dir, &device, &account);
        let mut authority = AuthorityHistory::load(profile.clone(), job, channel).unwrap();
        let member = LegacyAccountMember {
            public: device.public(),
            membership_event: EventId::new([1; 32]),
            acceptance_event: None,
        };
        let genesis = EventId::new([2; 32]);
        let departure = EventId::new([3; 32]);
        authority.genesis = Some(genesis);
        authority
            .legacy_seen
            .insert(lifetime_key(&member), departure);
        authority.legacy_omitted.push(member);
        let closing = || {
            let before = READ_GUARDS.get();
            let result = authority
                .try_legacy_closing_basis(&device.public(), &proof)
                .unwrap();
            assert_eq!(READ_GUARDS.get() - before, 2);
            result
        };
        let add_origin = |index, event: EventId| {
            let id = AccountGrantId {
                account_pub: proof.account_cert.as_ref().unwrap().account_ed25519_pub,
                incarnation: [index; 16],
            };
            profile
                .database()
                .transaction(|c| {
                    authority.history.as_ref().unwrap().put_on(
                        c,
                        ORIGIN,
                        encode(&id)?,
                        Some(id.account_pub),
                        &event,
                    )
                })
                .unwrap();
        };
        assert_eq!(closing(), [genesis, departure]);
        add_origin(1, genesis);
        assert!(closing().is_empty());
        assert_eq!(
            authority
                .try_omitted_legacy_departure(&device.public(), &proof)
                .unwrap(),
            Some(departure)
        );
        add_origin(2, EventId::new([4; 32]));
        assert!(closing().is_empty());
        assert_eq!(
            authority
                .try_omitted_legacy_departure(&device.public(), &proof)
                .unwrap(),
            None
        );
    }

    #[test]
    fn authority_fact_pages_finish_on_the_last_grant_without_revisiting_the_prefix() {
        use crate::storage::database::observations::READ_GUARDS;
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let (profile, job, channel) = indexed_profile(&dir, &device, &Account::generate());
        let indexed = AuthorityHistory::load(profile.clone(), job, channel).unwrap();
        let mut memory = AccountAuthority::default();
        let account = [8; 32];
        let grants: Vec<_> = (0u16..512)
            .map(|i| {
                let mut incarnation = [0; 16];
                incarnation[..2].copy_from_slice(&i.to_be_bytes());
                let id = AccountGrantId {
                    account_pub: account,
                    incarnation,
                };
                let mut bytes = [0; 32];
                bytes[..2].copy_from_slice(&i.to_be_bytes());
                (id, EventId::new(bytes))
            })
            .collect();
        profile
            .database()
            .transaction(|c| {
                let history = indexed.history.as_ref().unwrap();
                for &(id, event) in &grants {
                    memory.revoked.insert(id, event);
                    // These keys precede the requested account in the primary key.
                    let other = AccountGrantId {
                        account_pub: [7; 32],
                        ..id
                    };
                    history.put_on(c, REVOKED, encode(&other)?, Some(other.account_pub), &event)?;
                    for kind in [ORIGIN, REVOKED] {
                        history.put_on(c, kind, encode(&id)?, Some(account), &event)?;
                    }
                }
                Ok(())
            })
            .unwrap();

        for authority in [&memory, &indexed] {
            assert!(matches!(
                authority.revocation_page_with_limit(&account, None, 0),
                Err(LogError::InvalidPageBudget)
            ));
            assert!(
                authority
                    .revocation_page(&[9; 32], None)
                    .unwrap()
                    .next
                    .is_none()
            );
            let mut cursor = None;
            let before = READ_GUARDS.get();
            for (i, chunk) in grants.chunks(64).enumerate() {
                let page = authority
                    .revocation_page_with_limit(&account, cursor.as_deref(), usize::MAX)
                    .unwrap();
                assert_eq!(page.grants, chunk);
                assert!(
                    page.events
                        .iter()
                        .copied()
                        .eq(chunk.iter().map(|pair| pair.1))
                );
                assert_eq!(page.next.is_some(), (i + 1) * 64 < grants.len());
                cursor = page.next;
            }
            assert_eq!(
                READ_GUARDS.get() - before,
                if authority.history.is_some() { 8 } else { 0 }
            );
            let key = encode(&grants[508].0).unwrap();
            let tail = authority
                .revocation_page_with_limit(&account, Some(&key), 4)
                .unwrap();
            assert_eq!(tail.grants, &grants[509..]);
            assert!(tail.next.is_none());
        }
        let before = READ_GUARDS.get();
        assert!(
            !indexed
                .historical_origin_matches(account, |_, _| false)
                .unwrap()
        );
        assert_eq!(READ_GUARDS.get() - before, 8);

        let measure = |sql: &str| {
            use rusqlite::StatementStatus;
            profile
                .database()
                .read(|c| {
                    let query = c.prepare_cached(sql)?;
                    assert_eq!(query.reset_status(StatementStatus::Sort), 0);
                    Ok(query.reset_status(StatementStatus::VmStep))
                })
                .unwrap()
        };
        for (sql, after) in [
            (FIRST_GRANTS_SQL, None),
            (MORE_GRANTS_SQL, Some(encode(&grants[509].0).unwrap())),
        ] {
            let _ = measure(sql);
            let page = indexed
                .revocation_page_with_limit(&account, after.as_deref(), 1)
                .unwrap();
            assert_eq!(page.grants, [grants[if after.is_some() { 510 } else { 0 }]]);
            let steps = measure(sql);
            assert!((1..150).contains(&steps), "one grant took {steps} VM steps");
        }
        let mut stale = indexed.clone();
        Arc::make_mut(stale.history.as_mut().unwrap()).source_revision += 1;
        let cursor = encode(&grants[62].0).unwrap();
        for limit in [0, 64] {
            assert!(matches!(
                stale.revocation_page_with_limit(&account, Some(&cursor), limit),
                Err(LogError::StaleCursor)
            ));
        }
        // The lookahead must not decode the first row of a future page.
        profile
            .database()
            .transaction(|c| {
                c.execute(
                    "UPDATE channel_authority_facts SET value=x'FF' WHERE kind=?1 AND key=?2",
                    params![REVOKED, encode(&grants[64].0)?],
                )?;
                Ok(())
            })
            .unwrap();
        let first = indexed.revocation_page(&account, None).unwrap();
        assert_eq!(first.grants, &grants[..64]);
        assert!(matches!(
            indexed.revocation_page(&account, first.next.as_deref()),
            Err(LogError::CorruptFile(_))
        ));
    }

    #[test]
    fn legacy_member_final_page_rejects_old_and_changed_sources() {
        use rusqlite::StatementStatus;
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let (profile, job, channel) = indexed_profile(&dir, &device, &Account::generate());
        let authority = AuthorityHistory::load(profile.clone(), job, channel).unwrap();
        let history = authority.history.as_ref().unwrap();
        let check = |_: &ProfileStorage, _: &Connection| Ok(());
        let mut stale = history.as_ref().clone();
        stale.source_revision += 1;
        assert!(matches!(
            stale.read_member_page::<()>(Some(&check), |_| panic!("read a stale page")),
            Err(LogError::StaleCursor)
        ));

        // A transaction has no committed-source stamp. It must still do the
        // terminal SQL check even when the source did not change.
        let source_runs = || {
            profile
                .database()
                .read(|c| {
                    Ok(
                        c.prepare_cached(crate::node::channel::graph::REQUIRE_SOURCE_SQL)?
                            .reset_status(StatementStatus::Run),
                    )
                })
                .unwrap()
        };
        let _ = source_runs();
        profile
            .database()
            .read(|c| {
                c.execute_batch("BEGIN")?;
                Ok(())
            })
            .unwrap();
        let result = history.read_member_page(Some(&check), |_| Ok(()));
        profile
            .database()
            .read(|c| {
                c.execute_batch("ROLLBACK")?;
                Ok(())
            })
            .unwrap();
        result.unwrap();
        assert_eq!(source_runs(), 2);

        // Inject a MAIN mutation inside this disposable fixture. The check at
        // entry alone cannot authorize the old result after this change.
        assert!(matches!(
            history.read_member_page(Some(&check), |c| {
                assert_eq!(
                    c.execute(
                        "DELETE FROM event_order_current WHERE job=?1",
                        [job.as_slice()]
                    )?,
                    1
                );
                Ok(())
            }),
            Err(LogError::StaleCursor)
        ));
        assert_eq!(source_runs(), 2);
    }

    #[test]
    fn legacy_member_pages_preserve_sparse_facts_and_source_guards() {
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let (profile, source, channel) = indexed_profile(&dir, &device, &Account::generate());
        let mut job = source;
        job[0] ^= 1;
        use crate::storage::database::observations::READ_GUARDS;
        let before = READ_GUARDS.get();
        let mut authority =
            AuthorityHistory::load_bound(profile.clone(), job, source, channel).unwrap();
        assert_eq!(READ_GUARDS.get() - before, 1);
        let history = authority.history.clone().unwrap();
        let members: Vec<_> = (1..=17)
            .map(|i| LegacyAccountMember {
                public: device.public(),
                membership_event: EventId::new([i; 32]),
                acceptance_event: None,
            })
            .collect();
        let key = encode(&lifetime_key(&members[0])).unwrap();
        assert_eq!(
            history.get::<EventId>(LEGACY_SEEN, key.clone()).unwrap(),
            None
        );
        // Check at the end of the actual final page, even when there are
        // no facts, a scalar tail, or more grants than member lifetimes.
        let check_pages = |authority: &mut AccountAuthority, count: usize, pages: usize| {
            let before = READ_GUARDS.get();
            let checked = std::cell::Cell::new(0);
            authority
                .prepare_legacy_members_checked(
                    members[..count].iter(),
                    true,
                    Some(&|owner, _| {
                        assert!(std::ptr::eq(owner.database(), profile.database()));
                        assert_eq!(READ_GUARDS.get() - before, pages);
                        checked.set(checked.get() + 1);
                        Ok(())
                    }),
                )
                .unwrap();
            assert_eq!(checked.get(), 1);
            assert_eq!(READ_GUARDS.get() - before, pages);
        };
        for count in [0_usize, 1, 2, 8, 9, 16, 17] {
            check_pages(&mut authority, count, count.div_ceil(8).max(1));
        }
        assert!(matches!(
            authority.prepare_legacy_members_checked(
                members.iter(),
                true,
                Some(&|_, _| Err(LogError::StaleCursor))
            ),
            Err(LogError::StaleCursor)
        ));
        let mut seen = HashMap::new();
        let mut candidates = HashSet::new();
        profile
            .database()
            .transaction(|c| {
                for (i, member) in members.iter().enumerate() {
                    let key = lifetime_key(member);
                    let event = EventId::new([i as u8; 32]);
                    if i % 2 == 0 {
                        history.put_on(c, LEGACY_SEEN, encode(&key)?, None, &event)?;
                        seen.insert(key, event);
                    }
                    if i % 3 == 0 {
                        c.execute(
                            "INSERT INTO channel_legacy_candidates VALUES(?1,?2,?3,?4,?5)",
                            params![
                                source.as_slice(),
                                channel.as_bytes().as_slice(),
                                event.as_bytes().as_slice(),
                                encode(&key)?,
                                encode(member)?
                            ],
                        )?;
                        candidates.insert(key);
                    }
                }
                Ok(())
            })
            .unwrap();
        authority
            .prepare_legacy_members(members.iter().chain(members.iter()), true)
            .unwrap();
        assert_eq!(authority.legacy_seen, seen);
        assert_eq!(authority.legacy_candidate_lifetimes, candidates);
        authority
            .prepare_legacy_members(members[..1].iter(), false)
            .unwrap();
        assert!(authority.legacy_candidate_lifetimes.is_empty());
        assert_eq!(authority.legacy_seen.len(), 1);
        assert_eq!(
            history.get::<EventId>(LEGACY_SEEN, key.clone()).unwrap(),
            Some(EventId::new([0; 32]))
        );
        let original = Announce::new_with_account(&device, &Account::generate(), "legacy", 1);
        let take_revocation_runs = || {
            use rusqlite::StatementStatus;
            profile
                .database()
                .read(|c| {
                    let batch = c.prepare_cached(REVOKED_BATCH_SQL)?;
                    assert_eq!(batch.reset_status(StatementStatus::FullscanStep), 0);
                    assert_eq!(batch.reset_status(StatementStatus::Sort), 0);
                    Ok((
                        batch.reset_status(StatementStatus::Run),
                        c.prepare_cached(GET_FACT_SQL)?
                            .reset_status(StatementStatus::Run),
                    ))
                })
                .unwrap()
        };
        let _ = take_revocation_runs();
        let mut revoked = HashSet::new();
        for i in 0..17 {
            let grant = AccountGrant {
                incarnation: [i; 16],
                pending: false,
                original: original.clone(),
                membership_event: members[usize::from(i)].membership_event,
                acceptance_event: None,
            };
            let id = grant.id().unwrap();
            authority.initial_legacy.insert(
                id,
                InitialLegacyCohort {
                    grant,
                    originals: vec![members[usize::from(i)].clone()],
                },
            );
            if i % 3 == 0 {
                profile
                    .database()
                    .transaction(|c| {
                        history.put_on(
                            c,
                            REVOKED,
                            encode(&id)?,
                            Some(id.account_pub),
                            &EventId::new([i; 32]),
                        )?;
                        Ok(())
                    })
                    .unwrap();
                revoked.insert(id);
            }
            if matches!(i, 0 | 1 | 3 | 7 | 8 | 16) {
                let before = READ_GUARDS.get();
                authority
                    .prepare_legacy_members(std::iter::empty(), true)
                    .unwrap();
                assert_eq!(authority.legacy_revoked, revoked);
                assert_eq!(READ_GUARDS.get() - before, usize::from(i) / 8 + 1);
                let count = i32::from(i) + 1;
                assert_eq!(take_revocation_runs(), (count / 4, count % 4));
            }
        }
        for cohort in authority.initial_legacy.values_mut() {
            cohort.originals.clear();
        }
        let before = READ_GUARDS.get();
        authority
            .prepare_legacy_members(std::iter::empty(), false)
            .unwrap();
        assert_eq!(READ_GUARDS.get() - before, 3);
        assert_eq!(authority.legacy_revoked, revoked);
        assert_eq!(take_revocation_runs(), (4, 1));
        check_pages(&mut authority, 0, 3);
        check_pages(&mut authority, 1, 3);
        assert_eq!(authority.legacy_revoked, revoked);
        // Corrupt a batched value regardless of the map's iteration order.
        let id = authority
            .initial_legacy
            .keys()
            .take(16)
            .copied()
            .find(|id| revoked.contains(id))
            .unwrap();
        profile.database().transaction(|c| {
            c.execute("UPDATE channel_authority_facts SET value=?1 WHERE job=?2 AND channel=?3 AND kind=?4 AND key=?5", params![vec![1u8], job.as_slice(),channel.as_bytes().as_slice(),REVOKED,encode(&id)?])?;
            Ok(())
        }).unwrap();
        assert!(
            authority
                .prepare_legacy_members(members.iter(), true)
                .is_err()
        );
        drop(history);
        Arc::get_mut(authority.history.as_mut().unwrap())
            .unwrap()
            .source_revision += 1;
        assert!(matches!(
            authority
                .history
                .as_ref()
                .unwrap()
                .get::<EventId>(LEGACY_SEEN, key),
            Err(LogError::StaleCursor)
        ));
        assert!(matches!(
            authority.prepare_legacy_members(members.iter(), true),
            Err(LogError::StaleCursor)
        ));
    }

    #[test]
    fn channel_historical_device_binding_keeps_each_account_certificate() {
        let dir = tempfile::tempdir().unwrap();
        let device = DeviceIdentity::generate();
        let first = Account::generate();
        let second = Account::generate();
        let (profile, job, channel) = indexed_profile(&dir, &device, &first);
        let first_proof = Announce::new_with_account(&device, &first, "first", 1);
        let second_proof = Announce::new_with_account(&device, &second, "second", 1);
        assert!(first_proof.valid_presence() && second_proof.valid_presence());
        // The reducer supplies authenticated bindings at distinct grant lifetimes;
        // each checkpoint then drops retired roles from its current-only blob.
        for proof in [&first_proof, &second_proof] {
            let mut candidate = AuthorityHistory::load(profile.clone(), job, channel).unwrap();
            candidate.originals.push(proof.clone());
            profile
                .database()
                .transaction(|c| candidate.checkpoint_on(c))
                .unwrap();
        }
        let restored = AuthorityHistory::load(profile, job, channel).unwrap();
        assert_eq!(
            restored
                .try_registered_account(&device.public(), &first_proof)
                .unwrap(),
            Some(first.public().ed25519_pub)
        );
        assert_eq!(
            restored
                .try_registered_account(&device.public(), &second_proof)
                .unwrap(),
            Some(second.public().ed25519_pub)
        );
        assert!(!restored.conflicting_original(&device.public()).unwrap());
        let mut conflicting = DeviceIdentity::generate().public();
        conflicting.ed25519_pub = device.public().ed25519_pub;
        assert!(restored.conflicting_original(&conflicting).unwrap());
    }
}
