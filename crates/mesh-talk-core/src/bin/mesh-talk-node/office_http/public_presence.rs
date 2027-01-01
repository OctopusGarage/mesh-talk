//! Short-lived rendezvous packets stay in memory. Only phone activity may
//! extend the durable account inventory, independently of the LAN directory.
use super::*;
use mesh_talk_protocol::mailbox::browser::{PresenceUpdate, presence_update};

pub(super) struct Packet {
    device: String,
    raw: String,
    expires: u64,
    result: Option<Value>,
}

impl Office {
    pub(super) fn public_presence(
        &self,
        scope: &Scope,
        raw: &str,
        bridge: bool,
    ) -> Result<Json<Value>, Error> {
        if raw.len() > if bridge { 96 * 1024 } else { 8192 } {
            return Err(StatusCode::BAD_REQUEST);
        }
        let body: Value = serde_json::from_str(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
        if !body.is_object() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let _authority = self.denial_writer.lock().expect("denial writer");
        let public = self.public_custody.as_ref().ok_or(StatusCode::FORBIDDEN)?;
        if self.bridge_allowed(scope) != bridge || (!bridge && !self.phone_allowed(scope)) {
            return Err(StatusCode::FORBIDDEN);
        }
        let key = (scope.account.clone(), scope.mailbox.clone());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let mut leases = self.leases.lock().expect("public presence");
        leases.retain(|_, v| v.expires > now);
        if bridge {
            let Some(current) = leases.get_mut(&key) else {
                return Ok(Json(json!({})));
            };
            let phone = Scope {
                device: current.device.clone(),
                ..scope.clone()
            };
            if !self.phone_allowed(&phone) {
                leases.remove(&key);
                return Ok(Json(json!({})));
            }
            if body["lease"].as_str() == Some(current.raw.as_str())
                && body["result"]["expires"].as_u64() == Some(current.expires)
            {
                current.result = Some(body["result"].clone());
            }
            return Ok(Json(json!({"packet":current.raw})));
        }
        let signed = field(&body, "lease")?;
        let lease: Value = serde_json::from_str(signed).map_err(|_| StatusCode::BAD_REQUEST)?;
        let expires = lease["expires"].as_u64().ok_or(StatusCode::BAD_REQUEST)?;
        if lease["account"] != scope.account
            || lease["mailbox"] != scope.mailbox
            || lease["device"] != scope.device
            || !DeviceIdentity::verify(
                &decode(&scope.device)?,
                format!("mesh-talk-office-presence-v1\n{signed}").as_bytes(),
                &decode(field(&body, "signature")?)?,
            )
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let current = leases.get(&key);
        let update = presence_update(
            now,
            expires,
            current.map(|v| v.expires),
            leases.len() as u32,
        );
        match update {
            PresenceUpdate::Reject => return Err(StatusCode::FORBIDDEN),
            PresenceUpdate::Full => return Err(StatusCode::TOO_MANY_REQUESTS),
            PresenceUpdate::Keep | PresenceUpdate::Replace => {}
        }
        let account_route = self.accounts.admits(scope);
        let discovered = if account_route {
            public
                .phone_present(&decode(&scope.account)?, &decode(&scope.mailbox)?)
                .map_err(public_rejection)?
        } else {
            false
        };
        let result = current
            .filter(|v| v.device == scope.device)
            .and_then(|v| v.result.clone())
            .filter(|v| v["expires"].as_u64().is_some_and(|end| end > now));
        if update == PresenceUpdate::Replace {
            leases.insert(
                key,
                Packet {
                    device: scope.device.clone(),
                    raw: raw.to_owned(),
                    expires,
                    result: result.clone(),
                },
            );
        }
        self.sessions.publish(
            scope,
            if discovered { "changed" } else { "presence" },
            account_route,
        );
        Ok(Json(result.unwrap_or_else(|| json!({}))))
    }
}
