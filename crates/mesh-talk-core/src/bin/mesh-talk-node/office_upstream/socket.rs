//! One in-flight mailbox request on an authenticated upstream session.
use super::{IO_TIMEOUT, Socket, invalid, reply_status};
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
    active: bool,
}

#[derive(Deserialize)]
pub(super) struct Reply {
    id: u64,
    status: u16,
    value: Value,
}

impl Reply {
    pub(super) fn into_value(self) -> io::Result<Value> {
        reply_status(self.status)?;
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
            .map(Reply::into_value)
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
        let id = self.next_id;
        let frame = json!({"id":id,"action":action,"body":body}).to_string();
        if frame.len() > MAX_REQUEST {
            return Ok(None);
        }
        self.next_id += 1;
        timeout(IO_TIMEOUT, self.exchange(id, frame, inventory_notice))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
            .map(Some)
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
