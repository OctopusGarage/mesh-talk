use serde::Serialize;

/// A peer as shown in the roster.
#[derive(Serialize)]
pub struct PeerInfo {
    pub user_id: String,
    pub name: String,
    pub addr: String,
    pub post_office: bool,
    /// Current public presence, independent of retained dial routes.
    pub online: bool,
    /// True when this device has a directly discovered LAN route.
    pub discovered_on_lan: bool,
    /// A known direct application route, including routed/Tailscale discovery.
    /// Actual connectivity and pinned identity are rechecked during transport.
    pub directly_reachable: bool,
    pub relay_call_available: bool,
    /// The account this device belongs to (devices sharing it are one user's). The
    /// UI keys conversations by this so a multi-device contact is one conversation.
    pub account_id: Option<String>,
}

impl PeerInfo {
    pub(crate) fn for_node(
        node: &mesh_talk_core::node::Node,
        peer: mesh_talk_core::discovery::PeerRecord,
    ) -> Self {
        let relay_call_available = node.has_relay_call_route(&peer);
        Self {
            relay_call_available,
            ..Self::from(peer)
        }
    }
}

impl From<mesh_talk_core::discovery::PeerRecord> for PeerInfo {
    fn from(peer: mesh_talk_core::discovery::PeerRecord) -> Self {
        Self {
            online: super::presence::peer_is_online(&peer, std::time::Instant::now()),
            discovered_on_lan: peer.has_lan_route(),
            directly_reachable: peer.has_direct_route(),
            relay_call_available: false,
            user_id: peer.public.user_id(),
            name: peer.name,
            addr: peer.addr.to_string(),
            post_office: peer.post_office,
            account_id: peer.account_id,
        }
    }
}

/// File metadata for a history line that represents a file/media message. Lets the UI
/// render inline media (image/video) or a file card, and read/save bytes by `file_conv`.
#[derive(Serialize)]
pub struct HistoryFileInfo {
    pub transfer_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub image_dimensions: Option<[u32; 2]>,
    pub file_conv: String, // hex — pass to read_file/save_file
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub media: bool, // inline media (media button) vs attachment (attach button), by intent
}

use mesh_talk_core::node::{CallOutcome, CallSummary};

pub(super) fn attachment_wire_mode(mode: mesh_talk_core::file::TransferMode) -> &'static str {
    match mode {
        mesh_talk_core::file::TransferMode::Encrypted => "encrypted",
        mesh_talk_core::file::TransferMode::Raw => "raw",
        mesh_talk_core::file::TransferMode::PlainTcp => "plainTcp",
    }
}

/// One merged history line (sent or received) for display.
#[derive(Serialize)]
pub struct HistoryItem {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub call: Option<CallSummary>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub received_via: Option<mesh_talk_core::node::ReceivedVia>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub file_message_aliases: Vec<String>,
    pub protection: Option<mesh_talk_core::node::MessageProtection>,
    pub expires_at_ms: Option<u64>,
    pub id: Option<String>, // hex EventId; null when there is no stable id (see From impl)
    pub from_me: bool,
    pub who: String,
    pub text: String,
    pub wall_clock: u64,
    pub reply_to: Option<String>, // hex EventId of the parent message, if any
    pub file: Option<HistoryFileInfo>, // present when this line is a file/media message
    pub unlimited_recall: bool,
    pub recalled: bool, // true when the message was recalled → render a placeholder
    pub recalled_text: Option<String>, // our own recalled text, for "re-edit" (None otherwise)
    pub sticker: Option<String>, // animated-sticker id when this message is a sticker
    pub forwarded: Option<mesh_talk_core::node::ForwardedCollection>,
}

