//! Foreground, device-addressed signaling. Only the bounded Core inbox can
//! supply a sender. The SDP and the remote display hint never select a peer.
use super::*;
use crate::MobileSession;
use mesh_talk_core::node::NodeError;
use serde_json::{Value, json};
use std::{
    sync::{Arc, Mutex, mpsc},
    time::Duration,
};

const PAGE: usize = 16;
const MAX_BYTES: usize = 64 * 1024;
const DEVICES: usize = 64;

#[derive(PartialEq, uniffi::Enum)]
#[cfg_attr(test, derive(Debug))]
pub enum DirectSignal {
    Offer {
        sdp: String,
        video: bool,
        acknowledge: bool,
        select_before_media: bool,
        whiteboard: bool,
    },
    Ringing,
    Request,
    Grant,
    Answer {
        sdp: String,
        whiteboard: bool,
    },
    Hangup,
    Elsewhere,
    Busy,
    Decline,
    Failed,
}

#[derive(uniffi::Record)]
pub struct IncomingCallSignal {
    pub account: String,
    pub device: String,
    pub name: String,
    pub call_id: String,
    pub signal: DirectSignal,
}

pub(super) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.encode_utf16().count() <= 128 && !id.chars().any(char::is_control)
}

pub(super) fn valid_sdp(sdp: &str) -> bool {
    sdp.lines().next() == Some("v=0") && !sdp.contains('\0')
}

fn frame(bytes: &[u8]) -> Option<Value> {
    if bytes.len() > MAX_BYTES {
        return None;
    }
    serde_json::from_slice(bytes).ok()
}

impl DirectSignal {
    #[cfg(test)]
    fn decode(bytes: &[u8]) -> Option<(String, Self)> {
        Self::parse(frame(bytes)?)
    }

    fn parse(raw: Value) -> Option<(String, Self)> {
        let id = raw["callId"].as_str()?;
        if !valid_id(id) || raw.get("protocol").is_some() {
            return None;
        }
        let sdp = || {
            raw["sdp"]
                .as_str()
                .filter(|s| valid_sdp(s))
                .map(str::to_owned)
        };
        let signal = match raw["kind"].as_str()? {
            "offer" if raw["name"].is_string() => Self::Offer {
                sdp: sdp()?,
                video: raw["video"].as_bool()?,
                acknowledge: raw["acknowledgeRing"] == true,
                select_before_media: raw["selectBeforeMedia"] == true,
                whiteboard: raw["whiteboardStream"] == 2,
            },
            "answer" => Self::Answer {
                sdp: sdp()?,
                whiteboard: raw["whiteboardStream"] == 2,
            },
            "ringing" => match raw.get("pickup") {
                None => Self::Ringing,
                Some(value) if value == "request" => Self::Request,
                Some(value) if value == "grant" => Self::Grant,
                _ => return None,
            },
            "bye" => match raw["reason"].as_str()? {
                "hangup" if raw["answeredElsewhere"] == true => Self::Elsewhere,
                "hangup" => Self::Hangup,
                "decline" => Self::Decline,
                "busy" => Self::Busy,
                "failed" => Self::Failed,
                _ => return None,
            },
            _ => return None,
        };
        Some((id.to_owned(), signal))
    }

    fn encode(&self, id: &str, name: &str) -> Result<Vec<u8>> {
        if !valid_id(id) {
            return Err(MobileError::InvalidInput);
        }
        let mut raw = match self {
            Self::Offer { sdp, .. } | Self::Answer { sdp, .. }
                if sdp.len() > MAX_BYTES || !valid_sdp(sdp) =>
            {
                return Err(MobileError::InvalidInput);
            }
            Self::Offer {
                sdp,
                video,
                acknowledge,
                select_before_media,
                ..
            } => json!({
                "kind":"offer", "name":name, "sdp":sdp, "video":video,
                "acknowledgeRing":acknowledge, "selectBeforeMedia":select_before_media
            }),
            Self::Answer { sdp, .. } => json!({"kind":"answer","sdp":sdp}),
            Self::Ringing => json!({"kind":"ringing"}),
            Self::Request => json!({"kind":"ringing","pickup":"request"}),
            Self::Grant => json!({"kind":"ringing","pickup":"grant"}),
            Self::Hangup => json!({"kind":"bye","reason":"hangup"}),
            Self::Elsewhere => json!({"kind":"bye","reason":"hangup","answeredElsewhere":true}),
            Self::Busy => json!({"kind":"bye","reason":"busy"}),
            Self::Decline => json!({"kind":"bye","reason":"decline"}),
            Self::Failed => json!({"kind":"bye","reason":"failed"}),
        };
        if matches!(
            self,
            Self::Offer {
                whiteboard: true,
                ..
            } | Self::Answer {
                whiteboard: true,
                ..
            }
        ) {
            raw["whiteboardStream"] = 2.into();
        }
        raw["callId"] = Value::String(id.to_owned());
        let payload = serde_json::to_vec(&raw).map_err(unavailable)?;
        if payload.len() > MAX_BYTES {
            return Err(MobileError::InvalidInput);
        }
        Ok(payload)
    }
}

