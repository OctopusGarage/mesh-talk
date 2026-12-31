//! One in-flight mailbox request on an authenticated upstream session.
use super::{IO_TIMEOUT, Socket, action_status, invalid};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::timeout,
};
use tokio_tungstenite::tungstenite::Message;

const MAX_REQUEST: usize = 128 * 1024;

pub(super) struct MailSocket {
    pub(super) stream: Socket,
    next_id: u64,
    changed: bool,
    presence: bool,
    bridge_presence: bool,
    active: bool,
}

#[derive(Deserialize)]
pub(super) struct Reply {
    id: u64,
    status: u16,
    value: Value,
}

impl Reply {
    pub(super) fn into_value(self, action: &str) -> io::Result<Value> {
        action_status(action, self.status)?;
        Ok(self.value)
    }
}

pub(super) type RequestResult = io::Result<Option<Reply>>;

pub(super) struct SocketRequest {
    pub(super) action: &'static str,
    pub(super) body: Value,
    pub(super) reply: oneshot::Sender<RequestResult>,
}

// Each connected generation owns a fresh receiver. An abandoned generation
// cannot send queued operations through its successor.
#[derive(Default)]
pub(super) struct AccountSocket {
    active: watch::Sender<Option<Session>>,
}

#[derive(Clone)]
struct Session {
    sender: mpsc::Sender<SocketRequest>,
    supports_proofs: bool,
}

impl AccountSocket {
    pub(super) fn connect(&self, supports_proofs: bool) -> mpsc::Receiver<SocketRequest> {
        let (sender, receiver) = mpsc::channel(1);
        self.active.send_replace(Some(Session {
            sender,
            supports_proofs,
        }));
        receiver
    }

    pub(super) fn disconnect(&self) {
        self.active.send_replace(None);
    }

    pub(super) async fn request(&self, action: &'static str, body: &Value) -> RequestResult {
        self.dispatch(action, body, false).await
    }

    // Capabilities and the sender are selected atomically for one generation.
    // An older office never sees an unsupported action after reconnection.
    pub(super) async fn negotiated(
        &self,
        action: &'static str,
        body: &Value,
    ) -> io::Result<Option<Value>> {
        self.dispatch(action, body, true)
            .await?
            .map(|reply| reply.into_value(action))
            .transpose()
    }

    async fn dispatch(&self, action: &'static str, body: &Value, extended: bool) -> RequestResult {
        let Some(session) = self.active.borrow().clone() else {
            return Ok(None);
        };
        if extended && !session.supports_proofs {
            return Ok(None);
        }
        let (reply, result) = oneshot::channel();
        match session.sender.try_send(SocketRequest {
            action,
            body: body.clone(),
            reply,
        }) {
            Ok(()) => result.await.map_err(|_| io::ErrorKind::ConnectionReset)?,
            Err(mpsc::error::TrySendError::Closed(_)) => Ok(None),
            Err(mpsc::error::TrySendError::Full(_)) => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
}

type InventoryNotice<'a> = Option<&'a (dyn Fn(&str) -> io::Result<()> + Sync)>;

impl MailSocket {
    pub(super) fn new(stream: Socket) -> Self {
        Self {
            stream,
            next_id: 1,
            changed: false,
            presence: false,
            bridge_presence: false,
            active: false,
        }
    }

    pub(super) fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    pub(super) fn take_presence(&mut self) -> bool {
        std::mem::take(&mut self.presence)
    }

    pub(super) fn note_change(&mut self, presence: bool) {
        if presence {
            self.presence = true;
        } else {
            self.changed = true;
        }
    }

    pub(super) fn take_activity(&mut self) -> bool {
        std::mem::take(&mut self.active)
    }

    pub(super) async fn request(
        &mut self,
        action: &'static str,
        body: &Value,
        inventory_notice: InventoryNotice<'_>,
    ) -> RequestResult {
        // A new connection starts without the mailbox extension. Control
        // discovery and broadcasts have their own existing negotiation.
        if action == "presence-bridge"
            && !self.bridge_presence
            && body["mailbox"] != hex::encode(super::account::CONTROL)
        {
            return Ok(None);
        }
        let id = self.next_id;
        let frame = json!({"id":id,"action":action,"body":body}).to_string();
        if frame.len() > MAX_REQUEST {
            return Ok(None);
        }
        self.next_id += 1;
        let reply = timeout(IO_TIMEOUT, self.exchange(id, frame, inventory_notice))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))??;
        if action == "challenge" {
            self.bridge_presence = reply.status == 200 && reply.value["bridgePresence"] == 1;
        }
        Ok(Some(reply))
    }

