//! A separately signed profile companion. Keep a high-water mark even after
//! clearing or expiry, so replay cannot restore an earlier state.
use super::*;
use crate::identity::{
    account::{Account, AccountPublic},
    device::DeviceIdentity,
};
use serde::{Deserialize, Serialize};

pub(crate) const PREFIX: &[u8] = b"MTST1";
const DAY: u64 = 86_400_000;
const LIMIT: u64 = 1024;
const CLOCK_SKEW_MS: u64 = 300_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StatusText {
    pub emoji: String,
    pub preset: Option<String>,
    pub name: String,
    pub message: String,
}
impl StatusText {
    pub(crate) fn valid(&self) -> bool {
        let plain = |s: &str, n| s.chars().count() <= n && !s.chars().any(char::is_control);
        !self.emoji.trim().is_empty()
            && plain(&self.emoji, 12)
            && plain(&self.message, 40)
            && match &self.preset {
                Some(key) => {
                    self.name.is_empty()
                        && !key.is_empty()
                        && key.len() <= 24
                        && key.bytes().all(|b| b.is_ascii_lowercase())
                }
                None => !self.name.trim().is_empty() && plain(&self.name, 12),
            }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub(crate) struct SignedStatus {
    key: [u8; 32],
    revision: u64,
    issued: u64,
    value: Option<StatusText>,
    #[serde(with = "crate::node::profile::sig_bytes")]
    signature: [u8; 64],
}
impl SignedStatus {
    fn input(&self) -> Vec<u8> {
        let mut bytes = b"mesh-talk-personal-status-v1".to_vec();
        bytes.extend(
            bincode::serialize(&(self.key, self.revision, self.issued, &self.value))
                .expect("status fields"),
        );
        bytes
    }
    pub(crate) fn account_id(&self) -> String {
        AccountPublic {
            ed25519_pub: self.key,
        }
        .account_id()
    }
    pub(crate) fn wire(&self) -> Vec<u8> {
        let mut bytes = PREFIX.to_vec();
        bytes.extend(bincode::serialize(self).expect("status fields"));
        bytes
    }
    pub(crate) fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > LIMIT as usize {
            return None;
        }
        let s: Self = bincode::DefaultOptions::new()
            .with_fixint_encoding()
            .with_limit(LIMIT)
            .reject_trailing_bytes()
            .deserialize(bytes.strip_prefix(PREFIX)?)
            .ok()?;
        (s.revision > 0
            && s.revision < u64::MAX
            && s.issued > 0
            && s.issued <= 253_402_214_399_999
            && s.value.as_ref().is_none_or(StatusText::valid)
            && DeviceIdentity::verify(&s.key, &s.input(), &s.signature))
        .then_some(s)
    }
    pub(crate) fn visible(&self, now: u64) -> Option<(StatusText, u64)> {
        let end = self.issued + DAY;
        (self.issued <= now.saturating_add(CLOCK_SKEW_MS) && now < end)
            .then(|| self.value.clone().map(|v| (v, end)))
            .flatten()
    }
    pub(crate) fn publishable(&self, now: u64) -> bool {
        self.value.is_none() || now < self.issued + DAY
    }
    pub(crate) fn publication_key(&self, profile: u64) -> u64 {
        use sha2::{Digest, Sha256};
        let mut hash = Sha256::new();
        hash.update(profile.to_le_bytes());
        hash.update(self.signature);
        u64::from_le_bytes(hash.finalize()[..8].try_into().unwrap())
    }
}
impl IndexedAccountProfileStore {
    pub(crate) fn status(&self, id: &str) -> Result<Option<SignedStatus>, LogError> {
        self.source.profile().database().read(|c| {
            let bytes: Option<Vec<u8>> = c
                .query_row(
                    "SELECT body FROM personal_status WHERE account=?1",
                    [id],
                    |r| r.get(0),
                )
                .optional()?;
            bytes
                .map(|b| {
                    SignedStatus::decode(&b)
                        .filter(|v| v.account_id() == id)
                        .ok_or(LogError::CorruptId)
                })
                .transpose()
        })
    }
    pub(crate) fn set_status(
        &mut self,
        account: &Account,
        value: Option<StatusText>,
        now: u64,
    ) -> Result<bool, LogError> {
        if !value.as_ref().is_none_or(StatusText::valid) {
            return Err(LogError::AdmissionRejected(
                "Invalid personal status".into(),
            ));
        }
        let revision = self
            .status(&account.account_id())?
            .map_or(1, |s| s.revision + 1);
        let mut s = SignedStatus {
            key: account.public().ed25519_pub,
            revision,
            issued: now,
            value,
            signature: [0; 64],
        };
        s.signature = account.sign(&s.input());
        self.accept_status(&s, now)
    }
    pub(crate) fn accept_status(&mut self, s: &SignedStatus, now: u64) -> Result<bool, LogError> {
        let id = s.account_id();
        if s.issued > now.saturating_add(CLOCK_SKEW_MS) || s.revision == u64::MAX {
            return Ok(false);
        }
        let old = self.status(&id)?;
        let order = |v: &SignedStatus| (v.revision, v.value.is_none(), v.signature);
        if old.as_ref().is_some_and(|v| order(v) >= order(s)) {
            return Ok(false);
        }
        self.source.check_write()?;
        let applied = self.source.profile().database().transaction(|c| {
            if old.is_none() {
                let count: i64 =
                    c.query_row("SELECT count(*) FROM personal_status", [], |r| r.get(0))?;
                if count >= MAX_ACCOUNTS as i64 {
                    return Ok(false);
                }
            }
            c.execute(
                "INSERT INTO personal_status(account,body) VALUES(?1,?2)
                 ON CONFLICT(account) DO UPDATE SET body=excluded.body",
                params![id, s.wire()],
            )?;
            Ok(true)
        })?;
        if applied
            && let Some((own, changes)) = &self.own_changes
            && own == &id
        {
            changes.send_replace(());
        }
        Ok(applied)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn personal_status_signed_expiry_and_bounds() {
        let a = Account::generate();
        let mut s = SignedStatus {
            key: a.public().ed25519_pub,
            revision: 1,
            issued: 42,
            value: Some(StatusText {
                emoji: "🎧".into(),
                preset: Some("music".into()),
                name: String::new(),
                message: "hello".into(),
            }),
            signature: [0; 64],
        };
        s.signature = a.sign(&s.input());
        let mut bytes = s.wire();
        assert!(
            SignedStatus::decode(&bytes)
                .unwrap()
                .visible(41 + DAY)
                .is_some()
        );
        assert!(s.visible(41).is_some());
        assert!(s.visible(42 + DAY).is_none());
        bytes.push(0);
        assert!(SignedStatus::decode(&bytes).is_none());
        s.issued += 1;
        assert!(SignedStatus::decode(&s.wire()).is_none());
        s.value.as_mut().unwrap().message = "x".repeat(41);
        assert!(!s.value.unwrap().valid());
    }
}
