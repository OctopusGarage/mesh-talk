//! Only the paired endpoint opens these commands. No browser frames reach the peer.
use super::{BrowserAccess, PublicIdentity};
use crate::node::{DeliveryStatus, MessageDestination, NodeError, OutgoingMessageRequest};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Instant;

const DOMAIN: &[u8] = b"mesh-talk-phone-account-v1";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Command {
    target: String,
    account: String,
    send: Option<SendText>,
    remark: Option<Remark>,
    #[serde(rename = "knownHistory")]
    known_history: Option<String>,
    #[serde(default, rename = "reuseRows")]
    reuse_rows: bool,
    #[serde(default)]
    copies: Vec<SentCopy>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Remark {
    previous: String,
    value: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SentCopy {
    id: String,
    clock: u64,
    text: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendText {
    id: String,
    text: String,
}

#[derive(Clone, Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(in crate::node) struct OfficeHint {
    pub(super) url: String,
    pub(super) key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) root: Option<String>,
}

pub(super) fn valid_root(url: &url::Url, root: Option<&str>) -> Option<()> {
    if let Some(root) = root {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        let (digest, encoded) = root.split_once('.')?;
        let der = URL_SAFE_NO_PAD.decode(encoded).ok()?;
        let host = url.domain()?;
        if !host.ends_with(".local")
            || !(300..=768).contains(&der.len())
            || hex::encode(Sha256::digest(&der)) != digest
        {
            return None;
        }
        let ([], cert) = x509_parser::parse_x509_certificate(&der).ok()? else {
            return None;
        };
        if !cert.is_ca()
            || !crate::lan_https::issuer_for_host(&cert, host)
            || cert.verify_signature(None).is_err()
        {
            return None;
        }
    }
    Some(())
}

// Only public endpoint metadata travels in the authenticated directory.
// A malformed operator setting must not prevent ordinary desktop chat.
pub(super) fn office_hints(value: &str) -> Option<Vec<OfficeHint>> {
    if value.len() > 12288 {
        return None;
    }
    let mut hints: Vec<OfficeHint> = serde_json::from_str(value).ok()?;
    if hints.len() > super::CONFIGURED_OFFICE_LIMIT {
        return None;
    }
    let mut keys = std::collections::HashSet::new();
    for hint in &mut hints {
        let url = crate::browser_gateway::https_origin(&hint.url).ok()?;
        hint.url = url.origin().ascii_serialization();
        valid_root(&url, hint.root.as_deref())?;
        let mut raw = [0; 32];
        hex::decode_to_slice(&hint.key, &mut raw).ok()?;
        if !keys.insert(raw) {
            return None;
        }
        hint.key = hex::encode(raw);
    }
    Some(hints)
}

// A version is a comparison hint, never an authorization. Recompute the
// filtered window before referencing a previous row, including receipt changes.
pub(super) struct HistoryWindow {
    version: String,
    hashes: Vec<[u8; 32]>,
}

impl HistoryWindow {
    fn new(account: &str, target: &str, rows: &[serde_json::Value]) -> Self {
        let mut digest = Sha256::new();
        digest.update(b"mesh-talk-phone-history-v1");
        for scope in [account, target] {
            digest.update((scope.len() as u64).to_be_bytes());
            digest.update(scope.as_bytes());
        }
        let scope = digest.clone();
        let hashes = rows
            .iter()
            .map(|row| {
                let mut hash = scope.clone();
                serde_json::to_writer(&mut hash, row).expect("JSON values serialize to SHA-256");
                let hash: [u8; 32] = hash.finalize().into();
                digest.update(hash);
                hash
            })
            .collect();
        Self {
            version: hex::encode(digest.finalize()),
            hashes,
        }
    }

    fn compact(&self, rows: &mut [serde_json::Value], base: &Self) {
        // At most 32 rows on either side. Each prior row is reusable once.
        let mut positions: std::collections::HashMap<_, _> = base
            .hashes
            .iter()
            .enumerate()
            .map(|(index, hash)| (hash, index))
            .collect();
        for (row, hash) in rows.iter_mut().zip(&self.hashes) {
            if let Some(index) = positions.remove(hash) {
                *row = index.into();
            }
        }
    }
}

impl BrowserAccess {
    fn authorize_target(
        &self,
        device: &PublicIdentity,
        command: &Command,
    ) -> Result<(), NodeError> {
        self.require_certified(device)?;
        if command.account == self.node.account_id()
            || self
                .recipient_proof(&command.target)
                .and_then(|a| a.account_id())
                .as_ref()
                != Some(&command.account)
        {
            return Err(NodeError::Authorization("phone destination denied".into()));
        }
        Ok(())
    }

    async fn enqueue_phone_text(
        &self,
        request: &OutgoingMessageRequest,
        authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<crate::eventlog::event::EventId, NodeError> {
        // WAL acceptance already wakes the delivery worker. An HTTP deadline
        // must never cancel a destination after taking its first attempt.
        let result = self
            .node
            .enqueue_message_once_if(request, authorize)
            .await?;
        if !result.duplicate {
            // No desktop composer ran to refresh this account conversation.
            self.node.note_account_history_change();
        }
        Ok(result.message_id)
    }

    pub(crate) async fn account_command(
        &self,
        device: PublicIdentity,
        nonce: [u8; 32],
        sealed: Vec<u8>,
        signature: [u8; 64],
    ) -> Result<String, NodeError> {
        let denied = || NodeError::Authorization("phone command denied".into());
        self.authenticate(&device, nonce, DOMAIN, &sealed, signature)?;
        let grant = self.grants.clone().read_owned().await;
        self.require_certified(&device)?;
        let bytes = crate::dm::open(&self.node.identity, &device.x25519_pub, &sealed)
            .map_err(|_| denied())?;
        let command: Command =
            serde_json::from_slice(bytes.strip_prefix(DOMAIN).ok_or_else(denied)?)
                .map_err(|_| denied())?;
        if let Some(edit) = &command.remark {
            if command.send.is_some()
                || !command.copies.is_empty()
                || command.known_history.is_some()
                || command.reuse_rows
                || [&edit.previous, &edit.value]
                    .iter()
                    .any(|v| v.len() > 1024 || v.chars().count() > 256 || v.trim() != v.as_str())
            {
                return Err(denied());
            }
            let store = self.remarks.clone().ok_or_else(denied)?;
            let check = self.exclusions.clone().ok_or_else(denied)?;
            {
                // Host contact policy and favorites each have their own lane.
                // Release privacy before waiting on either one or the session.
                let _privacy = self.node.privacy.gate.read().await;
                self.authorize_target(&device, &command)?;
            }
            let node = self.node.clone();
            let account = command.account.clone();
            let edit = command.remark.unwrap();
            let work = node.runtime_work.admit().ok_or_else(denied)?;
            let updated = work
                .spawn_blocking(move || {
                    // Revocation cannot overtake a committed write if the HTTP
                    // waiter disappears. No network or UI wait inside the lane.
                    let _authority = grant;
                    if check(&node)?.contains(&account) {
                        return Err("contact unavailable".into());
                    }
                    store.replace(&account, &edit.previous, &edit.value)
                })
                .await
                .map_err(|_| denied())?
                .into_inner()
                .map_err(|_| denied())?;
            if !updated {
                return Err(NodeError::RequestConflict);
            }
            let reply = serde_json::json!({"nonce":hex::encode(nonce),"account":command.account,"remarkSaved":true});
            return self.seal_answer(&device, &reply);
        }
        if !command.copies.is_empty() && command.send.is_some() {
            return Err(denied());
        }
        if let Some(version) = &command.known_history
            && (command.send.is_some()
                || !command.copies.is_empty()
                || version.len() != 64
                || !version.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err(denied());
        }
        let mut accepted = None;
        if let Some(send) = &command.send {
            if send.text.is_empty() || send.text.len() > 8192 {
                return Err(denied());
            }
            let mut id = [0; 32];
            hex::decode_to_slice(&send.id, &mut id).map_err(|_| denied())?;
            let request = OutgoingMessageRequest {
                request_id: Sha256::new()
                    .chain_update(DOMAIN)
                    .chain_update(device.ed25519_pub)
                    .chain_update(id)
                    .finalize()
                    .into(),
                destination: MessageDestination::Account(command.account.clone()),
                text: send.text.as_bytes().to_vec(),
                reply_to: None,
                expires_at_ms: None,
                body: None,
            };
            accepted = Some(
                self.enqueue_phone_text(&request, |accept| {
                    self.authorize_target(&device, &command)?;
                    accept()
                })
                .await?,
            );
        }
        let _privacy = self.node.privacy.gate.read().await;
        self.authorize_target(&device, &command)?;
        let copied = if command.copies.is_empty() {
            false
        } else {
            // Serialize with device policy changes and native history imports.
            // Never enqueue a second delivery to the contact.
            let records = sent_copies(&self.node.account_id(), &command)?;
            let _commit = self
                .node
                .account_sync_commit
                .lock()
                .expect("sync commit mutex");
            self.require_certified(&device)?;
            if self.node.device_sync_policy().history {
                self.node.publish_phone_history(&records)?;
                true
            } else {
                false
            }
        };
        let now = Instant::now();
        let online = self
            .node
            .roster
            .lock()
            .expect("roster")
            .peer_records()
            .any(|p| {
                !p.post_office
                    && p.account_id.as_ref() == Some(&command.account)
                    && p.presence_deadline(now).is_some()
            });
        let delivered = |id| self.node.delivery_status(id) == Some(DeliveryStatus::Delivered);
        let read = accepted.is_none() && command.copies.is_empty();
        let mut messages = if !read {
            Vec::new()
        } else {
            self.node
                .account_history(&command.account, 32)?
                .into_iter()
                .filter(|m| {
                    !m.recalled
                        && m.file.is_none()
                        && m.protection.is_none()
                        && m.expires_at_ms.is_none()
                        && m.text.len() <= 8192
                })
                .filter_map(|m| {
                    let text = String::from_utf8(m.text).ok()?;
                    Some(serde_json::json!({
                        "id": m.id.to_hex(), "clock": m.wall_clock, "text": text,
                        "own": m.from_me, "delivered": m.from_me && delivered(m.id)
                    }))
                })
                .collect()
        };
        let mut unchanged = false;
        let version = if read {
            let window = HistoryWindow::new(&command.account, &command.target, &messages);
            let version = window.version.clone();
            let id = device.user_id();
            let mut windows = self.history_windows.lock().expect("phone history windows");
            let previous = windows.get(&id);
            unchanged = command.known_history.as_ref() == Some(&version);
            if unchanged {
                messages.clear();
            } else if command.reuse_rows
                && let Some(base) = previous
                && command.known_history.as_ref() == Some(&base.version)
            {
                window.compact(&mut messages, base);
            }
            if previous.is_none_or(|old| old.version != version) {
                windows.insert(id, window);
            }
            Some(version)
        } else {
            None
        };
        let (mut offices, discovered) = self
            .directory_offices
            .lock()
            .expect("office directory")
            .clone();
        super::append_lan_offices(&mut offices, discovered, &self.node);
        let reply = serde_json::json!({
            "historyVersion":version, "unchanged":unchanged,
            "nonce":hex::encode(nonce),"account":command.account, "online":online,
            "accepted":accepted.map(|id| id.to_hex()), "delivered":accepted.is_some_and(delivered),
            // Only the local account profile is authoritative. A peer name may
            // itself have come from a linked device's discovery announcement.
            "displayName": self.node.profile_display_name(&self.node.account_id()).ok().flatten(),
            "historySync":self.node.device_sync_policy().history, "copied":copied, "messages":messages, "offices":offices
        });
        self.seal_answer(&device, &reply)
    }

    fn seal_answer(
        &self,
        device: &PublicIdentity,
        reply: &serde_json::Value,
    ) -> Result<String, NodeError> {
        let denied = || NodeError::Authorization("phone command denied".into());
        let mut plaintext = DOMAIN.to_vec();
        serde_json::to_writer(&mut plaintext, reply).map_err(|_| denied())?;
        let reply = crate::dm::seal(&self.node.identity, &device.x25519_pub, &plaintext)
            .map_err(|_| denied())?;
        Ok(hex::encode(reply))
    }
}

// Only an authenticated phone may supply its own ordinary outgoing text.
// Derive the author, conversation, body format and route here, never from a log dump.
fn sent_copies(
    own: &str,
    command: &Command,
) -> Result<Vec<crate::node::BackfillRecord>, NodeError> {
    use crate::node::{
        BackfillRecord, DmEnvelope, MessageBody, conversation::account_conversation_id,
    };
    let denied = || NodeError::Authorization("invalid phone history".into());
    if command.copies.len() > 32
        || command
            .copies
            .iter()
            .map(|row| row.text.len())
            .sum::<usize>()
            > 8192
    {
        return Err(denied());
    }
    let conv = *account_conversation_id(own, &command.account).as_bytes();
    let latest = crate::node::node::now_millis().saturating_add(300_000);
    command
        .copies
        .iter()
        .map(|row| {
            if row.text.is_empty() || row.clock == 0 || row.clock > latest {
                return Err(denied());
            }
            let mut id = [0; 32];
            hex::decode_to_slice(&row.id, &mut id).map_err(|_| denied())?;
            let body = MessageBody::new(row.text.as_bytes().to_vec(), None).encode();
            Ok(BackfillRecord {
                conv,
                from: own.to_owned(),
                wall_clock: row.clock,
                event_id: id,
                plaintext: DmEnvelope::new(own.to_owned(), command.account.clone(), id, body)
                    .encode(),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn phone_send_refreshes_desktop_once_and_leaves_first_attempt_to_worker() {
        use crate::identity::{account::Account, device::DeviceIdentity};
        let dir = tempfile::tempdir().unwrap();
        let peer = Account::generate();
        let proof = crate::discovery::Announce::new_with_account(
            &DeviceIdentity::generate(),
            &peer,
            "recipient",
            47475,
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let access = BrowserAccess::open(node.clone(), "https://pc.local").unwrap();
        let request = OutgoingMessageRequest {
            request_id: [42; 32],
            destination: MessageDestination::Account(peer.account_id()),
            text: b"gateway text".to_vec(),
            reply_to: None,
            expires_at_ms: None,
            body: None,
        };
        let before = node.account_history_revision();
        let mut ui = node.subscribe_ui_changes();
        let id = access
            .enqueue_phone_text(&request, |accept| accept())
            .await
            .unwrap();
        assert!(ui.has_changed().unwrap());
        ui.borrow_and_update();
        let history = node.account_history(&peer.account_id(), 10).unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].id, id);
        assert_eq!(history[0].text, request.text);
        assert_eq!(
            access
                .enqueue_phone_text(&request, |accept| accept())
                .await
                .unwrap(),
            id
        );
        assert!(
            access
                .enqueue_phone_text(&request, |_| Err(NodeError::Authorization("denied".into())))
                .await
                .is_err()
        );
        assert_eq!(node.account_history_revision(), before + 1);
        assert!(!ui.has_changed().unwrap());
        assert!(node.delivery.lock().unwrap().has_first_attempt(id));
    }

    #[test]
    fn phone_history_version_tracks_scope_delivery_content_and_removal() {
        let mut rows = [serde_json::json!({"id":"a","text":"hi","delivered":false})];
        let original = HistoryWindow::new("a", "b", &rows);
        assert_eq!(
            HistoryWindow::new("a", "b", &rows).version,
            original.version
        );
        assert_ne!(
            HistoryWindow::new("b", "a", &rows).version,
            original.version
        );
        assert_ne!(HistoryWindow::new("a", "b", &[]).version, original.version);
        rows[0]["delivered"] = true.into();
        let delivered = HistoryWindow::new("a", "b", &rows);
        assert_ne!(delivered.version, original.version);
        rows[0]["text"] = "other".into();
        assert_ne!(
            HistoryWindow::new("a", "b", &rows).version,
            delivered.version
        );
    }

    #[test]
    fn phone_history_delta_handles_eviction_late_insert_and_changed_delivery() {
        let mut rows: Vec<_> = (0..32)
            .map(|n| serde_json::json!({"id":n,"delivered":false}))
            .collect();
        let original = HistoryWindow::new("a", "b", &rows);
        rows.remove(0);
        rows.insert(4, serde_json::json!({"id":42}));
        rows[31]["delivered"] = true.into();
        let next = HistoryWindow::new("a", "b", &rows);
        let mut foreign = rows.clone();
        next.compact(&mut foreign, &HistoryWindow::new("x", "b", &rows));
        assert_eq!(foreign, rows);
        next.compact(&mut rows, &original);
        assert_eq!(rows[0], 1);
        assert_eq!(rows[4]["id"], 42);
        assert_eq!(rows[31]["delivered"], true);
        assert_eq!(rows.iter().filter(|m| m.is_number()).count(), 30);
    }

    #[test]
    fn phone_history_only_encodes_bounded_outgoing_text() {
        let own = "ab".repeat(16);
        let mut cmd = Command {
            target: "cd".repeat(16),
            account: "ef".repeat(16),
            send: None,
            remark: None,
            known_history: None,
            reuse_rows: false,
            copies: vec![SentCopy {
                id: "12".repeat(32),
                clock: 10,
                text: "hello".into(),
            }],
        };
        let record = sent_copies(&own, &cmd).unwrap().remove(0);
        let dm = crate::node::DmEnvelope::decode(&record.plaintext).unwrap();
        assert_eq!(record.from, own);
        assert_eq!(dm.route.sender_account, own);
        assert_eq!(dm.route.recipient_account, cmd.account);
        assert_eq!(dm.msg_id, [0x12; 32]);
        assert_eq!(record.wall_clock, 10);
        cmd.copies[0].clock = u64::MAX;
        assert!(sent_copies(&own, &cmd).is_err());
        cmd.copies[0].clock = 10;
        cmd.copies[0].text = "x".repeat(8193);
        assert!(sent_copies(&own, &cmd).is_err());
        cmd.copies[0].text = "x".into();
        cmd.copies[0].id.clear();
        assert!(sent_copies(&own, &cmd).is_err());
    }

    #[test]
    fn office_hints_are_bounded_public_https_origins() {
        let key = "ab".repeat(32);
        let valid = serde_json::json!({"url":"https://mail.example/","key":key});
        let parse =
            |rows: Vec<serde_json::Value>| office_hints(&serde_json::to_string(&rows).unwrap());
        assert_eq!(
            parse(vec![valid.clone()]).unwrap()[0].url,
            "https://mail.example"
        );
        assert!(parse(vec![valid.clone(), valid.clone()]).is_none());
        for url in [
            "http://mail.example",
            "https://secret@mail.example",
            "https://mail.example/path",
            "https://mail.example/?secret",
        ] {
            assert!(parse(vec![serde_json::json!({"url":url,"key":key})]).is_none());
        }
        assert!(
            parse(vec![
                serde_json::json!({"url":"https://mail.example","key":key,"token":"secret"})
            ])
            .is_none()
        );
        assert!(
            parse(vec![
                serde_json::json!({"url":"https://mail.example","key":"abcd"})
            ])
            .is_none()
        );
    }
}