    async fn exchange(
        &mut self,
        id: u64,
        frame: String,
        inventory_notice: InventoryNotice<'_>,
    ) -> io::Result<Reply> {
        self.stream
            .send(Message::Text(frame.into()))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::ConnectionReset))?;
        while let Some(Ok(message)) = self.stream.next().await {
            self.active = true;
            match message {
                Message::Text(message) => match message.as_str() {
                    "heartbeat-v1" | "pong" => {}
                    message if message.starts_with('{') => {
                        let reply: Reply = serde_json::from_str(message)
                            .map_err(|_| invalid("invalid upstream socket reply"))?;
                        if reply.id != id {
                            return Err(invalid("unexpected upstream request ID"));
                        }
                        return Ok(reply);
                    }
                    message => match inventory_notice {
                        Some(note) => note(message)?,
                        None if message == "changed" => self.note_change(false),
                        None if message == "presence" => self.note_change(true),
                        None => return Err(invalid("invalid upstream socket reply")),
                    },
                },
                Message::Ping(_) | Message::Pong(_) => {}
                Message::Close(Some(frame)) if u16::from(frame.code) == 1008 => {
                    return Err(io::ErrorKind::PermissionDenied.into());
                }
                _ => break,
            }
        }
        Err(io::ErrorKind::ConnectionReset.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_terminal_deposit_can_skip_a_retired_copy() {
        for (action, status, terminal) in [
            ("deposit", 410, true),
            ("challenge", 410, false),
            ("read", 410, false),
            ("deposit", 507, false),
            ("deposit", 403, false),
            ("deposit", 503, false),
        ] {
            let response = Reply {
                id: 1,
                status,
                value: Value::Null,
            };
            let error = response.into_value(action).unwrap_err();
            assert_eq!(
                error
                    .get_ref()
                    .is_some_and(|e| e.is::<super::super::DepositGone>()),
                terminal
            );
        }
    }

    #[tokio::test]
    async fn mailbox_presence_waits_for_this_connections_challenge() {
        use tokio::net::{TcpListener, TcpStream};
        use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, tungstenite::protocol::Role};

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let connect = TcpStream::connect(listener.local_addr().unwrap());
        let (client, server) = tokio::join!(connect, listener.accept());
        let mut socket = MailSocket::new(
            Socket::from_raw_socket(MaybeTlsStream::Plain(client.unwrap()), Role::Client, None)
                .await,
        );
        let mut peer =
            WebSocketStream::from_raw_socket(server.unwrap().0, Role::Server, None).await;
        let body = json!({"mailbox": "4d544633".to_owned() + &"cd".repeat(28), "packet":"{}"});
        let client = async {
            for supported in [false, true, false] {
                assert!(
                    socket
                        .request("challenge", &body, None)
                        .await
                        .unwrap()
                        .is_some()
                );
                let reply = socket
                    .request("presence-bridge", &body, None)
                    .await
                    .unwrap();
                assert_eq!(reply.is_some(), supported);
            }
        };
        let server = async {
            for (action, value) in [
                ("challenge", json!({})),
                ("challenge", json!({"bridgePresence":1})),
                ("presence-bridge", json!({})),
                ("challenge", json!({})),
            ] {
                let message = peer.next().await.unwrap().unwrap();
                let frame: Value = serde_json::from_str(message.to_text().unwrap()).unwrap();
                assert_eq!(frame["action"], action);
                let reply = json!({"id":frame["id"],"status":200,"value":value});
                peer.send(Message::Text(reply.to_string().into()))
                    .await
                    .unwrap();
            }
        };
        timeout(IO_TIMEOUT, async { tokio::join!(client, server) })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn account_requests_retire_with_their_socket_generation() {
        let dispatch = AccountSocket::default();
        let body = json!({"after":0});
        assert!(matches!(dispatch.request("read", &body).await, Ok(None)));

        let mut previous = dispatch.connect(true);
        let (result, mut replacement) = tokio::join!(dispatch.request("read", &body), async {
            let held = previous.recv().await.expect("admitted read");
            dispatch.disconnect();
            let replacement = dispatch.connect(false);
            drop(previous);
            drop(held);
            replacement
        });
        assert_eq!(
            result.err().map(|error| error.kind()),
            Some(io::ErrorKind::ConnectionReset)
        );
        assert!(
            dispatch
                .negotiated("challenge", &body)
                .await
                .unwrap()
                .is_none()
        );
        assert!(matches!(
            replacement.try_recv(),
            Err(mpsc::error::TryRecvError::Empty)
        ));
    }
}
