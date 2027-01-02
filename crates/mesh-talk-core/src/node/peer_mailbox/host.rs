//! Only opaque relay events enter these tables. Never project them into the
//! volunteer's history, outgoing queue, search index or account replication.
use super::*;
use rusqlite::{OptionalExtension, params};

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS client_grant(
 recipient TEXT NOT NULL, scope BLOB NOT NULL, sender TEXT NOT NULL,
 expires INTEGER NOT NULL, permit BLOB NOT NULL, PRIMARY KEY(recipient,scope));
CREATE TABLE IF NOT EXISTS client_envelope(
 recipient TEXT NOT NULL, scope BLOB NOT NULL, id BLOB NOT NULL,
 expires INTEGER NOT NULL, body BLOB NOT NULL, PRIMARY KEY(recipient,scope,id));";

fn prune(tx: &rusqlite::Transaction<'_>, now: u64) -> rusqlite::Result<()> {
    tx.execute_batch(SCHEMA)?;
    tx.execute("DELETE FROM client_grant WHERE expires<=?1", [now as i64])?;
    tx.execute("DELETE FROM client_envelope WHERE expires<=?1 OR NOT EXISTS
 (SELECT 1 FROM client_grant g WHERE g.recipient=client_envelope.recipient AND g.scope=client_envelope.scope)",[now as i64])?;
    Ok(())
}
impl Node {
    pub(super) fn prune_peer_mail(&self) {
        let policy = self.peer_mailbox.borrow().clone();
        let _ = self.storage.database().transaction(|tx| {
            prune(tx, now())?;
            let mut stmt = tx.prepare("SELECT DISTINCT recipient,sender FROM client_grant")?;
            let pairs = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
                .collect::<Result<Vec<_>, _>>()?;
            for (r, s) in pairs {
                if !policy.host || !policy.clients.contains(&r) || !policy.clients.contains(&s) {
                    tx.execute(
                        "DELETE FROM client_grant WHERE recipient=?1 AND sender=?2",
                        params![r, s],
                    )?;
                }
            }
            prune(tx, now())?;
            Ok(())
        });
    }
    fn authorized_client(&self, peer: &PublicIdentity) -> bool {
        let p = self.peer_mailbox.borrow().clone();
        p.host
            && self.network_assistance().enabled
            && p.clients.contains(&peer.user_id())
            && !self.delivery_suspended.load(Ordering::Acquire)
            && self.known_account_allowed(peer)
    }
    fn grant(&self, recipient: &str, scope: ConversationId) -> Option<Permit> {
        let bytes: Vec<u8> = self
            .storage
            .database()
            .read(|db| {
                Ok(db.query_row(
 "SELECT permit FROM client_grant WHERE recipient=?1 AND scope=?2 AND expires>?3",
 params![recipient,scope.as_bytes(),now() as i64],|r|r.get(0))?)
            })
            .ok()?;
        let Frame::Granted(p) = Frame::decode(&bytes)? else {
            return None;
        };
        let g = &p.grant;
        (g.scope == scope
            && g.recipient.user_id() == recipient
            && g.helper == self.identity.public()
            && self.authorized_client(&g.sender)
            && self.authorized_client(&g.recipient)
            && p.valid(now()))
        .then_some(p)
    }
    fn handle_mail(&self, peer: &PublicIdentity, request: Frame) -> Option<Frame> {
        if !self.authorized_client(peer) {
            return None;
        }
        let caller = peer.user_id();
        let db = self.storage.database();
        match request {
            Frame::Register(p) => {
                let g = &p.grant;
                if g.recipient != *peer
                    || g.helper != self.identity.public()
                    || !self.authorized_client(&g.sender)
                    || !p.valid(now())
                {
                    return None;
                }
                let bytes = Frame::Granted(p.clone()).encode()?;
                db.transaction(|tx| {
                    prune(tx, now())?;
                    let n = tx.execute(
                        "INSERT INTO client_grant SELECT ?1,?2,?3,?4,?5
 WHERE (SELECT count(*) FROM client_grant WHERE recipient=?1)<32
 OR EXISTS(SELECT 1 FROM client_grant WHERE recipient=?1 AND scope=?2 AND sender=?3)
 ON CONFLICT(recipient,scope) DO UPDATE SET expires=excluded.expires,permit=excluded.permit
 WHERE sender=excluded.sender",
                        params![
                            caller,
                            g.scope.as_bytes(),
                            g.sender.user_id(),
                            g.until as i64,
                            bytes
                        ],
                    )?;
                    Ok(n == 1)
                })
                .ok()?
                .then_some(Frame::Empty)
            }
            Frame::Probe { recipient, scope } => {
                let p = self.grant(&recipient, scope)?;
                (p.grant.sender == *peer).then_some(Frame::Granted(p))
            }
            Frame::Deposit {
                recipient,
                scope,
                envelope,
            } => {
                let p = self.grant(&recipient, scope)?;
                if p.grant.sender != *peer
                    || envelope.conversation_id != scope
                    || !mesh_talk_protocol::mailbox::envelope_shape(&envelope)
                    || !envelope.verify_signed_event()
                {
                    return None;
                }
                let id = envelope.id;
                let bytes = Frame::Envelope(envelope).encode()?;
                db.transaction(|tx| {
                    prune(tx, now())?;
                    tx.execute(
                        "INSERT OR IGNORE INTO client_envelope
                         SELECT ?1,?2,?3,expires,?4 FROM client_grant
                         WHERE recipient=?1 AND scope=?2 AND sender=?5 AND expires>?6
                         AND (SELECT count(*) FROM client_envelope WHERE recipient=?1 AND length(body)>0)<128
                         AND (SELECT count(*) FROM client_envelope WHERE length(body)>0)<1024
                         AND (SELECT coalesce(sum(length(body)),0) FROM client_envelope)+length(?4)<=16777216",
                        params![recipient, scope.as_bytes(), id.as_bytes(), bytes, caller, now() as i64],
                    )?;
                    Ok(tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM client_envelope
                         WHERE recipient=?1 AND scope=?2 AND id=?3)",
                        params![recipient, scope.as_bytes(), id.as_bytes()],
                        |r| r.get::<_,bool>(0),
                    )?)
                }).ok()?.then_some(Frame::Held)
            }
            Frame::Fetch { scope, after } => {
                let Some(p) = self.grant(&caller, scope) else {
                    return Some(Frame::Renew);
                };
                if p.grant.recipient != *peer {
                    return None;
                }
                let body: Option<Vec<u8>> = db
                    .read(|cx| {
                        Ok(cx
                            .query_row(
                                "SELECT body FROM client_envelope
 WHERE recipient=?1 AND scope=?2 AND expires>?3 AND length(body)>0 AND rowid>coalesce(
 (SELECT rowid FROM client_envelope WHERE recipient=?1 AND scope=?2 AND id=?4),0)
 ORDER BY rowid LIMIT 1",
                                params![
                                    caller,
                                    scope.as_bytes(),
                                    now() as i64,
                                    after.map(|id| id.as_bytes().to_vec())
                                ],
                                |r| r.get(0),
                            )
                            .optional()?)
                    })
                    .ok()?;
                match body {
                    Some(b) => Frame::decode(&b),
                    None if p.grant.until <= now() + 86400 => Some(Frame::Renew),
                    None => Some(Frame::Empty),
                }
            }
            Frame::Acknowledge { scope, id } => {
                db.transaction(|tx| {
                    // Keep only a bounded deduplication marker. Collection is
                    // independent from the signed receipt reaching the author.
                    tx.execute(
                        "UPDATE client_envelope SET body=x'' WHERE recipient=?1 AND scope=?2 AND id=?3",
                        params![caller, scope.as_bytes(), id.as_bytes()],
                    )?;
                    tx.execute(
                        "DELETE FROM client_envelope WHERE rowid IN (
                         SELECT rowid FROM client_envelope WHERE length(body)=0
                         ORDER BY rowid DESC LIMIT -1 OFFSET 1024)", [],
                    )?;
                    Ok(())
                })
                .ok()?;
                Some(Frame::Empty)
            }
            Frame::Revoke { scope } => {
                db.transaction(|tx| {
                    tx.execute(
                        "DELETE FROM client_grant WHERE recipient=?1 AND scope=?2",
                        params![caller, scope.as_bytes()],
                    )?;
                    prune(tx, now())?;
                    Ok(())
                })
                .ok()?;
                Some(Frame::Empty)
            }
            _ => None,
        }
    }
    pub(in crate::node) async fn serve_peer_mailbox(
        &self,
        channel: &mut SecureChannel<TcpStream>,
        first: &[u8],
    ) -> Option<()> {
        let peer = channel.peer_identity();
        if !self.authorized_client(peer) || !local(channel.tcp_peer_addr().ok()?).await {
            return None;
        }
        let response = self.handle_mail(peer, Frame::decode(first)?)?;
        let forwarding = matches!(response, Frame::Envelope(_));
        let bytes = response.encode()?;
        if !self.authorized_client(peer) {
            return None;
        }
        channel.send(&bytes).await.ok()?;
        if forwarding {
            self.assistance_activity
                .mailbox
                .fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        discovery::Announce,
        identity::{account::Account, device::DeviceIdentity},
        node::test_support::node_with_files,
    };
    #[tokio::test]
    async fn peer_mailbox_reopen_expiry_capacity_and_revoke() {
        let dir = tempfile::tempdir().unwrap();
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let c = DeviceIdentity::generate();
        let secret = c.secret_bytes();
        let account = Account::generate().secret_bytes();
        let proof = Announce::new_with_account(&a, &Account::generate(), "a", 1);
        let open = || {
            let (host, _, _) = node_with_files(
                dir.path(),
                DeviceIdentity::from_secret_bytes(secret.0, secret.1),
                Account::from_secret_bytes(account),
                &proof,
            );
            host.set_peer_mailbox(PeerMailboxPolicy {
                host: true,
                clients: vec![a.user_id(), b.user_id()],
                ..Default::default()
            });
            host
        };
        let host = open();
        let mailbox = RelayMailbox::new(&a, &b.public(), &c.public()).unwrap();
        let scope = mailbox.id();
        let register = |duration| {
            Frame::Register(
                Grant {
                    sender: a.public(),
                    recipient: b.public(),
                    helper: c.public(),
                    scope,
                    until: now() + duration,
                }
                .sign(&b),
            )
        };
        assert!(
            host.handle_mail(&a.public(), register(LEASE_SECONDS))
                .is_none()
        );
        assert!(
            host.handle_mail(&b.public(), register(LEASE_SECONDS))
                .is_some()
        );
        // A stale or misindexed row cannot transfer the signed permit.
        host.storage.database().transaction(|tx| {
            tx.execute("INSERT INTO client_grant SELECT ?1,scope,sender,expires,permit FROM client_grant WHERE recipient=?2", params![a.user_id(), b.user_id()])?;
            Ok(())
        }).unwrap();
        assert!(host.grant(&b.user_id(), scope).is_some());
        assert!(host.grant(&a.user_id(), scope).is_none());
        host.storage
            .database()
            .transaction(|tx| {
                tx.execute("DELETE FROM client_grant WHERE recipient=?1", [a.user_id()])?;
                Ok(())
            })
            .unwrap();
        let deposit = || {
            let inner = Event::new(
                &a,
                ConversationId::new([7; 32]),
                1,
                vec![],
                1,
                1,
                EventKind::Message,
                b"private".to_vec(),
            );
            Frame::Deposit {
                scope,
                recipient: b.user_id(),
                envelope: Box::new(mailbox.wrap(&inner).unwrap()),
            }
        };
        assert!(host.handle_mail(&a.public(), deposit()).is_some());
        drop(host);
        let host = open();
        let fetch = || Frame::Fetch { scope, after: None };
        assert!(!matches!(
            host.handle_mail(&a.public(), fetch()),
            Some(Frame::Envelope(_))
        ));
        let Some(Frame::Envelope(outer)) = host.handle_mail(&b.public(), fetch()) else {
            panic!("missing stored envelope")
        };
        host.handle_mail(
            &b.public(),
            Frame::Acknowledge {
                scope,
                id: outer.id,
            },
        )
        .unwrap();
        assert!(host.handle_mail(&a.public(), deposit()).is_some());
        assert!(matches!(
            host.handle_mail(&b.public(), fetch()),
            Some(Frame::Empty)
        ));
        assert!(host.handle_mail(&b.public(), register(3600)).is_some());
        assert!(matches!(
            host.handle_mail(&b.public(), fetch()),
            Some(Frame::Renew)
        ));
        host.storage
            .database()
            .transaction(|tx| {
                tx.execute("DELETE FROM client_envelope", [])?;
                tx.execute(
                    "WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<128)
            INSERT INTO client_envelope SELECT ?1,?2,i,?3,x'01' FROM n",
                    params![b.user_id(), scope.as_bytes(), now() as i64 + 300],
                )?;
                Ok(())
            })
            .unwrap();
        assert!(host.handle_mail(&a.public(), deposit()).is_none());
        host.storage
            .database()
            .transaction(|tx| {
                tx.execute("UPDATE client_envelope SET expires=0", [])?;
                Ok(())
            })
            .unwrap();
        assert!(host.handle_mail(&a.public(), deposit()).is_some());
        tokio::time::pause();
        host.toggle_assistance_pause();
        let deadline = host.assistance_status().pause_until;
        host.wait_assistance_pause_change(0).await;
        // A stale timer cannot release this pause, even after consuming the wake.
        host.wait_assistance_pause_change(1).await;
        assert_eq!(host.assistance_status().pause_until, deadline);
        let latest = crate::node::NetworkAssistance {
            files: false,
            receive_calls: false,
            ..Default::default()
        };
        host.set_network_assistance(latest);
        assert!(!host.network_assistance().enabled);
        let before = tokio::time::Instant::now();
        host.wait_assistance_pause_change(deadline).await;
        assert!((3595..=3601).contains(&before.elapsed().as_secs()));
        assert_eq!(host.network_assistance(), latest);
        assert!(host.group_file_sharing_status().paused);
        assert!(matches!(
            host.handle_mail(&b.public(), fetch()),
            Some(Frame::Envelope(_))
        ));
        assert_eq!(host.assistance_status().pause_until, 0);
        assert!(host.network_assistance().enabled);
        tokio::time::resume();
        host.toggle_assistance_pause();
        assert!(!host.network_assistance().enabled);
        assert!(host.network_assistance().receive_files);
        assert!(host.handle_mail(&b.public(), fetch()).is_none());
        host.set_network_assistance(crate::node::NetworkAssistance {
            enabled: false,
            ..Default::default()
        });
        host.toggle_assistance_pause();
        assert_eq!(host.assistance_status().pause_until, 0);
        assert!(host.handle_mail(&b.public(), fetch()).is_none());
        host.set_network_assistance(Default::default());
        host.handle_mail(&b.public(), Frame::Revoke { scope })
            .unwrap();
        assert!(host.handle_mail(&a.public(), deposit()).is_none());
        assert!(matches!(
            host.handle_mail(&b.public(), fetch()),
            Some(Frame::Renew)
        ));
    }
}
