//! Authenticated group meeting controls. The sending device comes from Core,
//! never a roster entry or a self-reported identity inside the JSON.
mod conference;
use super::*;
use crate::MobileSession;
pub use conference::MobileConference;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, sync::Arc};

const DISTRIBUTED: &str = "group-voice-3";
const DISTRIBUTED_CAPACITY: usize = 8;
const PROTOCOL: &str = "group-voice-1";
const MAX_PACKET: usize = 32768;
const MAX_TARGETS: usize = 64;
const CAPACITY: usize = 4;

#[derive(PartialEq, Serialize, Deserialize, uniffi::Enum)]
#[cfg_attr(test, derive(Debug))]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum VoiceSignal {
    Announce,
    Join,
    Ready {
        revision: u64,
    },
    Roster {
        revision: u64,
        devices: Vec<String>,
    },
    Introduce {
        devices: Vec<String>,
    },
    Offer {
        connection: String,
        revision: u64,
        sdp: String,
        #[serde(default)]
        recovery: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        replaces: Option<String>,
    },
    Answer {
        connection: String,
        revision: u64,
        sdp: String,
        #[serde(default)]
        recovery: bool,
    },
    Repair {
        connection: String,
        revision: u64,
    },
    Leave,
    End,
}

#[derive(uniffi::Record)]
pub struct IncomingVoiceSignal {
    pub distributed: bool,
    pub group: String,
    pub meeting: String,
    pub device: String,
    pub account: String,
    pub signal: VoiceSignal,
}

#[derive(Serialize, Deserialize)]
struct VoicePacket {
    protocol: String,
    group: String,
    meeting: String,
    #[serde(flatten)]
    signal: VoiceSignal,
}

fn audio_only(sdp: &str) -> bool {
    let mut media = sdp
        .split(['\r', '\n'])
        .filter(|line| line.starts_with("m="));
    calls::valid_sdp(sdp)
        && media
            .next()
            .is_some_and(|line| line.starts_with("m=audio "))
        && media.next().is_none()
}

fn valid_devices(devices: &[String], limit: usize) -> bool {
    devices.len() <= limit
        && devices.iter().all(|id| key(id).is_ok())
        && devices.iter().collect::<BTreeSet<_>>().len() == devices.len()
}

impl VoiceSignal {
    fn valid(&self, distributed: bool) -> bool {
        if distributed
            && matches!(
                self,
                Self::Offer { .. } | Self::Answer { .. } | Self::Repair { .. }
            )
        {
            return false;
        }
        let capacity = if distributed {
            DISTRIBUTED_CAPACITY
        } else {
            CAPACITY
        };
        let revision_ok = |number: &u64| (1..=9_007_199_254_740_991).contains(number);
        match self {
            Self::Offer {
                revision,
                connection,
                sdp,
                recovery,
                replaces,
            } => {
                revision_ok(revision)
                    && calls::valid_id(connection)
                    && audio_only(sdp)
                    && replaces
                        .as_ref()
                        .is_none_or(|old| *recovery && calls::valid_id(old) && old != connection)
            }
            Self::Answer {
                revision,
                connection,
                sdp,
                ..
            } => revision_ok(revision) && calls::valid_id(connection) && audio_only(sdp),
            Self::Repair {
                revision,
                connection,
            } => revision_ok(revision) && calls::valid_id(connection),
            Self::Roster { revision, devices } => {
                revision_ok(revision) && !devices.is_empty() && valid_devices(devices, capacity)
            }
            Self::Introduce { devices } => valid_devices(devices, MAX_TARGETS),
            Self::Ready { revision } => revision_ok(revision),
            Self::Announce | Self::Join | Self::End | Self::Leave => true,
        }
    }
}

impl VoicePacket {
    fn new(group: String, meeting: String, signal: VoiceSignal) -> Self {
        Self {
            protocol: PROTOCOL.into(),
            group,
            meeting,
            signal,
        }
    }

