use super::*;
use crate::storage::profile::manifest;
use rand_core::{OsRng, RngCore};
use rusqlite::{OptionalExtension, params};

// Identities remain exact after pending metadata is retired. Otherwise replaying
// a committed journal entry after a host ACK could create a second unread event.
const SCHEMA: &str = "
CREATE TABLE reception_stream(account BLOB PRIMARY KEY CHECK(length(account)=32), epoch BLOB NOT NULL CHECK(length(epoch)=16), high_water INTEGER NOT NULL CHECK(high_water>=0), retired_through INTEGER NOT NULL CHECK(retired_through>=0 AND retired_through<=high_water));
CREATE TABLE reception_identities(sequence INTEGER PRIMARY KEY AUTOINCREMENT, account BLOB NOT NULL CHECK(length(account)=32), kind INTEGER NOT NULL CHECK(kind BETWEEN 1 AND 4), conversation BLOB NOT NULL CHECK(length(conversation)=32), event_id BLOB NOT NULL CHECK(length(event_id)=32), terminal_key TEXT NOT NULL CHECK(length(terminal_key)<=200), UNIQUE(account,kind,conversation,event_id,terminal_key));
CREATE INDEX reception_account_sequence ON reception_identities(account,sequence);
CREATE TABLE reception_pending(sequence INTEGER PRIMARY KEY REFERENCES reception_identities(sequence), metadata BLOB NOT NULL CHECK(length(metadata)<=2048));
CREATE TABLE reception_consumers(account BLOB NOT NULL CHECK(length(account)=32), kind INTEGER NOT NULL CHECK(kind BETWEEN 1 AND 3), acknowledged INTEGER NOT NULL CHECK(acknowledged>=0), PRIMARY KEY(account,kind));
";

pub(super) struct StreamState {
    pub head: ReceptionCursor,
    pub retired: u64,
}

pub(super) fn active_account_on(c: &Connection) -> Result<[u8; 32], LogError> {
    c.query_row(
        "SELECT account FROM participant_profile WHERE singleton=1",
        [],
        |row| row.get::<_, Vec<u8>>(0),
    )?
    .try_into()
    .map_err(|_| invalid("invalid reception account authority"))
}
fn ensure_stream_on(c: &Connection, account: &[u8; 32]) -> Result<(), LogError> {
    let present: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM reception_stream WHERE account=?1)",
        [account.as_slice()],
        |row| row.get(0),
    )?;
    if !present {
        let mut epoch = [0; 16];
        OsRng.fill_bytes(&mut epoch);
        c.execute(
            "INSERT INTO reception_stream VALUES(?1,?2,0,0)",
            params![account.as_slice(), epoch.as_slice()],
        )?;
    }
    Ok(())
}
pub(super) fn state_on(c: &Connection, account: &[u8; 32]) -> Result<StreamState, LogError> {
    if active_account_on(c)? != *account {
        return Err(LogError::StaleCursor);
    }
    let mut statement = c.prepare(
        "SELECT epoch,high_water,retired_through FROM reception_stream WHERE account=?1",
    )?;
    let mut rows = statement.query([account.as_slice()])?;
    let row = rows
        .next()?
        .ok_or_else(|| invalid("missing reception stream owner"))?;
    Ok(StreamState {
        head: ReceptionCursor {
            epoch: blob(row, 0)?,
            sequence: natural(row.get(1)?)?,
        },
        retired: natural(row.get(2)?)?,
    })
}

pub(super) fn validate_cursor(
    state: &StreamState,
    cursor: ReceptionCursor,
) -> Result<(), LogError> {
    if cursor.epoch != state.head.epoch
        || cursor.sequence > state.head.sequence
        || cursor.sequence < state.retired
    {
        return Err(LogError::StaleCursor);
    }
    Ok(())
}

