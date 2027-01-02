//! One deadline-driven sender per configured public HTTP listener.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use mesh_talk_core::postoffice::public_custody::alerts::PendingAlert;
use web_push_native::{
    WebPushBuilder,
    jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair},
    p256::PublicKey,
};
use zeroize::Zeroizing;

#[derive(Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE", deny_unknown_fields)]
struct Config {
    vapid_private_key: String,
    vapid_public_key: String,
    vapid_subject: String,
}

pub(super) struct Provider {
    pub(super) public: String,
    key: ES256KeyPair,
    subject: String,
    client: reqwest::Client,
    #[cfg(test)]
    mock: Option<url::Url>,
}

fn subscription(value: &Value) -> Option<WebPushBuilder> {
    let endpoint = value["endpoint"].as_str()?;
    let url = url::Url::parse(endpoint).ok()?;
    if endpoint.len() > 2048
        || url.scheme() != "https"
        || url.port().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || !matches!(
            url.host_str()?,
            "web.push.apple.com" | "updates.push.services.mozilla.com" | "fcm.googleapis.com"
        )
    {
        return None;
    }
    let keys = &value["keys"];
    let point = URL_SAFE_NO_PAD.decode(keys["p256dh"].as_str()?).ok()?;
    if point.len() != 65 || point[0] != 4 {
        return None;
    }
    let auth = URL_SAFE_NO_PAD
        .decode(keys["auth"].as_str()?)
        .ok()?
        .try_into()
        .ok()?;
    Some(WebPushBuilder::new(
        url.as_str().parse().ok()?,
        PublicKey::from_sec1_bytes(&point).ok()?,
        auth,
    ))
}

pub(crate) fn registration(packet: &Value) -> Result<(String, &str), Error> {
    let token = field(packet, "token")?;
    let value = &packet["subscription"];
    if token.len() != 32
        || !token
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        || subscription(value).is_none()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let encoded=json!({"endpoint":value["endpoint"],"keys":{"auth":value["keys"]["auth"],"p256dh":value["keys"]["p256dh"]}}).to_string();
    Ok((encoded, token))
}

impl Provider {
    fn new(config: Config) -> Option<Self> {
        let private = Zeroizing::new(config.vapid_private_key);
        let raw = Zeroizing::new(URL_SAFE_NO_PAD.decode(private.as_bytes()).ok()?);
        if raw.len() != 32 {
            return None;
        }
        let key = ES256KeyPair::from_bytes(&raw).ok()?;
        let public = URL_SAFE_NO_PAD.encode(key.public_key().public_key().to_bytes_uncompressed());
        let subject = url::Url::parse(&config.vapid_subject).ok()?;
        if public != config.vapid_public_key
            || !matches!(subject.scheme(), "https" | "mailto")
            || subject.as_str().len() > 512
            || !subject.username().is_empty()
            || subject.password().is_some()
            || (subject.scheme() == "mailto" && !subject.path().contains('@'))
        {
            return None;
        }
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .https_only(true)
            .timeout(Duration::from_secs(8))
            .build()
            .ok()?;
        Some(Self {
            public,
            key,
            subject: config.vapid_subject,
            client,
            #[cfg(test)]
            mock: None,
        })
    }

    fn request(&self, item: &PendingAlert) -> Option<reqwest::Request> {
        let data = serde_json::from_str(&item.subscription).ok()?;
        let message = subscription(&data)?
            .with_valid_duration(Duration::from_secs(300))
            .with_vapid(&self.key, &self.subject)
            .build(json!({"token":item.token}).to_string())
            .ok()?;
        let request = reqwest::Request::try_from(message).ok()?;
        #[cfg(test)]
        if let Some(url) = &self.mock {
            let mut local = request;
            *local.url_mut() = url.clone();
            return Some(local);
        }
        Some(request)
    }
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64
}

