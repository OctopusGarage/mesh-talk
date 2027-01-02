//! Native endpoint for the desktop distributed meeting format. A roster
//! revision owns all of its capabilities, keys and bounded playback queues.
use super::*;
use mesh_talk_core::{
    eventlog::ConversationId,
    node::{ConferenceHost, ConferenceMode, ConferenceScope, Node},
};
use mesh_talk_protocol::group_voice::{TrackPublisher, TrackReceiver, TrackScope, WrappedTrack};
use std::{
    sync::{Mutex, Weak},
    time::Duration,
};
use tokio::sync::{mpsc, watch};
mod pcm;
mod tracks;
use tracks::Control;

struct Publication {
    handle: String,
    scope: ConferenceScope,
    publisher: TrackPublisher,
    next: u32,
    grants: BTreeMap<String, Control>,
}

#[derive(Default)]
struct Output {
    handle: String,
    audio: pcm::Playout,
}

struct Epoch {
    members: BTreeMap<String, String>,
    permit: watch::Receiver<()>,
    publication: Mutex<Option<Publication>>,
    output: Mutex<BTreeMap<String, Output>>,
}

impl Epoch {
    fn active(&self) -> bool {
        matches!(self.permit.has_changed(), Ok(false))
    }
    fn includes(&self, device: &str) -> bool {
        self.active() && self.members.contains_key(device)
    }
}

struct Admission {
    group: String,
    meeting: String,
    channel: ConversationId,
    device: String,
    node: Weak<Node>,
    office: Option<String>,
}

type Active = Option<Arc<Epoch>>;
type Incoming = (Weak<Epoch>, String, Control);

#[derive(Default)]
struct Lease {
    revision: u64,
    permit: Option<watch::Sender<()>>,
}

#[derive(uniffi::Object)]
pub struct MobileConference {
    site: Arc<Admission>,
    live: Mutex<Option<Lease>>,
    task: tokio::task::AbortHandle,
    roster: watch::Sender<Active>,
    inbox: mpsc::Sender<Incoming>,
}

impl State {
    pub(crate) fn retire_conference(&mut self) {
        if let Some(room) = std::mem::take(&mut self.conference).upgrade() {
            room.stop();
        }
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn begin_conference(
        &self,
        group: String,
        meeting: String,
    ) -> Result<Arc<MobileConference>> {
        if !calls::valid_id(&meeting) || meeting.len() > 128 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, runtime| {
            let channel = s.active_group(&group)?;
            if s.lan.is_none()
                || !s.offices.call_signals
                || !s.node.conference_member_available(channel)
            {
                return Err(MobileError::Unavailable);
            }
            s.retire_conference();
            let site = Arc::new(Admission {
                device: s.node.user_id(),
                node: Arc::downgrade(&s.node),
                channel,
                group,
                meeting,
                office: s.offices.conference_host.clone(),
            });
            let (inbox, messages) = mpsc::channel(32);
            let (roster, updates) = watch::channel(None);
            let job = runtime.spawn(tracks::serve(
                site.clone(),
                updates,
                messages,
                s.call_slots.clone(),
            ));
            let room = Arc::new(MobileConference {
                site,
                live: Mutex::new(Some(Lease::default())),
                task: job.abort_handle(),
                roster,
                inbox,
            });
            s.lan
                .as_mut()
                .ok_or(MobileError::Network)?
                .register_host_task(job);
            s.conference = Arc::downgrade(&room);
            Ok(room)
        })
    }
}

impl MobileConference {
    pub(super) fn ingest(&self, device: &str, raw: serde_json::Value) {
        if raw["group"] != self.site.group
            || raw["meeting"] != self.site.meeting
            || raw.get("callId").is_some()
            || raw["control"].get("secret").is_some()
        {
            return;
        }
        let Some(epoch) = self.roster.borrow().clone().filter(|e| e.includes(device)) else {
            return;
        };
        if let Ok(control) = serde_json::from_value::<Control>(raw["control"].clone())
            && control.valid(device)
        {
            let _ = self
                .inbox
                .try_send((Arc::downgrade(&epoch), device.to_string(), control));
        }
    }

    fn epoch(&self) -> Result<Active> {
        let epoch = self.roster.borrow().clone().filter(|epoch| epoch.active());
        if epoch.is_none() && self.live.lock().map_err(unavailable)?.is_none() {
            return Err(MobileError::Unavailable);
        }
        Ok(epoch)
    }

