//! Authenticated direct-device label queries.
use super::*;
impl Node {
    pub(super) async fn reply_device_label(
        &self,
        channel: &mut Channel,
        account: &str,
    ) -> io::Result<()> {
        let prefs = self.device_label();
        let visible = account == self.account_id()
            || (prefs.share_label && self.local_contact_grant_current(account));
        let name = if visible && !prefs.label.is_empty() {
            prefs.label.as_str()
        } else {
            std::env::consts::OS
        };
        channel
            .send(name.as_bytes())
            .await
            .map_err(io::Error::other)
    }

    pub async fn direct_device_label(
        &self,
        account: &str,
        device: &str,
        file: Option<crate::eventlog::event::ConversationId>,
    ) -> io::Result<String> {
        let generation = *self.network_changes.borrow();
        let p = self
            .roster
            .lock()
            .unwrap()
            .get(device)
            .cloned()
            .ok_or_else(invalid)?;
        if !eligible(&p, account)
            || !self.direct_identity_allowed(&p.public, account)
            || !self.known_account_allowed(&p.public)
            || !self.personal_peer_allowed(&p.public, None)
        {
            return Err(invalid());
        }
        let addr = p
            .routes
            .iter()
            .find(|r| {
                p.direct_discovery_deadline(r.addr)
                    .is_some_and(|d| d > Instant::now())
            })
            .ok_or_else(invalid)?
            .addr;
        timeout(Duration::from_secs(3), async {
            let mut c = self
                .privacy_dial_direct_file(addr, &p.public, account, generation)
                .await
                .map_err(io::Error::other)?;
            self.check_direct(&c, account)?;
            let request = if let Some(file) = file {
                if account != self.account_id() {
                    return Err(invalid());
                }
                [PREFIX, b"personal-source", file.as_bytes()].concat()
            } else {
                [PREFIX, b"device-label"].concat()
            };
            c.send(&request).await.map_err(io::Error::other)?;
            let name = String::from_utf8(c.recv().await.map_err(io::Error::other)?)
                .map_err(io::Error::other)?;
            if name.trim().is_empty() || name.len() > 128 || name.chars().any(char::is_control) {
                return Err(invalid());
            }
            Ok(name)
        })
        .await?
    }
}
