//! Bounded CLI autosaves: a durable file card can precede its immutable chunks.
use mesh_talk_core::node::{Node, ParticipantWork, ReceiveDecision};
#[cfg(test)]
use mesh_talk_core::{
    eventlog::ConversationId,
    node::{FileProgress, ReceivedFile},
};
#[cfg(test)]
use std::{collections::VecDeque, time::Duration};
use std::{path::PathBuf, sync::Arc};
#[cfg(test)]
use tokio::{sync::mpsc, task::JoinSet};

#[cfg(test)]
const MAX_FILES: usize = 256;

/// The durable receipt prefix remains unacknowledged until every admitted file
/// is saved, declined, or no longer visible. Capacity and temporary save failure
/// never discard the sole autosave schedule. Later pages remain on disk.
pub(super) async fn run_bounded(
    node: Arc<Node>,
    directory: PathBuf,
    mut cursor: mesh_talk_core::node::ReceptionCursor,
    emit: impl Fn(&str) + Send + Sync + 'static,
    work: ParticipantWork,
) {
    use mesh_talk_core::node::{HostReception, ReceptionConsumer, ReceptionLimit};
    let mut changes = node.subscribe_ui_changes();
    let mut through = None;
    loop {
        let reader = node.clone();
        let Some(page) = super::reception::blocking(&work, move || {
            reader.reception_page(
                cursor,
                through,
                ReceptionLimit {
                    rows: 32,
                    ..Default::default()
                },
            )
        })
        .await
        else {
            return;
        };
        let page = match page {
            Ok(page) => page,
            Err(error) => {
                emit(&format!(
                    "file receipt page unavailable; will retry: {error}"
                ));
                super::reception::retry(&mut changes).await;
                continue;
            }
        };
        let mut pending = page
            .receipts
            .into_iter()
            .filter_map(|receipt| match receipt {
                HostReception::File(file) => Some(file),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut announced = std::collections::HashSet::new();
        while !pending.is_empty() {
            let reader = node.clone();
            let destination = directory.clone();
            let Some(result)=super::reception::blocking(&work,move ||{
                let mut remaining=Vec::new();let mut observations=Vec::new();let mut saved=false;
                for file in pending {
                    let result=(||->Result<Option<PathBuf>,mesh_talk_core::node::NodeError>{
                        match reader.attachment_consent_status(file.file_conv)? {
                            Some(ReceiveDecision::Declined)=>return Ok(None),
                            Some(ReceiveDecision::Pending)=>{observations.push((file.file_conv,format!("file offer from {}: {} ({} bytes) id {} — /receive {} or /decline {}",file.from,file.name,file.size,hex::encode(file.file_conv.as_bytes()),hex::encode(file.file_conv.as_bytes()),hex::encode(file.file_conv.as_bytes()))));remaining.push(file.clone());return Ok(None);},
                            _=>{},
                        }
                        if reader.file_progress(file.file_conv)?.is_none() {return Ok(None);}
                        if saved || !reader.file_ready_to_save(file.file_conv)? {remaining.push(file.clone());return Ok(None);}
                        saved=true;
                        reader.save_file_into_dir(file.file_conv,&destination).map(Some)
                    })();
                    match result {
                        Ok(Some(path))=>observations.push((file.file_conv,format!("file from {}: {} ({} bytes) saved {}",file.from,file.name,file.size,path.display()))),
                        Ok(None)=>{},
                        Err(error)=>{observations.push((file.file_conv,format!("file from {}: {} ({} bytes) save failed; will retry: {error}",file.from,file.name,file.size)));remaining.push(file);},
                    }
                }
                (remaining,observations)
            }).await else{return};
            pending = result.0;
            for (file, message) in result.1 {
                if announced.insert((file, message.clone())) {
                    emit(&message);
                }
            }
            // The page bounds all retained metadata; keep diagnostic evidence
            // bounded too while a disk or consent failure persists.
            if announced.len() > 64 {
                announced.clear();
            }
            if !pending.is_empty() {
                super::reception::retry(&mut changes).await;
            }
        }
        let next = page.next;
        let writer = node.clone();
        let Some(result) = super::reception::blocking(&work, move || {
            writer.acknowledge_reception(ReceptionConsumer::CliAutosave, cursor, next)
        })
        .await
        else {
            return;
        };
        if let Err(error) = result {
            emit(&format!(
                "file receipt acknowledgement failed; will retry: {error}"
            ));
            super::reception::retry(&mut changes).await;
            continue;
        }
        cursor = next;
        through = (!page.complete).then_some(page.through);
        if page.complete {
            super::reception::retry(&mut changes).await;
        } else {
            tokio::task::yield_now().await;
        }
    }
}

#[cfg(test)]
enum SaveWork {
    Readiness(Vec<(ConversationId, Option<FileProgress>)>),
    Saved(
        Box<ReceivedFile>,
        Result<PathBuf, mesh_talk_core::node::NodeError>,
    ),
}

#[cfg(test)]
#[derive(Default)]
struct PendingSaves {
    pending: VecDeque<(ReceivedFile, bool)>,
    recent: VecDeque<ConversationId>,
}

#[cfg(test)]
impl PendingSaves {
    fn enqueue(&mut self, file: ReceivedFile) -> Result<bool, ()> {
        if self.recent.contains(&file.file_conv)
            || self
                .pending
                .iter()
                .any(|(existing, _)| existing.file_conv == file.file_conv)
        {
            return Ok(false);
        }
        if self.pending.len() >= MAX_FILES {
            return Err(());
        }
        self.pending.push_back((file, false));
        Ok(true)
    }
    fn take_ready(
        &mut self,
        mut progress: impl FnMut(ConversationId) -> Option<FileProgress>,
    ) -> Option<ReceivedFile> {
        for _ in 0..self.pending.len() {
            let (file, saving) = self.pending.pop_front()?;
            if !saving {
                let Some(state) = progress(file.file_conv) else {
                    continue;
                };
                if state.done == state.total {
                    self.pending.push_back((file.clone(), true));
                    return Some(file);
                }
            }
            self.pending.push_back((file, saving));
        }
        None
    }
    fn finish(&mut self, file: ConversationId) {
        self.pending.retain(|(entry, _)| entry.file_conv != file);
        if self.recent.len() == MAX_FILES {
            self.recent.pop_front();
        }
        self.recent.push_back(file);
    }
}

#[cfg(test)]
pub(super) async fn run(
    node: Arc<Node>,
    directory: PathBuf,
    mut incoming: mpsc::UnboundedReceiver<ReceivedFile>,
    emit: impl Fn(&str) + Send + Sync + 'static,
    work: ParticipantWork,
) {
    let mut queue = PendingSaves::default();
    let mut saves = JoinSet::new();
    let mut tick = tokio::time::interval(Duration::from_millis(100));
    loop {
        tokio::select! {
            file = incoming.recv() => {
                let Some(file) = file else { break; };
                if queue.enqueue(file.clone()).is_err() {
                    emit(&format!("file from {}: {} ({} bytes) save failed: pending save capacity exhausted", file.from, file.name, file.size));
                } else if match node.attachment_consent_status(file.file_conv) { Ok(status) => status == Some(ReceiveDecision::Pending), Err(error) => { emit(&format!("file consent unavailable: {error}")); false } } {
                    emit(&format!("file offer from {}: {} ({} bytes) id {} — /receive {} or /decline {}", file.from, file.name, file.size, hex::encode(file.file_conv.as_bytes()), hex::encode(file.file_conv.as_bytes()), hex::encode(file.file_conv.as_bytes())));
                }
            }
            _ = tick.tick() => {
                if saves.is_empty() && !queue.pending.is_empty() {
                    let candidates: Vec<_> = queue.pending.iter().filter(|(_, saving)| !saving).map(|(file, _)| file.file_conv).collect();
                    let checking_node = node.clone();
                    if !work.spawn(&mut saves, move || {
                        let mut ready = false;
                        let states = candidates.into_iter().filter_map(|file| {
                            let progress = match checking_node.file_progress(file) {
                                Ok(progress) => progress,
                                Err(error) => { log::warn!("file progress unavailable; will retry: {error}"); return None; }
                            };
                            let state = progress.map(|mut progress| {
                                let consent = match checking_node.attachment_consent_status(file) { Ok(consent) => consent, Err(error) => { log::warn!("file consent unavailable: {error}"); progress.done = 0; return progress; } };
                                if matches!(consent, Some(ReceiveDecision::Pending | ReceiveDecision::Declined)) {
                                    progress.done = 0;
                                } else if !ready && match checking_node.file_ready_to_save(file) { Ok(ready) => ready, Err(error) => { log::warn!("file readiness unavailable: {error}"); false } } { progress.done = progress.total; ready = true; }
                                progress
                            });
                            Some((file, state))
                        }).collect();
                        SaveWork::Readiness(states)
                    }) { break; }
                }
            }
            saved = saves.join_next(), if !saves.is_empty() => {
                match saved {
                    Some(Ok(SaveWork::Readiness(states))) => {
                        if let Some(file) = queue.take_ready(|file| states.iter().find(|(id, _)| *id == file).map(|(_, state)| *state).unwrap_or(Some(FileProgress { done: 0, total: 1 }))) {
                            let saving_node = node.clone(); let destination = directory.clone();
                            if !work.spawn(&mut saves, move || {
                                let result = saving_node.save_file_into_dir(file.file_conv, &destination);
                                SaveWork::Saved(Box::new(file), result)
                            }) { break; }
                        }
                    }
                    Some(Ok(SaveWork::Saved(file, result))) => {
                        queue.finish(file.file_conv);
                        match node.file_progress(file.file_conv) {
                            Ok(None) => continue,
                            Err(error) => emit(&format!("file progress unavailable: {error}")),
                            Ok(Some(_)) => {},
                        }
                        match result {
                            Ok(path) => emit(&format!("file from {}: {} ({} bytes) saved {}", file.from, file.name, file.size, path.display())),
                            Err(error) => emit(&format!("file from {}: {} ({} bytes) save failed: {error}", file.from, file.name, file.size)),
                        }
                    }
                    Some(Err(_)) => {
                        // A panicking save task must not keep its slot or spin retries.
                        if let Some(file) = queue.pending.iter().find(|(_, saving)| *saving).map(|(file, _)| file.clone()) {
                            queue.finish(file.file_conv);
                            emit(&format!("file from {}: {} ({} bytes) save failed: save worker failed", file.from, file.name, file.size));
                        } else {
                            for (file, _) in queue.pending.drain(..) {
                                emit(&format!("file from {}: {} ({} bytes) save failed: readiness worker failed", file.from, file.name, file.size));
                            }
                            break;
                        }
                    }
                    None => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn file(n: u8) -> ReceivedFile {
        ReceivedFile {
            image_dimensions: None,
            received_via: None,
            protection: None,
            expires_at_ms: None,
            conv: ConversationId::new([1; 32]),
            is_channel: false,
            from: "peer".into(),
            name: "fixture.txt".into(),
            size: 1,
            mime: "text/plain".into(),
            file_conv: ConversationId::new([n; 32]),
            media: false,
            event_id: mesh_talk_core::eventlog::event::EventId::new([n; 32]),
            authored_at: 0,
            received_at: 0,
            arrival_kind: "live",
            own_device: false,
            batch_id: None,
            batch_complete: true,
            batch_size: 1,
        }
    }
    async fn participant(node: Arc<Node>) -> mesh_talk_core::node::ParticipantRuntime {
        mesh_talk_core::node::PreparedParticipant::prepare(
            node,
            tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap(),
            Arc::new(mesh_talk_core::discovery::DiscoveryVisibility::new(false)),
            mesh_talk_core::node::ParticipantConfig {
                discovery_port: 0,
                candidate_source: None,
            },
        )
        .unwrap()
        .launch("Test")
    }

    fn complete(_: ConversationId) -> Option<FileProgress> {
        Some(FileProgress { done: 1, total: 1 })
    }

    #[tokio::test]
    async fn late_cli_channel_media_callback_exports_verified_managed_copy_after_normal_prune() {
        use mesh_talk_core::{
            discovery::{Announce, Roster},
            identity::{account::Account, device::DeviceIdentity},
        };
        use std::{
            net::{IpAddr, Ipv4Addr},
            sync::Mutex,
        };
        use tokio::net::TcpListener;
        fn open(
            dir: &std::path::Path,
            identity: DeviceIdentity,
            account: Account,
            peer: &Announce,
        ) -> (Arc<Node>, mpsc::UnboundedReceiver<ReceivedFile>) {
            let mut roster = Roster::default();
            roster.update(peer, IpAddr::V4(Ipv4Addr::LOCALHOST), &identity.user_id());
            let (dm, _) = mpsc::unbounded_channel();
            let (channel, _) = mpsc::unbounded_channel();
            let (files, incoming) = mpsc::unbounded_channel();
            (
                Node::open_with_account(
                    identity,
                    account,
                    Arc::new(Mutex::new(roster)),
                    dm,
                    channel,
                    files,
                    &dir.join("events.log"),
                    &dir.join("sent.log"),
                    "pw",
                )
                .unwrap(),
                incoming,
            )
        }
        let ad = tempfile::tempdir().unwrap();
        let bd = tempfile::tempdir().unwrap();
        let alice = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob = DeviceIdentity::generate();
        let bob_account = Account::generate();
        let bpublic = bob.public();
        let al = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bl = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", al.local_addr().unwrap().port());
        let bp =
            Announce::new_with_account(&bob, &bob_account, "Bob", bl.local_addr().unwrap().port());
        let (a, _) = open(ad.path(), alice, aa, &bp);
        let (b, incoming) = open(bd.path(), bob, bob_account, &ap);
        let at = tokio::spawn(a.clone().run_accept_loop(al));
        let owner = mesh_talk_core::node::PreparedParticipant::prepare(
            b.clone(),
            bl,
            Arc::new(mesh_talk_core::discovery::DiscoveryVisibility::new(false)),
            mesh_talk_core::node::ParticipantConfig {
                discovery_port: 0,
                candidate_source: None,
            },
        )
        .unwrap()
        .launch("Bob");
        let channel = a.create_channel("media", vec![bpublic]).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while !b
                .list_channels()
                .unwrap()
                .iter()
                .any(|state| state.id == channel)
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect(
            "the participant worker must install the received channel before its policy changes",
        );
        // This fixture exercises the non-sharing receiver's normal prune path.
        // Sharing members retain ciphertext under the channel replica budget.
        b.set_channel_replica_enabled(channel, false).await.unwrap();
        let mut bytes = vec![7; 2048];
        bytes[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
        let source = ad.path().join("channel.png");
        std::fs::write(&source, &bytes).unwrap();
        let file = a
            .send_file_channel(channel, &source, mesh_talk_core::file::FileKind::Media)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                b.pull_pending_files().await;
                if b.read_media(file).as_ref() == Some(&bytes)
                    && matches!(b.read_file(file), Err(mesh_talk_core::node::NodeError::File(error)) if error.starts_with("file incomplete: 0/"))
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        // Progress includes a verified managed copy after ciphertext pruning.
        // The chunk-only reader above proves that this late callback must export
        // from that copy rather than from the original transfer chunks.
        let progress = b.file_progress(file).unwrap().unwrap();
        assert!(progress.total > 0 && progress.done == progress.total);
        assert!(b.file_ready_to_save(file).unwrap());
        let destination = bd.path().join("downloads");
        std::fs::create_dir(&destination).unwrap();
        let (output, mut printed) = mpsc::unbounded_channel();
        let work = owner.blocking_work();
        let runner = tokio::spawn(run(
            b.clone(),
            destination.clone(),
            incoming,
            move |line| {
                let _ = output.send(line.to_owned());
            },
            work,
        ));
        let success = tokio::time::timeout(Duration::from_secs(3), printed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            success.contains(": channel.png (2048 bytes) saved "),
            "{success}"
        );
        assert_eq!(
            std::fs::read(destination.join("channel.png")).unwrap(),
            bytes
        );
        assert!(
            matches!(b.read_file(file), Err(mesh_talk_core::node::NodeError::File(error)) if error.starts_with("file incomplete: 0/"))
        );
        let progress = b.file_progress(file).unwrap().unwrap();
        assert!(progress.total > 0 && progress.done == progress.total);
        assert!(
            tokio::time::timeout(Duration::from_millis(250), printed.recv())
                .await
                .is_err()
        );
        runner.abort();
        at.abort();
        let _ = runner.await;
        let _ = at.await;
        owner.stop().await;
    }

    #[test]
    fn incomplete_card_waits_then_complete_card_saves_once_and_deduplicates() {
        let mut queue = PendingSaves::default();
        assert_eq!(queue.enqueue(file(2)), Ok(true));
        assert!(
            queue
                .take_ready(|_| Some(FileProgress { done: 0, total: 1 }))
                .is_none()
        );
        assert_eq!(queue.enqueue(file(2)), Ok(false));
        assert_eq!(
            queue.take_ready(complete).unwrap().file_conv,
            file(2).file_conv
        );
        queue.finish(file(2).file_conv);
        assert_eq!(queue.enqueue(file(2)), Ok(false));
        assert!(queue.take_ready(complete).is_none());
    }

    #[test]
    fn incomplete_first_file_does_not_block_other_ready_files_or_retry_terminal_failure() {
        let mut queue = PendingSaves::default();
        queue.enqueue(file(2)).unwrap();
        queue.enqueue(file(3)).unwrap();
        let ready = queue
            .take_ready(|conv| {
                Some(FileProgress {
                    done: u32::from(conv == file(3).file_conv),
                    total: 1,
                })
            })
            .unwrap();
        assert_eq!(ready.file_conv, file(3).file_conv);
        queue.finish(ready.file_conv); // A genuine save/verification/I/O error is terminal too.
        assert_eq!(queue.enqueue(file(3)), Ok(false));
        assert_eq!(
            queue.take_ready(complete).unwrap().file_conv,
            file(2).file_conv
        );
        assert!(queue.take_ready(complete).is_none());
    }

    #[test]
    fn bounded_entries_refuse_overflow_and_deleted_or_unknown_cards_release_slots() {
        let mut queue = PendingSaves::default();
        for n in 0..MAX_FILES {
            let mut entry = file(0);
            let mut id = [0; 32];
            id[..8].copy_from_slice(&(n as u64).to_le_bytes());
            entry.file_conv = ConversationId::new(id);
            queue.enqueue(entry).unwrap();
        }
        assert_eq!(queue.enqueue(file(9)), Err(()));
        assert!(queue.take_ready(|_| None).is_none());
        assert_eq!(queue.enqueue(file(9)), Ok(true));
    }

    #[test]
    fn recent_terminal_cache_eviction_never_evicts_waiting_work_or_blocks_new_files() {
        let mut queue = PendingSaves::default();
        queue.enqueue(file(2)).unwrap();
        for n in 0..MAX_FILES + 1 {
            let mut entry = file(0);
            let mut id = [0; 32];
            id[..8].copy_from_slice(&(n as u64).to_le_bytes());
            entry.file_conv = ConversationId::new(id);
            queue.enqueue(entry.clone()).unwrap();
            let ready = queue
                .take_ready(|conv| {
                    if conv == file(2).file_conv {
                        Some(FileProgress { done: 0, total: 1 })
                    } else {
                        complete(conv)
                    }
                })
                .unwrap();
            queue.finish(ready.file_conv);
        }
        assert_eq!(queue.pending.len(), 1);
        assert_eq!(queue.recent.len(), MAX_FILES);
        assert_eq!(
            queue.take_ready(complete).unwrap().file_conv,
            file(2).file_conv
        );
    }

    #[tokio::test]
    async fn actual_save_io_failure_is_reported_once_without_retrying_or_duplicate_callbacks() {
        use mesh_talk_core::{
            discovery::{Announce, Roster},
            identity::{account::Account, device::DeviceIdentity},
        };
        use std::{
            net::{IpAddr, Ipv4Addr},
            sync::Mutex,
        };
        let dir = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let account = Account::generate();
        let peer = DeviceIdentity::generate();
        let proof = Announce::new_with_account(&peer, &Account::generate(), "Peer", 9);
        let mut roster = Roster::default();
        roster.update(&proof, IpAddr::V4(Ipv4Addr::LOCALHOST), &identity.user_id());
        let (dm, _) = mpsc::unbounded_channel();
        let (channel, _) = mpsc::unbounded_channel();
        let (files, _) = mpsc::unbounded_channel();
        let node = Node::open_with_account(
            identity,
            account,
            Arc::new(Mutex::new(roster)),
            dm,
            channel,
            files,
            &dir.path().join("events.log"),
            &dir.path().join("sent.log"),
            "pw",
        )
        .unwrap();
        let source = dir.path().join("fixture.txt");
        std::fs::write(&source, b"fixture").unwrap();
        let (_, conv) = node
            .enqueue_file_dm(
                &peer.user_id(),
                &source,
                mesh_talk_core::file::FileKind::File,
            )
            .await
            .unwrap();
        let mut entry = file(2);
        entry.file_conv = conv;
        let blocked = dir.path().join("not-a-directory");
        std::fs::write(&blocked, []).unwrap();
        let (tx, rx) = mpsc::unbounded_channel();
        let (output, mut printed) = mpsc::unbounded_channel();
        let owner = participant(node.clone()).await;
        let work = owner.blocking_work();
        let runner = tokio::spawn(run(
            node,
            blocked,
            rx,
            move |line| {
                let _ = output.send(line.to_owned());
            },
            work,
        ));
        tx.send(entry.clone()).unwrap();
        let failure = tokio::time::timeout(Duration::from_secs(2), printed.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(failure.starts_with("file from peer: fixture.txt (1 bytes) save failed:"));
        tx.send(entry).unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(250), printed.recv())
                .await
                .is_err()
        );
        runner.abort();
        let _ = runner.await;
        owner.stop().await;
    }
}
