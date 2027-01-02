//! The existing inbox delivers authenticated controls here. The room
//! owns at most seven subscriptions and one outbound publication.
use super::*;
use tokio::{
    sync::Semaphore,
    task::JoinSet,
    time::{Instant as Deadline, sleep_until, timeout},
};

const EXPIRE: Duration = Duration::from_secs(6);
const RENEW: Duration = Duration::from_secs(20 * 60);
const CONTROL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", rename_all_fields = "camelCase")]
pub(super) enum Control {
    Want {
        receiver_key: String,
        hosts: Vec<String>,
        #[serde(default)]
        retry: bool,
        #[serde(default)]
        degraded: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
    },
    Receive {
        stream: String,
        generation: u64,
        ticket: String,
        #[serde(flatten)]
        keys: WrappedTrack,
    },
    Allocate {
        stream: String,
    },
    Unavailable {
        stream: String,
    },
}

impl Control {
    pub(super) fn valid(&self, from: &str) -> bool {
        let point = |key: &str| {
            key.len() == 130
                && key.starts_with("04")
                && key
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        };
        let source = |stream: &str| {
            stream.split_once('.').is_some_and(|(device, nonce)| {
                device == from
                    && uuid::Uuid::parse_str(nonce)
                        .is_ok_and(|v| v.get_version_num() == 4 && v.to_string() == nonce)
            })
        };
        match self {
            Self::Want {
                receiver_key,
                hosts,
                ..
            } => point(receiver_key) && valid_devices(hosts, DISTRIBUTED_CAPACITY),
            Self::Receive {
                stream,
                generation,
                ticket,
                keys,
            } => {
                source(stream)
                    && (1..=9_007_199_254_740_991).contains(generation)
                    && !ticket.is_empty()
                    && ticket.len() <= 2048
                    && point(&keys.sender_key)
                    && point(&keys.public_key)
                    && keys.wrapped_key.len() == 80
            }
            Self::Allocate { stream } => source(stream),
            Self::Unavailable { .. } => false,
        }
    }
}

struct Session {
    site: Arc<Admission>,
    node: Arc<Node>,
    epoch: Arc<Epoch>,
    sessions: JoinSet<()>,
    permits: Arc<Semaphore>,
    receiver: TrackReceiver,
    wants: BTreeMap<String, String>,
    latest: BTreeMap<String, u64>,
    rebuild: Option<Deadline>,
    ready: Deadline,
    fallback: bool,
}

pub(super) async fn serve(
    site: Arc<Admission>,
    mut roster: watch::Receiver<Active>,
    mut inbox: mpsc::Receiver<Incoming>,
    permits: Arc<Semaphore>,
) {
    let mut generation = 0u64;
    while roster.changed().await.is_ok() {
        let current = roster.borrow_and_update().clone();
        let Some(epoch) = current.filter(|r| !r.members.is_empty()) else {
            continue;
        };
        let Some(node) = site.node.upgrade() else {
            break;
        };
        let Ok(receiver) = TrackReceiver::new() else {
            break;
        };
        let mut room = Session {
            site: site.clone(),
            node,
            epoch: epoch.clone(),
            sessions: JoinSet::new(),
            permits: permits.clone(),
            receiver,
            wants: BTreeMap::new(),
            latest: BTreeMap::new(),
            rebuild: None,
            ready: Deadline::now(),
            fallback: false,
        };
        let mut permit = epoch.permit.clone();
        tokio::select! {
            biased;
            _ = permit.changed() => (),
            _ = room.run(&mut inbox, &mut generation) => (),
        }
    }
}

impl Session {
    fn send(&mut self, device: &str, control: &Control) {
        if self.sessions.len() >= 16 || !self.epoch.includes(device) {
            return;
        }
        let payload =
            serde_json::json!({"protocol":DISTRIBUTED,"kind":"track","group":self.site.group,
            "meeting":self.site.meeting,"control":control})
            .to_string();
        if payload.len() > MAX_PACKET {
            return;
        }
        let device = device.to_owned();
        let epoch = self.epoch.clone();
        let node = self.node.clone();
        let group = self.site.channel;
        let permits = self.permits.clone();
        self.sessions.spawn(async move {
            let Ok(_slot) = permits.acquire_owned().await else {
                return;
            };
            let deliver = node.send_call_signal_if(&device, payload.as_bytes(), |commit| {
                if !epoch.active()
                    || node.group_voice_member(group, &device)?.as_ref()
                        != epoch.members.get(&device)
                {
                    return Err(NodeError::Authorization("meeting retired".into()));
                }
                commit()
            });
            let _ = timeout(CONTROL_TIMEOUT, deliver).await;
        });
    }

