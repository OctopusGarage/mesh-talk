//! One event-driven exchange per explicitly enabled, pinned office. Neither
//! phone interests nor a mailbox route are needed to move public announcements.
use super::*;
use mesh_talk_core::postoffice::federation::FederationDirectory;
use serde_json::Value;

impl AccountUpstream {
    pub(super) async fn exchange_announcements(
        &self,
        directory: &FederationDirectory,
        mut hints: watch::Receiver<Option<u64>>,
    ) {
        let mut changes = directory.subscribe_changes();
        let mut known = BTreeMap::<String, u64>::new();
        let mut ready = false;
        let mut retries = 0u8;
        loop {
            let refresh = tokio::select! {
                biased;
                changed = hints.changed() => {
                    if changed.is_err() {return}
                    let signal = *hints.borrow_and_update();
                    ready = signal.is_some();
                    retries = 0;
                    if !ready { continue }
                    true
                },
                change = changes.changed(), if ready => {
                    if change.is_err() {return}
                    false
                },
                _ = sleep(RETRY), if ready && (1..=2).contains(&retries) => true,
            };
            sleep(COALESCE).await;
            if hints.borrow().is_none() {
                continue;
            }
            if refresh && *hints.borrow() == Some(0) {
                known.clear()
            }
            changes.borrow_and_update();
            let snapshot = directory.public_announcements();
            let now = now_secs();
            known.retain(|_, end| *end > now);
            // Only newer device leases travel upstream. Remember imported
            // deadlines too, so an echo cannot become another publication.
            let mut pages = Vec::new();
            let mut page = Vec::new();
            let mut bytes = 0;
            for peer in snapshot {
                if known
                    .get(&peer.announce.user_id)
                    .is_some_and(|end| *end >= peer.expires_at_secs)
                {
                    continue;
                }
                let Ok(encoded) = serde_json::to_vec(&peer) else {
                    continue;
                };
                if page.len() == 32 || bytes + encoded.len() > 60 * 1024 {
                    pages.push(std::mem::take(&mut page));
                    bytes = 0;
                }
                bytes += encoded.len();
                page.push(peer);
            }
            if !page.is_empty() {
                pages.push(page);
            }
            if pages.is_empty() && !refresh {
                continue;
            }
            let mut pages = pages.into_iter();
            let mut after = String::new();

            // An empty page is a pull only. Bound catch-up even if a remote
            // continually moves the cursor. A newer origin wakes another turn.
            for _ in 0..128 {
                let page = pages.next().unwrap_or_default();
                let packet = json!({"broadcast":1,"after":after,"peers":page}).to_string();
                if hints.borrow().is_none() {
                    break;
                }
                let result = self.sync_public_page(packet).await;
                if hints.borrow().is_none() {
                    break;
                }
                let Ok(mut result) = result else {
                    retries = retries.saturating_add(1);
                    break;
                };
                let Ok(peers) = serde_json::from_value::<Vec<_>>(result["peers"].take()) else {
                    break;
                };
                retries = 0;
                if !directory.merge_public_announcements(&peers) {
                    break;
                }
                for p in page.iter().chain(&peers) {
                    if known.len() < 2048 || known.contains_key(&p.announce.user_id) {
                        let end = known.entry(p.announce.user_id.clone()).or_default();
                        *end = (*end).max(p.expires_at_secs);
                    }
                }
                let next = result["next"].as_str().unwrap_or("");
                if !next.is_empty() && (next.len() != 32 || next <= after.as_str()) {
                    break;
                }
                if next.is_empty() && pages.len() == 0 {
                    break;
                }
                after = next.to_owned();
            }
        }
    }

    async fn sync_public_page(&self, packet: String) -> io::Result<Value> {
        self.check_account()?;
        let hash = hex::encode(Sha256::digest(packet.as_bytes()));
        let mut body = self
            .remote
            .proof(&self.control, "presence-bridge", &hash)
            .await?;
        self.check_account()?;
        body["packet"] = json!(packet);
        let response = match self
            .remote
            .account_socket
            .negotiated("presence-bridge", &body)
            .await?
        {
            Some(reply) => reply,
            None => self.remote.http.post("presence-bridge", &body).await?,
        };
        self.check_account()?;
        Ok(response)
    }
}

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}
