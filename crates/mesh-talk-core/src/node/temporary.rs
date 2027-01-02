//! The signed invitation fixes the lifetime. Only authorized message headers
//! advance inactivity, never receipt time, reactions, reads or transport retries.
use super::{Node, NodeError};
use crate::eventlog::{ConversationId, Event, EventKind, LogError};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

const PREFIX: &[u8] = b"MTTEMP01";
// Keep the legacy temporary namespace and 128 random bits. The signed
// genesis must match the discriminator before replay admits membership.
const PAIR: &[u8] = b"MTTEMP01FIXED002";
pub(super) fn fixed_pair(id: ConversationId) -> bool {
    id.as_bytes().starts_with(PAIR)
}
pub(super) fn require_mutable_members(id: ConversationId) -> Result<(), NodeError> {
    if fixed_pair(id) {
        return Err(NodeError::Channel(
            "temporary pair membership is fixed".into(),
        ));
    }
    Ok(())
}
const YEAR: u64 = 365 * 86_400_000;
const SCHEMA: &str = "
CREATE TABLE temporary_chats(channel BLOB PRIMARY KEY,created INTEGER NOT NULL,idle INTEGER NOT NULL,hard INTEGER NOT NULL,deadline INTEGER NOT NULL,ended INTEGER NOT NULL,dirty INTEGER NOT NULL) WITHOUT ROWID;
CREATE INDEX temporary_due ON temporary_chats(deadline,channel) WHERE dirty=1;";

