//! One volatile receive permit per foreground socket. The office relays
//! sealed frames only to a reciprocal, still-authorized visit.
use super::*;
use tokio::sync::mpsc::Sender;

struct Permit {
    scope: Scope,
    peer: String,
    visit: String,
    expires: u64,
    invitation: Option<Value>,
    sender: Sender<String>,
}

#[derive(Default)]
pub(super) struct Rendezvous(Mutex<Vec<Permit>>);

impl Rendezvous {
    pub(super) fn retire(&self, sender: &Sender<String>) {
        self.0
            .lock()
            .expect("live permits")
            .retain(|permit| !permit.sender.same_channel(sender));
    }
}

fn key(packet: &Value, name: &str) -> Result<String, Error> {
    let value = field(packet, name)?;
    decode::<32>(value)?;
    if value.bytes().any(|v| v.is_ascii_uppercase()) {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(value.to_owned())
}

impl Office {
    pub(super) fn forward_live(
        &self,
        scope: Scope,
        body: Value,
        sender: Sender<String>,
    ) -> Result<Json<Value>, Error> {
        let raw = field(&body, "packet")?;
        if raw.len() > 97 * 1024 {
            return Err(StatusCode::BAD_REQUEST);
        }
        let packet: Value = serde_json::from_str(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
        let peer = key(&packet, "peer")?;
        let visit = key(&packet, "visit")?;
        let expires = packet["expires"].as_u64().ok_or(StatusCode::BAD_REQUEST)?;
        let _authority = self.denial_writer.lock().expect("denial writer");
        if sender.is_closed()
            || self.public_custody.is_none()
            || self.bridge_allowed(&scope)
            || !self.phone_allowed(&scope)
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        if peer == scope.device
            || expires <= now
            || expires > now + 20_000
            || packet.as_object().is_none_or(|obj| obj.len() != 4)
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let signed = json!({"account":scope.account,"mailbox":scope.mailbox,"device":scope.device,
            "packet":raw,"nonce":body["nonce"],"signature":body["signature"]});
        let mut active = self.live.0.lock().expect("live permits");
        // A socket can retire while this blocking request waits for the lock.
        if sender.is_closed() {
            return Err(StatusCode::FORBIDDEN);
        }
        active.retain(|p| p.expires > now && !p.sender.is_closed() && self.phone_allowed(&p.scope));
        let reciprocal = |p: &Permit| {
            p.scope.device == peer
                && p.peer == scope.device
                && p.scope.account == scope.account
                && p.scope.mailbox == scope.mailbox
        };
        if let Some(role) = packet.get("listen") {
            let mut response = json!({"listening":true});
            if role == "answer" {
                response["invitation"] = active
                    .iter()
                    .filter(|p| reciprocal(p))
                    .find_map(|p| p.invitation.clone())
                    .ok_or(StatusCode::CONFLICT)?;
            } else if role != "offer" && role != true {
                return Err(StatusCode::BAD_REQUEST);
            }
            let invitation = (role == "offer").then_some(signed);
            active.retain(|p| {
                !p.sender.same_channel(&sender)
                    && !(p.scope == scope
                        && p.peer == peer
                        && (p.visit == visit || (invitation.is_some() && p.invitation.is_some())))
            });
            active.push(Permit {
                scope,
                peer,
                visit,
                expires,
                invitation,
                sender,
            });
            return Ok(Json(response));
        }
        let sealed = field(&packet, "sealed")?;
        if sealed.is_empty()
            || sealed.len() > 96 * 1024
            || !sealed.len().is_multiple_of(2)
            || !sealed
                .bytes()
                .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        let index = active
            .iter()
            .position(|p| reciprocal(p) && p.visit == visit)
            .ok_or(StatusCode::CONFLICT)?;
        // Consume even on backpressure. A retry must negotiate a new visit.
        let target = active.swap_remove(index);
        target
            .sender
            .try_send(json!({"live":signed}).to_string())
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        Ok(Json(json!({"forwarded":true})))
    }
}