    #[cfg(test)]
    pub(crate) fn set_roster(&self, devices: Vec<String>) -> Result<()> {
        self.activate_roster(self.revise_roster()?, devices)
            .map(|_| ())
    }

    fn verify(&self, devices: Vec<String>) -> Result<BTreeMap<String, String>> {
        if !devices.contains(&self.site.device) || !valid_devices(&devices, DISTRIBUTED_CAPACITY) {
            return Err(MobileError::InvalidInput);
        }
        let node = self.site.node.upgrade().ok_or(MobileError::Unavailable)?;
        let mut roster = BTreeMap::new();
        let mut seen = BTreeSet::new();
        for device in devices {
            let account = node
                .group_voice_member(self.site.channel, &device)
                .map_err(unavailable)?
                .ok_or(MobileError::Unavailable)?;
            if !seen.insert(account.clone()) {
                return Err(MobileError::InvalidInput);
            }
            if device != self.site.device {
                roster.insert(device, account);
            }
        }
        Ok(roster)
    }
}

#[uniffi::export]
impl MobileConference {
    /// Revoke before the UI queues any membership reads. A delayed
    /// activation cannot restore a removed listener or reuse its controls.
    pub fn revise_roster(&self) -> Result<u64> {
        let mut state = self.live.lock().map_err(unavailable)?;
        let lease = state.as_mut().ok_or(MobileError::Unavailable)?;
        lease.permit.take();
        self.roster.send_replace(None);
        lease.revision = lease
            .revision
            .checked_add(1)
            .ok_or(MobileError::Unavailable)?;
        Ok(lease.revision)
    }

    pub fn activate_roster(&self, revision: u64, devices: Vec<String>) -> Result<bool> {
        let members = self.verify(devices);
        let mut state = self.live.lock().map_err(unavailable)?;
        let lease = state.as_mut().ok_or(MobileError::Unavailable)?;
        if revision == 0 || lease.revision != revision || lease.permit.is_some() {
            return Ok(false);
        }
        let members = members?;
        let (sender, permit) = watch::channel(());
        lease.permit = Some(sender);
        self.roster.send_replace(Some(Arc::new(Epoch {
            members,
            permit,
            publication: Mutex::new(None),
            output: Mutex::new(BTreeMap::new()),
        })));
        Ok(true)
    }

    /// Exactly 20 ms of signed little-endian mono PCM. The audio thread
    /// performs one encode and one nonblocking UDP write per publication.
    pub fn capture(&self, pcm: Vec<u8>) -> Result<()> {
        let audio = pcm::input(&pcm).ok_or(MobileError::InvalidInput)?;
        let Some(epoch) = self.epoch()? else {
            return Ok(());
        };
        let node = self.site.node.upgrade().ok_or(MobileError::Unavailable)?;
        let Ok(mut publishing) = epoch.publication.try_lock() else {
            return Ok(());
        };
        let Some(track) = publishing.as_mut() else {
            return Ok(());
        };
        let n = track.next;
        track.next = n.checked_add(1).ok_or(MobileError::Unavailable)?;
        let wire = track.publisher.seal(n, &audio).map_err(unavailable)?;
        if epoch.active() {
            // Drop a late frame under pressure. The subscriber asks for
            // a fresh binding on sustained loss.
            let _ = node.send_conference(&track.handle, n.into(), &wire);
        }
        Ok(())
    }

    pub fn playback(&self) -> Result<Vec<u8>> {
        let silence = || vec![0; pcm::SAMPLES * 2];
        let Some(epoch) = self.epoch()? else {
            return Ok(silence());
        };
        let mut mix = [0i32; pcm::SAMPLES];
        if let Ok(mut tracks) = epoch.output.try_lock() {
            for out in tracks.values_mut() {
                out.audio.play(&mut mix);
            }
        }
        Ok(if epoch.active() {
            pcm::output(mix)
        } else {
            silence()
        })
    }

    pub fn audible(&self) -> Result<Vec<String>> {
        let Some(epoch) = self.epoch()? else {
            return Ok(vec![]);
        };
        let speakers = epoch.output.lock().map_err(unavailable)?;
        Ok(speakers
            .iter()
            .filter(|(_, o)| o.audio.audible())
            .map(|(id, _)| id.clone())
            .collect())
    }

    pub fn stop(&self) {
        if let Ok(mut lease) = self.live.lock() {
            lease.take();
            self.roster.send_replace(None);
            self.task.abort();
        }
    }
}

impl Drop for MobileConference {
    fn drop(&mut self) {
        self.stop();
    }
}
