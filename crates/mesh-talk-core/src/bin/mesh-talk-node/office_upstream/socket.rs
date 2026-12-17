//! One in-flight mailbox request on an authenticated upstream session.
use super::{IO_TIMEOUT, Socket, invalid, reply_status};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io;
use tokio::time::timeout;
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
struct Reply {
    id: u64,
    status: u16,
    value: Value,
}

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
    ) -> io::Result<Option<Value>> {
        let id = self.next_id;
        let frame = json!({"id":id,"action":action,"body":body}).to_string();
        if frame.len() > MAX_REQUEST {
            return Ok(None);
        }
        self.next_id += 1;
        timeout(IO_TIMEOUT, self.exchange(id, frame))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
            .map(Some)
    }

    async fn exchange(&mut self, id: u64, frame: String) -> io::Result<Value> {
        self.stream
            .send(Message::Text(frame.into()))
            .await
            .map_err(|_| io::Error::from(io::ErrorKind::ConnectionReset))?;
        while let Some(Ok(message)) = self.stream.next().await {
            self.active = true;
            match message {
                Message::Text(message) => match message.as_str() {
                    "changed" => self.note_change(false),
                    "presence" => self.note_change(true),
                    "heartbeat-v1" | "pong" => {}
                    message => {
                        let reply: Reply = serde_json::from_str(message)
                            .map_err(|_| invalid("invalid upstream socket reply"))?;
                        if reply.id != id {
                            return Err(invalid("unexpected upstream request ID"));
                        }
                        reply_status(reply.status)?;
                        return Ok(reply.value);
                    }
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