impl State {
    pub(super) fn call_peers(&self) -> Result<BTreeMap<String, (String, String)>> {
        if self.lan.is_none() {
            return Err(MobileError::Network);
        }
        let own = self.node.account_id();
        Ok(self
            .node
            .cached_peer_snapshot()
            .map_err(unavailable)?
            .into_iter()
            .filter_map(|peer| {
                let account = peer.account_id?;
                (!peer.post_office && account != own && key(&account).is_ok())
                    .then(|| (peer.public.user_id(), (account, peer.name)))
            })
            .collect())
    }

    pub(crate) fn receive_calls(&self, inbox: &mut Inbox) -> Result<()> {
        if self.lan.is_none() {
            return Ok(());
        }
        let page = self
            .node
            .take_call_signals(PAGE, 256 * 1024)
            .map_err(unavailable)?;
        if page.is_empty() {
            return Ok(());
        }
        inbox.more |= page.len() == PAGE;
        // A roster race can discard transient signals, but must not fail
        // the durable inbox refresh or acknowledge a different sender.
        let mut peers = None;
        for signal in page {
            let Some(raw) = frame(&signal.payload) else {
                continue;
            };
            if raw.get("protocol").is_some() {
                if let Some(incoming) = self.incoming_voice(&signal.from, raw, signal.payload.len())
                {
                    inbox.voice_signals.push(incoming);
                }
                continue;
            }
            let peers = peers.get_or_insert_with(|| self.call_peers().unwrap_or_default());
            let Some((account, name)) = peers.get(&signal.from) else {
                continue;
            };
            if let Some((call_id, frame)) = DirectSignal::parse(raw) {
                inbox.call_signals.push(IncomingCallSignal {
                    account: account.clone(),
                    device: signal.from,
                    name: name.clone(),
                    call_id,
                    signal: frame,
                });
            }
        }
        Ok(())
    }
}

// The session actor only reserves a send. Waiting on a remote peer must
// never block lock, disconnect or a competing pickup on the same account.
struct Wait {
    start: tokio::sync::oneshot::Sender<()>,
    result: mpsc::Receiver<Result<()>>,
}

#[derive(uniffi::Object)]
pub struct CallDispatch {
    wait: Mutex<Option<Wait>>,
    live: Arc<Mutex<bool>>,
    task: tokio::task::AbortHandle,
}

#[uniffi::export]
impl CallDispatch {
    pub fn finish(&self) -> Result<()> {
        let wait = self
            .wait
            .lock()
            .map_err(unavailable)?
            .take()
            .ok_or(MobileError::Unavailable)?;
        wait.start.send(()).map_err(unavailable)?;
        wait.result.recv().map_err(unavailable)?
    }

    pub fn cancel(&self) {
        if let Ok(mut live) = self.live.lock() {
            *live = false;
        }
        self.task.abort();
    }
}

impl Drop for CallDispatch {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn call_targets(&self, account: String) -> Result<Vec<String>> {
        key(&account)?;
        self.access(|s, _| {
            if s.contact_excluded(&account)? {
                return Err(MobileError::Unavailable);
            }
            Ok(s.call_peers()?
                .into_iter()
                .filter_map(|(device, (id, _))| (id == account).then_some(device))
                .take(DEVICES)
                .collect())
        })
    }

    pub fn begin_call_signal(
        &self,
        account: String,
        device: String,
        call_id: String,
        signal: DirectSignal,
    ) -> Result<Arc<CallDispatch>> {
        key(&account)?;
        key(&device)?;
        self.access(|s, runtime| {
            if !s
                .call_peers()?
                .get(&device)
                .is_some_and(|(id, _)| id == &account)
            {
                return Err(MobileError::Unavailable);
            }
            let payload = signal.encode(&call_id, &s.name)?;
            s.dispatch_call(runtime, device, payload, None)
        })
    }
}

