//! A device-local marker grants no read access. Core re-resolves the exact
//! references when a visible page opens, a flag is added or a user jumps.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{
    node::{HistoryEntry, SearchReference},
    storage::record_log::EncryptedRecordLog,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

const LIMIT: usize = 1024;
const PAGE: usize = 20;
const MAGIC: &[u8; 6] = b"MTFLG1";

#[derive(Clone, Hash, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct FollowUpRef {
    pub target: String,
    pub message_id: String,
}

impl FollowUpRef {
    fn source(&self) -> Result<SearchReference> {
        let id = decode(&self.message_id)?;
        if id == [0; 32]
            || self
                .target
                .bytes()
                .chain(self.message_id.bytes())
                .any(|b| b.is_ascii_uppercase())
        {
            return Err(MobileError::InvalidInput);
        }
        let message_id = Some(EventId::new(id));
        if self.target.len() == 32 {
            key(&self.target)?;
            Ok(SearchReference::Account {
                account_id: self.target.clone(),
                message_id,
            })
        } else {
            Ok(SearchReference::Channel {
                channel_id: groups::channel(&self.target)?,
                message_id,
            })
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct FollowUps {
    owner: String,
    device: String,
    markers: Vec<FollowUpRef>,
}

#[derive(uniffi::Record)]
pub struct FollowUpItem {
    pub reference: FollowUpRef,
    pub title: String,
    pub preview: Option<String>,
    pub attachment: bool,
}

#[derive(uniffi::Record)]
pub struct FollowUpPage {
    pub items: Vec<FollowUpItem>,
    pub more: bool,
    pub refresh_after_ms: Option<u64>,
}

#[derive(uniffi::Record)]
pub struct FollowUpTarget {
    // A group has no Person. Absence of the source itself is an error.
    pub person: Option<Person>,
}

impl State {
    pub(crate) fn follow_up_path(&self) -> std::path::PathBuf {
        self.profile.directory.join(format!(
            "follow-ups-{}-{}.log",
            self.node.account_id(),
            self.node.user_id()
        ))
    }

    fn markers(&mut self) -> Result<&FollowUps> {
        if self.follow_ups.is_none() {
            let path = self.follow_up_path();
            let mut saved = FollowUps {
                owner: self.node.account_id(),
                device: self.node.user_id(),
                markers: Vec::new(),
            };
            if path.try_exists().map_err(unavailable)? {
                let (_, mut records) =
                    EncryptedRecordLog::<FollowUps>::open(&path, &self.password, MAGIC)
                        .map_err(unavailable)?;
                let row = records.pop().ok_or(MobileError::Unavailable)?;
                let mut seen = HashSet::new();
                if !records.is_empty()
                    || row.owner != saved.owner
                    || row.device != saved.device
                    || row.markers.len() > LIMIT
                    || row
                        .markers
                        .iter()
                        .any(|r| r.source().is_err() || !seen.insert(r))
                {
                    return Err(MobileError::Unavailable);
                }
                saved = row;
            }
            self.follow_ups = Some(saved);
        }
        self.follow_ups.as_ref().ok_or(MobileError::Unavailable)
    }

    fn resolve_markers(&mut self, markers: &[FollowUpRef]) -> Result<Vec<Option<HistoryEntry>>> {
        if markers.is_empty() {
            return Ok(Vec::new());
        }
        if self.lan.is_none() && markers.iter().any(|r| r.target != self.node.account_id()) {
            self.offline_routes()?;
        }
        let refs = markers
            .iter()
            .map(FollowUpRef::source)
            .collect::<Result<Vec<_>>>()?;
        let mut rows = self.node.search_selected(&refs).map_err(unavailable)?;
        let now = self.node.expiry_now();
        for (marker, item) in markers.iter().zip(&mut rows) {
            let Some(row) = item else { continue };
            if row.recalled
                || row.protection.is_some()
                || row.expires_at_ms.is_some_and(|end| end <= now)
                || self.retention.remaining(row.wall_clock, now) == Some(0)
                || if marker.target.len() == 32 {
                    self.contact_excluded(&marker.target)?
                } else {
                    self.readable_group(&marker.target).is_err()
                }
            {
                *item = None;
            }
        }
        Ok(rows)
    }

    fn require_source(&mut self, marker: &FollowUpRef) -> Result<()> {
        self.resolve_markers(std::slice::from_ref(marker))?
            .pop()
            .flatten()
            .ok_or(MobileError::Unavailable)?;
        Ok(())
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn follow_up_status(&self, reference: FollowUpRef) -> Result<bool> {
        reference.source()?;
        self.access(|s, _| Ok(s.markers()?.markers.contains(&reference)))
    }

    pub fn set_follow_up(&self, reference: FollowUpRef, flagged: bool) -> Result<()> {
        reference.source()?;
        self.access(|s, _| {
            if flagged {
                s.require_source(&reference)?;
            }
            let mut next = s.markers()?.clone();
            if next.markers.contains(&reference) == flagged {
                return Ok(());
            }
            if flagged {
                if next.markers.len() >= LIMIT {
                    return Err(MobileError::Unavailable);
                }
                next.markers.insert(0, reference);
            } else {
                next.markers.retain(|row| row != &reference);
            }
            snapshot::publish(&s.follow_up_path(), &s.password, MAGIC, &next)?;
            s.follow_ups = Some(next);
            Ok(())
        })
    }

    pub fn follow_up_target(&self, reference: FollowUpRef) -> Result<FollowUpTarget> {
        reference.source()?;
        self.access(|s, _| {
            if !s.markers()?.markers.contains(&reference) {
                return Err(MobileError::Unavailable);
            }
            s.require_source(&reference)?;
            let person = if reference.target.len() == 32 {
                Some(s.reference_person(&reference.target)?)
            } else {
                None
            };
            Ok(FollowUpTarget { person })
        })
    }

    pub fn follow_ups(&self, offset: u32) -> Result<FollowUpPage> {
        let offset = offset as usize;
        if offset > LIMIT {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            let markers = &s.markers()?.markers;
            let more = markers.len() > offset + PAGE;
            let page: Vec<_> = markers.iter().skip(offset).take(PAGE).cloned().collect();
            let rows = s.resolve_markers(&page)?;
            let mut readable = page
                .iter()
                .zip(&rows)
                .filter_map(|(marker, row)| row.as_ref().map(|_| marker.target.as_str()));
            let names = s.reference_names(readable.clone().filter(|id| id.len() == 32))?;
            let groups = if readable.any(|id| id.len() == 64) {
                s.node.list_channels().map_err(unavailable)?
            } else {
                Vec::new()
            };
            let now = s.node.expiry_now();
            let mut refresh_after_ms = None;
            let mut items = Vec::with_capacity(page.len());
            for (reference, entry) in page.into_iter().zip(rows) {
                let mut item = FollowUpItem {
                    reference,
                    title: String::new(),
                    preview: None,
                    attachment: false,
                };
                if let Some(row) = entry {
                    for remaining in [
                        row.expires_at_ms.map(|end| end.saturating_sub(now)),
                        s.retention.remaining(row.wall_clock, now),
                    ]
                    .into_iter()
                    .flatten()
                    {
                        refresh_after_ms =
                            Some(remaining.min(refresh_after_ms.unwrap_or(remaining)));
                    }
                    let target = &item.reference.target;
                    item.title = if target.len() == 32 {
                        names.get(target).cloned().unwrap_or_default()
                    } else {
                        let channel = groups::channel(target)?;
                        groups
                            .iter()
                            .find(|g| g.id == channel)
                            .map(|g| g.name.clone())
                            .unwrap_or_default()
                    };
                    item.preview = if let Some(file) = attachments::file_card(&row) {
                        item.attachment = true;
                        Some(file.name.chars().take(120).collect())
                    } else if timeline::visible_text(&row) {
                        Some(
                            String::from_utf8_lossy(&row.text)
                                .chars()
                                .take(120)
                                .collect(),
                        )
                    } else {
                        Some(String::new())
                    };
                }
                items.push(item);
            }
            Ok(FollowUpPage {
                items,
                more,
                refresh_after_ms,
            })
        })
    }
}
