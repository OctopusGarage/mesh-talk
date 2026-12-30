//! One event-driven exchange per explicitly enabled, pinned office. Neither
//! phone interests nor a mailbox route are needed to move public announcements.
use super::*;
use mesh_talk_core::postoffice::federation::FederationDirectory;
use serde_json::Value;

// Leave room for admission, a retry and the clock's one-second resolution.
// Only a strictly newer, otherwise unchanged lease can wait. Never extend
// the signed source's deadline or retain an announcement for a later send.
const LEASE_HEADROOM: u64 = 8;

struct Published {
    until: u64,
    signature: Vec<u8>,
}

#[derive(Default)]
struct Batch {
    due: Option<u64>,
}

impl Batch {
    fn include(&mut self, known: Option<&Published>, until: u64, signature: &[u8]) -> bool {
        let due = match known {
            Some(old) if old.until >= until => return false,
            Some(old) if old.signature == signature => old.until.saturating_sub(LEASE_HEADROOM),
            _ => 0,
        };
        self.due = Some(self.due.map_or(due, |first| first.min(due)));
        true
    }

    fn wait(&self, now: u64) -> Option<Duration> {
        self.due
            .filter(|due| *due > now)
            .map(|due| Duration::from_secs(due - now))
    }
}

impl AccountUpstream {
    pub(super) async fn exchange_announcements(
        &self,
        directory: &FederationDirectory,
        mut hints: watch::Receiver<Option<u64>>,
    ) {
        let mut changes = directory.subscribe_changes();
        let mut known = BTreeMap::<String, Published>::new();
        let mut renewal = None;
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
                    if !ready || signal == Some(0) {
                        renewal = None;
                        known.clear();
                    }
                    if !ready { continue }
                    true
                },
                change = changes.changed(), if ready => {
                    if change.is_err() {return}
                    false
                },
                _ = sleep(RETRY), if ready && (1..=2).contains(&retries) => true,
                _ = async { match renewal {
                    Some(at) => sleep_until(at).await,
                    None => pending::<()>().await,
                }}, if ready => false,
            };
            sleep(COALESCE).await;
            if hints.borrow().is_none() {
                continue;
            }
            renewal = None;
            changes.borrow_and_update();
            let mut snapshot = directory.public_announcements();
            let now = now_secs();
            known.retain(|_, old| old.until > now);
            let mut batch = Batch::default();
            snapshot.retain(|peer| {
                batch.include(
                    known.get(&peer.announce.user_id),
                    peer.expires_at_secs,
                    &peer.announce.sig,
                )
            });
            // Piggyback all renewals on an already required pull or a new
            // device. Otherwise re-snapshot once at the earliest deadline.
            if !refresh && let Some(delay) = batch.wait(now) {
                renewal = Some(Instant::now() + delay);
                continue;
            }
            // Only newer device leases travel upstream. Remember imported
            // deadlines too, so an echo cannot become another publication.
            let mut pages = Vec::new();
            let mut page = Vec::new();
            let mut bytes = 0;
            for peer in snapshot {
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
                    if retries <= 2 {
                        count(Upstream::Retry);
                    }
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
                    let old = known.get(&p.announce.user_id);
                    if (known.len() < 2048 || old.is_some())
                        && old.is_none_or(|old| old.until < p.expires_at_secs)
                    {
                        known.insert(
                            p.announce.user_id.clone(),
                            Published {
                                until: p.expires_at_secs,
                                signature: p.announce.sig.clone(),
                            },
                        );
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renewal_uses_earliest_real_deadline_and_no_idle_wake() {
        let mut batch = Batch::default();
        let mut old = Published {
            until: 115,
            signature: vec![1; 64],
        };
        assert!(!batch.include(Some(&old), 115, &[1; 64]));
        assert!(!batch.include(Some(&old), 110, &[1; 64]));
        assert_eq!(batch.due, None);
        assert!(batch.include(Some(&old), 116, &[1; 64]));
        assert_eq!(batch.wait(101), Some(Duration::from_secs(6)));
        old.until = 112;
        assert!(batch.include(Some(&old), 114, &[1; 64]));
        assert_eq!(batch.wait(101), Some(Duration::from_secs(3)));
        assert_eq!(batch.wait(104), None);
        // A new signed value or a cold connection flushes the batch now.
        for prior in [Some(&old), None] {
            let mut batch = Batch::default();
            assert!(batch.include(Some(&old), 114, &[1; 64]));
            assert!(batch.include(prior, 115, &[2; 64]));
            assert_eq!(batch.wait(101), None);
        }
    }

    #[test]
    fn steady_renewals_share_pages_without_extending_source_leases() {
        let mut sent = 0;
        let mut known = None;
        for now in 0..60 {
            let mut batch = Batch::default();
            let until = now + 15;
            if let Some(Published { until: end, .. }) = &known {
                assert!(*end > now);
            }
            if batch.include(known.as_ref(), until, &[1; 64]) && batch.wait(now).is_none() {
                sent += 1;
                known = Some(Published {
                    until,
                    signature: vec![1; 64],
                });
            }
        }
        assert_eq!(sent, 9);
    }
}
