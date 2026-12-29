//! Capability URLs are pasted into the app. The publisher stores a digest only.
use super::*;
use sha2::{Digest, Sha256};

fn valid(value: &str, len: usize) -> bool {
    value.len() == len && value.bytes().all(|b| b.is_ascii_hexdigit())
}
fn digest(secret: &str) -> String {
    hex::encode(Sha256::digest(secret.as_bytes()))
}

impl Node {
    pub(super) fn make_link(
        &self,
        action: &DriveAction,
        guard: &mut impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<DrivePage, NodeError> {
        let DriveAction::CreateLink {
            id,
            revision,
            recipient,
            once,
            expires,
        } = action
        else {
            return Err(NodeError::RequestConflict);
        };
        if recipient.as_ref().is_some_and(|v| !valid(v, 32))
            || *expires > super::super::node::now_millis() as i64 + 7 * 86400000
        {
            return Err(invalid("Invalid link scope or lifetime"));
        }
        self.drive_object(id, *revision)?;
        let secret = hex::encode(super::super::node::random_msg_id());
        let kind = if *once { "once" } else { "link" };
        let grant = format!(
            "{kind}:{}:{}",
            recipient.as_deref().unwrap_or("*"),
            digest(&secret)
        );
        let owner = self.account_id();
        guard(&mut || {
            self.storage.database().transaction(|c| {
                self.storage.check_participant_account_on(c)?;
                catalog::grant(c, &owner, id, *revision, &grant, *expires)
            })?;
            Ok(())
        })?;
        Ok(DrivePage {
            link: Some(format!("meshdrive://{}/{id}#{secret}", self.user_id())),
            ..Default::default()
        })
    }

    // Claim before sending the first byte. A failed transfer consumes a single-use link.
    pub(super) fn claim_link(&self, id: &str, reader: &str, secret: &str) -> Option<(String, i64)> {
        if !valid(secret, 64) || !valid(reader, 32) {
            return None;
        }
        let hash = digest(secret);
        let now = super::super::node::now_millis() as i64;
        let owner = self.account_id();
        self.storage.database().transaction(|c|{
            self.storage.check_participant_account_on(c)?;
            let sql="SELECT g.account,d.revision FROM drive_grant_v1 g JOIN drive_v1 d ON d.owner=g.owner AND d.id=g.id
                WHERE g.owner=? AND g.id=? AND g.expires>? AND d.trash=0 AND g.account IN (?,?,?,?)";
            let (mut grant,revision):(String,i64)=c.query_row(sql,params![owner,id,now,format!("link:*:{hash}"),format!("once:*:{hash}"),format!("link:{reader}:{hash}"),format!("once:{reader}:{hash}")],|r|Ok((r.get(0)?,r.get(1)?)))?;
            if grant.starts_with("once:"){
                let used=grant.replacen("once:","used:",1);
                if c.execute("UPDATE drive_grant_v1 SET account=? WHERE owner=? AND id=? AND account=?",params![used,owner,id,grant])?!=1{return Err(LogError::StaleCursor);}
                grant=used;
            }
            Ok((grant,revision))
        }).ok()
    }

    pub async fn drive_open_link(
        &self,
        link: &str,
        path: &Path,
        guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let bad = || invalid("Invalid link or publisher unavailable");
        let (device, rest) = link
            .strip_prefix("meshdrive://")
            .and_then(|s| s.split_once('/'))
            .ok_or_else(bad)?;
        let (id, secret) = rest.split_once('#').ok_or_else(bad)?;
        if !valid(device, 32) || !valid(secret, 64) || Uuid::parse_str(id).is_err() {
            return Err(bad());
        }
        let source = self
            .routing_peer(device)
            .filter(|p| !p.post_office)
            .and_then(|p| p.account_id)
            .ok_or_else(bad)?;
        self.download_sources(
            std::iter::once((
                source,
                device.to_owned(),
                Request::Link(id.into(), secret.into()),
            )),
            path,
            None,
            guard,
        )
        .await
        .map(|_| ())
    }
}