    fn valid(&self) -> bool {
        matches!(self.protocol.as_str(), PROTOCOL | DISTRIBUTED)
            && groups::channel(&self.group).is_ok()
            && calls::valid_id(&self.meeting)
            && self.signal.valid(self.protocol == DISTRIBUTED)
    }

    fn encode(&self) -> Result<Vec<u8>> {
        if !self.valid() {
            return Err(MobileError::InvalidInput);
        }
        let bytes = serde_json::to_vec(self).map_err(unavailable)?;
        if bytes.len() > MAX_PACKET {
            return Err(MobileError::InvalidInput);
        }
        Ok(bytes)
    }

    #[cfg(test)]
    fn decode(bytes: &[u8]) -> Option<Self> {
        Self::parse(serde_json::from_slice(bytes).ok()?, bytes.len())
    }

    fn parse(raw: serde_json::Value, bytes: usize) -> Option<Self> {
        // A probe is a parallel trial. Treating one as a repair would
        // replace working audio without a negotiated route decision.
        if bytes > MAX_PACKET
            || !matches!(raw["protocol"].as_str(), Some(PROTOCOL | DISTRIBUTED))
            || raw.get("callId").is_some()
            || raw.get("probe").is_some()
        {
            return None;
        }
        let packet: Self = serde_json::from_value(raw).ok()?;
        packet.valid().then_some(packet)
    }
}

impl State {
    fn voice_device(&self, group: &str, device: &str) -> Result<Option<String>> {
        key(device)?;
        if self.lan.is_none() {
            return Err(MobileError::Network);
        }
        let id = self.active_group(group)?;
        self.node
            .group_voice_member(id, device)
            .map_err(unavailable)
    }