    fn want(&mut self, from: &str) {
        if let Ok(receiver_key) = self.receiver.public_key() {
            let generation = self.latest.get(from).copied();
            self.send(
                from,
                &Control::Want {
                    receiver_key,
                    hosts: Vec::new(),
                    retry: generation.is_some(),
                    degraded: false,
                    generation,
                },
            );
        }
    }

    fn schedule(&mut self) {
        self.rebuild
            .get_or_insert_with(|| (Deadline::now() + Duration::from_millis(180)).max(self.ready));
    }

    fn request(
        &mut self,
        device: &str,
        receiver: String,
        retry: bool,
        degraded: bool,
        generation: Option<u64>,
    ) {
        let same = self.wants.get(device) == Some(&receiver);
        let cached = self
            .epoch
            .publication
            .lock()
            .ok()
            .and_then(|p| p.as_ref()?.grants.get(device).cloned());
        if same
            && let Some(
                c @ Control::Receive {
                    generation: sent, ..
                },
            ) = cached
        {
            if !retry || degraded || generation.is_some_and(|n| n < sent) {
                self.send(device, &c);
                return;
            }
            self.fallback = !self.fallback;
        }
        self.wants.insert(device.to_owned(), receiver);
        self.schedule();
    }

    async fn run(&mut self, inbox: &mut mpsc::Receiver<Incoming>, generation: &mut u64) {
        let mut health = Deadline::now();
        let mut renew = health + RENEW;
        while self.epoch.active() {
            tokio::select! {
                _ = self.sessions.join_next(), if !self.sessions.is_empty() => (),
                _ = sleep_until(health) => {
                    health = Deadline::now() + EXPIRE;
                    let need = {
                        let Ok(output) = self.epoch.output.lock() else {return};
                        self.epoch.members.keys().filter(|id| !output.get(*id).is_some_and(|o| o.audio.audible()))
                            .cloned().collect::<Vec<_>>()
                    };
                    for id in need { self.want(&id); }
                },
                _ = sleep_until(self.rebuild.unwrap_or(renew)) => {
                    renew = Deadline::now() + RENEW;
                    self.rebuild = None;
                    if !self.wants.is_empty() {
                        *generation += 1;
                        if self.publish(*generation).await.is_err() {
                            self.fallback = true;
                            self.rebuild = Some(Deadline::now()+EXPIRE);
                        }
                        self.ready = Deadline::now() + Duration::from_secs(1);
                    }
                }
                incoming = inbox.recv() => {
                    let Some((epoch, from, control)) = incoming else {return};
                    if !epoch.ptr_eq(&Arc::downgrade(&self.epoch)) || !self.epoch.includes(&from) {continue;}
                    match control {
                        Control::Want{receiver_key,retry,degraded,generation,..} => {
                            self.request(&from,receiver_key,retry,degraded,generation);
                        }
                        Control::Receive{stream,generation,ticket,keys} => {
                            if self.latest.get(&from).is_none_or(|n| generation > *n) {
                                let _ = self.subscribe(from,stream,generation,ticket,keys).await;
                            }
                        }
                        // This phone offers no relay slot for another publisher.
                        Control::Allocate{stream} => self.send(&from,&Control::Unavailable{stream}),
                        Control::Unavailable{..} => (),
                    }
                }
            }
        }
    }

    fn scope(&self, stream: String) -> ConferenceScope {
        ConferenceScope {
            group: self.site.channel,
            meeting: self.site.meeting.clone(),
            stream,
        }
    }

    fn context(&self, stream: &str) -> TrackScope {
        TrackScope::new(&self.site.group, &self.site.meeting, stream)
    }

