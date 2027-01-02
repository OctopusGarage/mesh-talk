//! Bounded public bridge sessions. On a lost hint, close the stream so the
//! connector reconciles the inventory and both mail cursors on reconnect.
use super::*;
use mesh_talk_core::browser_gateway::{native_protocol_proof, serve_session};
use tokio::sync::mpsc;

type Subscription = (bool, mpsc::Sender<String>);

#[derive(Default)]
pub(super) struct Sessions(Mutex<HashMap<Scope, Subscription>>);

impl Sessions {
    fn subscribe(&self, scope: Scope, directional: bool) -> mpsc::Receiver<String> {
        let (sender, receiver) = mpsc::channel(16);
        let mut sessions = self.0.lock().expect("bridge sessions");
        sessions.retain(|_, (_, tx)| !tx.is_closed());
        sessions.insert(scope, (directional, sender));
        receiver
    }

    pub(super) fn publish(&self, source: &Scope, kind: &str, account_route: bool) {
        let mut sessions = self.0.lock().expect("bridge sessions");
        sessions.retain(|target, (directional, tx)| {
            if tx.is_closed() {
                return false;
            }
            if target.account != source.account || target.device == source.device {
                return true;
            }
            let kind = if *directional { kind } else { "changed" };
            let message = if control(target) {
                if !account_route {
                    return true;
                }
                format!("{kind}/{}", source.mailbox)
            } else if target.mailbox == source.mailbox {
                if kind == "presence" {
                    "presence".into()
                } else {
                    "changed".into()
                }
            } else {
                return true;
            };
            tx.try_send(message).is_ok()
        });
    }
}

pub(super) fn control(scope: &Scope) -> bool {
    scope.mailbox == "4d54463300000000000000000000000000000000000000000000000000000000"
}

pub(super) async fn wake(
    State(office): State<Arc<Office>>,
    lifetime: Option<axum::Extension<mesh_talk_core::lan_https::SocketLifetime>>,
    headers: axum::http::HeaderMap,
    ws: axum::extract::ws::WebSocketUpgrade,
) -> Result<axum::response::Response, Error> {
    let protocol = "mt-mail-v2";
    if office.public_custody.is_none() {
        return Err(StatusCode::NOT_FOUND);
    }
    let proof: Value = native_protocol_proof(&headers, protocol)?;
    let primary = request_scope(&proof)?;
    if field(&proof, "packet")? != r#"{"subscribe":true}"#
        || !office.bridge_allowed(&primary)
        || (office.accounts.bridge(&primary) != control(&primary))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    let directional = proof["directional"] == true;
    let mut denied = office.subscribe_denials();
    let _ = handler(
        State(office.clone()),
        Path("presence-bridge".into()),
        None,
        Json(proof),
    )
    .await?;
    if !office.bridge_allowed(&primary) {
        return Err(StatusCode::FORBIDDEN);
    }
    let notices = office.sessions.subscribe(primary.clone(), directional);
    let permitted = if control(&primary) {
        Vec::new()
    } else {
        vec![ConversationId::new(decode(&primary.mailbox)?)]
    };
    Ok(ws.protocols([protocol]).max_frame_size(128*1024).max_message_size(128*1024)
        .on_upgrade(move|socket| async move{
            let exchange=|message|mail_frame(&office,&primary,&permitted,None,message,false);
            tokio::select!{_=denied.changed()=>{},_=serve_session(socket,lifetime,notices,exchange)=>{}}
        }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bridge_hints_isolate_accounts_replace_sessions_and_bound_slow_consumers() {
        let sessions = Sessions::default();
        let bridge = Scope {
            account: "11".repeat(32),
            device: "22".repeat(32),
            mailbox: format!("4d544633{}", "00".repeat(28)),
        };
        let phone = Scope {
            device: "33".repeat(32),
            mailbox: format!("4d544633{}", "44".repeat(28)),
            ..bridge.clone()
        };
        let mut retired = sessions.subscribe(bridge.clone(), true);
        let mut active = sessions.subscribe(bridge.clone(), true);
        assert!(retired.is_closed());
        assert!(retired.try_recv().is_err());
        let foreign = Scope {
            account: "55".repeat(32),
            ..phone.clone()
        };
        sessions.publish(&foreign, "changed", true);
        sessions.publish(&phone, "mail", false);
        sessions.publish(&bridge, "mail", true);
        assert!(active.try_recv().is_err());
        let scoped = Scope {
            mailbox: phone.mailbox.clone(),
            device: "66".repeat(32),
            ..bridge.clone()
        };
        let mut exact = sessions.subscribe(scoped, false);
        sessions.publish(&phone, "presence", true);
        assert_eq!(
            active.try_recv().unwrap(),
            format!("presence/{}", phone.mailbox)
        );
        assert_eq!(exact.try_recv().unwrap(), "changed");
        for _ in 0..17 {
            sessions.publish(&phone, "mail", true);
        }
        assert!(active.is_closed());
        assert_eq!(active.len(), 16);
        let mut reconnected = sessions.subscribe(bridge, true);
        assert!(reconnected.try_recv().is_err());
        sessions.publish(&phone, "changed", true);
        assert_eq!(
            reconnected.try_recv().unwrap(),
            format!("changed/{}", phone.mailbox)
        );
    }
}