impl HistoryItem {
    pub(crate) fn account_history(
        node: &mesh_talk_core::node::Node,
        account: &str,
        limit: usize,
        since_ms: Option<u64>,
    ) -> Result<Vec<Self>, crate::commands::CommandError> {
        let limit = limit.min(500);
        let mut rows: Vec<_> = node
            .account_history_since(account, limit, since_ms)?
            .into_iter()
            .map(HistoryItem::from)
            .collect();
        let mut calls = std::collections::BTreeMap::<String, (u8, u64, CallSummary)>::new();
        for doc in node.recent_call_documents(account, limit, since_ms.unwrap_or(0))? {
            let mesh_talk_core::node::AccountDocumentKey::CallHistory {
                started_ms,
                call_id,
                ..
            } = &doc.meta.key
            else {
                continue;
            };
            let Ok(mut call) = serde_json::from_slice::<CallSummary>(doc.payload()) else {
                continue;
            };
            call.call_id.clone_from(call_id);
            // A losing device can fail capture before another sibling answers.
            // Prefer an observed connection over a setup failure for the same call.
            let priority = match call.outcome {
                CallOutcome::Completed => 3,
                CallOutcome::Interrupted if call.seconds.is_some() => 2,
                CallOutcome::Interrupted => 1,
                CallOutcome::Failed => 0,
            };
            if calls
                .get(call_id)
                .is_none_or(|previous| priority > previous.0)
            {
                calls.insert(call_id.clone(), (priority, *started_ms, call));
            }
        }
        for (_, started_ms, call) in calls.into_values() {
            let index = rows
                .iter()
                .position(|row| row.wall_clock > started_ms)
                .unwrap_or(rows.len());
            rows.insert(
                index,
                HistoryItem {
                    from_me: call.outgoing,
                    call: Some(call),
                    wall_clock: started_ms,
                    id: None,
                    who: account.to_owned(),
                    text: String::new(),
                    received_via: None,
                    file_message_aliases: vec![],
                    protection: None,
                    expires_at_ms: None,
                    reply_to: None,
                    file: None,
                    unlimited_recall: false,
                    recalled: false,
                    recalled_text: None,
                    sticker: None,
                    forwarded: None,
                },
            );
        }
        rows.drain(..rows.len().saturating_sub(limit));
        Ok(rows)
    }
}

impl From<mesh_talk_core::node::HistoryEntry> for HistoryItem {
    fn from(h: mesh_talk_core::node::HistoryEntry) -> Self {
        // A sent entry whose event isn't yet in the log gets the all-zero sentinel id; surface
        // it as null (like a pending message) so the UI never targets a react/reply at a
        // bogus id, instead of leaking the sentinel as a real hex id.
        let id = if h.id.as_bytes() == &[0u8; 32] {
            None
        } else {
            Some(hex::encode(h.id.as_bytes()))
        };
        HistoryItem {
            call: None,
            received_via: if h.from_me { None } else { h.received_via },
            file_message_aliases: h
                .file_message_aliases
                .iter()
                .map(|id| hex::encode(id.as_bytes()))
                .collect(),
            protection: h.protection,
            expires_at_ms: h.expires_at_ms,
            id,
            from_me: h.from_me,
            who: h.who,
            text: if h.protection.is_some() {
                String::new()
            } else {
                String::from_utf8_lossy(&h.text).into_owned()
            },
            wall_clock: h.wall_clock,
            reply_to: h.reply_to.map(|id| hex::encode(id.as_bytes())),
            file: h.file.map(|f| HistoryFileInfo {
                transfer_mode: attachment_wire_mode(f.transfer_mode),
                image_dimensions: f.image_dimensions,
                file_conv: hex::encode(f.file_conv.as_bytes()),
                name: if h.protection.is_some() {
                    "Protected image".into()
                } else {
                    f.name
                },
                size: f.size,
                mime: f.mime,
                media: f.media,
            }),
            unlimited_recall: h.unlimited_recall,
            recalled: h.recalled,
            recalled_text: if h.protection.is_some() {
                None
            } else {
                h.recalled_text
                    .map(|t| String::from_utf8_lossy(&t).into_owned())
            },
            sticker: h.sticker,
            forwarded: h.forwarded,
        }
    }
}

/// A channel member as shown in the chat UI.
#[derive(Serialize)]
pub struct ChannelMemberInfo {
    pub user_id: String,
    pub name: String,
    pub account_id: Option<String>,
    pub pending: bool,
    pub replica_enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replica_declared: Option<bool>,
    /// This exact local device only; remote members' network cost is private.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_sharing: Option<mesh_talk_core::node::GroupFileSharingStatus>,
}