/// Called inside the existing plaintext/evidence transaction, before its journal
/// intent is retired. The source body must already exist in that transaction.
pub(crate) fn install_on(
    c: &Connection,
    source: ReceptionSource,
    metadata: &ReceptionMetadata,
) -> Result<u64, LogError> {
    metadata.validate(source.kind)?;
    let account = active_account_on(c)?;
    ensure_stream_on(c, &account)?;
    let terminal_key = if metadata.reception_only {
        metadata.batch_id.as_deref().unwrap_or_default()
    } else {
        ""
    };
    let previous: Option<i64> = c.query_row(
        "SELECT sequence FROM reception_identities WHERE kind=?1 AND conversation=?2 AND event_id=?3 AND terminal_key=?4 AND account=?5",
        params![source.kind.tag(),source.conversation.as_bytes().as_slice(),source.event_id.as_bytes().as_slice(),terminal_key,account.as_slice()], |row|row.get(0),
    ).optional()?;
    if let Some(sequence) = previous {
        return natural(sequence);
    }
    if !metadata.reception_only {
        let exists: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM transcript_rows WHERE kind=?1 AND conversation=?2 AND row_key=?3)",
            params![source.kind.transcript_kind(),source.conversation.as_bytes().as_slice(),source.event_id.as_bytes().as_slice()],|row|row.get(0))?;
        if !exists {
            return Err(invalid(
                "reception effect has no installed transcript source",
            ));
        }
    }
    let encoded =
        bincode::serialize(metadata).map_err(|_| invalid("invalid reception encoding"))?;
    if encoded.len() > MAX_METADATA_BYTES {
        return Err(invalid("reception metadata exceeds budget"));
    }
    c.execute("INSERT INTO reception_identities(kind,conversation,event_id,terminal_key,account) VALUES(?1,?2,?3,?4,?5)",params![source.kind.tag(),source.conversation.as_bytes().as_slice(),source.event_id.as_bytes().as_slice(),terminal_key,account.as_slice()])?;
    let sequence = c.last_insert_rowid();
    c.execute(
        "INSERT INTO reception_pending VALUES(?1,?2)",
        params![sequence, encoded],
    )?;
    if c.execute(
        "UPDATE reception_stream SET high_water=?1 WHERE account=?2 AND high_water<?1",
        params![sequence, account.as_slice()],
    )? != 1
    {
        return Err(invalid("reception sequence did not advance"));
    }
    if !metadata.reception_only {
        super::origins::project_on(c, &account, source)?;
    }
    natural(sequence)
}