pub(super) fn initialize(c: &Connection) -> Result<(), LogError> {
    if !c.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='temporary_chats')",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        c.execute_batch(SCHEMA)?;
    }
    crate::storage::profile::manifest::validate_ddl(c, SCHEMA)
}
pub(super) fn marked(id: ConversationId) -> bool {
    id.as_bytes().starts_with(PREFIX)
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemporaryChat {
    Idle {
        duration_ms: u64,
        max_lifetime_ms: Option<u64>,
    },
    Duration {
        duration_ms: u64,
    },
    Until {
        at_ms: u64,
    },
}
#[derive(Clone, Copy, Debug, Serialize)]
pub struct TemporaryChatInfo {
    pub fixed_pair: bool,
    pub created_at_ms: u64,
    pub idle_ms: Option<u64>,
    pub hard_deadline_ms: Option<u64>,
    pub expires_at_ms: u64,
}
impl TemporaryChat {
    pub(super) fn invitation(
        self,
        now: u64,
        meta: &crate::channel::ChannelMeta,
    ) -> Result<(ConversationId, Vec<u8>), NodeError> {
        let (idle, hard) = match self {
            Self::Idle {
                duration_ms,
                max_lifetime_ms,
            } if (60_000..=YEAR).contains(&duration_ms)
                && max_lifetime_ms.is_none_or(|v| (duration_ms..=YEAR).contains(&v)) =>
            {
                (duration_ms, max_lifetime_ms.map_or(0, |v| now + v))
            }
            Self::Duration { duration_ms } if (60_000..=YEAR).contains(&duration_ms) => {
                (0, now + duration_ms)
            }
            Self::Until { at_ms } if at_ms > now && at_ms <= now + YEAR => (0, at_ms),
            _ => {
                return Err(NodeError::InvalidInput(
                    "invalid temporary chat lifetime".into(),
                ));
            }
        };
        let mut id = *crate::channel::new_channel_id().as_bytes();
        id[..PREFIX.len()].copy_from_slice(PREFIX);
        // MTCT2 remains read-only for legacy fixed pairs. New chats use the
        // mutable invitation format regardless of the initial account count.
        let bytes = [
            crate::channel::model::TEMPORARY_GENESIS,
            &idle.to_be_bytes(),
            &hard.to_be_bytes(),
            &meta.encode(),
        ]
        .concat();
        Ok((ConversationId::new(id), bytes))
    }
}
pub(super) fn project_on(
    c: &Connection,
    channel: ConversationId,
    kind: EventKind,
    wall: u64,
    event: Option<&Event>,
    dissolved: bool,
) -> Result<(), LogError> {
    if !marked(channel) {
        return Ok(());
    }
    let key = channel.as_bytes().as_slice();
    if dissolved {
        c.execute(
            "UPDATE temporary_chats SET ended=1,deadline=0 WHERE channel=?1 AND ended=0",
            [key],
        )?;
    } else if let Some(root) =
        event.filter(|e| kind == EventKind::MembershipChange && e.parents.is_empty())
        && let Some(bytes) = crate::channel::model::temporary_rule(&root.ciphertext)
        && let Some(rule) = bytes.get(..16)
    {
        let idle = u64::from_be_bytes(rule[..8].try_into().unwrap());
        let hard = u64::from_be_bytes(rule[8..].try_into().unwrap());
        if wall > 9_007_199_254_740_991 - YEAR
            || (idle != 0 && !(60_000..=YEAR).contains(&idle))
            || (hard == 0 && idle == 0)
            || (hard != 0 && (hard <= wall || hard > wall + YEAR || hard < wall + idle))
        {
            return Ok(());
        }
        let deadline = if idle == 0 { hard } else { wall + idle };
        c.execute(
            "INSERT OR IGNORE INTO temporary_chats VALUES(?1,?2,?3,?4,?5,0,0)",
            params![key, wall as i64, idle as i64, hard as i64, deadline as i64],
        )?;
    } else if matches!(kind, EventKind::Message | EventKind::FileManifest)
        && wall <= 9_007_199_254_740_991
    {
        c.execute(
            "UPDATE temporary_chats
             SET deadline=CASE WHEN hard=0 THEN ?2+idle ELSE min(hard,?2+idle) END
             WHERE channel=?1 AND ended=0 AND idle>0 AND ?2<deadline
               AND ?2+idle>deadline AND (hard=0 OR deadline<hard)",
            params![key, wall as i64],
        )?;
    }
    Ok(())
}
impl Node {
    /// Only accepted account bindings determine the current direct target.
    /// Never infer a peer from device count, presence or an incomplete projection.
    pub fn temporary_chat_peer(&self, id: ConversationId) -> Option<String> {
        if !marked(id) {
            return None;
        }
        let own = self.account_id();
        let book = self.channels.lock().expect("channels mutex not poisoned");
        book.state(&id)?.accepted_pair_peer(&own).map(str::to_owned)
    }

    pub fn temporary_chat_info(
        &self,
        id: ConversationId,
    ) -> Result<Option<TemporaryChatInfo>, LogError> {
        if !marked(id) {
            return Ok(None);
        }
        self.storage.database().read(|c| {
            let mut query = c.prepare_cached(
                "SELECT created,NULLIF(idle,0),NULLIF(hard,0),deadline
                 FROM temporary_chats WHERE channel=?1",
            )?;
            Ok(query
                .query_row([id.as_bytes().as_slice()], |r| {
                    Ok(TemporaryChatInfo {
                        fixed_pair: fixed_pair(id),
                        created_at_ms: r.get::<_, i64>(0)? as u64,
                        idle_ms: r.get::<_, Option<i64>>(1)?.map(|n| n as u64),
                        hard_deadline_ms: r.get::<_, Option<i64>>(2)?.map(|n| n as u64),
                        expires_at_ms: r.get::<_, i64>(3)? as u64,
                    })
                })
                .optional()?)
        })
    }
    pub(super) fn temporary_hidden(&self, id: ConversationId) -> Result<bool, LogError> {
        Ok(marked(id)
            && self
                .temporary_chat_info(id)?
                .is_none_or(|info| self.expiry_now() >= info.expires_at_ms))
    }
    /// Display and maintenance supply the same ID order, so all temporary
    /// keys are contiguous. List visibility never grants access to a chat.
    pub(super) fn visible_channel_rows<T>(
        &self,
        rows: impl ExactSizeIterator<Item = (ConversationId, bool, T)>,
    ) -> Result<Vec<T>, LogError> {
        const PAGE: usize = 32;
        let mut visible = Vec::with_capacity(rows.len());
        let mut candidates = rows
            .filter(|(id, dissolved, _)| !*dissolved || !marked(*id))
            .peekable();
        while let Some((id, _, value)) = candidates.next() {
            if !marked(id) {
                visible.push(value);
                continue;
            }
            let mut page = vec![(id, value)];
            while page.len() < PAGE
                && let Some((id, _, value)) = candidates.next_if(|(id, ..)| marked(*id))
            {
                page.push((id, value));
            }
            let keys = vec!["?"; page.len()].join(",");
            let sql =
                format!("SELECT channel,deadline FROM temporary_chats WHERE channel IN ({keys})");
            let deadlines = self.storage.database().read(|c| {
                let mut statement = c.prepare_cached(&sql)?;
                let ids = page.iter().map(|(id, _)| id.as_bytes().as_slice());
                let mut results = statement.query(rusqlite::params_from_iter(ids))?;
                let mut deadlines = std::collections::HashMap::with_capacity(page.len());
                while let Some(row) = results.next()? {
                    deadlines.insert(ConversationId::new(row.get(0)?), row.get::<_, u64>(1)?);
                }
                Ok(deadlines)
            })?;
            // Time can advance while we wait for storage. A missing deadline
            // keeps the row hidden. A failed page invalidates the whole list.
            let now = self.expiry_now();
            for (id, value) in page {
                if deadlines.get(&id).is_some_and(|&deadline| deadline > now) {
                    visible.push(value);
                }
            }
        }
        Ok(visible)
    }
    pub(super) fn require_live_chat(&self, id: ConversationId) -> Result<(), NodeError> {
        if self.temporary_hidden(id)? {
            return Err(NodeError::Channel("temporary chat has ended".into()));
        }
        Ok(())
    }
    // Piggyback on ordinary expiry repair. Retain the compact termination
    // record so delayed replication cannot revive an explicitly ended chat.
    pub(super) fn clean_temporary_chats(&self) -> Result<(), NodeError> {
        let now = self.expiry_now();
        let due = self.storage.database().read(|c| {
            let mut stmt = c.prepare_cached(
                "SELECT channel,deadline FROM temporary_chats
                 WHERE dirty=1 AND deadline<=?1 ORDER BY deadline,channel LIMIT 8",
            )?;
            let rows = stmt.query_map([now as i64], |r| {
                Ok((ConversationId::new(r.get(0)?), r.get::<_, i64>(1)?))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })?;
        for (id, deadline) in due {
            if !self.temporary_hidden(id)? {
                continue;
            }
            self.clear_temporary_history(id)?;
            self.storage.database().transaction(|c| {
                c.execute(
                    "UPDATE temporary_chats SET dirty=0 WHERE channel=?1 AND deadline=?2
                     AND NOT EXISTS (SELECT 1 FROM transcript_rows
                       WHERE kind IN (1,2,3) AND conversation=?1)",
                    params![id.as_bytes().as_slice(), deadline],
                )?;
                Ok(())
            })?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn temporary_chat_legacy_pair_remains_immutable() {
        let mut bytes = [0; 32];
        bytes[..PAIR.len()].copy_from_slice(PAIR);
        assert!(require_mutable_members(ConversationId::new(bytes)).is_err());
        bytes[PREFIX.len()] = 0;
        assert!(require_mutable_members(ConversationId::new(bytes)).is_ok());
    }

    #[test]
    fn temporary_chat_replay_uses_signed_activity_and_never_reopens_after_end() {
        let db = Connection::open_in_memory().unwrap();
        initialize(&db).unwrap();
        initialize(&db).unwrap();
        let mut key = [7; 32];
        key[..PREFIX.len()].copy_from_slice(PREFIX);
        let id = ConversationId::new(key);
        db.execute(
            "INSERT INTO temporary_chats VALUES(?1,1000,60000,111000,61000,0,0)",
            [key.as_slice()],
        )
        .unwrap();
        let deadline = || {
            db.query_row("SELECT deadline FROM temporary_chats", [], |r| {
                r.get::<_, i64>(0)
            })
            .unwrap()
        };
        for clock in [61000, 65000, 1000] {
            project_on(&db, id, EventKind::Message, clock, None, false).unwrap();
            assert_eq!(deadline(), 61000);
        }
        project_on(&db, id, EventKind::ChannelAccept, 30000, None, false).unwrap();
        assert_eq!(deadline(), 61000);
        project_on(&db, id, EventKind::Message, 40000, None, false).unwrap();
        assert_eq!(deadline(), 100000);
        project_on(&db, id, EventKind::Message, 20000, None, false).unwrap();
        assert_eq!(deadline(), 100000);
        project_on(&db, id, EventKind::FileManifest, 90000, None, false).unwrap();
        assert_eq!(deadline(), 111000);
        project_on(&db, id, EventKind::ChannelDissolve, 91000, None, true).unwrap();
        project_on(&db, id, EventKind::Message, 50000, None, false).unwrap();
        assert_eq!(deadline(), 0);
    }
}
