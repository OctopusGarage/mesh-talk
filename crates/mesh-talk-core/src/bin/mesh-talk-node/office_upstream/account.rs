//! Account discovery owns an inventory stream and one writer for scoped mail.
#[path = "announcements.rs"]
mod announcements;
use super::{
    DISCOVER, IO_TIMEOUT, MailSocket, Office, OfficeIngress, OfficeUpstream, PhoneGate, Remote,
    fixed_hex, invalid, stopped,
};
use crate::service_output::live::{Stage, Upstream, count, note};
use futures_util::{SinkExt, StreamExt};
use mesh_talk_core::{
    eventlog::ConversationId,
    postoffice::{
        IndexedPostOffice,
        live::{Arrival, Outlet},
        office_ingress::MAX_ACCOUNT_ROUTES,
    },
};
use mesh_talk_protocol::mailbox::{RelayMailbox, watch::MailboxWatchToken};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashSet},
    future::pending,
    io,
    ops::Bound::{Excluded, Unbounded},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    sync::{Notify, mpsc, watch},
    time::{Instant, sleep, sleep_until, timeout},
};
use tokio_tungstenite::tungstenite::Message;

pub(super) const CONTROL: [u8; 32] = {
    let mut id = [0; 32];
    id[0] = b'M';
    id[1] = b'T';
    id[2] = b'F';
    id[3] = b'3';
    id
};
const MAX_DENIALS: usize = 256;
const RECOVER: Duration = Duration::from_secs(30);
const RETRY: Duration = Duration::from_secs(5);
const COALESCE: Duration = Duration::from_millis(150);

// Socket reconnects have their own backoff. A failed HTTPS inventory must
// not keep probing a disconnected office faster than healthy fallback work.
#[derive(Default)]
struct InventoryBackoff(Duration);

impl InventoryBackoff {
    fn failed(&mut self, connected: bool) -> Duration {
        self.0 = if connected || self.0.is_zero() {
            RETRY
        } else {
            (self.0 * 2).min(RECOVER)
        };
        self.0
    }

    fn reset(&mut self) {
        self.0 = Duration::ZERO;
    }
}

type Mailbox = [u8; 32];

pub(crate) struct AccountUpstream {
    remote: Arc<Remote>,
    control: String,
    registry: OfficeIngress,
    office: Arc<Office>,
    store: IndexedPostOffice,
    publish: bool,
    gate: Option<PhoneGate>,
    federation: Option<mesh_talk_core::postoffice::federation::FederationDirectory>,
}

#[derive(Deserialize)]
struct Inventory {
    network: Option<String>,
    mailboxes: Vec<String>,
    denied: Vec<Denial>,
}

#[derive(Deserialize)]
struct Denial {
    account: String,
    device: String,
    signature: String,
}

#[derive(Default)]
struct Work {
    inbound: bool,
    outbound: bool,
    presence: bool,
}

impl Work {
    fn all(publish: bool) -> Self {
        Self {
            inbound: true,
            outbound: publish,
            presence: true,
        }
    }

    fn any(&self) -> bool {
        self.inbound || self.outbound || self.presence
    }
}

// One non-preemptible custody operation per turn. Return to the owner
// between presence, import and export so a new arrival or denial is seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Turn {
    #[default]
    Presence,
    Import,
    Export,
    Directed,
}

#[derive(Default)]
struct Turns {
    scan: Turn,
    prefer_read: bool,
}

impl Turns {
    fn select(&mut self, work: &Work, live: bool, pushed: bool, expedited: bool) -> Turn {
        if expedited && (live || pushed) {
            // Two directions of one busy conversation share the fast path.
            if pushed && (!live || self.prefer_read) {
                self.prefer_read = false;
                return Turn::Import;
            }
            self.prefer_read = true;
            return Turn::Directed;
        }
        // Rotate the ordinary work even on error. A long import or repeated
        // presence hints must not prevent an export from making progress.
        for _ in 0..3 {
            let candidate = self.scan;
            let (next, pending) = match candidate {
                Turn::Presence => (Turn::Import, work.presence),
                Turn::Import => (Turn::Export, work.inbound),
                Turn::Export => (Turn::Presence, work.outbound),
                Turn::Directed => unreachable!("live mail has its own queue"),
            };
            self.scan = next;
            if pending {
                return candidate;
            }
        }
        Turn::Directed
    }
}

struct Route {
    turns: Turns,
    pending: Work,
    live: std::collections::VecDeque<Arrival>,
    transfer: Option<Arc<OfficeUpstream>>,
    armed: bool,
    restored: bool,
    urgent: bool,
    pushed: bool,
    retry_head: bool,
    stamp: Option<MailboxWatchToken>,
    retry: Instant,
}

impl Route {
    fn pending(&self) -> bool {
        self.pending.any() || (self.armed && !self.live.is_empty())
    }