impl ReceptionEffects {
    pub(crate) fn open(profile: Arc<ProfileStorage>) -> Result<Self, LogError> {
        let (account, owner)=profile.database().transaction(|c| {
            let present: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name='reception_stream')",[],|row|row.get(0))?;
            if !present {
                let partial: bool = c.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name IN ('reception_identities','reception_pending','reception_consumers'))",[],|row|row.get(0))?;
                if partial { return Err(invalid("incomplete reception schema")); }
                c.execute_batch(SCHEMA)?;
            }
            manifest::validate_ddl(c,SCHEMA)?;
            super::origins::initialize_on(c)?;
            let account=active_account_on(c)?;
            ensure_stream_on(c,&account)?;
            state_on(c,&account)?;
            let loaded=crate::identity::account::AccountPublic {ed25519_pub:account};
            let owner=match event_ownership::capture_event_owner_on(c,&loaded) {
                Ok(owner)=>Some(owner),
                Err(LogError::StaleCursor)=>None,
                Err(error)=>return Err(error),
            };
            Ok((account,owner))
        })?;
        Ok(Self {
            profile,
            account,
            owner,
            #[cfg(test)]
            body_reads: std::sync::atomic::AtomicUsize::new(0),
        })
    }
    pub(super) fn state_on(&self, c: &Connection) -> Result<StreamState, LogError> {
        let owner = self.owner.as_ref().ok_or(LogError::StaleCursor)?;
        event_ownership::check_event_owner_on(c, owner)?;
        state_on(c, &self.account)
    }
    pub(crate) fn head(&self) -> Result<ReceptionCursor, LogError> {
        self.profile.database().read(|c| Ok(self.state_on(c)?.head))
    }
    pub(crate) fn oldest(&self) -> Result<ReceptionCursor, LogError> {
        self.profile.database().read(|c| {
            let state = self.state_on(c)?;
            Ok(ReceptionCursor {
                sequence: state.retired,
                ..state.head
            })
        })
    }

    pub(crate) fn registered(
        &self,
        consumer: ReceptionConsumer,
    ) -> Result<Option<ReceptionCursor>, LogError> {
        self.profile.database().read(|c| {
            let state = self.state_on(c)?;
            let sequence: Option<i64> = c
                .query_row(
                    "SELECT acknowledged FROM reception_consumers WHERE account=?1 AND kind=?2",
                    params![self.account.as_slice(), consumer.tag()],
                    |row| row.get(0),
                )
                .optional()?;
            sequence
                .map(|sequence| {
                    Ok(ReceptionCursor {
                        sequence: natural(sequence)?,
                        ..state.head
                    })
                })
                .transpose()
        })
    }
    /// A consumer name is fixed by the host role, never allocated per window or
    /// per reconnect. Existing durable progress wins over a caller's baseline.
    pub(crate) fn register(
        &self,
        consumer: ReceptionConsumer,
        baseline: ReceptionCursor,
    ) -> Result<ReceptionCursor, LogError> {
        self.profile.database().transaction(|c| {
            let state = self.state_on(c)?;
            if baseline.epoch != state.head.epoch {
                return Err(LogError::StaleCursor);
            }
            if let Some(sequence) = c
                .query_row(
                    "SELECT acknowledged FROM reception_consumers WHERE kind=?1 AND account=?2",
                    params![consumer.tag(), self.account.as_slice()],
                    |row| row.get::<_, i64>(0),
                )
                .optional()?
            {
                return Ok(ReceptionCursor {
                    sequence: natural(sequence)?,
                    ..state.head
                });
            }
            validate_cursor(&state, baseline)?;
            c.execute(
                "INSERT INTO reception_consumers VALUES(?3,?1,?2)",
                params![
                    consumer.tag(),
                    integer(baseline.sequence)?,
                    self.account.as_slice()
                ],
            )?;
            Ok(baseline)
        })
    }
    /// ACK means the host committed its own processing/snapshot, never that a
    /// network peer received or read the message. Expected progress fences retries.
    pub(crate) fn acknowledge(
        &self,
        consumer: ReceptionConsumer,
        expected: ReceptionCursor,
        next: ReceptionCursor,
    ) -> Result<(), LogError> {
        self.profile.database().transaction(|c| {
            let state = self.state_on(c)?;
            validate_cursor(&state, expected)?;
            validate_cursor(&state, next)?;
            if next.sequence < expected.sequence {
                return Err(LogError::StaleCursor);
            }
            let changed = c.execute(
                "UPDATE reception_consumers SET acknowledged=?1 WHERE kind=?2 AND acknowledged=?3 AND account=?4",
                params![
                    integer(next.sequence)?,
                    consumer.tag(),
                    integer(expected.sequence)?,self.account.as_slice()
                ],
            )?;
            if changed != 1 {
                return Err(LogError::StaleCursor);
            }
            Ok(())
        })
    }
    /// Retire only pending metadata, in bounded work, after every enrolled fixed
    /// consumer has committed the prefix. No consumers means retain pending work.
    pub(crate) fn retire(&self, rows: usize) -> Result<usize, LogError> {
        if rows == 0 || rows > MAX_RECEPTION_ROWS {
            return Err(LogError::InvalidPageBudget);
        }
        self.profile.database().transaction(|c| {
            let state = self.state_on(c)?;
            let retired = integer(state.retired)?;
            let floor: Option<i64> = c.query_row(
                "SELECT MIN(acknowledged) FROM reception_consumers WHERE account=?1",
                [self.account.as_slice()],
                |row| row.get(0),
            )?;
            let Some(floor) = floor.filter(|&floor| floor > retired) else {
                return Ok(0);
            };

            // Identity rows outlive their pending metadata. Seek past the
            // retired prefix and read one extra sequence to locate the next
            // boundary without rescanning the account after deletion.
            let mut sequences = {
                let mut statement = c.prepare(
                    "SELECT i.sequence FROM reception_identities i
                     JOIN reception_pending p ON p.sequence=i.sequence
                     WHERE i.account=?1 AND i.sequence>?2 AND i.sequence<=?3
                     ORDER BY i.sequence LIMIT ?4",
                )?;
                let selected = statement.query_map(
                    params![self.account.as_slice(), retired, floor, (rows + 1) as i64],
                    |row| row.get::<_, i64>(0),
                )?.collect::<Result<Vec<_>, _>>()?;
                #[cfg(test)]
                super::tests::observe_selection(&statement);
                selected
            };
            let through = sequences.get(rows).map_or(floor, |&next| next - 1);
            sequences.truncate(rows);
            let mut delete = c.prepare("DELETE FROM reception_pending WHERE sequence=?1")?;
            for sequence in &sequences {
                if delete.execute([sequence])? != 1 {
                    return Err(invalid("reception retirement did not delete pending metadata"));
                }
            }
            c.execute(
                "UPDATE reception_stream SET retired_through=?1 WHERE account=?2 AND retired_through<?1",
                params![through, self.account.as_slice()],
            )?;
            Ok(sequences.len())
        })
    }
}
