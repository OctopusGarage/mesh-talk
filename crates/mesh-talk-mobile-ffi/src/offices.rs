//! Foreground client consent. A discovered office never enables transport.
use super::{MobileError, MobileSession, PhoneIdentity, Result};
use mesh_talk_core::node::Node;

#[derive(Clone, Debug, Default, PartialEq, Eq, uniffi::Record)]
pub struct OfficePolicy {
    pub enabled: bool,
    pub send: bool,
    pub receive: bool,
    pub introductions: bool,
    /// Local to this foreground connection. Always empty on reconnect.
    pub call_issuers: Vec<String>,
    /// Allow sealed signaling over an explicitly enabled office directory.
    pub call_signals: bool,
    /// Optional preferred outbound conference distributor for this connection.
    pub conference_host: Option<String>,
}

impl OfficePolicy {
    pub(super) fn apply(&self, node: &Node) {
        if !self.call_signals {
            node.set_relay_calls_enabled(false);
        }
        if !self.enabled {
            node.set_post_office_enabled(false);
        }
        node.set_post_office_permissions(self.enabled && self.send, self.enabled && self.receive);
        node.set_bridge_discovery_enabled(self.enabled && self.introductions);
        if self.enabled {
            node.set_post_office_enabled(true);
            if self.call_signals {
                node.set_relay_calls_enabled(true);
            }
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
            if policy.call_signals
                && (!policy.send
                    || !policy.receive
                    || !policy.introductions
                    || s.node.physical_lan_only())
            {
                return Err(MobileError::InvalidInput);
            }
            if policy.conference_host.is_some() && !policy.call_signals {
                return Err(MobileError::InvalidInput);
            }
            if !policy.call_issuers.is_empty() || policy.conference_host.is_some() {
                if !policy.send
                    || s.node.physical_lan_only()
                    || policy.call_issuers.len() > 2
                    || policy
                        .call_issuers
                        .windows(2)
                        .any(|pair| pair[0] == pair[1])
                {
                    return Err(MobileError::InvalidInput);
                }
                let peers = s
                    .node
                    .cached_peer_snapshot()
                    .map_err(|_| MobileError::Network)?;
                let known = |id: &String| {
                    peers
                        .iter()
                        .any(|peer| peer.post_office && peer.public.user_id() == *id)
                };
                if !policy
                    .call_issuers
                    .iter()
                    .all(|id| s.offices.call_issuers.contains(id) || known(id))
                    || policy.conference_host.as_ref().is_some_and(|id| {
                        s.offices.conference_host.as_ref() != Some(id) && !known(id)
                    })
                {
                    return Err(MobileError::InvalidInput);
                }
            }
            if s.offices != policy {
                s.retire_conference();
                s.retire_ice();
            }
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