    // A transport failure must not demote the most recent envelope to
    // the end of a potentially long history scan. Keep only one retry,
    // under the existing per-mailbox deadline and authorization checks.
    fn finish_live(&mut self, result: &io::Result<()>) {
        if !self.retry_head
            && result
                .as_ref()
                .is_err_and(|error| error.kind() != io::ErrorKind::PermissionDenied)
        {
            self.retry_head = true;
        } else {
            self.live.pop_front();
            self.retry_head = false;
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.turns = Turns::default();
        self.pending = Work::default();
        self.live.clear();
        self.retry_head = false;
        self.urgent = false;
        self.pushed = false;
    }
}

#[derive(Default)]
struct Hints {
    reconcile: bool,
    discover: bool,
    connected: bool,
    denied: bool,
    routes: BTreeMap<Mailbox, Work>,
}

#[derive(Default)]
struct Wake {
    outlet: Option<Outlet>,
    directory: Option<mpsc::Sender<String>>,
    broadcasts: Option<watch::Sender<Option<u64>>>,
    hints: Mutex<Hints>,
    changed: Notify,
}

impl Wake {
    fn link(&self, connected: bool) {
        if !connected && let Some(changes) = &self.broadcasts {
            changes.send_replace(None);
        }
        let mut hints = self.hints.lock().expect("upstream wake");
        if !connected && let Some(outlet) = &self.outlet {
            outlet.clear();
        }
        if hints.connected != connected {
            hints.connected = connected;
            hints.reconcile = true;
            self.changed.notify_one();
        }
    }

    fn note(&self, message: &str) -> io::Result<()> {
        if let Some(request) = message.strip_prefix("directory/") {
            if let Some(changes) = &self.broadcasts {
                match request {
                    "ready" => {
                        changes.send_replace(Some(0));
                    }
                    "refresh" => changes.send_modify(|value| {
                        if let Some(v) = value {
                            *v = v.wrapping_add(1);
                        }
                    }),
                    _ => {}
                }
                return Ok(());
            }
            if let Some(queue) = &self.directory
                && request.len() <= 24 * 1024 + 65
            {
                // A missed hint is retried by the next foreground lease.
                let _ = queue.try_send(request.to_owned());
            }
            return Ok(());
        }
        let mut hints = self.hints.lock().expect("upstream wake");
        match message.split_once('/') {
            Some(("mail" | "presence" | "changed", mailbox)) => {
                let id = mailbox_id(mailbox)?;
                if message.starts_with("changed/") {
                    hints.discover = true;
                }
                if hints.routes.len() == MAX_ACCOUNT_ROUTES && !hints.routes.contains_key(&id) {
                    hints.routes.clear();
                    hints.reconcile = true;
                } else {
                    let work = hints.routes.entry(id).or_default();
                    if message.starts_with("presence/") {
                        work.presence = true;
                    } else {
                        work.inbound = true;
                    }
                }
            }
            None if message == "changed" => hints.discover = true,
            _ => return Err(invalid("invalid upstream inventory notification")),
        }
        self.changed.notify_one();
        Ok(())
    }

    fn publish_routes(&self, routes: &BTreeMap<Mailbox, Route>) {
        let Some(outlet) = &self.outlet else { return };
        let hints = self.hints.lock().expect("upstream wake");
        if hints.connected && !hints.denied && !hints.discover && !hints.reconcile {
            outlet.replace(routes.iter().filter_map(|(id, route)| {
                (route.armed && (route.restored || route.transfer.is_some())).then_some(*id)
            }));
        } else {
            outlet.clear();
        }
    }

    fn drain(&self) -> Hints {
        let mut pending = self.hints.lock().expect("upstream wake");
        let taken = std::mem::take(&mut *pending);
        pending.connected = taken.connected;
        pending.denied = taken.denied;
        taken
    }
}

fn mailbox_id(encoded: &str) -> io::Result<Mailbox> {
    let id = fixed_hex(encoded)?;
    if id == CONTROL || !RelayMailbox::is_federated_id(&ConversationId::new(id)) {
        return Err(invalid("invalid mailbox in upstream inventory"));
    }
    Ok(id)
}

impl AccountUpstream {
    pub(super) fn new(
        remote: Arc<Remote>,
        store: IndexedPostOffice,
        office: Arc<Office>,
        publish: bool,
        gate: Option<PhoneGate>,
        federate_presence: bool,
    ) -> io::Result<Self> {
        if !remote.transit && !office.upstream_account_allowed(&remote.account_id, &remote.key) {
            return Err(invalid(
                "account discovery requires a local account grant, bridge grant and pinned revocation source",
            ));
        }
        let registry = store
            .office_ingress(remote.key, remote.account_id, CONTROL)
            .map_err(io::Error::other)?;
        let federation = if federate_presence {
            Some(
                office
                    .federation_directory()
                    .ok_or(invalid("missing federation directory"))?,
            )
        } else {
            None
        };
        Ok(Self {
            federation,
            remote,
            control: hex::encode(CONTROL),
            registry,
            office,
            store,
            publish,
            gate,
        })
    }