    pub(super) fn incoming_voice(
        &self,
        device: &str,
        raw: serde_json::Value,
        bytes: usize,
    ) -> Option<IncomingVoiceSignal> {
        if raw["protocol"] == DISTRIBUTED && raw["kind"] == "track" {
            if bytes <= MAX_PACKET
                && let Some(room) = self.conference.upgrade()
            {
                room.ingest(device, raw);
            }
            return None;
        }
        let packet = VoicePacket::parse(raw, bytes)?;
        let account = self.voice_device(&packet.group, device).ok()??;
        if account == self.node.account_id() {
            return None;
        }
        Some(IncomingVoiceSignal {
            distributed: packet.protocol == DISTRIBUTED,
            group: packet.group,
            meeting: packet.meeting,
            device: device.to_owned(),
            account,
            signal: packet.signal,
        })
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn voice_targets(&self, group: String) -> Result<Vec<String>> {
        self.access(|s, _| {
            let id = s.active_group(&group)?;
            let (members, _) = s
                .node
                .channel_member_account_sets(id)
                .map_err(unavailable)?;
            let mut devices = Vec::new();
            // Only examine devices bound to known members. The last check
            // also requires a current signed proof and accepted membership.
            for (device, (known, _)) in s
                .call_peers()?
                .into_iter()
                .filter(|(_, (account, _))| members.contains(account))
                .take(MAX_TARGETS * 2)
            {
                if s.node
                    .group_voice_member(id, &device)
                    .map_err(unavailable)?
                    .as_ref()
                    == Some(&known)
                {
                    devices.push(device);
                    if devices.len() == MAX_TARGETS {
                        break;
                    }
                }
            }
            Ok(devices)
        })
    }

    pub fn voice_member(&self, group: String, device: String) -> Result<Option<String>> {
        self.access(|s, _| s.voice_device(&group, &device))
    }

    pub fn begin_voice_signal(
        &self,
        group: String,
        meeting: String,
        device: String,
        signal: VoiceSignal,
    ) -> Result<Arc<CallDispatch>> {
        self.dispatch_voice(device, VoicePacket::new(group, meeting, signal))
    }

    pub fn begin_distributed_signal(
        &self,
        group: String,
        meeting: String,
        device: String,
        signal: VoiceSignal,
    ) -> Result<Arc<CallDispatch>> {
        let mut message = VoicePacket::new(group, meeting, signal);
        message.protocol = DISTRIBUTED.into();
        self.dispatch_voice(device, message)
    }
}

impl MobileSession {
    fn dispatch_voice(&self, device: String, message: VoicePacket) -> Result<Arc<CallDispatch>> {
        key(&device)?;
        let payload = message.encode()?;
        self.access(|s, runtime| {
            let id = s.active_group(&message.group)?;
            if message.protocol == DISTRIBUTED && !s.offices.call_signals {
                return Err(MobileError::Unavailable);
            }
            let account = s
                .node
                .group_voice_member(id, &device)
                .map_err(unavailable)?
                .filter(|account| *account != s.node.account_id())
                .ok_or(MobileError::Unavailable)?;
            s.dispatch_call(runtime, device, payload, Some((id, account)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn distributed_rosters_remain_in_their_own_protocol() {
        let mut envelope = VoicePacket::new(
            "1".repeat(64),
            "meeting".into(),
            VoiceSignal::Roster {
                revision: 2,
                devices: (0..8).map(|i| format!("{i:032x}")).collect(),
            },
        );
        assert!(envelope.encode().is_err());
        envelope.protocol = DISTRIBUTED.into();
        assert!(VoicePacket::decode(&envelope.encode().unwrap()).is_some());
        if let VoiceSignal::Roster { devices, .. } = &mut envelope.signal {
            devices.push("9".repeat(32));
        }
        assert!(envelope.encode().is_err());
        envelope.signal = VoiceSignal::Repair {
            revision: 1,
            connection: "a".into(),
        };
        assert!(envelope.encode().is_err());
    }

    #[test]
    fn desktop_voice_envelopes_have_one_audio_track_and_a_bounded_unique_roster() {
        let group = "1".repeat(64);
        let meeting = "meeting-7";
        let offer = json!({
            "protocol":"group-voice-1","group":group, "meeting":meeting,
            "kind":"offer","connection":"audio-a","revision":1,
            "sdp":"v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n","recovery":true,"adaptive":true
        });
        let envelope = VoicePacket::decode(offer.to_string().as_bytes()).unwrap();
        assert!(matches!(
            envelope.signal,
            VoiceSignal::Offer {
                recovery: true,
                revision: 1,
                ..
            }
        ));
        let data = envelope.encode().unwrap();
        let actual: serde_json::Value = serde_json::from_slice(&data).unwrap();
        assert_eq!(actual["kind"], "offer");
        assert_eq!(actual["protocol"], "group-voice-1");
        assert_eq!(actual["meeting"], meeting);
        assert!(actual.get("adaptive").is_none());
        assert!(actual.get("replaces").is_none());

        for (name, value) in [
            ("protocol", json!("group-voice-3")),
            ("probe", json!("turn")),
            ("callId", json!("direct")),
            ("revision", json!(0)),
            ("revision", json!(9007199254740992u64)),
            ("meeting", json!("")),
            ("group", json!("not-a-group")),
            ("connection", json!("\n")),
            ("sdp", json!("v=0\r\nm=video 9 foo 90\r\n")),
            (
                "sdp",
                json!("v=0\r\nm=audio 9 name 0\r\nm=application 9 foo 1"),
            ),
            ("replaces", json!("audio-a")),
        ] {
            let mut bad = offer.clone();
            bad[name] = value;
            assert!(
                VoicePacket::decode(bad.to_string().as_bytes()).is_none(),
                "{name}"
            );
        }
        let roster = |devices: Vec<String>| {
            VoicePacket::new(
                group.clone(),
                meeting.into(),
                VoiceSignal::Roster {
                    devices,
                    revision: 4,
                },
            )
            .encode()
        };
        let devices = (1..=5).map(|id| format!("{id:032x}")).collect::<Vec<_>>();
        assert!(roster(devices[..4].to_vec()).is_ok());
        assert!(roster(devices.clone()).is_err());
        assert!(roster(vec![devices[0].clone(), devices[0].clone()]).is_err());
        assert!(roster(vec!["bad".into()]).is_err());
        assert!(VoicePacket::decode(&[0; 32769]).is_none());
    }
}