impl Office {
    pub(crate) fn configure_push(&self, path: &std::path::Path) -> std::io::Result<()> {
        let invalid =
            || std::io::Error::other("invalid or mismatched public office push configuration");
        let store = self.public_custody.as_ref().ok_or_else(invalid)?;
        let mobile = self.mobile.as_ref().ok_or_else(invalid)?;
        if std::fs::metadata(path)?.len() > 4096 {
            return Err(invalid());
        }
        let raw = Zeroizing::new(super::super::read_password_file(path)?);
        let config = serde_json::from_str(&raw).map_err(|_| invalid())?;
        let provider = Provider::new(config).ok_or_else(invalid)?;
        store
            .check_alert_provider(|origin| mobile.accepts(origin), &provider.public)
            .map_err(|_| invalid())?;
        self.push.set(provider).map_err(|_| invalid())
    }

    async fn send_alert(
        self: &Arc<Self>,
        store: &PublicCustody,
        item: PendingAlert,
    ) -> Result<(), ()> {
        let office = self.clone();
        let db = store.clone();
        let Some((item, allowed, request)) = tokio::task::spawn_blocking(move || {
            let id = item.id;
            let scope = Scope {
                account: hex::encode(id.account),
                device: hex::encode(id.device),
                mailbox: hex::encode(id.mailbox),
            };
            let request = office
                .push
                .get()
                .and_then(|provider| provider.request(&item));
            let _writer = office.denial_writer.lock().expect("denial writer");
            if !db.alert_current(&item).map_err(|_| ())? {
                return Ok(None);
            }
            let allowed = office.phone_allowed(&scope) && !office.bridge_allowed(&scope);
            Ok::<_, ()>(Some((item, allowed, request)))
        })
        .await
        .map_err(|_| ())??
        else {
            return Ok(());
        };
        let status = match (allowed, request) {
            (false, _) => 410,
            (_, None) => 0,
            (_, Some(req)) => self
                .push
                .get()
                .ok_or(())?
                .client
                .execute(req)
                .await
                .map(|r| r.status().as_u16())
                .unwrap_or(0),
        };
        let db = store.clone();
        tokio::task::spawn_blocking(move || db.finish_alert(&item, status, now()))
            .await
            .map_err(|_| ())?
            .map_err(|_| ())
    }

