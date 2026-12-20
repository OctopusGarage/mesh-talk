//! One-use WebAuthn ceremonies for an already authorized phone.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mesh_talk_core::postoffice::public_custody::alerts::{AlertId, Change};
use mesh_talk_protocol::mailbox::browser::{
    MobileStep, ceremony_allows, ceremony_lifetime_ms, mobile_step,
};
use std::collections::hash_map::Entry;
use webauthn_rs::prelude::{
    Passkey, PasskeyAuthentication, PasskeyRegistration, Uuid, Webauthn, WebauthnBuilder,
};

type AccountDevice = ([u8; 32], [u8; 32]);

enum Purpose {
    Register(PasskeyRegistration),
    Assert(PasskeyAuthentication, String, String),
}

struct Pending {
    origin: String,
    expires: Instant,
    mailbox: String,
    purpose: Purpose,
}

pub(super) struct Mobile {
    verifiers: HashMap<String, Webauthn>,
    single_origin: bool,
    pending: Mutex<HashMap<AccountDevice, Pending>>,
}

impl Mobile {
    pub(super) fn new(origins: &PwaOrigins) -> Option<Self> {
        let mut verifiers = HashMap::new();
        for origin in origins.iter_origins() {
            let url = url::Url::parse(origin).ok()?;
            // HTTPS IP listeners cannot supply a WebAuthn RP domain. They
            // must not disable ceremonies on other configured domains.
            let Some(domain) = url.domain() else { continue };
            let verifier = WebauthnBuilder::new(domain, &url).ok()?.build().ok()?;
            verifiers.insert(origin.to_owned(), verifier);
        }
        (!verifiers.is_empty()).then_some(Self {
            single_origin: origins.iter_origins().count() == 1,
            verifiers,
            pending: Mutex::default(),
        })
    }

    pub(super) fn accepts(&self, origin: &str) -> bool {
        self.verifiers.contains_key(origin)
    }

    #[cfg(test)]
    pub(super) fn has_pending(&self, scope: &Scope) -> bool {
        self.pending.lock().unwrap().contains_key(&(
            decode(&scope.account).unwrap(),
            decode(&scope.device).unwrap(),
        ))
    }

    fn select(&self, header: Option<&HeaderValue>) -> Result<(&str, &Webauthn), Error> {
        let selected = match header {
            Some(value) => self
                .verifiers
                .get_key_value(value.to_str().map_err(|_| StatusCode::FORBIDDEN)?),
            None if self.single_origin => self.verifiers.iter().next(),
            None => None,
        };
        selected
            .map(|(key, verifier)| (key.as_str(), verifier))
            .ok_or(StatusCode::FORBIDDEN)
    }
}

