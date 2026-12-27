//! Phone-local display history. Only the certified roster can introduce an
//! entry. Neither saved timestamps nor completed sync rounds grant presence.
use super::profile::State;
use mesh_talk_core::storage::record_log::EncryptedRecordLog;
use std::{
    collections::BTreeMap,
    path::Path,
    time::{Instant, SystemTime, UNIX_EPOCH},
};

const VISIBLE_SECONDS: u64 = 72 * 3600;
const SAVE_INTERVAL: u64 = 300;

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct Observation {
    added: u64,
    seen: Option<u64>,
}
type Rows = BTreeMap<String, Observation>;

pub(super) struct Activity {
    file: Option<EncryptedRecordLog<Rows>>,
    saved: Rows,
    current: Rows,
}

pub(super) struct Presence {
    pub online: bool,
    pub seen: Option<u64>,
    pub hidden: bool,
}

impl Activity {
    fn open(path: &Path, password: &str) -> Self {
        // A damaged display cache must not block sign-in or reset a profile.
        let (file, saved) = match EncryptedRecordLog::open(path, password, b"MTSEEN") {
            Ok((file, mut rows)) => (Some(file), rows.pop().unwrap_or_default()),
            Err(_) => (None, Rows::new()),
        };
        Self {
            file,
            current: saved.clone(),
            saved,
        }
    }

    fn observe(
        &mut self,
        now: u64,
        samples: BTreeMap<String, Option<u64>>,
    ) -> BTreeMap<String, Presence> {
        let mut result = BTreeMap::new();
        self.current.retain(|id, _| samples.contains_key(id));
        let mut save = samples.len() != self.saved.len();
        for (id, age) in samples {
            let row = self.current.entry(id.clone()).or_insert(Observation {
                added: now,
                seen: None,
            });
            row.added = row.added.min(now);
            row.seen = row.seen.map(|at| at.min(now));
            if let Some(age) = age {
                row.seen = row.seen.max(Some(now.saturating_sub(age)));
            }
            save |= self.saved.get(&id).is_none_or(|old| {
                old.added != row.added
                    || old.seen.is_some() != row.seen.is_some()
                    || old
                        .seen
                        .zip(row.seen)
                        .is_some_and(|(a, b)| a > b || b - a >= SAVE_INTERVAL)
            });
            result.insert(
                id,
                Presence {
                    online: age.is_some(),
                    seen: row.seen,
                    hidden: age.is_none()
                        && now.saturating_sub(row.seen.unwrap_or(row.added)) >= VISIBLE_SECONDS,
                },
            );
        }
        if save {
            self.flush();
        }
        result
    }

    pub fn flush(&mut self) {
        if self.current == self.saved {
            return;
        }
        if let Some(file) = &mut self.file {
            if file.rewrite(std::slice::from_ref(&self.current)).is_ok() {
                self.saved.clone_from(&self.current);
            } else {
                // Retry on the next unlock, never on every roster wake.
                self.file = None;
            }
        }
    }
}

impl State {
    pub fn observe_devices(
        &mut self,
        siblings: impl Iterator<Item = String>,
    ) -> BTreeMap<String, Presence> {
        let me = self.node.user_id();
        let account = self.node.account_id();
        let mut samples = siblings
            .filter(|id| id != &me)
            .map(|id| (id, None))
            .collect::<BTreeMap<_, _>>();
        if samples.is_empty() && self.activity.is_none() {
            return BTreeMap::new();
        }
        if self.lan.is_some()
            && let Ok(roster) = self.roster.lock()
        {
            let now = Instant::now();
            for (id, age) in &mut samples {
                if let Some(peer) = roster.get(id)
                    && peer.account_id.as_ref() == Some(&account)
                {
                    *age = peer.presence_routes(now).map(|(_, age, _)| age).min();
                }
            }
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        self.activity
            .get_or_insert_with(|| {
                Activity::open(
                    &self
                        .profile
                        .directory
                        .join(format!("device-seen-{account}.log")),
                    &self.password,
                )
            })
            .observe(now, samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_synthetic_sightings_and_hidden_devices_return_only_on_fresh_evidence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("activity");
        let sample = |age| BTreeMap::from([("sibling".to_owned(), age)]);
        let mut activity = Activity::open(&path, "pass");
        let first = activity.observe(10, sample(None));
        assert!(!first["sibling"].online && !first["sibling"].hidden);
        assert_eq!(first["sibling"].seen, None);
        drop(activity);
        let mut activity = Activity::open(&path, "pass");
        let now = 10 + VISIBLE_SECONDS;
        assert!(activity.observe(now, sample(None))["sibling"].hidden);
        let online = activity.observe(now, sample(Some(4)));
        assert!(online["sibling"].online && !online["sibling"].hidden);
        assert_eq!(online["sibling"].seen, Some(now - 4));
        let bytes = std::fs::read(&path).unwrap();
        activity.observe(now + 1, sample(Some(0)));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        activity.flush();
        drop(activity);
        let mut activity = Activity::open(&path, "pass");
        let offline = activity.observe(now + 5, sample(None));
        assert_eq!(offline["sibling"].seen, Some(now + 1));
        assert!(!offline["sibling"].online && !offline["sibling"].hidden);
        activity.observe(now + 6, BTreeMap::new());
        assert!(activity.saved.is_empty());
    }
}
