//! A mention is one bit alongside its unread ID. No message text or display
//! name survives here. Muting and unread changes share the same writer.
use super::*;
use serde::{Deserialize, Serialize};
use std::{fs, io::Read, path::Path};

pub(super) const MAX_MUTED: usize = 4096;
pub(super) const MAGIC: &[u8; 6] = b"MTURD2";
const LEGACY: &[u8; 6] = b"MTURD1";

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Ledger {
    pub(super) account: String,
    device: String,
    pub(super) through: ReceptionCursor,
    // 32 lowercase hex digits for accounts, 64 for groups.
    pub(super) chats: BTreeMap<String, BTreeMap<Id, Arrival>>,
    pub(super) muted: BTreeSet<String>,
}

#[derive(Serialize, Deserialize)]
struct LegacyLedger {
    account: String,
    device: String,
    through: ReceptionCursor,
    chats: BTreeMap<String, BTreeMap<Id, u64>>,
}

impl From<LegacyLedger> for Ledger {
    fn from(old: LegacyLedger) -> Self {
        let chats = old
            .chats
            .into_iter()
            .map(|(key, rows)| {
                let rows = rows
                    .into_iter()
                    .map(|(id, clock)| {
                        (
                            id,
                            Arrival {
                                clock,
                                mentioned: false,
                            },
                        )
                    })
                    .collect();
                (key, rows)
            })
            .collect();
        Self {
            account: old.account,
            device: old.device,
            through: old.through,
            chats,
            muted: BTreeSet::new(),
        }
    }
}

impl Ledger {
    fn validate(&self, expected: &Self) -> Result<()> {
        if self.account != expected.account
            || self.device != expected.device
            || self.through.epoch != expected.through.epoch
            || self.len() > MAX_UNREAD
            || self.chats.keys().any(|chat| target(chat).is_err())
            || self.muted.len() > MAX_MUTED
            || self.muted.iter().any(|id| groups::channel(id).is_err())
        {
            return Err(MobileError::Unavailable);
        }
        Ok(())
    }

    pub(super) fn load(
        path: &Path,
        password: &str,
        account: String,
        device: String,
        through: ReceptionCursor,
    ) -> Result<(Self, Option<EncryptedRecordLog<Self>>)> {
        let expected = Self {
            account,
            device,
            through,
            chats: BTreeMap::new(),
            muted: BTreeSet::new(),
        };
        if !path.try_exists().map_err(unavailable)? {
            return Ok((expected, None));
        }
        let mut magic = [0; 6];
        fs::File::open(path)
            .and_then(|mut f| f.read_exact(&mut magic))
            .map_err(unavailable)?;
        if &magic == LEGACY {
            Self::upgrade(path, password, &expected)?;
        }
        let (file, mut rows) =
            EncryptedRecordLog::<Self>::open(path, password, MAGIC).map_err(unavailable)?;
        let ledger = rows.pop().unwrap_or_else(|| expected.clone());
        if !rows.is_empty() {
            return Err(MobileError::Unavailable);
        }
        ledger.validate(&expected)?;
        Ok((ledger, Some(file)))
    }

    // The profile lease excludes another writer. Publish one complete,
    // reopened snapshot over v1. Any failure before rename leaves v1 intact.
    fn upgrade(path: &Path, password: &str, expected: &Self) -> Result<()> {
        let (_, mut rows) = EncryptedRecordLog::<LegacyLedger>::open(path, password, LEGACY)
            .map_err(unavailable)?;
        let next = rows
            .pop()
            .map(Self::from)
            .unwrap_or_else(|| expected.clone());
        if !rows.is_empty() {
            return Err(MobileError::Unavailable);
        }
        next.validate(expected)?;
        let stage = path.with_extension("upgrading");
        if stage.try_exists().map_err(unavailable)? {
            fs::remove_file(&stage).map_err(unavailable)?;
        }
        let publish = || -> Result<()> {
            let (mut file, _) =
                EncryptedRecordLog::<Self>::open(&stage, password, MAGIC).map_err(unavailable)?;
            file.append_durable(&next).map_err(unavailable)?;
            drop(file);
            let (_, saved) =
                EncryptedRecordLog::<Self>::open(&stage, password, MAGIC).map_err(unavailable)?;
            if saved.len() != 1 || saved[0] != next {
                return Err(MobileError::Unavailable);
            }
            fs::rename(&stage, path).map_err(unavailable)
        };
        let outcome = publish();
        if outcome.is_err() {
            let _ = fs::remove_file(stage);
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut() -> ReceptionCursor {
        ReceptionCursor {
            epoch: [7; 16],
            sequence: 48,
        }
    }

    fn seed(path: &Path, group: &str) {
        let record = LegacyLedger {
            account: "12".repeat(16),
            device: "34".repeat(16),
            through: cut(),
            chats: BTreeMap::from([(group.to_owned(), BTreeMap::from([([9u8; 32], 312)]))]),
        };
        let (mut log, _) = EncryptedRecordLog::open(path, "pw", LEGACY).unwrap();
        log.append_durable(&record).unwrap();
    }

    #[test]
    fn upgrade_retains_the_cut_and_does_not_invent_a_mention() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unread.log");
        let stage = path.with_extension("upgrading");
        let group = "56".repeat(32);
        seed(&path, &group);
        fs::write(&stage, b"interrupted upgrade").unwrap();
        for _ in 0..2 {
            let mut previous = cut();
            previous.sequence -= 1;
            let (ledger, _) =
                Ledger::load(&path, "pw", "12".repeat(16), "34".repeat(16), previous).unwrap();
            assert_eq!(ledger.through, cut());
            assert!(ledger.muted.is_empty());
            assert_eq!(ledger.len(), 1);
            let row = ledger.chats[&group][&[9; 32]];
            assert_eq!(row.clock, 312);
            assert!(!row.mentioned);
            assert!(!stage.exists());
            assert!(fs::read(&path).unwrap().starts_with(MAGIC));
        }
    }

    #[test]
    fn wrong_account_epoch_or_credential_cannot_replace_legacy_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unread.log");
        seed(&path, &"56".repeat(32));
        let before = fs::read(&path).unwrap();
        let mut foreign = cut();
        foreign.epoch = [0; 16];
        for (password, account, device, cursor) in [
            ("other", "12", "34", cut()),
            ("pw", "00", "34", cut()),
            ("pw", "12", "00", cut()),
            ("pw", "12", "34", foreign),
        ] {
            assert!(
                Ledger::load(
                    &path,
                    password,
                    account.repeat(16),
                    device.repeat(16),
                    cursor
                )
                .is_err()
            );
            assert_eq!(fs::read(&path).unwrap(), before);
        }
    }
}