    pub(super) async fn run(self, mut stop: watch::Receiver<bool>) {
        let (directory, mut interests) = mpsc::channel(8);
        let (broadcasts, hints) = watch::channel(None);
        let wake = Wake {
            outlet: (self.publish && self.gate.is_none()).then(|| self.store.live_outlet()),
            broadcasts: self.federation.as_ref().map(|_| broadcasts),
            directory: (self.publish && self.gate.is_none() && !self.remote.transit)
                .then_some(directory),
            ..Default::default()
        };
        let (retire, listener_stop) = watch::channel(false);
        let mut ending = listener_stop.clone();
        tokio::join!(
            self.listen(&wake, listener_stop),
            async {
                tokio::select! {
                    biased;
                    _ = stopped(&mut ending) => {}
                    _ = async {
                        if let Some(directory) = &self.federation {
                            return self.exchange_announcements(directory, hints).await;
                        }
                        while let Some(query) = interests.recv().await {
                            self.answer_directory(query).await;
                        }
                    } => {}
                }
            },
            async {
                self.write(&wake, &mut stop).await;
                retire.send_replace(true);
            }
        );
    }

    // Verify public interests off the socket reader. Only the signed control
    // reply crosses this account. Neither the inventory nor custody is touched.
    async fn answer_directory(&self, query: String) {
        if self.check_account().is_err() {
            return;
        }
        let office = self.office.clone();
        let Ok(Some((owner, device, expiry, packet))) =
            tokio::task::spawn_blocking(move || office.answer_directory(&query)).await
        else {
            return;
        };
        let allowed = || {
            self.office
                .directory_viewer_allowed(&owner, &device, expiry)
                && self.check_account().is_ok()
        };
        if !allowed() {
            return;
        }
        let hash = hex::encode(Sha256::digest(packet.as_bytes()));
        let Ok(mut body) = self
            .remote
            .proof(&self.control, "presence-bridge", &hash)
            .await
        else {
            return;
        };
        if allowed() {
            body["packet"] = json!(packet);
            let _ = self.remote.http.post("presence-bridge", &body).await;
        }
    }

    async fn listen(&self, wake: &Wake, mut stop: watch::Receiver<bool>) {
        let mut delay = Duration::from_secs(1);
        while !*stop.borrow() {
            let result = self.watch(wake, &mut stop, &mut delay).await;
            self.remote.account_socket.disconnect();
            if result.is_ok() {
                return;
            }
            wake.link(false);
            if result.is_err_and(|error| error.kind() == io::ErrorKind::PermissionDenied) {
                wake.hints.lock().expect("upstream wake").denied = true;
                wake.changed.notify_one();
                return;
            }
            count(Upstream::Retry);
            let jitter = Duration::from_millis(u64::from(OsRng.next_u32() % 250));
            tokio::select! {
                _ = stopped(&mut stop) => return,
                _ = sleep(delay + jitter) => {}
            }
            delay = (delay * 2).min(Duration::from_secs(60));
        }
    }

    async fn watch(
        &self,
        wake: &Wake,
        stop: &mut watch::Receiver<bool>,
        delay: &mut Duration,
    ) -> io::Result<()> {
        let mut denials = self.office.subscribe_denials();
        self.check_account()?;
        let version = wake
            .directory
            .as_ref()
            .map(|_| if self.federation.is_some() { 3 } else { 2 });
        let (socket, supports_proofs) = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            socket = self.remote.subscribe(&self.control, true, version) => socket?,
        };
        let mut socket = MailSocket::new(socket);
        let mut requests = self.remote.account_socket.connect(supports_proofs);
        let notice = |message: &str| wake.note(message);
        *delay = Duration::from_secs(1);
        wake.link(true);
        let heartbeat = Duration::from_secs(25);
        let mut deadline = Instant::now() + heartbeat;
        let mut awaiting = false;
        loop {
            tokio::select! {
                biased;
                _ = stopped(stop) => {
                    let _ = timeout(Duration::from_secs(1), socket.stream.close(None)).await;
                    return Ok(());
                }
                _ = denials.changed() => self.check_account()?,
                _ = sleep_until(deadline) => {
                    if awaiting { return Err(io::ErrorKind::TimedOut.into()); }
                    timeout(IO_TIMEOUT, socket.stream.send(Message::Text("ping".into())))
                        .await.map_err(io::Error::other)?.map_err(io::Error::other)?;
                    awaiting = true;
                    deadline = Instant::now() + IO_TIMEOUT;
                }
                Some(request) = requests.recv() => {
                    if request.reply.is_closed() {
                        continue;
                    }
                    if let Err(error) = self.check_account() {
                        let _ = request.reply.send(Err(io::ErrorKind::PermissionDenied.into()));
                        return Err(error);
                    }
                    let result = tokio::select! {
                        biased;
                        _ = stopped(stop) => {
                            let _ = timeout(Duration::from_secs(1), socket.stream.close(None)).await;
                            return Ok(());
                        }
                        _ = self.account_revoked(&mut denials) => Err(io::ErrorKind::PermissionDenied.into()),
                        result = socket.request(request.action, &request.body, Some(&notice)) => result,
                    };
                    let failed = result.as_ref().err().map(io::Error::kind);
                    let _ = request.reply.send(result);
                    if let Some(error) = failed {
                        return Err(error.into());
                    }
                    if socket.take_activity() {
                        awaiting = false;
                        deadline = Instant::now() + heartbeat;
                    }
                }
                message = socket.stream.next() => {
                    match message {
                        Some(Ok(Message::Text(text))) if text == "heartbeat-v1" || text == "pong" => {}
                        Some(Ok(Message::Text(text))) => wake.note(&text)?,
                        Some(Ok(Message::Close(Some(frame)))) if u16::from(frame.code) == 1008 => {
                            return Err(io::ErrorKind::PermissionDenied.into());
                        }
                        Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                        _ => return Err(io::ErrorKind::ConnectionReset.into()),
                    }
                    awaiting = false;
                    deadline = Instant::now() + heartbeat;
                }
            }
        }
    }