impl State {
    pub(super) fn dispatch_call(
        &mut self,
        runtime: &Runtime,
        device: String,
        payload: Vec<u8>,
        voice: Option<(mesh_talk_core::eventlog::ConversationId, String)>,
    ) -> Result<Arc<CallDispatch>> {
        let permit = self
            .call_slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| MobileError::Busy)?;
        let participant = self.lan.as_mut().ok_or(MobileError::Network)?;
        let node = self.node.clone();
        let (start, ready) = tokio::sync::oneshot::channel();
        let (send, result) = mpsc::sync_channel(1);
        let live = Arc::new(Mutex::new(true));
        let admission = live.clone();
        let work = runtime.spawn(async move {
            let _permit = permit;
            if !matches!(
                tokio::time::timeout(Duration::from_secs(10), ready).await,
                Ok(Ok(()))
            ) {
                return;
            }
            let delivery = node.send_call_signal_if(&device, &payload, |commit| {
                let retired = || NodeError::Authorization("call send retired".into());
                // Resolve membership again after waiting for the host and dial.
                // Do not hold the cancellation lock across a Core lookup.
                if let Some((group, account)) = &voice
                    && node.group_voice_member(*group, &device)?.as_ref() != Some(account)
                {
                    return Err(retired());
                }
                let active = admission.lock().map_err(|_| retired())?;
                if !*active {
                    return Err(retired());
                }
                commit()
            });
            let outcome = tokio::time::timeout(Duration::from_secs(10), delivery)
                .await
                .map_err(|_| MobileError::Network)
                .and_then(|sent| sent.map_err(unavailable));
            let _ = send.try_send(outcome);
        });
        let task = work.abort_handle();
        participant.register_host_task(work);
        Ok(Arc::new(CallDispatch {
            task,
            live,
            wait: Mutex::new(Some(Wait { start, result })),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_signal_shapes_distinguish_pickup_and_other_protocols() {
        for signal in [
            DirectSignal::Ringing,
            DirectSignal::Request,
            DirectSignal::Grant,
            DirectSignal::Answer {
                whiteboard: true,
                sdp: "v=0\r\n".into(),
            },
            DirectSignal::Hangup,
            DirectSignal::Elsewhere,
            DirectSignal::Busy,
            DirectSignal::Decline,
            DirectSignal::Failed,
        ] {
            let bytes = signal.encode("17", "mobile").unwrap();
            assert_eq!(DirectSignal::decode(&bytes).unwrap().1, signal);
        }
        let desktop = json!({"kind":"offer", "callId":"42", "name":"another display hint",
            "sdp":"v=0\r\n", "video":true, "whiteboardStream":2, "acknowledgeRing":true,
            "selectBeforeMedia":true});
        assert!(matches!(
            DirectSignal::decode(desktop.to_string().as_bytes()),
            Some((
                _,
                DirectSignal::Offer {
                    video: true,
                    acknowledge: true,
                    select_before_media: true,
                    whiteboard: true,
                    ..
                }
            ))
        ));
        for stream in [Value::Null, json!(1), json!(3), json!("2"), json!(true)] {
            let answer =
                json!({"kind":"answer", "callId":"42", "sdp":"v=0", "whiteboardStream":stream});
            let (_, reply) = DirectSignal::decode(answer.to_string().as_bytes()).unwrap();
            assert!(matches!(
                reply,
                DirectSignal::Answer {
                    whiteboard: false,
                    ..
                }
            ));
            let encoded = reply.encode("42", "Peer").unwrap();
            assert!(
                serde_json::from_slice::<Value>(&encoded)
                    .unwrap()
                    .get("whiteboardStream")
                    .is_none()
            );
        }
        for raw in [
            json!({"kind":"offer", "callId":"42", "video":true, "name":"A"}),
            json!({"kind":"answer","callId":"42","sdp":"invalid"}),
            json!({"kind":"ringing","callId":"42","protocol":"group"}),
            json!({"kind":"ringing","callId":"42","pickup":"pickup"}),
            json!({"kind":"bye","callId":"42","reason":"accepted"}),
            json!({"kind":"ringing","callId":"a".repeat(129)}),
        ] {
            assert!(DirectSignal::decode(raw.to_string().as_bytes()).is_none());
        }
        assert!(DirectSignal::decode(&vec![0; MAX_BYTES + 1]).is_none());
    }
}
