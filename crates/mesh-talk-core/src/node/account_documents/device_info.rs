//! Account-private display hints. Neither the label nor this record grants access.
use super::*;
use crate::identity::device::PublicIdentity;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct DeviceInfo {
    pub platform: String,
    pub system_version: Option<String>,
    pub channel: String,
    pub version: Option<String>,
    pub client: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Report {
    info: DeviceInfo,
    grant: Option<DocumentVersion>,
}

#[derive(Default, Serialize)]
pub struct DeviceDirectory {
    pub names: BTreeMap<String, String>,
    pub info: BTreeMap<String, DeviceInfo>,
    pub phones: BTreeSet<String>,
    pub revoked: BTreeSet<String>,
}

impl DeviceInfo {
    fn valid(&self, phone: bool) -> bool {
        let valid_version = |s: &String| {
            !s.is_empty()
                && s.len() <= 64
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-+_ ()".contains(&b))
        };
        self.version.as_ref().is_none_or(valid_version)
            && self.system_version.as_ref().is_none_or(valid_version)
            && matches!(
                self.channel.as_str(),
                "stable" | "dev" | "nightly" | "unknown"
            )
            && if phone {
                self.client == "pwa"
                    && self.system_version.is_none()
                    && matches!(
                        self.platform.as_str(),
                        "iphone" | "ipad" | "android" | "unknown"
                    )
            } else {
                self.client == "desktop"
                    && matches!(
                        self.platform.as_str(),
                        "macos" | "windows" | "linux" | "ubuntu" | "debian" | "fedora" | "unknown"
                    )
            }
    }
}

pub(super) fn valid_payload(meta: &AccountDocumentMeta, payload: &[u8]) -> bool {
    let AccountDocumentKey::DeviceInfo { device_id } = &meta.key else {
        return false;
    };
    serde_json::from_slice::<Report>(payload).is_ok_and(|report| {
        report.info.valid(report.grant.is_some())
            && match report.grant {
                None => device_id == &meta.writer_device,
                Some(grant) => {
                    grant.revision > 0
                        && hex(&grant.writer_device, 32)
                        && device_id != &meta.writer_device
                }
            }
    })
}

impl Node {
    pub fn publish_desktop_info(&self, info: DeviceInfo) -> Result<(), NodeError> {
        self.publish_device_info(self.user_id(), info, None)
    }

    // Called only after gateway authentication. Compare the exact grant again
    // under the document lock, including a concurrent withdrawal from a sibling.
    pub(in crate::node) fn publish_phone_info(
        &self,
        device: &PublicIdentity,
        info: DeviceInfo,
        grant: DocumentVersion,
    ) -> Result<(), NodeError> {
        self.publish_device_info(device.user_id(), info, Some(grant))
    }

    fn publish_device_info(
        &self,
        device_id: String,
        info: DeviceInfo,
        grant: Option<DocumentVersion>,
    ) -> Result<(), NodeError> {
        if !info.valid(grant.is_some()) {
            return Err(invalid());
        }
        let report = Report { info, grant };
        let bytes = serde_json::to_vec(&report).map_err(|_| invalid())?;
        let changed = {
            let mut store = self.account_documents.lock().expect("documents mutex");
            if let Some(expected) = &report.grant
                && store
                    .meta(&AccountDocumentKey::PhoneGrant {
                        device_id: device_id.clone(),
                    })
                    .filter(|m| !m.tombstone)
                    .map(|m| m.version())
                    .as_ref()
                    != Some(expected)
            {
                return Err(invalid());
            }
            let key = AccountDocumentKey::DeviceInfo { device_id };
            let prior = store.meta(&key);
            let meta = match prior {
                Some(meta) if meta.content_hash == content_hash(&bytes) => meta,
                old => AccountDocumentMeta::new(
                    &self.account,
                    self.user_id(),
                    key,
                    old.map_or(1, |m| m.revision + 1),
                    &bytes,
                    false,
                ),
            };
            store.merge(meta, &bytes)?
        };
        if changed {
            self.documents_changed_domain(Some(AccountDocumentDomain::DeviceInfo));
        }
        Ok(())
    }

    pub fn device_directory(&self) -> Result<DeviceDirectory, NodeError> {
        let mut ids: BTreeSet<_> = self
            .linked_devices()
            .into_iter()
            .map(|d| d.public.user_id())
            .collect();
        ids.insert(self.user_id());
        let store = self.account_documents.lock().expect("documents mutex");
        // A sibling can learn about a phone through its grant alone.
        let mut result = DeviceDirectory {
            phones: store.granted_phone_ids().into_iter().collect(),
            ..Default::default()
        };
        ids.extend(result.phones.iter().cloned());
        for device_id in ids {
            let grant = store.meta(&AccountDocumentKey::PhoneGrant {
                device_id: device_id.clone(),
            });
            if grant.as_ref().is_some_and(|m| m.tombstone) {
                result.revoked.insert(device_id);
                continue;
            }
            if let Some(doc) = store.get(&AccountDocumentKey::DeviceHostname {
                device_id: device_id.clone(),
            })? {
                result.names.insert(
                    device_id.clone(),
                    std::str::from_utf8(doc.payload())
                        .map_err(|_| invalid())?
                        .to_owned(),
                );
            }
            // A missing report blob can be repaired by the next sync. Keep the
            // name, grant state and every other row usable in the meantime.
            if let Ok(Some(doc)) = store.get(&AccountDocumentKey::DeviceInfo {
                device_id: device_id.clone(),
            }) && let Ok(report) = serde_json::from_slice::<Report>(doc.payload())
                && report.grant == grant.map(|m| m.version())
            {
                result.info.insert(device_id, report.info);
            }
        }
        Ok(result)
    }
}