    async fn account_revoked(&self, denials: &mut watch::Receiver<()>) {
        while self.check_account().is_ok() && denials.changed().await.is_ok() {}
    }

    fn check_account(&self) -> io::Result<()> {
        if !self.remote.transit
            && !self
                .office
                .upstream_account_allowed(&self.remote.account_id, &self.remote.key)
        {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    async fn inventory(
        &self,
        routes: &mut BTreeMap<Mailbox, Route>,
        reconcile: bool,
        stop: &mut watch::Receiver<bool>,
    ) -> io::Result<()> {
        let payload = hex::encode(Sha256::digest(DISCOVER.as_bytes()));
        let mut without_direct_socket = None;
        let reply = tokio::select! {
            biased;
            _ = stopped(stop) => return Ok(()),
            reply = self.remote.signed_request(
                &self.control,
                "presence-bridge",
                &payload,
                json!({"packet":DISCOVER}),
                &mut without_direct_socket,
                || self.check_account(),
            ) => reply?,
        };
        let snapshot: Inventory = serde_json::from_value(reply)
            .map_err(|_| invalid("invalid upstream account inventory"))?;
        let transit = self.remote.transit;
        if snapshot.network.as_deref() != transit.then_some(self.remote.account.as_str())
            || (transit && !snapshot.denied.is_empty())
        {
            return Err(invalid("mismatched federation inventory"));
        }
        if snapshot.mailboxes.len() > MAX_ACCOUNT_ROUTES || snapshot.denied.len() > MAX_DENIALS {
            return Err(invalid("oversized upstream inventory"));
        }
        let ids = snapshot
            .mailboxes
            .iter()
            .map(|s| mailbox_id(s))
            .collect::<io::Result<Vec<_>>>()?;
        let distinct: HashSet<_> = ids.iter().copied().collect();
        if distinct.len() != ids.len()
            || snapshot.denied.iter().any(|d| {
                d.account != self.remote.account
                    || fixed_hex::<32>(&d.device).is_err()
                    || fixed_hex::<64>(&d.signature).is_err()
            })
        {
            return Err(invalid("invalid upstream inventory scope"));
        }
        let registry = self.registry.clone();
        let office = self.office.clone();
        let local_ids = ids.clone();
        let account = self.remote.account_id;
        let issuer = self.remote.key;
        let ending = stop.clone();
        let restored = tokio::task::spawn_blocking(move || {
            if transit {
                return registry
                    .reconcile_inventory_exports(&local_ids)
                    .map_err(io::Error::other);
            }
            for denial in snapshot.denied {
                if *ending.borrow() {
                    return Ok(HashSet::new());
                }
                office
                    .record_denial(
                        &denial.account,
                        &denial.device,
                        &denial.signature,
                        Some(&issuer),
                    )
                    .map_err(|status| match status.as_u16() {
                        403 => io::Error::from(io::ErrorKind::PermissionDenied),
                        _ => io::Error::other("could not persist upstream device denial"),
                    })?;
            }
            office.with_upstream_account(&account, &issuer, || {
                registry
                    .reconcile_inventory_exports(&local_ids)
                    .map_err(io::Error::other)
            })
        })
        .await
        .map_err(io::Error::other)??;
        routes.retain(|id, _| distinct.contains(id));
        for id in ids {
            let route = routes.entry(id).or_insert_with(|| Route {
                turns: Turns::default(),
                pending: Work::all(self.publish),
                live: Default::default(),
                transfer: None,
                armed: self.gate.is_none(),
                restored: false,
                urgent: false,
                pushed: false,
                retry_head: false,
                stamp: None,
                retry: Instant::now(),
            });
            route.restored = self.publish && self.gate.is_none() && restored.contains(&id);
            if reconcile {
                route.pending = Work::all(self.publish);
            }
        }
        Ok(())
    }

    async fn observe_local(&self, routes: &mut BTreeMap<Mailbox, Route>) -> io::Result<()> {
        let scopes: Vec<_> = routes
            .iter()
            .filter(|(_, route)| route.armed)
            .map(|(id, _)| ConversationId::new(*id))
            .collect();
        if scopes.is_empty() {
            return Ok(());
        }
        let store = self.store.clone();
        let stamps = tokio::task::spawn_blocking(move || {
            let mut stamps = Vec::with_capacity(scopes.len());
            for batch in scopes.chunks(64) {
                stamps.extend(store.mailbox_watch_snapshot(batch)?);
            }
            Ok::<_, mesh_talk_core::eventlog::LogError>(stamps)
        })
        .await
        .map_err(io::Error::other)?
        .map_err(io::Error::other)?;
        for stamp in stamps {
            if let Some(route) = routes.get_mut(stamp.conversation.as_bytes())
                && route.stamp.as_ref() != Some(&stamp)
            {
                // The first snapshot is already covered by inventory.
                route.urgent |= route.stamp.is_some();
                route.stamp = Some(stamp);
                route.pending.outbound = true;
            }
        }
        Ok(())
    }

    async fn transfer(
        &self,
        id: Mailbox,
        route: &mut Route,
        expedited: bool,
        stop: &mut watch::Receiver<bool>,
    ) -> io::Result<()> {
        self.check_account()?;
        if route.transfer.is_none() {
            let remote = self.remote.clone();
            let store = self.store.clone();
            let office = self.office.clone();
            let publish = self.publish;
            let gate = self.gate.clone();
            let transit = remote.transit;
            let transfer = tokio::task::spawn_blocking(move || {
                let route = OfficeUpstream::new(
                    remote,
                    store,
                    id,
                    publish,
                    gate,
                    (!transit).then_some(office),
                )?;
                route.initialize_export()?;
                Ok::<_, io::Error>(Arc::new(route))
            })
            .await
            .map_err(io::Error::other)??;
            route.transfer = Some(transfer);
        }
        let transfer = route
            .transfer
            .as_ref()
            .expect("discovered transfer initialized");
        if self.remote.transit {
            route.pending.presence = false;
        }
        if *stop.borrow() || !route.pending() {
            return Ok(());
        }
        if transfer.check_mail_authority().is_err() {
            route.disarm();
            return Ok(());
        }
        let turn = if route.armed {
            route.turns.select(
                &route.pending,
                !route.live.is_empty(),
                route.pushed,
                expedited,
            )
        } else {
            // A phone cannot move any mail until the activation gate opens.
            Turn::Presence
        };
        match turn {
            Turn::Directed => {
                let Some(&arrival) = route.live.front() else {
                    return Ok(());
                };
                route.pending.outbound = true;
                let started = Instant::now();
                let result = transfer.export_arrival(arrival, stop).await;
                if result.is_err() {
                    note(Stage::ExportFailed, started.elapsed());
                }
                route.finish_live(&result);
                result?;
            }
            Turn::Presence => {
                let was_armed = route.armed;
                route.armed = transfer.refresh_presence(stop).await?;
                route.pending.presence = false;
                if !route.armed {
                    route.disarm();
                } else if !was_armed {
                    route.pending.inbound = true;
                    route.pending.outbound = self.publish;
                }
            }
            Turn::Import => {
                route.pending.inbound = transfer.import_page(stop, &mut None).await?;
                route.pushed = false;
            }
            Turn::Export => {
                route.pending.outbound = transfer.export_page(stop, &mut None).await?;
            }
        }
        Ok(())
    }

    async fn write(&self, wake: &Wake, stop: &mut watch::Receiver<bool>) {
        let mut local = self.store.subscribe_changes();
        let mut arrivals = self.store.subscribe_arrivals();
        let mut denials = self.office.subscribe_denials();
        let mut routes = BTreeMap::<Mailbox, Route>::new();
        let mut previous = CONTROL;
        let mut priority = Priority::default();
        let mut reconcile = true;
        let mut refresh = true;
        let mut refresh_at = Instant::now();
        let mut backoff = InventoryBackoff::default();
        let mut observe = false;
        let mut observe_at = Instant::now();
        while !*stop.borrow() && self.check_account().is_ok() {
            let hints = wake.drain();
            if hints.denied {
                break;
            }
            let now = Instant::now();
            if self.publish {
                for _ in 0..64 {
                    match arrivals.try_recv() {
                        Ok(arrival) => queue_arrival(&mut routes, arrival),
                        Err(tokio::sync::broadcast::error::TryRecvError::Lagged(_)) => continue,
                        Err(_) => break,
                    }
                }
            }
            if self.publish && !routes.is_empty() && local.has_changed().unwrap_or(false) {
                local.borrow_and_update();
                if !observe {
                    observe = true;
                    observe_at = now + COALESCE;
                }
            }
            if hints.discover || hints.reconcile {
                // A new connection or signed inventory wake preempts any
                // old fallback deadline. Never delay a newly viable route.
                backoff.reset();
                refresh = true;
                refresh_at = now;
                reconcile |= hints.reconcile || self.remote.transit;
            }
            for (id, hint) in hints.routes {
                if let Some(route) = routes.get_mut(&id) {
                    route.pushed |= hint.inbound && route.armed;
                    route.pending.inbound |= hint.inbound && route.armed;
                    route.pending.presence |= hint.presence;
                } else {
                    refresh = true;
                    refresh_at = now;
                }
            }
            if refresh && now >= refresh_at {
                if let Some(outlet) = &wake.outlet {
                    outlet.clear();
                }
                match self
                    .inventory(&mut routes, reconcile || !hints.connected, stop)
                    .await
                {
                    Ok(()) => {
                        backoff.reset();
                        reconcile = false;
                        refresh = !hints.connected;
                        refresh_at = Instant::now() + RECOVER;
                        observe = self.publish;
                        wake.publish_routes(&routes);
                    }
                    Err(error) if error.kind() == io::ErrorKind::PermissionDenied => break,
                    Err(_) => {
                        count(Upstream::Retry);
                        reconcile = true;
                        refresh_at = Instant::now() + backoff.failed(hints.connected);
                    }
                }
                continue;
            }
            // A failed authoritative refresh defers custody until the account can
            // see current membership and apply signed revocations.
            let ready = !reconcile && (!refresh || !hints.connected);
            if ready && observe && now >= observe_at {
                if self.observe_local(&mut routes).await.is_ok() {
                    observe = false;
                } else {
                    observe_at = Instant::now() + RETRY;
                }
            }
            if ready && let Some((id, route)) = priority.select(&mut routes, &mut previous, now) {
                let initializing = route.transfer.is_none();
                if let Err(error) = self.transfer(id, route, priority.yield_to_scan, stop).await {
                    if error.kind() == io::ErrorKind::PermissionDenied {
                        // Recheck account authority and retire denied mailbox work.
                        refresh = true;
                        reconcile = true;
                        refresh_at = Instant::now() + RETRY;
                    }
                    count(Upstream::Retry);
                    route.retry = Instant::now() + RETRY;
                    if reconcile && let Some(outlet) = &wake.outlet {
                        outlet.clear();
                    }
                } else if initializing {
                    wake.publish_routes(&routes);
                }
                continue;
            }
            let retry = ready
                .then(|| {
                    routes
                        .values()
                        .filter(|r| r.pending())
                        .map(|r| r.retry)
                        .min()
                })
                .flatten();
            let deadline = [
                refresh.then_some(refresh_at),
                (ready && observe).then_some(observe_at),
                retry,
            ]
            .into_iter()
            .flatten()
            .min();
            tokio::select! {
                biased;
                _ = stopped(stop) => return,
                _ = wake.changed.notified() => {}
                _ = denials.changed() => {
                    for route in routes.values_mut() {
                        if route.transfer.as_ref().is_some_and(|route| route.check_mail_authority().is_err()) {
                            route.disarm();
                        }
                    }
                }
                Ok(arrival) = arrivals.recv(), if self.publish => {
                    queue_arrival(&mut routes, arrival);
                }
                _ = local.changed(), if self.publish && !routes.is_empty() => {
                    if !observe {
                        observe = true;
                        observe_at = Instant::now() + COALESCE;
                    }
                }
                _ = async { match deadline {
                    Some(deadline) => sleep_until(deadline).await,
                    None => pending::<()>().await,
                }} => {
                    if refresh && !hints.connected && Instant::now() >= refresh_at {
                        reconcile = true;
                    }
                }
            }
        }
    }
}

fn queue_arrival(routes: &mut BTreeMap<Mailbox, Route>, arrival: Arrival) {
    // An upstream import already excluded this ID from every local export.
    if arrival.source != mesh_talk_core::postoffice::live::ArrivalSource::Upstream
        && let Some(route) = routes.get_mut(arrival.mailbox.as_bytes())
        && route.armed
    {
        if route.live.len() == 8 {
            route.live.pop_front();
            route.retry_head = false;
        }
        route.live.push_back(arrival);
        note(Stage::Queued, Duration::ZERO);
        route.pending.outbound = true;
    }
}

// Alternate a live mailbox hint with the ordinary circular scan. Advancing
// the same cursor for both would let a hot mailbox skip quiet routes forever.
#[derive(Default)]
struct Priority {
    previous: Option<Mailbox>,
    yield_to_scan: bool,
}

impl Priority {
    fn select<'a>(
        &mut self,
        routes: &'a mut BTreeMap<Mailbox, Route>,
        previous: &mut Mailbox,
        now: Instant,
    ) -> Option<(Mailbox, &'a mut Route)> {
        let choose = |cursor: Mailbox, eligible: fn(&Route) -> bool| {
            routes
                .range((Excluded(cursor), Unbounded))
                .chain(routes.range(..=cursor))
                .find(|(_, route)| eligible(route) && route.pending() && route.retry <= now)
                .map(|(id, _)| *id)
        };
        let urgent = (!self.yield_to_scan)
            .then(|| {
                let cursor = self.previous.unwrap_or(CONTROL);
                // A pushed read and a directed upload are equally urgent.
                // Snapshot changes can represent an entire repair backlog.
                choose(cursor, |route| route.pushed || !route.live.is_empty())
                    .or_else(|| choose(cursor, |route| route.urgent))
            })
            .flatten();
        self.yield_to_scan = urgent.is_some();
        let id = if let Some(id) = urgent {
            self.previous = Some(id);
            id
        } else {
            *previous = choose(*previous, |_| true)?;
            *previous
        };
        let route = routes.get_mut(&id)?;
        route.urgent = false;
        Some((id, route))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pushed_read_and_live_upload_interrupt_but_never_erase_the_repair_turn() {
        let mut turns = Turns::default();
        let work = Work::all(true);
        let mut expected = Turn::Directed;
        for _ in 0..64 {
            for scan in [Turn::Presence, Turn::Import, Turn::Export] {
                assert_eq!(turns.select(&work, true, true, false), scan);
                assert_eq!(turns.select(&work, true, true, true), expected);
                expected = if expected == Turn::Directed {
                    Turn::Import
                } else {
                    Turn::Directed
                };
            }
        }
        assert_eq!(turns.select(&work, false, true, true), Turn::Import);
        assert_eq!(turns.select(&work, true, true, true), Turn::Directed);
        assert_eq!(turns.select(&work, true, true, true), Turn::Import);
        assert_eq!(
            turns.select(&Work::default(), true, false, false),
            Turn::Directed
        );
        let only_export = Work {
            outbound: true,
            ..Default::default()
        };
        assert_eq!(
            turns.select(&only_export, false, false, false),
            Turn::Export
        );
    }

    #[test]
    fn new_mail_preempts_history_without_moving_the_fair_cursor_or_bypassing_retry() {
        let mut routes = BTreeMap::new();
        let now = Instant::now();
        for n in 1..=64 {
            routes.insert(
                [n; 32],
                Route {
                    turns: Turns::default(),
                    pending: Work::all(true),
                    live: Default::default(),
                    transfer: None,
                    armed: true,
                    restored: false,
                    urgent: false,
                    pushed: false,
                    retry_head: false,
                    stamp: None,
                    retry: now,
                },
            );
        }
        let mut priority = Priority::default();
        let mut cursor = [0; 32];
        let last = [64; 32];
        for i in 1..=63 {
            routes.get_mut(&last).unwrap().urgent = true;
            assert_eq!(
                priority.select(&mut routes, &mut cursor, now).unwrap().0,
                last
            );
            assert_eq!(
                priority.select(&mut routes, &mut cursor, now).unwrap().0,
                [i; 32]
            );
        }
        let hot = routes.get_mut(&last).unwrap();
        hot.urgent = true;
        hot.retry = now + RETRY;
        assert_eq!(
            priority.select(&mut routes, &mut cursor, now).unwrap().0,
            [1; 32]
        );
        for route in routes.values_mut() {
            route.pending = Work::default();
        }
        assert!(
            priority
                .select(&mut routes, &mut cursor, now + RETRY)
                .is_none()
        );
    }

    #[test]
    fn directed_mail_overtakes_all_changed_repair_routes_and_keeps_scan_fair() {
        use mesh_talk_core::{eventlog::EventId, postoffice::live::ArrivalSource};
        let now = Instant::now();
        let mut routes = BTreeMap::new();
        for n in 1..=64 {
            routes.insert(
                [n; 32],
                Route {
                    turns: Turns::default(),
                    pending: Work {
                        outbound: true,
                        ..Default::default()
                    },
                    live: Default::default(),
                    transfer: None,
                    armed: true,
                    restored: false,
                    urgent: true,
                    pushed: false,
                    retry_head: false,
                    stamp: None,
                    retry: now,
                },
            );
        }
        let last = [64; 32];
        let id = EventId::new([9; 32]);
        queue_arrival(
            &mut routes,
            Arrival {
                mailbox: ConversationId::new(last),
                id,
                source: ArrivalSource::Federation,
            },
        );
        let mut priority = Priority::default();
        let mut cursor = [0; 32];
        let (chosen, _) = priority.select(&mut routes, &mut cursor, now).unwrap();
        assert_eq!(chosen, last, "a fresh handoff waited behind repair");
        assert_eq!(cursor, [0; 32]);
        assert_eq!(
            priority.select(&mut routes, &mut cursor, now).unwrap().0,
            [1; 32]
        );
        assert_eq!(cursor, [1; 32]);
        let failed = Err(io::ErrorKind::TimedOut.into());
        let route = routes.get_mut(&last).unwrap();
        route.finish_live(&failed);
        route.retry = now + RETRY;
        // Even if a concurrent repair snapshot has no more pages, retry
        // the same ID once at the original retry deadline.
        route.pending = Work::default();
        let other = routes.get_mut(&[17; 32]).unwrap();
        other.pushed = true;
        other.pending.inbound = true;
        assert_eq!(
            priority.select(&mut routes, &mut cursor, now).unwrap().0,
            [17; 32]
        );
        routes.get_mut(&[17; 32]).unwrap().pushed = false;
        assert_eq!(
            priority.select(&mut routes, &mut cursor, now).unwrap().0,
            [2; 32]
        );
        let (chosen, route) = priority
            .select(&mut routes, &mut cursor, now + RETRY)
            .unwrap();
        assert_eq!(chosen, last);
        assert_eq!(route.live.front().unwrap().id, id);
        route.finish_live(&failed);
        assert!(route.live.is_empty() && !route.pending());
        for n in 0..10 {
            queue_arrival(
                &mut routes,
                Arrival {
                    mailbox: ConversationId::new(last),
                    id: EventId::new([n; 32]),
                    source: ArrivalSource::Participant,
                },
            );
            if n == 0 {
                routes.get_mut(&last).unwrap().finish_live(&failed);
            }
        }
        let route = routes.get_mut(&last).unwrap();
        assert_eq!(route.live.len(), 8);
        assert!(!route.retry_head);
        assert_eq!(route.live[0].id, EventId::new([2; 32]));
        route.finish_live(&Err(io::ErrorKind::PermissionDenied.into()));
        assert_eq!(route.live.len(), 7);
        route.disarm();
        assert!(route.live.is_empty() && !route.pending());
    }

    #[test]
    fn restored_authorized_outlet_does_not_wait_for_history_or_reopen_a_phone_gate() {
        use mesh_talk_core::{
            identity::device::DeviceIdentity, storage::profile::ProfileStorageLease,
        };
        let root = tempfile::tempdir().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(root.path()).unwrap(),
            &root.path().join("relay.log"),
            "loopback-test",
            DeviceIdentity::generate(),
        )
        .unwrap();
        let id = |n| {
            let mut id = CONTROL;
            id[4] = n;
            id
        };
        let saved = id(1);
        let gated = id(2);
        let new = id(3);
        let absent = id(4);
        let registry = office.office_ingress([7; 32], [9; 32], CONTROL).unwrap();
        for m in [saved, absent] {
            office
                .office_ingress([7; 32], [9; 32], m)
                .unwrap()
                .enable_export()
                .unwrap();
        }
        office
            .office_ingress([7; 32], [9; 32], gated)
            .unwrap()
            .activate_export(&[21; 32])
            .unwrap();
        office
            .office_ingress([7; 32], [18; 32], new)
            .unwrap()
            .enable_export()
            .unwrap();
        let active = [saved, gated, new];
        let restored = registry.reconcile_inventory_exports(&active).unwrap();
        assert_eq!(restored, HashSet::from([saved]));
        let wake = Wake {
            outlet: Some(office.live_outlet()),
            ..Default::default()
        };
        wake.link(true);
        wake.drain();
        let routes = active
            .into_iter()
            .map(|id| {
                (
                    id,
                    Route {
                        turns: Turns::default(),
                        pending: Work::all(true),
                        live: Default::default(),
                        transfer: None,
                        armed: true,
                        restored: restored.contains(&id),
                        urgent: false,
                        pushed: false,
                        retry_head: false,
                        stamp: None,
                        retry: Instant::now(),
                    },
                )
            })
            .collect();
        wake.publish_routes(&routes);
        let available = |m| office.has_live_outlet(&ConversationId::new(m));
        assert!(
            available(saved),
            "activated export was hidden until history catch-up"
        );
        assert!(!available(gated) && !available(new) && !available(absent));
        wake.link(false);
        assert!(!available(saved));
        assert!(
            registry
                .reconcile_inventory_exports(&[])
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            registry.reconcile_inventory_exports(&active).unwrap(),
            restored
        );
    }

    #[test]
    fn unreachable_inventory_backs_off_but_new_connections_start_fresh() {
        let mut backoff = InventoryBackoff::default();
        for expected in [5, 10, 20, 30, 30, 30] {
            assert_eq!(backoff.failed(false), Duration::from_secs(expected));
        }
        backoff.reset();
        assert_eq!(backoff.failed(false), RETRY);
        assert_eq!(backoff.failed(false), RETRY * 2);
        for _ in 0..8 {
            assert_eq!(backoff.failed(true), RETRY);
        }
    }

    #[test]
    fn repeated_blocked_upgrades_leave_https_mailbox_work_eligible() {
        let wake = Wake::default();
        wake.link(false);
        assert!(!wake.drain().reconcile);
        wake.link(true);
        assert!(wake.drain().reconcile);
        wake.link(false);
        assert!(wake.drain().reconcile);
        wake.link(false);
        assert!(!wake.drain().reconcile);
    }

    #[test]
    fn notification_bursts_coalesce_and_reconcile_at_capacity() {
        let wake = Wake::default();
        let mut id = CONTROL;
        id[4] = 1;
        let first = hex::encode(id);
        wake.note(&format!("mail/{first}")).unwrap();
        wake.note(&format!("presence/{first}")).unwrap();
        assert!(
            wake.note(&format!("mail/{}", hex::encode(CONTROL)))
                .is_err()
        );
        let hints = wake.drain();
        assert_eq!(hints.routes.len(), 1);
        assert!(hints.routes[&id].inbound && hints.routes[&id].presence);
        // An overlapping transit wake preserves discovery and urgent mail
        // in either order, even if the older broad notification was lost.
        for frames in [
            ["changed".to_owned(), format!("changed/{first}")],
            [format!("changed/{first}"), "changed".to_owned()],
        ] {
            for frame in frames {
                wake.note(&frame).unwrap();
            }
            let hints = wake.drain();
            assert!(hints.discover && hints.routes[&id].inbound);
        }
        for n in 0..=MAX_ACCOUNT_ROUTES as u16 {
            id[5..7].copy_from_slice(&n.to_be_bytes());
            wake.note(&format!("mail/{}", hex::encode(id))).unwrap();
        }
        let hints = wake.drain();
        assert!(hints.reconcile && hints.routes.is_empty());
    }
}