    async fn publish(&mut self, generation: u64) -> Result<()> {
        let stream = format!("{}.{}", self.site.device, uuid::Uuid::new_v4());
        let scope = self.scope(stream.clone());
        let publisher = TrackPublisher::new(self.context(&stream)).map_err(unavailable)?;
        let grants = self
            .wants
            .iter()
            .filter_map(|(device, receiver)| {
                publisher
                    .grant(device, receiver)
                    .ok()
                    .map(|keys| (device.clone(), keys))
            })
            .collect::<BTreeMap<_, _>>();
        self.wants.retain(|device, _| grants.contains_key(device));
        if grants.is_empty() {
            return Ok(());
        }
        let mut selected = self.site.device.clone();
        if !self.fallback
            && let Some(office) = &self.site.office
            && self
                .node
                .conference_office_available(scope.group, office)
                .await
        {
            selected.clone_from(office);
        }
        let host = ConferenceHost {
            host: selected,
            listeners: grants.keys().cloned().collect(),
            upstream: None,
        };
        let tickets = timeout(
            CONTROL_TIMEOUT,
            self.node
                .open_conference(scope.clone(), host, self.epoch.permit.clone()),
        )
        .await
        .map_err(unavailable)?
        .map_err(unavailable)?;
        let grant = self.node.connect_conference(
            scope.clone(),
            &tickets.publisher,
            ConferenceMode::Publish,
            self.epoch.permit.clone(),
            |_, _, _| {},
        );
        let Ok(Ok(handle)) = timeout(CONTROL_TIMEOUT, grant).await else {
            self.node
                .close_conference(scope.group, &scope.meeting, Some(&stream));
            return Err(MobileError::Network);
        };
        let messages = grants
            .into_iter()
            .filter_map(|(device, keys)| {
                let ticket = tickets.subscribers.get(&device)?.clone();
                Some((
                    device,
                    Control::Receive {
                        stream: stream.clone(),
                        generation,
                        ticket,
                        keys,
                    },
                ))
            })
            .collect::<BTreeMap<_, _>>();
        let old = self
            .epoch
            .publication
            .lock()
            .map_err(unavailable)?
            .replace(Publication {
                handle,
                scope,
                publisher,
                next: 0,
                grants: messages.clone(),
            });
        if let Some(old) = old {
            self.node.close_conference(
                old.scope.group,
                &old.scope.meeting,
                Some(&old.scope.stream),
            );
        }
        for (id, frame) in messages {
            self.send(&id, &frame);
        }
        Ok(())
    }

    async fn subscribe(
        &mut self,
        device: String,
        stream: String,
        generation: u64,
        ticket: String,
        keys: WrappedTrack,
    ) -> Result<()> {
        let decoder = self
            .receiver
            .accept(self.context(&stream), &self.site.device, &keys)
            .map_err(unavailable)?;
        let source = device.clone();
        let active = Arc::downgrade(&self.epoch);
        let receive = move |id: &str, n: u64, wire: &[u8]| {
            let Some(epoch) = active.upgrade().filter(|e| e.active()) else {
                return;
            };
            let Ok(n) = u32::try_from(n) else { return };
            let Ok(frame) = decoder.open(n, wire) else {
                return;
            };
            let Ok(mut states) = epoch.output.try_lock() else {
                return;
            };
            if let Some(output) = states.get_mut(&source).filter(|o| o.handle == id) {
                output.audio.push(n, frame);
            }
        };
        let connect = self.node.connect_conference(
            self.scope(stream),
            &ticket,
            ConferenceMode::Subscribe,
            self.epoch.permit.clone(),
            receive,
        );
        let handle = timeout(CONTROL_TIMEOUT, connect)
            .await
            .map_err(unavailable)?
            .map_err(unavailable)?;
        self.latest.insert(device.clone(), generation);
        let old = self.epoch.output.lock().map_err(unavailable)?.insert(
            device,
            Output {
                handle,
                audio: pcm::Playout::default(),
            },
        );
        if let Some(old) = old {
            self.node.disconnect_conference(&old.handle);
        }
        Ok(())
    }
}