impl Office {
    pub(super) fn mobile_request(
        &self,
        scope: &Scope,
        packet: &str,
        header: Option<&HeaderValue>,
    ) -> Result<Json<Value>, Error> {
        let public = self.public_custody.as_ref().ok_or(StatusCode::FORBIDDEN)?;
        let mobile = self.mobile.as_ref().ok_or(StatusCode::NOT_IMPLEMENTED)?;
        let (origin, verifier) = mobile.select(header)?;
        if packet.len() > 32768 {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        let request: Value = serde_json::from_str(packet).map_err(|_| StatusCode::BAD_REQUEST)?;
        let op = field(&request, "op")?;
        let account = decode(&scope.account)?;
        let device = decode(&scope.device)?;
        let authorize = || {
            let writer = self.denial_writer.lock().expect("denial writer");
            if !self.phone_allowed(scope) || self.bridge_allowed(scope) {
                return Err(StatusCode::FORBIDDEN);
            }
            Ok(writer)
        };
        let writer = authorize()?;
        let saved = public
            .passkey(&account, &device, origin)
            .map_err(public_rejection)?;
        let passkey: Option<Passkey> = saved
            .as_deref()
            .map(serde_json::from_str)
            .transpose()
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        let id = AlertId {
            account,
            device,
            mailbox: decode(&scope.mailbox)?,
        };
        let provider = self.push.get().map(|p| p.public.as_str());
        let enabled = public.alert_enabled(id, origin).map_err(public_rejection)?;
        let mut info = json!({"version":1,"passkeys":true,
            "enabled":provider.is_some() && enabled,"pushKey":provider,
            "id": passkey.as_ref().map(|k| URL_SAFE_NO_PAD.encode(k.cred_id()))});
        let response = request.get("response");
        let step = mobile_step(op, saved.is_some(), provider.is_some(), response.is_some());
        match step {
            MobileStep::Status => return Ok(Json(info)),
            MobileStep::Conflict => return Err(StatusCode::CONFLICT),
            MobileStep::BadRequest => return Err(StatusCode::BAD_REQUEST),
            MobileStep::Unavailable => return Err(StatusCode::NOT_FOUND),
            MobileStep::Forbidden => return Err(StatusCode::FORBIDDEN),
            MobileStep::Apply | MobileStep::Challenge | MobileStep::Verify => {}
        }
        let registration;
        let change = match op {
            "unsubscribe" => Some(Change::Unsubscribe),
            "test" => Some(Change::Test),
            "subscribe" => {
                let provider = provider.ok_or(StatusCode::BAD_REQUEST)?;
                registration = push::registration(&request)?;
                Some(Change::Subscribe {
                    provider,
                    subscription: &registration.0,
                    token: registration.1,
                })
            }
            "register" | "remove" => None,
            _ => return Err(StatusCode::BAD_REQUEST),
        };
        let apply = |change, proof| {
            if !public
                .change_alert(id, origin, proof, change)
                .map_err(public_rejection)?
            {
                return Err(StatusCode::NOT_FOUND);
            }
            Ok(Json(json!({"ok":true})))
        };
        if step == MobileStep::Apply {
            return apply(change.ok_or(StatusCode::BAD_REQUEST)?, None);
        }
        let purpose = match &change {
            Some(Change::Subscribe {
                subscription,
                token,
                ..
            }) => json!([op, subscription, token]).to_string(),
            _ => op.to_owned(),
        };
        let mut pending = mobile.pending.lock().expect("office ceremonies");
        let now = Instant::now();
        pending.retain(|_, v| v.expires > now);
        let key = (account, device);
        let Some(response) = response else {
            if !ceremony_allows(pending.len() as u32, pending.contains_key(&key)) {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
            let (challenge, purpose) = if let (Some(passkey), Some(saved)) = (passkey, saved) {
                let (options, state) = verifier
                    .start_passkey_authentication(&[passkey])
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                (
                    options.public_key.challenge,
                    Purpose::Assert(state, saved, purpose),
                )
            } else {
                let (options, state) = verifier
                    .start_passkey_registration(
                        Uuid::new_v4(),
                        "Mesh Talk office",
                        "Mesh Talk",
                        None,
                    )
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                (options.public_key.challenge, Purpose::Register(state))
            };
            pending.insert(
                key,
                Pending {
                    origin: origin.to_owned(),
                    expires: now + Duration::from_millis(ceremony_lifetime_ms().into()),
                    mailbox: scope.mailbox.clone(),
                    purpose,
                },
            );
            info["challenge"] = json!(URL_SAFE_NO_PAD.encode(challenge));
            return Ok(Json(info));
        };
        let forbidden = StatusCode::FORBIDDEN;
        let Entry::Occupied(entry) = pending.entry(key) else {
            return Err(forbidden);
        };
        let bound = match &entry.get().purpose {
            Purpose::Register(_) => "register",
            Purpose::Assert(_, _, bound) => bound.as_str(),
        };
        if entry.get().origin != origin || entry.get().mailbox != scope.mailbox || bound != purpose
        {
            return Err(forbidden);
        }
        // Only a matching request consumes the challenge, even if verification fails.
        let ceremony = entry.remove();
        drop(pending);
        drop(writer);
        // Never hold the grant or ceremony locks through authenticator verification.
        match ceremony.purpose {
            Purpose::Register(state) => {
                let response = serde_json::from_value(response.clone()).map_err(|_| forbidden)?;
                let passkey = verifier
                    .finish_passkey_registration(&response, &state)
                    .map_err(|_| forbidden)?;
                if passkey.cred_id().is_empty()
                    || URL_SAFE_NO_PAD.encode(passkey.cred_id()) != response.id
                {
                    return Err(forbidden);
                }
                let credential =
                    serde_json::to_string(&passkey).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                let _writer = authorize()?;
                // The subscription may have changed during verification.
                public.alert_enabled(id, origin).map_err(public_rejection)?;
                public
                    .register_passkey(&account, &device, origin, &credential)
                    .map_err(public_rejection)?;
            }
            Purpose::Assert(state, expected, _) if saved.as_ref() == Some(&expected) => {
                let response = serde_json::from_value(response.clone()).map_err(|_| forbidden)?;
                let verified = verifier
                    .finish_passkey_authentication(&response, &state)
                    .map_err(|_| forbidden)?;
                if !verified.user_verified()
                    || URL_SAFE_NO_PAD.encode(verified.cred_id()) != response.id
                {
                    return Err(forbidden);
                }
                let _writer = authorize()?;
                if let Some(change) = change {
                    let mut current = passkey.ok_or(forbidden)?;
                    current.update_credential(&verified).ok_or(forbidden)?;
                    let next = serde_json::to_string(&current)
                        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                    return apply(change, Some((&expected, &next)));
                }
                public
                    .remove_passkey(&account, &device, origin, &expected)
                    .map_err(public_rejection)?;
            }
            _ => return Err(forbidden),
        }
        Ok(Json(json!({"ok":true})))
    }
}