/// Membership and management rights projected by the core authority owner.
/// Device provenance and account ownership remain distinct; UI presence cannot
/// establish a management permission.
#[derive(Serialize)]
pub struct ChannelMembersInfo {
    pub history_policy: mesh_talk_core::channel::HistoryPolicy,
    /// False when a descriptive reference has no source-confirmed policy.
    pub history_policy_known: bool,
    pub directory_reconciling: bool,
    pub owner: String,
    pub owner_account_id: Option<String>,
    pub can_manage: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_access: Option<super::channels::AccountGroupAccessInfo>,
    pub members: Vec<ChannelMemberInfo>,
}

#[cfg(test)]
mod peer_route_tests {
    use super::*;
    use mesh_talk_core::{
        discovery::{Announce, Roster},
        identity::{account::Account, device::DeviceIdentity},
    };

    #[test]
    fn peer_info_online_tracks_presence_not_retained_routes() {
        let device = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&device, &Account::generate(), "Contact", 47475);
        let mut roster = Roster::default();
        roster.update(&proof, "192.168.1.2".parse().unwrap(), "self");
        let mut peer = roster.get(&device.user_id()).unwrap().clone();
        assert_eq!(
            serde_json::to_value(PeerInfo::from(peer.clone())).unwrap()["online"],
            true
        );
        for route in &mut peer.routes {
            route.last_seen -= std::time::Duration::from_secs(600);
            route.presence_expires_at = None;
        }
        assert_eq!(
            serde_json::to_value(PeerInfo::from(peer)).unwrap()["online"],
            false
        );
    }

    #[test]
    fn peer_info_preserves_direct_routed_and_gateway_provenance() {
        let device = DeviceIdentity::generate();
        let proof =
            Announce::new_post_office_with_account(&device, &Account::generate(), "Relay", 47475);
        let mut roster = Roster::default();
        roster.update_gateway(&proof, "192.168.1.2".parse().unwrap(), 47476, "self");
        roster.mark_authenticated(&device.public(), "192.168.1.2:47476".parse().unwrap());
        let gateway = PeerInfo::from(roster.get(&device.user_id()).unwrap().clone());
        assert!(!gateway.directly_reachable);
        assert!(!gateway.discovered_on_lan);
        roster.update_routed(&proof, "100.101.1.2".parse().unwrap(), "self");
        let routed = PeerInfo::from(roster.get(&device.user_id()).unwrap().clone());
        assert!(routed.directly_reachable);
        assert!(!routed.discovered_on_lan);
        let json = serde_json::to_value(&routed).unwrap();
        assert_eq!(json["directly_reachable"], true);
        assert_eq!(json["discovered_on_lan"], false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::channel::HistoryPolicy;
    #[test]
    fn account_history_projects_call_outcomes_in_time_order_and_respects_bounds() {
        use mesh_talk_core::{
            identity::{account::Account, device::DeviceIdentity},
            node::{AccountDocumentKey, Node},
        };
        let root = tempfile::tempdir().unwrap();
        let node = Node::open_with_account(
            DeviceIdentity::generate(),
            Account::generate(),
            Default::default(),
            tokio::sync::mpsc::unbounded_channel().0,
            tokio::sync::mpsc::unbounded_channel().0,
            tokio::sync::mpsc::unbounded_channel().0,
            &root.path().join("messages.log"),
            &root.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let peer = "a".repeat(32);
        for (started_ms, call_id, outcome, seconds) in [
            (10, "z-old", "failed", None),
            (20, "a-connected", "completed", Some(8)),
            (21, "a-connected", "failed", None),
            (30, "middle", "interrupted", Some(3)),
            (40, "latest", "interrupted", None),
        ] {
            let payload = serde_json::json!({
                "outgoing": true, "video": false, "outcome": outcome, "seconds": seconds
            });
            node.put_account_document_if(
                AccountDocumentKey::CallHistory {
                    floor: None,
                    peer_account: peer.clone(),
                    started_ms,
                    call_id: call_id.into(),
                },
                serde_json::to_vec(&payload).unwrap(),
                None,
                |commit| commit(),
            )
            .unwrap();
        }
        let rows = HistoryItem::account_history(&node, &peer, 500, None).unwrap();
        assert_eq!(
            rows.iter().map(|r| r.wall_clock).collect::<Vec<_>>(),
            [10, 20, 30, 40]
        );
        let row = serde_json::to_value(&rows[1]).unwrap();
        assert_eq!(row["call"]["call_id"], "a-connected");
        assert_eq!(row["call"]["outcome"], "completed");
        assert_eq!(row["call"]["seconds"], 8);
        assert_eq!(row["from_me"], true);
        assert_eq!(row["who"], peer);
        let latest = HistoryItem::account_history(&node, &peer, 1, Some(30)).unwrap();
        assert_eq!(latest.len(), 1);
        assert_eq!(latest[0].wall_clock, 40);
        assert!(
            HistoryItem::account_history(&node, &peer, 500, Some(41))
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn membership_metadata_serializes_each_history_policy() {
        for (policy, expected) in [
            (HistoryPolicy::Off, "off"),
            (HistoryPolicy::LastTen, "last_ten"),
            (HistoryPolicy::LastThreeDays, "last_three_days"),
            (
                HistoryPolicy::LastTenWithinThreeDays,
                "last_ten_within_three_days",
            ),
        ] {
            let value = serde_json::to_value(ChannelMembersInfo {
                owner: "owner".into(),
                owner_account_id: None,
                can_manage: false,
                account_access: None,
                members: vec![],
                history_policy: policy,
                history_policy_known: true,
                directory_reconciling: false,
            })
            .unwrap();
            assert_eq!(value["history_policy"], expected);
        }
    }
}

#[cfg(test)]
mod protected_projection_tests {
    use super::*;

    #[test]
    fn reception_source_history_projection_is_local_and_optional() {
        use mesh_talk_core::node::{HistoryEntry, ReceivedVia};
        for (from_me, source, expected) in [
            (false, None, None),
            (false, Some(ReceivedVia::PostOffice), Some("post_office")),
            (true, Some(ReceivedVia::Member), None),
        ] {
            let item = HistoryItem::from(HistoryEntry {
                received_via: source,
                expires_at_ms: None,
                id: mesh_talk_core::eventlog::EventId::new([1; 32]),
                file_message_aliases: Vec::new(),
                from_me,
                who: "sender".into(),
                text: Vec::new(),
                protection: None,
                wall_clock: 1,
                reply_to: None,
                file: None,
                unlimited_recall: false,
                recalled: false,
                recalled_text: None,
                sticker: None,
                forwarded: None,
            });
            let json = serde_json::to_value(item).unwrap();
            assert_eq!(json.get("received_via").and_then(|v| v.as_str()), expected);
            assert_eq!(json.get("received_via").is_none(), expected.is_none());
        }
    }

    #[test]
    fn protected_history_redacts_live_and_recalled_text_defensively() {
        let mut item = HistoryItem::from(mesh_talk_core::node::HistoryEntry {
            received_via: None,
            expires_at_ms: None,
            id: mesh_talk_core::eventlog::EventId::new([1; 32]),
            from_me: true,
            who: "me".into(),
            text: b"protected secret".to_vec(),
            protection: Some(mesh_talk_core::node::MessageProtection::Authenticate),
            wall_clock: 1,
            reply_to: None,
            file: Some(mesh_talk_core::node::FileHistoryInfo {
                transfer_mode: mesh_talk_core::file::TransferMode::Encrypted,
                image_dimensions: None,
                file_conv: mesh_talk_core::eventlog::ConversationId::new([2; 32]),
                name: "sensitive-private-image.png".into(),
                size: 12,
                mime: "image/png".into(),
                media: true,
            }),
            unlimited_recall: false,
            recalled: true,
            recalled_text: Some(b"protected secret".to_vec()),
            sticker: None,
            forwarded: None,
            file_message_aliases: vec![mesh_talk_core::eventlog::EventId::new([3; 32])],
        });
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(
            json["file_message_aliases"],
            serde_json::json!([hex::encode([3; 32])])
        );
        item.file_message_aliases.clear();
        assert!(
            serde_json::to_value(&item)
                .unwrap()
                .get("file_message_aliases")
                .is_none()
        );
        assert_eq!(json["text"], "");
        assert!(json["recalled_text"].is_null());
        assert_eq!(json["protection"], "authenticate");
        assert!(!json.to_string().contains("protected secret"));
        assert_eq!(json["file"]["name"], "Protected image");
        assert!(!json.to_string().contains("sensitive-private-image.png"));
    }
}