    pub(crate) async fn run_push(self: Arc<Self>) {
        let Some(store) = self
            .public_custody
            .as_ref()
            .filter(|_| self.push.get().is_some())
        else {
            return;
        };
        loop {
            let db = store.clone();
            let delay = match tokio::task::spawn_blocking(move || db.pending_alerts(now())).await {
                Ok(Ok((items, _))) if !items.is_empty() => {
                    let results = futures_util::future::join_all(
                        items.into_iter().map(|item| self.send_alert(store, item)),
                    )
                    .await;
                    if results.iter().all(Result::is_ok) {
                        continue;
                    }
                    Some(5000)
                }
                Ok(Ok((_, delay))) => delay,
                _ => Some(5000),
            };
            if let Some(ms) = delay {
                tokio::select! {_=store.alert_changed()=>{},_=tokio::time::sleep(Duration::from_millis(ms))=>{}}
            } else {
                store.alert_changed().await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mesh_talk_core::{
        eventlog::EventKind,
        postoffice::{
            opaque::RelayMailbox,
            public_custody::alerts::{AlertId, Change},
        },
        storage::profile::ProfileStorageLease,
    };
    use web_push_native::p256::{SecretKey, elliptic_curve::sec1::ToSec1Point};

    #[tokio::test]
    async fn bridge_alert_survives_restart_encrypts_only_token_and_retires_on_gone() {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let open = || {
            IndexedPostOffice::open_with_lease(
                ProfileStorageLease::acquire(root.path()).unwrap(),
                &root.path().join("relay.log"),
                "test-password",
                &identity,
            )
            .unwrap()
        };
        let sender = DeviceIdentity::generate();
        let recipient = DeviceIdentity::generate();
        let mailbox = RelayMailbox::federated(&sender, &recipient.public()).unwrap();
        let wrap = |seq, body| {
            mailbox
                .wrap(&Event::new(
                    &sender,
                    ConversationId::new([31; 32]),
                    seq,
                    vec![],
                    seq,
                    seq,
                    EventKind::Message,
                    body,
                ))
                .unwrap()
        };
        let envelope = |seq| wrap(seq, vec![3; 128]);
        let event = envelope(1);
        let id = AlertId {
            account: [12; 32],
            device: [7; 32],
            mailbox: *event.conversation_id.as_bytes(),
        };
        let origin = "https://example.org";
        let private = SecretKey::from_slice(&[1; 32]).unwrap();
        let receiver = SecretKey::from_slice(&[2; 32]).unwrap();
        let point = |key: &SecretKey| {
            URL_SAFE_NO_PAD.encode(key.public_key().to_sec1_point(false).as_bytes())
        };
        let mut provider = Provider::new(Config {
            vapid_private_key: URL_SAFE_NO_PAD.encode([1; 32]),
            vapid_public_key: point(&private),
            vapid_subject: "mailto:test@example.org".into(),
        })
        .unwrap();
        let token = "ab".repeat(16);
        let packet = json!({"token":token,"subscription":{"endpoint":"https://web.push.apple.com/test","keys":{"auth":URL_SAFE_NO_PAD.encode([4;16]),"p256dh":point(&receiver)}}});
        let (data, token) = registration(&packet).unwrap();
        let subscribe = Change::Subscribe {
            provider: &provider.public,
            subscription: &data,
            token,
        };
        let mut store = open();
        let db = store.enable_public_custody().unwrap();
        db.change_alert(id, origin, None, subscribe).unwrap();
        let other = "https://preview.example.org";
        assert!(db.alert_enabled(id, other).is_err());
        for change in [Change::Test, Change::Unsubscribe, subscribe] {
            assert!(db.change_alert(id, other, None, change).is_err());
        }
        assert!(db.alert_enabled(id, origin).unwrap());
        assert!(
            db.check_alert_provider(|v| [origin, other].contains(&v), &provider.public)
                .is_ok()
        );
        assert!(
            db.check_alert_provider(|v| v == other, &provider.public)
                .is_err()
        );
        let wire = bincode::serialize(&event).unwrap();
        let bridge = Access::ScopedBridge(sender.public().ed25519_pub);
        db.deposit(&id.account, &id.mailbox, &wire, Access::Scoped)
            .unwrap();
        db.deposit(&id.account, &id.mailbox, &wire, bridge).unwrap();
        assert!(db.pending_alerts(i64::MAX).unwrap().0.is_empty());
        let mut quiet = mesh_talk_protocol::mailbox::QUIET_DELIVERY_FRAME.to_vec();
        quiet.resize(128, 3);
        let quiet = bincode::serialize(&wrap(4, quiet)).unwrap();
        let (cursor, _, changed) = db
            .deposit(&id.account, &id.mailbox, &quiet, bridge)
            .unwrap();
        assert!(changed.is_some());
        assert_eq!(
            db.deposit(&id.account, &id.mailbox, &quiet, bridge)
                .unwrap()
                .0,
            cursor
        );
        assert!(db.pending_alerts(i64::MAX).unwrap().0.is_empty());
        for seq in [2, 3] {
            db.deposit(
                &id.account,
                &id.mailbox,
                &bincode::serialize(&envelope(seq)).unwrap(),
                bridge,
            )
            .unwrap();
        }
        let (items, _) = db.pending_alerts(i64::MAX).unwrap();
        assert_eq!(items.len(), 1);
        drop(db);
        drop(store);
        let mut store = open();
        let db = store.enable_public_custody().unwrap();
        assert!(db.alert_current(&items[0]).unwrap());
        let read = |after, device| {
            db.read_page(&id.account, &id.mailbox, after, Access::Scoped, &device)
                .unwrap()
        };
        let page = read(0, id.device);
        let last = page.items.last().unwrap().cursor;
        assert!(db.alert_current(&items[0]).unwrap());
        assert!(read(last, [8; 32]).items.is_empty());
        assert!(db.alert_current(&items[0]).unwrap());
        assert!(db.change_alert(id, origin, None, Change::Test).unwrap());
        assert!(db.alert_current(&items[0]).unwrap());
        assert!(read(last, id.device).items.is_empty());
        assert!(db.pending_alerts(i64::MAX).unwrap().0.is_empty());
        db.finish_alert(&items[0], 410, now()).unwrap();
        assert!(db.alert_enabled(id, origin).unwrap());
        db.change_alert(id, origin, None, subscribe).unwrap();
        db.finish_alert(&items[0], 410, now()).unwrap();
        assert!(db.alert_enabled(id, origin).unwrap());
        db.change_alert(id, origin, None, Change::Test).unwrap();
        assert!(read(last, id.device).items.is_empty());
        let mut at = now();
        for delay in [5000, 10000, 20000, 40000, 0] {
            let batch = db.pending_alerts(at).unwrap().0;
            assert!(db.change_alert(id, origin, None, Change::Test).unwrap());
            assert!(db.alert_current(&batch[0]).unwrap());
            db.finish_alert(&batch[0], 503, at).unwrap();
            assert_eq!(
                db.pending_alerts(at).unwrap().1,
                (delay > 0).then_some(delay)
            );
            at += delay as i64;
        }
        assert!(db.pending_alerts(i64::MAX).unwrap().0.is_empty());
        let grants = root.path().join("grants");
        std::fs::write(
            &grants,
            json!([{"role":"account","account":hex::encode(id.account)}]).to_string(),
        )
        .unwrap();
        let (_, office) = router(
            store,
            DeviceIdentity::generate(),
            &grants,
            None,
            format!("{origin},{other}").parse().unwrap(),
            None,
            Some(db.clone()),
        )
        .unwrap();
        let scope = Scope {
            account: hex::encode(id.account),
            mailbox: hex::encode(id.mailbox),
            device: hex::encode(id.device),
        };
        let register = r#"{"op":"register"}"#;
        let finish = r#"{"op":"register","response":{}}"#;
        let primary = HeaderValue::from_static(origin);
        let preview = HeaderValue::from_static(other);
        assert_eq!(
            office.mobile_request(&scope, register, None).unwrap_err(),
            StatusCode::FORBIDDEN
        );
        let fresh = Scope {
            device: hex::encode([90; 32]),
            ..scope
        };
        assert!(
            office
                .mobile_request(&fresh, register, Some(&primary))
                .unwrap()
                .0["challenge"]
                .is_string()
        );
        assert_eq!(
            office
                .mobile_request(&fresh, finish, Some(&preview))
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        assert!(office.mobile.as_ref().unwrap().has_pending(&fresh));
        assert_eq!(
            office
                .mobile_request(&fresh, finish, Some(&primary))
                .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        assert!(!office.mobile.as_ref().unwrap().has_pending(&fresh));
        assert!(
            office
                .mobile_request(&fresh, register, Some(&preview))
                .unwrap()
                .0["challenge"]
                .is_string()
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        provider.mock = Some(
            format!("http://{}/", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        provider.client = reqwest::Client::builder().no_proxy().build().unwrap();
        assert!(office.push.set(provider).is_ok());
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let handler = move |headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
            tx.send((headers, body)).await.unwrap();
            StatusCode::GONE
        };
        let server = tokio::spawn(async move {
            axum::serve(listener, Router::new().route("/", post(handler)))
                .await
                .unwrap()
        });
        let worker = tokio::spawn(office.clone().run_push());
        db.change_alert(id, origin, None, Change::Test).unwrap();
        let (headers, body) = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(headers["ttl"], "300");
        assert_eq!(headers["content-encoding"], "aes128gcm");
        assert!(
            headers["authorization"]
                .to_str()
                .unwrap()
                .ends_with(&format!("k={}", point(&private)))
        );
        let clear = web_push_native::decrypt(body.to_vec(), &receiver, &[4; 16]).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&clear).unwrap(),
            json!({"token":token})
        );
        tokio::time::timeout(Duration::from_secs(3), async {
            while db.alert_enabled(id, origin).unwrap() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let provider = office.push.get().unwrap();
        let subscribe = Change::Subscribe {
            provider: &provider.public,
            subscription: &data,
            token,
        };
        db.change_alert(id, origin, None, subscribe).unwrap();
        assert!(
            db.check_alert_provider(|value| value == origin, "different")
                .is_err()
        );
        db.deny_device(&id.account, &id.device).unwrap();
        assert!(!db.alert_enabled(id, origin).unwrap());
        assert!(db.change_alert(id, origin, None, subscribe).is_err());
        worker.abort();
        server.abort();
    }
}
