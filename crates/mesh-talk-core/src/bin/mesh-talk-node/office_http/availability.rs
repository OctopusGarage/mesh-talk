//! Volatile availability shared by the native LAN and public HTTP adapters.
use super::{Error, Json, Office, Scope, StatusCode, Value, field, json};
use mesh_talk_protocol::mailbox::browser::availability::{
    MAX_INTERESTS, availability_reference, grant_text, verify_availability_grant,
    verify_availability_lease,
};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

type Grant = [String; 3];
pub(super) struct Entry {
    scope: Scope,
    lease: String,
    signature: String,
    expires: u64,
    generation: u64,
    through: u64,
    sequence: u64,
    session: String,
    grants: HashMap<String, Grant>,
}

fn seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

impl Entry {
    fn verify(scope: Scope, packet: &Value) -> Result<Self, Error> {
        let lease = field(packet, "lease")?;
        let signature = field(packet, "signature")?;
        let now = seconds();
        if !verify_availability_lease(now, lease, signature) {
            return Err(StatusCode::FORBIDDEN);
        }
        let parts: Vec<_> = lease.split('\n').collect();
        if parts[1] != scope.account || parts[2] != scope.device {
            return Err(StatusCode::FORBIDDEN);
        }
        let rows = packet["grants"]
            .as_array()
            .filter(|rows| rows.len() <= MAX_INTERESTS)
            .ok_or(StatusCode::BAD_REQUEST)?;
        let mut grants = HashMap::new();
        let through = parts[4].parse().map_err(|_| StatusCode::BAD_REQUEST)?;
        for row in rows {
            let [tag, rights, proof]: Grant =
                serde_json::from_value(row.clone()).map_err(|_| StatusCode::BAD_REQUEST)?;
            let message = grant_text(
                &scope.account,
                &scope.device,
                parts[3],
                through,
                &tag,
                &rights,
            );
            if !verify_availability_grant(now, &message, &proof)
                || grants.insert(tag.clone(), [tag, rights, proof]).is_some()
            {
                return Err(StatusCode::FORBIDDEN);
            }
        }
        Ok(Self {
            scope,
            lease: lease.into(),
            signature: signature.into(),
            grants,
            through,
            generation: parts[3].parse().map_err(|_| StatusCode::BAD_REQUEST)?,
            session: parts[5].into(),
            sequence: parts[6].parse().map_err(|_| StatusCode::BAD_REQUEST)?,
            expires: parts[7].parse().map_err(|_| StatusCode::BAD_REQUEST)?,
        })
    }
}

impl Office {
    pub(super) fn exchange_availability(
        &self,
        scope: Scope,
        packet: Value,
    ) -> Result<Json<Value>, Error> {
        let entry = Entry::verify(scope, &packet)?;
        // Never take the denial writer across signature work or an async wait.
        let _authority = self.denial_writer.lock().expect("denial writer");
        let allowed = |scope: &Scope| {
            self.accounts.admits(scope) && !self.accounts.bridge(scope) && self.phone_allowed(scope)
        };
        let now = seconds();
        if entry.expires <= now || !allowed(&entry.scope) {
            return Err(StatusCode::FORBIDDEN);
        }
        let mut active = self.availability.lock().expect("availability");
        active.retain(|_, live| live.expires > now);
        let owner = &entry.scope.account;
        let key = (owner.clone(), entry.scope.device.clone());
        if let Some(old) = active.get(&key) {
            if old.generation > entry.generation
                || old.expires > entry.expires
                || old.session == entry.session && old.sequence >= entry.sequence
            {
                return Err(StatusCode::CONFLICT);
            }
        } else if active.len() >= 4096
            || active
                .keys()
                .filter(|(account, _)| account == owner)
                .count()
                >= 64
        {
            return Err(StatusCode::TOO_MANY_REQUESTS);
        }
        let mut proofs = HashMap::new();
        for ((peer, _), live) in active.iter() {
            if peer == owner
                || !entry
                    .grants
                    .get(&availability_reference(owner, peer, entry.through))
                    .is_some_and(|g| g[1].contains('s'))
            {
                continue;
            }
            let Some(grant) = live
                .grants
                .get(&availability_reference(peer, owner, live.through))
            else {
                continue;
            };
            if !grant[1].contains('p') || !allowed(&live.scope) {
                continue;
            }
            if proofs
                .get(peer)
                .is_none_or(|(until, _)| *until < live.expires)
            {
                proofs.insert(
                    peer.clone(),
                    (
                        live.expires,
                        json!({"lease":live.lease,"signature":live.signature,"grant":grant}),
                    ),
                );
            }
        }
        active.insert(key, entry);
        Ok(Json(
            json!({"proofs":proofs.into_values().map(|(_,proof)|proof).collect::<Vec<_>>()}),
        ))
    }
}
