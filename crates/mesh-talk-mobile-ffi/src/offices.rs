//! Foreground client consent. A discovered office never enables transport.
use super::{MobileError, MobileSession, PhoneIdentity, Result};
use mesh_talk_core::node::Node;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct OfficePolicy {
    pub enabled: bool,
    pub send: bool,
    pub receive: bool,
    pub introductions: bool,
}

impl OfficePolicy {
    pub(super) fn apply(&self, node: &Node) {
        if !self.enabled {
            node.set_post_office_enabled(false);
        }
        node.set_post_office_permissions(self.enabled && self.send, self.enabled && self.receive);
        node.set_bridge_discovery_enabled(self.enabled && self.introductions);
        if self.enabled {
            node.set_post_office_enabled(true);
        }
    }
}

#[derive(uniffi::Record)]
pub struct OfficeSummary {
    pub device_id: String,
    pub name: String,
}

#[uniffi::export]
impl MobileSession {
    /// Like routed discovery, this opt-in belongs to a single connection.
    /// Disabling every office also clears the individual grants.
    pub fn set_office_policy(&self, policy: OfficePolicy) -> Result<PhoneIdentity> {
        self.access(|s, _| {
            s.lan.as_ref().ok_or(MobileError::Network)?;
            let policy = if policy.enabled {
                policy
            } else {
                OfficePolicy::default()
            };
            policy.apply(&s.node);
            s.offices = policy;
            Ok(s.identity())
        })
    }

    /// A roster snapshot is evidence of discovery only. Never interpret
    /// this list as permission to use the relay or evidence of custody.
    pub fn available_offices(&self) -> Result<Vec<OfficeSummary>> {
        self.access(|s, _| {
            s.lan.as_ref().ok_or(MobileError::Network)?;
            let mut peers = s
                .node
                .cached_peer_snapshot()
                .map_err(|_| MobileError::Network)?;
            peers.retain(|p| p.post_office);
            peers.sort_by_key(|p| std::cmp::Reverse(p.last_seen));
            Ok(peers
                .into_iter()
                .take(24)
                .map(|peer| OfficeSummary {
                    device_id: peer.public.user_id(),
                    name: peer.name,
                })
                .collect())
        })
    }
}
