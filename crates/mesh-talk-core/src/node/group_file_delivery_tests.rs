//! Ordinary group files cross opaque federation without a direct client route.
use super::{Node, ReceiveDecision, ReceivedFile, test_support::node_with_files};
use crate::{
    discovery::Announce,
    eventlog::{ConversationId, EventId},
    identity::{account::Account, device::DeviceIdentity},
    postoffice::{PostOffice, federation::FederationDirectory},
};
use std::{
    collections::HashSet,
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

struct GroupRelayFixture {
    directory: tempfile::TempDir,
    a: Arc<Node>,
    b: Arc<Node>,
    offers: mpsc::UnboundedReceiver<ReceivedFile>,
    ap: Announce,
    bp: Announce,
    akeys: ([u8; 32], [u8; 32]),
    bkeys: ([u8; 32], [u8; 32]),
    aaccount: [u8; 32],
    baccount: [u8; 32],
    group: ConversationId,
    p: DeviceIdentity,
    q: DeviceIdentity,
    pproof: Announce,
    qproof: Announce,
    qaddr: SocketAddr,
    ps: Arc<Mutex<PostOffice>>,
    qs: Arc<Mutex<PostOffice>>,
    federation: FederationDirectory,
    tasks: Vec<JoinHandle<()>>,
}

fn duplicate(identity: &DeviceIdentity) -> DeviceIdentity {
    let (ed, x) = identity.secret_bytes();
    DeviceIdentity::from_secret_bytes(ed, x)
}

// These fixtures intentionally run no participant worker, so mailbox and raw
// signed-event intake must explicitly resume the same bounded channel/file work.
async fn settle_group_files(node: &Node, channel: ConversationId) {
    node.await_channel_metadata(channel).await.unwrap();
    for _ in 0..64 {
        let before = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts()
            .0;
        node.process_channel_file_reception(channel, "live")
            .unwrap();
        let after = node
            .log
            .lock()
            .unwrap()
            .repository()
            .unwrap()
            .body_read_counts()
            .0;
        assert!(
            after - before <= 64,
            "one file turn must retain its body budget"
        );
        if node.pending_channel_file().is_none() {
            return;
        }
        tokio::task::yield_now().await;
    }
    panic!("group file fixture must complete its bounded continuation");
}

impl GroupRelayFixture {
    async fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        for name in ["a", "b", "relays"] {
            std::fs::create_dir(directory.path().join(name)).unwrap();
        }
        // Neither client can complete a direct Noise handshake. Immediate EOF
        // also avoids platform-dependent connect waits on a closed TCP port.
        let rejecting = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = rejecting.local_addr().unwrap().port();
        let rejecting_task = tokio::spawn(async move {
            while let Ok((stream, _)) = rejecting.accept().await {
                drop(stream);
            }
        });
        let alice = DeviceIdentity::generate();
        let aa = Account::generate();
        let bob = DeviceIdentity::generate();
        let bob_account = Account::generate();
        let akeys = alice.secret_bytes();
        let bkeys = bob.secret_bytes();
        let aaccount = aa.secret_bytes();
        let baccount = bob_account.secret_bytes();
        let ap = Announce::new_with_account(&alice, &aa, "Alice", port);
        let bp = Announce::new_with_account(&bob, &bob_account, "Bob", port);
        let (a, _, _) = node_with_files(&directory.path().join("a"), alice, aa, &bp);
        let (b, _, offers) = node_with_files(&directory.path().join("b"), bob, bob_account, &ap);
        // Seed only genuine signed group setup controls. The offer and every
        // file byte below must travel through actual encrypted TCP mailboxes.
        let group = a
            .create_channel("Remote files", vec![bp.public()])
            .await
            .unwrap();
        let setup = a
            .log
            .lock()
            .unwrap()
            .events(&group)
            .unwrap()
            .into_iter()
            .collect::<Vec<_>>();
        for event in setup {
            b.log.lock().unwrap().append_durable(event).unwrap();
        }
        b.await_channel_metadata(group).await.unwrap();
        a.set_bridge_discovery_enabled(true);
        b.set_bridge_discovery_enabled(true);
        // Group authority must be sufficient; no private-DM permission is added.
        a.replace_verified_dm_pull_peers(vec![]);
        b.replace_verified_dm_pull_peers(vec![]);
        let p = DeviceIdentity::generate();
        let q = DeviceIdentity::generate();
        let pl = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let ql = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let paddr = pl.local_addr().unwrap();
        let qaddr = ql.local_addr().unwrap();
        let pproof = Announce::new_post_office(&p, "P", paddr.port());
        let qproof = Announce::new_post_office(&q, "Q", qaddr.port());
        let ps = Arc::new(Mutex::new(
            PostOffice::open(&directory.path().join("relays/p"), "pw", duplicate(&p)).unwrap(),
        ));
        let qs = Arc::new(Mutex::new(
            PostOffice::open(&directory.path().join("relays/q"), "pw", duplicate(&q)).unwrap(),
        ));
        let pt = tokio::spawn(
            super::postbox::run_federated_relay_accept_loop_with_directory(
                duplicate(&p),
                pl,
                ps.clone(),
                Arc::new(HashSet::from([q.user_id()])),
                FederationDirectory::new(),
            ),
        );
        let qt = tokio::spawn(
            super::postbox::run_federated_relay_accept_loop_with_directory(
                duplicate(&q),
                ql,
                qs.clone(),
                Arc::new(HashSet::from([p.user_id()])),
                FederationDirectory::new(),
            ),
        );
        a.roster
            .lock()
            .unwrap()
            .update(&pproof, paddr.ip(), &a.user_id());
        b.roster
            .lock()
            .unwrap()
            .update(&qproof, qaddr.ip(), &b.user_id());
        Self {
            directory,
            a,
            b,
            offers,
            ap,
            bp,
            akeys,
            bkeys,
            aaccount,
            baccount,
            group,
            p,
            q,
            pproof,
            qproof,
            qaddr,
            ps,
            qs,
            federation: FederationDirectory::new(),
            tasks: vec![rejecting_task, pt, qt],
        }
    }

    async fn connect_sender(&mut self) -> (SocketAddr, Announce) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let current = Announce::new_with_account(
            &self.a.identity,
            &self.a.account,
            "Recovery source",
            address.port(),
        );
        {
            let mut roster = self.b.roster.lock().unwrap();
            roster.forget(&self.a.identity.public());
            roster.update(&current, address.ip(), &self.b.user_id());
        }
        self.tasks
            .push(tokio::spawn(self.a.clone().run_accept_loop(listener)));
        (address, current)
    }

    async fn federate(&self) {
        self.federation
            .sync_with_relay(self.qaddr, &self.p, &self.q.public(), &self.ps)
            .await
            .unwrap();
    }

    async fn offer(&mut self) -> (EventId, ConversationId, Vec<u8>) {
        self.offer_expiring(None).await
    }

    async fn offer_expiring(
        &mut self,
        expires_at_ms: Option<u64>,
    ) -> (EventId, ConversationId, Vec<u8>) {
        let (manifest, file, payload) = self.enqueue_offer_expiring(expires_at_ms).await;
        self.federate().await;
        self.b.drain_from_post_office().await;
        settle_group_files(&self.b, self.group).await;
        let offer = self.offers.try_recv().expect("an authorized group offer must arrive through federation without granting private-DM access");
        assert_eq!(offer.event_id, manifest);
        assert_eq!(offer.file_conv, file);
        assert!(offer.is_channel);
        assert_eq!(self.b.file_progress(file).unwrap().unwrap().done, 0);
        (manifest, file, payload)
    }

    async fn enqueue_offer_expiring(
        &self,
        expires_at_ms: Option<u64>,
    ) -> (EventId, ConversationId, Vec<u8>) {
        self.enqueue_offer_with_size(expires_at_ms, crate::file::CHUNK_SIZE * 2 + 73)
            .await
    }

    async fn enqueue_offer_with_size(
        &self,
        expires_at_ms: Option<u64>,
        size: usize,
    ) -> (EventId, ConversationId, Vec<u8>) {
        let payload = vec![0x9d; size];
        let source = self.directory.path().join("ordinary-document.bin");
        std::fs::write(&source, &payload).unwrap();
        let (manifest, file) = self
            .a
            .enqueue_file_channel_progress_expiring_if(
                self.group,
                &source,
                crate::file::FileKind::File,
                |_| {},
                expires_at_ms,
                |commit| commit(),
            )
            .await
            .unwrap();
        // The manual attachment worker also needs the just-accepted signed
        // manifest's current authority before selecting recipient custody.
        self.a.await_channel_metadata(self.group).await.unwrap();
        self.a
            .flush_channel_file_record(self.group, file, manifest)
            .await;
        (manifest, file, payload)
    }

    async fn return_controls(&self) {
        self.b.drain_from_post_office().await;
        settle_group_files(&self.b, self.group).await;
        self.federate().await;
        self.a.drain_from_post_office().await;
        settle_group_files(&self.a, self.group).await;
    }

    async fn transfer_tick(&self) {
        // This is the existing production attachment worker seam. It must
        // retry relay-backed outgoing group work even with no incoming files.
        self.a.await_channel_metadata(self.group).await.unwrap();
        self.a.pull_pending_files().await;
        self.federate().await;
        self.b.drain_from_post_office().await;
        settle_group_files(&self.b, self.group).await;
    }

    fn restart_clients(&mut self) {
        // Both nodes are quiescent and run no background tasks. Release each
        // old writer before reopening its encrypted logs, rather than having
        // two Node instances own the same storage even briefly.
        let old_a = std::mem::replace(&mut self.a, self.b.clone());
        drop(old_a);
        let (a, _, _) = node_with_files(
            &self.directory.path().join("a"),
            DeviceIdentity::from_secret_bytes(self.akeys.0, self.akeys.1),
            Account::from_secret_bytes(self.aaccount),
            &self.bp,
        );
        self.a = a.clone();
        let old_b = std::mem::replace(&mut self.b, a.clone());
        drop(old_b);
        let (b, _, offers) = node_with_files(
            &self.directory.path().join("b"),
            DeviceIdentity::from_secret_bytes(self.bkeys.0, self.bkeys.1),
            Account::from_secret_bytes(self.baccount),
            &self.ap,
        );
        for node in [&a, &b] {
            node.set_bridge_discovery_enabled(true);
            node.replace_verified_dm_pull_peers(vec![]);
        }
        a.roster
            .lock()
            .unwrap()
            .update(&self.pproof, self.qaddr.ip(), &a.user_id());
        b.roster
            .lock()
            .unwrap()
            .update(&self.qproof, self.qaddr.ip(), &b.user_id());
        self.a = a;
        self.b = b;
        self.offers = offers;
    }
}

impl Drop for GroupRelayFixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_file_record_post_office_confirmation_does_not_claim_byte_delivery() {
    let f = GroupRelayFixture::new().await;
    let (manifest, file, _) = f.enqueue_offer_expiring(None).await;
    assert_eq!(
        f.a.channel_custody_counts(f.group, &[manifest]).unwrap(),
        vec![(Some(0), Some(1))],
        "only the encrypted file-message record has confirmed relay custody"
    );
    assert!(f.b.log.lock().unwrap().get(&manifest).unwrap().is_none());
    assert!(
        f.b.file_progress(file).unwrap().is_none(),
        "record custody cannot imply recipient card or chunk delivery"
    );
}

#[tokio::test]
async fn group_file_policy_is_independent_of_direct_auto_and_controls_both_routes() {
    let mut f = GroupRelayFixture::new().await;
    f.b.set_attachment_contact_auto(&f.a.account_id(), Some(true))
        .unwrap();
    let (offer, file, _) = f.offer().await;
    let check = |expected| {
        assert_eq!(f.b.attachment_consent_status(file).unwrap(), Some(expected));
        assert_eq!(
            f.b.attachment_consent_for_peer(file, offer, &f.ap.public())
                .unwrap(),
            expected
        );
        assert_eq!(
            f.b.attachment_chunk_author_allowed(file, &f.ap.ed25519_pub)
                .unwrap(),
            expected == ReceiveDecision::Accepted
        );
        let controls =
            f.b.file_consent_controls(&f.ap.public(), &[(file, offer)], true)
                .unwrap();
        assert_eq!(
            super::file_consent::Decision::open(&controls[0])
                .unwrap()
                .decision,
            expected
        );
    };
    check(ReceiveDecision::Pending);
    f.return_controls().await;
    f.transfer_tick().await;
    assert_eq!(f.b.file_progress(file).unwrap().unwrap().done, 0);
    f.b.set_attachment_group_auto(f.group, Some(true)).unwrap();
    check(ReceiveDecision::Accepted);
    f.b.set_attachment_contact_auto(&f.a.account_id(), Some(false))
        .unwrap();
    check(ReceiveDecision::Accepted);
    f.b.set_attachment_group_auto(f.group, None).unwrap();
    check(ReceiveDecision::Pending);
    f.b.set_attachment_global_auto(true).unwrap();
    check(ReceiveDecision::Accepted);
    f.b.set_attachment_group_auto(f.group, Some(false)).unwrap();
    check(ReceiveDecision::Pending);
    f.b.decide_attachment(file, true).unwrap();
    check(ReceiveDecision::Accepted);
    f.b.decide_attachment(file, false).unwrap();
    f.b.set_attachment_group_auto(f.group, Some(true)).unwrap();
    check(ReceiveDecision::Declined);
}

#[tokio::test]
async fn ordinary_group_file_crosses_federation_after_consent_and_client_restart() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut f = GroupRelayFixture::new().await;
        let (manifest, file, payload) = f.offer().await;
        f.return_controls().await;
        f.transfer_tick().await;
        assert_eq!(
            f.b.file_progress(file).unwrap().unwrap().done,
            0,
            "ordinary file bytes require explicit recipient consent"
        );
        f.b.decide_attachment(file, true).unwrap();
        f.return_controls().await;
        f.restart_clients();
        assert_eq!(
            f.b.attachment_consent_status(file).unwrap(),
            Some(ReceiveDecision::Accepted)
        );
        for _ in 0..8 {
            f.return_controls().await;
            f.transfer_tick().await;
            if f.b.file_ready_to_save(file).unwrap() {
                break;
            }
        }
        assert_eq!(
            f.b.read_file(file).expect(
                "consented ordinary group bytes must arrive without any direct client route"
            ),
            payload
        );
        assert_eq!(
            f.a.delivery_status(manifest),
            None,
            "group file transfer must not create private-DM delivery status"
        );
        let saved = f.directory.path().join("saved-document.bin");
        f.b.save_file(file, &saved).unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), payload);
        f.return_controls().await;
        let control =
            f.a.file_consent
                .lock()
                .unwrap()
                .received_control(manifest)
                .unwrap()
                .expect("verified group completion must return through federation");
        assert!(
            super::file_consent::Decision::open(&control)
                .unwrap()
                .completion
                .is_some(),
            "relay custody alone cannot replace verified recipient completion"
        );
        assert!(!f.ps.lock().unwrap().has(&control.id));
        assert!(!f.qs.lock().unwrap().has(&control.id));
    })
    .await
    .expect("group file federation must make bounded progress");
}

#[tokio::test]
async fn plain_channel_file_uses_signed_history_and_a_consented_native_pull() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let mut f = GroupRelayFixture::new().await;
        let payload = vec![0xAB; 256 * 1024];
        let source = f.directory.path().join("plain-channel.bin");
        std::fs::write(&source, &payload).unwrap();
        let (offer, file) =
            f.a.enqueue_plain_file_channel_progress_expiring_if(
                f.group,
                &source,
                crate::file::FileKind::File,
                |_| {},
                None,
                |accept| accept(),
            )
            .await
            .unwrap();
        f.a.flush_channel_file_record(f.group, file, offer).await;
        f.federate().await;
        f.b.drain_from_post_office().await;
        settle_group_files(&f.b, f.group).await;
        let received = f.offers.try_recv().unwrap();
        assert_eq!(received.file_conv, file);
        assert_eq!(received.size, payload.len() as u64);
        assert_eq!(received.name, "plain-channel.bin");
        let manifest = f.b.active_attachment_manifest(file).unwrap().unwrap();
        assert!(manifest.size() > received.size);
        assert_eq!(
            manifest.original_checksum(),
            crate::file::file_checksum(&payload)
        );
        assert_eq!(f.b.file_progress(file).unwrap().unwrap().done, 0);
        f.b.decide_attachment(file, true).unwrap();
        f.return_controls().await;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let current = Announce::new_with_account(
            &f.a.identity,
            &f.a.account,
            "Plain source",
            listener.local_addr().unwrap().port(),
        );
        f.b.roster
            .lock()
            .unwrap()
            .update(&current, "127.0.0.1".parse().unwrap(), &f.b.user_id());
        f.tasks
            .push(tokio::spawn(f.a.clone().run_accept_loop(listener)));
        while !f.b.file_ready_to_save(file).unwrap() {
            f.b.pull_pending_files_direct().await;
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(f.b.read_file(file).unwrap(), payload);
        let staged = f.directory.path().join("plain-channel-export.bin");
        f.b.save_file(file, &staged).unwrap();
        assert_eq!(std::fs::read(staged).unwrap(), payload);
    })
    .await
    .expect("a group member with the exact signed offer can pull the native file");
}

#[tokio::test]
async fn group_attachments_in_both_modes_complete_without_a_post_office() {
    Box::pin(tokio::time::timeout(Duration::from_secs(60), async {
        for plain in [false, true] {
            // The encrypted case replaces Bob's endpoint. Neither mode should
            // inherit the other's roster, pooled sessions or retained controls.
            let mut f = GroupRelayFixture::new().await;
            // Remove the optional service and every published route to it before
            // the cards or file bytes exist. Serve real inbound sessions only. The full accept
            // loop would start delivery and channel recovery alongside our
            // explicit file turns, once more for each replacement endpoint.
            for task in f.tasks.iter().skip(1) {
                task.abort();
            }
            let a_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let b_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let a_addr = a_listener.local_addr().unwrap();
            let b_addr = b_listener.local_addr().unwrap();
            let a_proof =
                Announce::new_with_account(&f.a.identity, &f.a.account, "Alice", a_addr.port());
            let b_proof =
                Announce::new_with_account(&f.b.identity, &f.b.account, "Bob", b_addr.port());
            for (node, peer, address) in [(&f.a, &b_proof, b_addr), (&f.b, &a_proof, a_addr)] {
                let mut roster = node.roster.lock().unwrap();
                roster.forget(&f.p.public());
                roster.forget(&f.q.public());
                roster.forget(&peer.public());
                roster.update(peer, address.ip(), &node.user_id());
                assert!(node.post_office_candidates(&roster).is_empty());
            }
            f.tasks.push(tokio::spawn(
                f.a.clone().run_inbound_connections_for_test(a_listener),
            ));
            f.tasks.push(tokio::spawn(
                f.b.clone().run_inbound_connections_for_test(b_listener),
            ));
            let payload = vec![if plain { 0xae } else { 0x37 }; 70 * crate::file::CHUNK_SIZE];
            let input = f.directory.path().join(if plain {
                "lan-plain.bin"
            } else {
                "lan-encrypted.bin"
            });
            std::fs::write(&input, &payload).unwrap();
            let kind = crate::file::FileKind::File;
            let (offer, file) = if plain {
                f.a.enqueue_plain_file_channel_progress_expiring_if(
                    f.group,
                    &input,
                    kind,
                    |_| {},
                    None,
                    |accept| accept(),
                )
                .await
                .unwrap()
            } else {
                f.a.enqueue_file_channel_progress_expiring_if(
                    f.group,
                    &input,
                    kind,
                    |_| {},
                    None,
                    |accept| accept(),
                )
                .await
                .unwrap()
            };
            f.a.flush_channel_file_record(f.group, file, offer).await;
            settle_group_files(&f.b, f.group).await;
            let received = f
                .offers
                .try_recv()
                .unwrap_or_else(|err| panic!("missing LAN offer for plain={plain}: {err}"));
            assert_eq!(received.file_conv, file);
            assert_eq!(f.b.file_progress(file).unwrap().unwrap().done, 0);
            if plain {
                f.b.decide_attachment(file, false).unwrap();
                let declined =
                    f.a.refresh_group_attachment_receipts(file, offer, None, || true)
                        .await
                        .unwrap();
                assert_eq!(declined.entries.len(), 1);
                assert_eq!(declined.entries[0].device_id, f.b.user_id());
                assert_eq!(
                    declined.entries[0].decision,
                    super::ReceiveDecision::Declined
                );
                assert!(declined.entries[0].progress.is_none());
                f.a.roster.lock().unwrap().forget(&b_proof.public());
                let unavailable =
                    f.a.refresh_group_attachment_receipts(file, offer, None, || true)
                        .await
                        .unwrap();
                assert_eq!(unavailable.entries.len(), 1);
                assert_eq!(
                    unavailable.entries[0].decision,
                    super::ReceiveDecision::Declined
                );
                f.a.roster
                    .lock()
                    .unwrap()
                    .update(&b_proof, b_addr.ip(), &f.a.user_id());
            }
            f.b.decide_attachment(file, true).unwrap();
            let accepted =
                f.a.refresh_group_attachment_receipts(file, offer, None, || true)
                    .await
                    .unwrap();
            assert_eq!(accepted.entries.len(), 1);
            assert_eq!(accepted.entries[0].device_id, f.b.user_id());
            assert_eq!(
                accepted.entries[0].decision,
                super::ReceiveDecision::Accepted
            );
            assert!(!accepted.entries[0].completed);
            let live = accepted.entries[0].progress.unwrap();
            let manifest = f.b.active_attachment_manifest(file).unwrap().unwrap();
            assert_eq!(manifest.original_size(), payload.len() as u64);
            assert_eq!((live.done, live.total), (0, manifest.chunk_count()));
            assert_eq!(manifest.size() > manifest.original_size(), plain);
            let unrelated = f.p.public();
            assert!(
                f.b.direct_group_file_progress(file, offer, &unrelated)
                    .unwrap()
                    .is_none()
            );

            // The outer deadline bounds both modes. Do not enter the export
            // race with a partial file, or a download stall looks like a
            // missing withdrawal callback. Only new chunks renew this wait.
            let mut done = live.done;
            let mut last_progress = tokio::time::Instant::now();
            loop {
                f.b.pull_pending_files_direct().await;
                if f.b.file_ready_to_save(file).unwrap() {
                    break;
                }
                let progress = f.b.file_progress(file).unwrap().unwrap();
                if progress.done > done {
                    done = progress.done;
                    last_progress = tokio::time::Instant::now();
                }
                assert!(
                    last_progress.elapsed() < Duration::from_secs(12),
                    "LAN download stalled before export for plain={plain} at {done}/{} chunks",
                    progress.total
                );
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            let denied = input.with_extension("denied");
            f.b.decide_attachment(file, false).unwrap();
            let rejected = f.b.save_manual_export_if(
                "bob",
                super::ManualExportSource::Attachment(file),
                super::ManualExportDestination::SelectedFile(&denied),
                |_| {},
                |publish| publish(),
            );
            assert!(matches!(rejected, Err(super::NodeError::Authorization(_))));
            assert!(!denied.exists());
            f.b.decide_attachment(file, true).unwrap();
            let mut consent_withdrawn = false;
            let rejected = f.b.save_manual_export_if(
                "bob",
                super::ManualExportSource::Attachment(file),
                super::ManualExportDestination::SelectedFile(&denied),
                |_| {
                    if !consent_withdrawn {
                        f.b.decide_attachment(file, false).unwrap();
                        consent_withdrawn = true;
                    }
                },
                |publish| publish(),
            );
            assert!(
                consent_withdrawn,
                "export returned before withdrawal for plain={plain} with {rejected:?}"
            );
            assert!(matches!(rejected, Err(super::NodeError::Authorization(_))));
            assert!(!denied.exists());
            f.b.decide_attachment(file, true).unwrap();
            let output = input.with_extension("saved");
            f.b.save_file(file, &output).unwrap();
            assert_eq!(std::fs::read(output).unwrap(), payload);
            if !plain {
                assert!(
                    f.b.delivery
                        .lock()
                        .unwrap()
                        .file_completion(offer)
                        .is_some()
                );
                f.a.roster.lock().unwrap().forget(&b_proof.public());
                // A missed refresh must retain acceptance without inventing
                // progress or completion from Bob's local export.
                let unavailable =
                    f.a.refresh_group_attachment_receipts(file, offer, None, || true)
                        .await
                        .unwrap();
                assert_eq!(unavailable.entries.len(), 1);
                let cached = &unavailable.entries[0];
                assert_eq!(cached.device_id, f.b.user_id());
                assert_eq!(cached.decision, ReceiveDecision::Accepted);
                assert!(!cached.completed);
                assert!(cached.progress.is_none());

                // A new port forces a fresh authenticated session instead of
                // depending on an idle socket surviving the large transfer.
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let returning =
                    Announce::new_with_account(&f.b.identity, &f.b.account, "Bob", addr.port());
                f.tasks.push(tokio::spawn(
                    f.b.clone().run_inbound_connections_for_test(listener),
                ));
                f.a.roster
                    .lock()
                    .unwrap()
                    .update(&returning, addr.ip(), &f.a.user_id());
            }
            let complete =
                f.a.refresh_group_attachment_receipts(file, offer, None, || true)
                    .await
                    .unwrap();
            assert_eq!(complete.entries.len(), 1);
            assert_eq!(complete.entries[0].device_id, f.b.user_id());
            assert!(
                complete.entries[0].completed,
                "missing verified completion for plain={plain}"
            );
        }
    }))
    .await
    .expect("ordinary group attachments must transfer over LAN without relay custody");
}

#[tokio::test]
async fn plain_group_attachment_is_held_for_an_offline_member_without_private_dm_access() {
    use crate::postoffice::{IndexedPostOffice, federation::IndexedRelayEndpoint};
    use crate::storage::profile::ProfileStorageLease;
    use crate::transport::SecureChannel;

    tokio::time::timeout(Duration::from_secs(45), async {
        let mut fixture = GroupRelayFixture::new().await;
        let profile = fixture.directory.path().join("indexed-native-relay");
        std::fs::create_dir(&profile).unwrap();
        let relay = Arc::new(DeviceIdentity::generate());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let office = IndexedPostOffice::open_with_lease(
            ProfileStorageLease::acquire(&profile).unwrap(),
            &profile.join("events.log"),
            "pw",
            duplicate(&relay),
        ).unwrap();
        let endpoint = Arc::new(IndexedRelayEndpoint::new(office, None, None));
        let proof = Announce::new_post_office(&relay, "Native file relay", address.port());
        let relay_id = relay.public().user_id();
        for member in [&fixture.a, &fixture.b] {
            member.roster.lock().unwrap().update(&proof, address.ip(), &member.user_id());
            member.set_bridge_hub_id(Some(&relay_id)).unwrap();
        }
        fixture.tasks.push(tokio::spawn(async move {
            let mut sessions = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    connection = listener.accept() => {
                        let (socket, _) = connection.unwrap();
                        let relay = relay.clone();
                        let endpoint = endpoint.clone();
                        sessions.spawn(async move {
                            if let Ok(channel) = SecureChannel::accept(socket, &relay).await {
                                let _ = endpoint.serve_tcp_connection_checked(channel, &relay).await;
                            }
                        });
                    }
                    _ = sessions.join_next(), if !sessions.is_empty() => {}
                }
            }
        }));
        let payload = vec![0xAB; 512 * 1024 + 17];
        let source = fixture.directory.path().join("group-offline.bin");
        std::fs::write(&source, &payload).unwrap();
        let (offer, file) = fixture.a.enqueue_plain_file_channel_progress_expiring_if(
            fixture.group, &source, crate::file::FileKind::File, |_| {}, None, |commit| commit(),
        ).await.unwrap();
        fixture.a.await_channel_metadata(fixture.group).await.unwrap();
        fixture.a.flush_channel_file_record(fixture.group, file, offer).await;
        let body = format!(".raw-{}.bin", hex::encode(file.as_bytes()));
        loop {
            fixture.a.pull_pending_files().await;
            let retained = std::fs::read_dir(&profile).unwrap().flatten()
                .find(|entry| entry.path().extension().is_some_and(|part| part == "plain-custody"))
                .into_iter().flat_map(|entry| std::fs::read_dir(entry.path()).into_iter().flatten().flatten())
                .map(|entry| entry.path().join(&body)).find(|path| path.is_file());
            if let Some(retained) = retained {
                assert_ne!(std::fs::read(retained).unwrap(), payload);
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // The sender never opens a direct listener. Its post-office job is
        // done before the recipient reconciles the group history and approves.
        while fixture.b.file_progress(file).unwrap().is_none() {
            fixture.b.drain_from_post_office().await;
            settle_group_files(&fixture.b, fixture.group).await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert_eq!(fixture.b.file_progress(file).unwrap().unwrap().done, 0);
        fixture.b.decide_attachment(file, true).unwrap();
        while !fixture.b.file_ready_to_save(file).unwrap() {
            fixture.b.pull_pending_files_direct().await;
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        let target = fixture.directory.path().join("group-offline-export.bin");
        fixture.b.save_file(file, &target).unwrap();
        assert_eq!(std::fs::read(target).unwrap(), payload);
    }).await.expect("eligible group members can recover a plain attachment from its post office");
}

#[tokio::test]
async fn one_attachment_decision_does_not_rediscover_other_offers() {
    let mut f = GroupRelayFixture::new().await;
    let (_, first, _) = f.offer().await;
    let (_, second, _) = f.offer().await;
    assert_ne!(first, second);
    let book = f.b.files.lock().unwrap().clone();
    let turn = || {
        f.b.attachment_consent
            .lock()
            .unwrap()
            .begin_download_turn(&book)
            .unwrap()
            .jobs
    };
    let initial = turn();
    assert_eq!(initial.len(), 2);
    for work in initial {
        book.finish_download(work).unwrap();
    }
    assert!(turn().is_empty());
    let db = f.b.storage.database();
    let generation = || f.b.attachment_consent.lock().unwrap().generation().unwrap();
    let previous = generation();
    let demand = f.b.file_download_demand.subscribe();
    let outgoing = f.b.group_file_changes.subscribe();
    let progress = f.b.subscribe_file_changes();
    db.transaction(|c| {
        c.execute_batch(
            "CREATE TEMP TRIGGER reject_ticket BEFORE INSERT ON file_download_pending
                         BEGIN SELECT RAISE(ABORT,'reject ticket'); END;",
        )?;
        Ok(())
    })
    .unwrap();
    assert!(f.b.decide_attachment(second, false).is_err());
    assert_eq!(generation(), previous);
    assert!(!demand.has_changed().unwrap());
    assert_eq!(
        f.b.attachment_consent_status(second).unwrap(),
        Some(ReceiveDecision::Pending)
    );
    assert!(turn().is_empty());
    db.transaction(|c| {
        c.execute_batch("DROP TRIGGER reject_ticket")?;
        Ok(())
    })
    .unwrap();
    let commits = db.successful_write_commits();
    f.b.decide_attachment(second, false).unwrap();
    assert_eq!(db.successful_write_commits() - commits, 1);
    assert!(demand.has_changed().unwrap());
    assert!(progress.has_changed().unwrap());
    assert!(
        !outgoing.has_changed().unwrap(),
        "inbound consent woke authored history"
    );
    assert_eq!(
        generation(),
        previous + 1,
        "publication decisions still fence stale readers"
    );
    let reads = crate::storage::database::observations::READ_GUARDS.get();
    let changed = turn();
    assert_eq!(
        crate::storage::database::observations::READ_GUARDS.get(),
        reads,
        "the download turn must not open a separate policy read"
    );
    assert_eq!(changed.len(), 1, "one decision reopened settled history");
    assert_eq!(changed[0].file, second);
    book.finish_download(changed[0]).unwrap();
    // Simulate interruption between a broad policy write and its wake.
    // A later decision must not acknowledge the missed scan.
    f.b.attachment_consent
        .lock()
        .unwrap()
        .set_global_auto(true)
        .unwrap();
    f.b.decide_attachment(second, true).unwrap();
    let all = turn();
    assert_eq!(all.len(), 2, "broad preferences must still revisit history");
}

#[tokio::test]
async fn empty_signed_window_paces_large_source_without_parking_short_custody() {
    use super::serving::FilePullCoverage;
    use crate::file::{FileKind, FileManifestV2, FileManifestV3};
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut f = GroupRelayFixture::new().await;
    // A compact, signed offer whose author no longer holds any chunks.
    // No need to stage 64 MiB just to exercise the size boundary.
    let size = crate::postoffice::LARGE_ATTACHMENT_BYTES + 1;
    let file = ConversationId::new([0x31; 32]);
    let manifest = FileManifestV3 {
        kind: FileKind::File,
        image_dimensions: None,
        v2: FileManifestV2 {
            file_conv: file,
            name: "unavailable.bin".into(),
            mime: "application/octet-stream".into(),
            size,
            chunk_size: crate::file::CHUNK_SIZE as u32,
            chunk_count: crate::file::chunk_count_for(size),
            chunk_hashes: vec![],
            checksum: [0x42; 32],
            file_key: [0x53; 32],
            file_nonce: [0x64; 8],
        },
    };
    let card =
        f.a.enqueue_channel_payload_if(
            f.group,
            crate::expiry::wrap(&super::files::outgoing_manifest_bytes(&manifest), None),
            crate::eventlog::EventKind::FileManifest,
            None,
            &mut |commit| commit(),
        )
        .unwrap();
    f.a.await_channel_metadata(f.group).await.unwrap();
    f.a.flush_channel_file_record(f.group, file, card).await;
    f.federate().await;
    f.b.drain_from_post_office().await;
    settle_group_files(&f.b, f.group).await;
    assert_eq!(f.offers.try_recv().unwrap().event_id, card);
    f.b.decide_attachment(file, true).unwrap();
    f.connect_sender().await;

    let direct = Arc::new(AtomicUsize::new(0));
    let office = Arc::new(AtomicUsize::new(0));
    let (requests, fallbacks) = (direct.clone(), office.clone());
    let (sender, relay) = (f.a.identity.public(), f.q.public());
    *f.b.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, stage| {
        if peer == sender && stage == "signed_attachment_source" {
            requests.fetch_add(1, Ordering::Relaxed);
        }
        if peer == relay && stage == "dial_privacy_gate_wait" {
            fallbacks.fetch_add(1, Ordering::Relaxed);
        }
    }));
    for _ in 0..2 {
        let previous = office.load(Ordering::Relaxed);
        assert_eq!(
            f.b.pull_pending_files_in_runtime().await,
            FilePullCoverage::Partial
        );
        assert!(
            office.load(Ordering::Relaxed) > previous,
            "short custody must remain eligible"
        );
        assert!(f.b.files.lock().unwrap().pending_for_test(file));
    }
    assert_eq!(
        direct.load(Ordering::Relaxed),
        1,
        "an office retry redialed the same empty file source"
    );
    f.b.pull_pending_files_direct().await;
    assert_eq!(
        direct.load(Ordering::Relaxed),
        2,
        "explicit pull must bypass pacing"
    );
    f.b.decide_attachment(file, false).unwrap();
    let before = office.load(Ordering::Relaxed);
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(direct.load(Ordering::Relaxed), 2);
    assert_eq!(office.load(Ordering::Relaxed), before);
}

#[tokio::test]
async fn empty_signed_window_paces_only_the_unchanged_background_source() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    let mut f = GroupRelayFixture::new().await;
    let (_, other, _) = f.offer().await;
    let (_, file, payload) = f.offer().await;
    assert_ne!(other, file);
    f.b.decide_attachment(file, true).unwrap();
    // Keep the real offer, but retire just the source's signed bodies.
    let chunks = {
        let mut log = f.a.log.lock().unwrap();
        let chunks = log.events(&file).unwrap();
        assert!(!chunks.is_empty());
        assert_eq!(log.drop_conversation(&file).unwrap(), chunks.len());
        chunks
    };
    let (address, current) = f.connect_sender().await;
    let directory_proof = current.clone();
    let original = f.a.identity.public();
    let repairs = f.b.roster.lock().unwrap().subscribe_direct_repairs();
    let attempts = Arc::new(AtomicUsize::new(0));
    let observed = attempts.clone();
    let source = original.clone();
    let receiver = Arc::downgrade(&f.b);
    *f.b.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, stage| {
        if peer == source
            && stage == "signed_attachment_source"
            && observed.fetch_add(1, Ordering::Relaxed) == 0
        {
            // This SDK fixture has no public presence exchange. Deliver the
            // signed announcement through the real handshake observer between
            // source selection and the first loopback request.
            receiver
                .upgrade()
                .unwrap()
                .remember_peer(&peer, Some(&current), address.ip())
                .unwrap();
        }
    }));
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts.load(Ordering::Relaxed), 1);
    assert!(
        repairs.has_changed().unwrap(),
        "the authenticated announcement recovered the route"
    );
    assert!(
        f.b.file_source_retries
            .lock()
            .unwrap()
            .status(&(file, original.ed25519_pub))
            .is_some(),
        "the empty bitmap and fallback must have completed"
    );
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        1,
        "a queued notification for the route just used must not redial the empty source"
    );
    let mut channel = f.b.privacy_sync_dial(address, &original).await.unwrap();
    let author = crate::eventlog::Author::from_ed25519(original.ed25519_pub);
    assert_eq!(
        super::session::request_signed_chunk_availability(&mut channel, file, author, 0, 3)
            .await
            .unwrap(),
        Some(vec![false; 3]),
    );
    drop(channel);
    tokio::time::sleep(Duration::from_millis(550)).await;
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "first repair stays prompt"
    );
    f.b.decide_attachment(other, false).unwrap();
    {
        let _busy = f.b.file_pull_gate.lock().await;
        assert_eq!(
            f.b.pull_pending_files_in_runtime().await,
            crate::node::serving::FilePullCoverage::Partial
        );
    }
    for turn in 0..8 {
        // The directory points at another office. The original sender
        // is still reachable on exactly the same authenticated socket.
        let relay = SocketAddr::new(address.ip(), 24000 + turn % 6);
        {
            let mut roster = f.b.roster.lock().unwrap();
            assert!(
                roster
                    .update_relayed(&directory_proof, relay, &f.b.user_id())
                    .accepted()
            );
            let peer = roster.get(&original.user_id()).unwrap();
            assert_eq!(peer.addr, address);
            assert!(peer.routes.iter().any(|route| route.addr == relay));
        }
        assert_eq!(
            f.b.pull_pending_files_in_runtime().await,
            crate::node::serving::FilePullCoverage::AllCandidates
        );
    }
    assert_eq!(
        attempts.load(Ordering::Relaxed),
        2,
        "unrelated wakes repeated an empty exchange"
    );
    assert!(f.b.files.lock().unwrap().pending_for_test(file));
    f.b.pull_pending_files_direct().await;
    assert_eq!(attempts.load(Ordering::Relaxed), 3);
    for chunk in chunks {
        f.a.log.lock().unwrap().append_durable(chunk).unwrap();
    }
    f.b.note_file_download_demand(file);
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts.load(Ordering::Relaxed), 4);
    assert_eq!(f.b.read_file(file).unwrap(), payload);
    assert!(!f.b.files.lock().unwrap().pending_for_test(file));
}

#[tokio::test]
async fn cached_group_media_without_completion_recovers_signed_chunks_and_retires_work() {
    let mut f = GroupRelayFixture::new().await;
    let mut payload = vec![0x7a; crate::file::CHUNK_SIZE * 2 + 71];
    payload[..8].copy_from_slice(b"\x89PNG\r\n\x1a\n");
    let source = f.directory.path().join("recovery.png");
    std::fs::write(&source, &payload).unwrap();
    let (manifest, file) =
        f.a.enqueue_file_channel_progress_expiring_if(
            f.group,
            &source,
            crate::file::FileKind::Media,
            |_| {},
            None,
            |commit| commit(),
        )
        .await
        .unwrap();
    f.a.await_channel_metadata(f.group).await.unwrap();
    f.a.flush_channel_file_record(f.group, file, manifest).await;
    f.federate().await;
    f.b.drain_from_post_office().await;
    settle_group_files(&f.b, f.group).await;
    let stored = f.b.active_attachment_manifest(file).unwrap().unwrap();
    assert_eq!(f.b.retained_attachment_progress(&stored).unwrap().done, 0);
    assert_eq!(
        f.b.attachment_consent_status(file).unwrap(),
        Some(super::ReceiveDecision::Accepted)
    );
    // Reopening can find exportable bytes before a recipient completion exists.
    f.b.media
        .store_from_path(file, stored.name(), &source)
        .unwrap();
    let shown = f.b.file_progress(file).unwrap().unwrap();
    assert_eq!(shown.done, shown.total);
    assert!(!f.b.local_media_recovery_complete(file).unwrap());
    assert!(!f.b.has_verified_file_completion(file));
    f.b.files.lock().unwrap().request_download(file).unwrap();
    assert!(f.b.files.lock().unwrap().pending_for_test(file));
    // The existing source accepts TCP and closes without a handshake.
    // Count admissions, including those rejected by transport pacing.
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = Arc::clone(&attempts);
    let original = f.a.identity.public();
    *f.b.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, stage| {
        if peer == original && stage == "signed_attachment_source" {
            observed.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }));
    let attempts = || attempts.load(std::sync::atomic::Ordering::Relaxed);
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts(), 1);
    // Preserve the prompt first retry for a sender still publishing its chunks.
    tokio::time::sleep(Duration::from_millis(550)).await;
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts(), 2);
    for id in 0..8 {
        f.b.note_file_download_demand(ConversationId::new([id; 32]));
        f.b.pull_pending_files_in_runtime().await;
    }
    assert_eq!(
        attempts(),
        2,
        "unrelated wakes must leave the source parked"
    );
    assert!(!f.b.has_verified_file_completion(file));
    assert!(f.b.files.lock().unwrap().pending_for_test(file));
    f.b.pull_pending_files_direct().await;
    assert_eq!(attempts(), 3, "explicit pulls bypass background pacing");
    f.b.files.lock().unwrap().request_download(file).unwrap();
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts(), 4, "a newer durable revision is new work");
    f.b.note_file_download_demand(file);
    f.b.pull_pending_files_in_runtime().await;
    assert_eq!(attempts(), 5, "new demand must interrupt the wait");
    *f.b.account_client_test_hook.lock().unwrap() = None;
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let current = Announce::new_with_account(
        &f.a.identity,
        &f.a.account,
        "Direct recovery source",
        listener.local_addr().unwrap().port(),
    );
    f.b.roster
        .lock()
        .unwrap()
        .update(&current, "127.0.0.1".parse().unwrap(), &f.b.user_id());
    f.tasks
        .push(tokio::spawn(f.a.clone().run_accept_loop(listener)));
    for _ in 0..8 {
        f.b.pull_pending_files_in_runtime().await;
        if f.b.has_verified_file_completion(file) {
            break;
        }
    }
    assert!(
        f.b.has_verified_file_completion(file),
        "exportable bytes cannot replace recovery of signed chunks"
    );
    assert_eq!(f.b.read_media(file).as_deref(), Some(payload.as_slice()));
    // Discovery also tracks unrelated event-log work. Run the next normal
    // turn and verify this exact download has not been requeued.
    f.b.retry_file_receives();
    f.b.pull_pending_files_direct().await;
    assert!(!f.b.files.lock().unwrap().pending_for_test(file));
}

#[tokio::test]
async fn accepted_group_download_after_restart_pulls_direct_without_new_demand() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut f = GroupRelayFixture::new().await;
        let (manifest, file, payload) = f.offer().await;
        f.b.decide_attachment(file, true).unwrap();
        let before = f.b.file_consent_controls(&f.a.identity.public(), &[(file, manifest)], false).unwrap();
        assert_eq!(before.len(), 1);
        f.restart_clients();
        settle_group_files(&f.b, f.group).await;
        assert_eq!(f.b.file_consent_controls(&f.a.identity.public(), &[(file, manifest)], false).unwrap(), before);
        assert!(f.b.file_progress(file).unwrap().is_some_and(|progress| progress.done < progress.total));
        // Remove all relay payloads. The accepted receiver's direct download
        // owner must recover independently of custody dispatch and reapproval.
        *f.ps.lock().unwrap() = PostOffice::open(&f.directory.path().join("empty-p.log"), "pw", DeviceIdentity::generate()).unwrap();
        *f.qs.lock().unwrap() = PostOffice::open(&f.directory.path().join("empty-q.log"), "pw", DeviceIdentity::generate()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let current = Announce::new_with_account(&f.a.identity, &f.a.account,
            "Direct recovery source", listener.local_addr().unwrap().port());
        f.b.roster.lock().unwrap().update(&current, "127.0.0.1".parse().unwrap(), &f.b.user_id());
        let source = f.a.clone();
        f.tasks.push(tokio::spawn(source.run_accept_loop(listener)));
        for _ in 0..8 {
            f.b.pull_pending_files_direct().await;
            if f.b.file_ready_to_save(file).unwrap() { break; }
        }
        assert_eq!(f.b.read_file(file).expect("the unchanged Accepted receiver must recover actual bytes from its returning source"), payload);
        assert_eq!(f.b.file_consent_controls(&f.a.identity.public(), &[(file, manifest)], false).unwrap(), before,
            "direct recovery must not invent a new receiver approval or demand revision");
    }).await.expect("accepted direct recovery must make bounded progress");
}

#[tokio::test]
async fn declined_group_file_and_removed_recipient_do_not_receive_relay_chunks() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut f = GroupRelayFixture::new().await;
        let (_, file, _) = f.offer().await;
        f.b.decide_attachment(file, true).unwrap();
        f.return_controls().await;
        f.b.decide_attachment(file, false).unwrap();
        f.return_controls().await;
        f.transfer_tick().await;
        assert_eq!(
            f.b.file_progress(file).unwrap().unwrap().done,
            0,
            "a newer decline must revoke an earlier signed approval before upload"
        );
        f.b.decide_attachment(file, true).unwrap();
        f.return_controls().await;
        f.a.remove_channel_member(f.group, &f.b.user_id())
            .await
            .unwrap();
        f.transfer_tick().await;
        assert_eq!(
            f.b.file_progress(file).unwrap().unwrap().done,
            0,
            "an approval cannot outlive current membership in its exact group"
        );
        assert!(f.b.read_file(file).is_err());
    })
    .await
    .expect("revoked group transfers must remain bounded");
}

#[tokio::test]
async fn expired_group_file_cannot_export_chunks_after_prior_recipient_approval() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut f = GroupRelayFixture::new().await;
        let deadline = super::node::now_millis() + 5_000;
        let (manifest, file, _) = f.offer_expiring(Some(deadline)).await;
        f.b.decide_attachment(file, true).unwrap();
        f.return_controls().await;
        let approved =
            f.a.file_consent
                .lock()
                .unwrap()
                .received_control(manifest)
                .unwrap()
                .expect("the sender must first durably receive the exact approval");
        assert_eq!(
            super::file_consent::Decision::open(&approved)
                .unwrap()
                .decision,
            ReceiveDecision::Accepted
        );
        let last_chunk =
            f.a.log
                .lock()
                .unwrap()
                .events(&file)
                .unwrap()
                .into_iter()
                .last()
                .unwrap()
                .clone();
        let outer = crate::postoffice::opaque::RelayMailbox::federated(
            &f.a.identity,
            &f.b.identity.public(),
        )
        .unwrap()
        .wrap(&last_chunk)
        .unwrap()
        .id;
        assert!(!f.ps.lock().unwrap().has(&outer));
        assert!(!f.qs.lock().unwrap().has(&outer));
        // Expiry uses the persisted wall-clock deadline rather than Tokio's
        // monotonic timer, so wait for the genuine outgoing policy to expire.
        let remaining = deadline.saturating_sub(super::node::now_millis());
        tokio::time::sleep(Duration::from_millis(remaining + 20)).await;
        f.transfer_tick().await;
        assert!(
            !f.ps.lock().unwrap().has(&outer) && !f.qs.lock().unwrap().has(&outer),
            "an old accepted control must not export expired ciphertext to either relay"
        );
        assert!(f.b.log.lock().unwrap().events(&file).unwrap().is_empty());
        assert!(f.b.read_file(file).is_err());
    })
    .await
    .expect("expired group work must terminate within its bounded retry turn");
}

#[tokio::test]
async fn consent_page_shares_only_the_current_group_projection() {
    let mut f = GroupRelayFixture::new().await;
    let (first, accepted, _) = f.offer().await;
    let (second, declined, _) = f
        .enqueue_offer_with_size(None, crate::file::CHUNK_SIZE + 17)
        .await;
    f.federate().await;
    f.b.drain_from_post_office().await;
    settle_group_files(&f.b, f.group).await;
    assert_eq!(f.offers.try_recv().unwrap().event_id, second);
    assert_ne!(first, second);
    assert_ne!(accepted, declined);
    f.b.decide_attachment(accepted, true).unwrap();
    f.b.decide_attachment(declined, false).unwrap();

    let sender = f.a.identity.public();
    let offers = [(accepted, first), (declined, second)];
    let single = |offer| {
        f.b.file_consent_controls(&sender, &[offer], true)
            .unwrap()
            .pop()
            .expect("each decision produces its own signed control")
    };
    let expected = offers.map(single);
    assert_ne!(expected[0], expected[1]);
    for _ in 0..2 {
        let before = f.b.channel_checkpoints.projection_hydrations();
        let controls = f.b.file_consent_controls(&sender, &offers, true).unwrap();
        assert_eq!(controls, expected);
        assert_eq!(
            f.b.channel_checkpoints.projection_hydrations() - before,
            1,
            "hydrate once per page, including on the next publication"
        );
    }

    let mismatched = [(accepted, first), (accepted, second)];
    assert_eq!(
        f.b.file_consent_controls(&sender, &mismatched, true)
            .unwrap(),
        &expected[..1],
        "a shared group cannot authorize a different file for the second manifest"
    );

    // Model a publication changing between the visibility and projection reads.
    let checkpoints = &f.b.channel_checkpoints;
    let mut stale = checkpoints.source_binding(f.group).unwrap().unwrap();
    stale.revision += 1;
    let before = checkpoints.projection_hydrations();
    assert!(matches!(
        checkpoints.published_projection_at(f.group, Some(stale)),
        Err(crate::eventlog::LogError::StaleCursor)
    ));
    assert_eq!(checkpoints.projection_hydrations(), before);
}

#[tokio::test]
async fn mailbox_discovery_keeps_current_groups_when_another_projection_is_stale() {
    use crate::eventlog::{Event, EventKind};
    let f = GroupRelayFixture::new().await;
    let other = DeviceIdentity::generate();
    let proof = Announce::new_with_account(&other, &Account::generate(), "Other", f.ap.tcp_port);
    f.a.roster
        .lock()
        .unwrap()
        .update(&proof, f.qaddr.ip(), &f.a.user_id());
    let group =
        f.a.create_channel("Changing", vec![proof.public()])
            .await
            .unwrap();
    let proofs = [f.bp.clone(), proof, f.bp.clone()];
    let reads = || f.a.channel_checkpoints.state_hydrations();
    let before = reads();
    assert!(f.a.group_mailbox_peers(&[], []).0.is_empty());
    assert_eq!(reads(), before);
    let mut substituted = f.bp.public();
    substituted.x25519_pub = other.public().x25519_pub;
    let (peers, pending) = f.a.group_mailbox_peers(&proofs, [&substituted]);
    assert!(!pending);
    assert_eq!(peers.len(), 2);
    assert!(peers.iter().any(|p| p.public() == f.bp.public()));
    assert!(peers.iter().any(|p| p.public() == other.public()));
    assert_eq!(
        reads() - before,
        2,
        "visit each current group once across all candidate devices"
    );
    {
        let mut log = f.a.log.lock().unwrap();
        let (parents, lamport) = log.prepare(&group).unwrap();
        log.append(Event::new(
            &other,
            group,
            1,
            parents,
            lamport,
            1,
            EventKind::ChannelLeave,
            vec![],
        ))
        .unwrap();
    }
    let (peers, pending) = f.a.group_mailbox_peers(&proofs, []);
    assert!(pending);
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].public(), f.bp.public());
    f.a.await_channel_metadata(group).await.unwrap();
    let (peers, pending) = f.a.group_mailbox_peers(&proofs, []);
    assert!(!pending);
    assert_eq!(peers.len(), 1);
    assert_eq!(peers[0].public(), f.bp.public());
}

#[tokio::test]
async fn malformed_and_other_group_consent_cannot_authorize_group_file_chunks() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let mut f = GroupRelayFixture::new().await;
        let (manifest, file, _) = f.offer().await;
        let outsider = DeviceIdentity::generate();
        let outsider_account = Account::generate();
        let proof = Announce::new_with_account(
            &outsider,
            &outsider_account,
            "Member of another group",
            f.ap.tcp_port,
        );
        f.a.roster
            .lock()
            .unwrap()
            .update(&proof, f.qaddr.ip(), &f.a.user_id());
        f.a.create_channel("Unrelated group", vec![proof.public()])
            .await
            .unwrap();
        assert!(f.a.group_member(&proof.public()).unwrap());
        let decision = super::file_consent::Decision {
            file,
            manifest,
            sender: f.a.identity.public(),
            recipient: proof.public(),
            sender_account: Some(f.a.account_id()),
            recipient_account: outsider_account.account_id(),
            decision: ReceiveDecision::Accepted,
            completion: None,
        };
        let unrelated = decision.event(&outsider, 1).unwrap();
        assert!(
            f.a.accept_file_consent_event(&unrelated, &proof.public())
                .unwrap()
        );
        assert!(
            f.a.file_consent
                .lock()
                .unwrap()
                .received_control(manifest)
                .unwrap()
                .is_none()
        );
        let mut correct = decision;
        correct.recipient = f.b.identity.public();
        correct.recipient_account = f.b.account_id();
        let mut malformed = correct.event(&f.b.identity, 1).unwrap();
        *malformed.ciphertext.last_mut().unwrap() ^= 1;
        assert!(
            f.a.accept_file_consent_event(&malformed, &f.b.identity.public())
                .unwrap()
        );
        let mut wrong_file = correct;
        wrong_file.file = ConversationId::new([0x52; 32]);
        let wrong_scope = wrong_file.event(&f.b.identity, 2).unwrap();
        assert!(
            f.a.accept_file_consent_event(&wrong_scope, &f.b.identity.public())
                .unwrap()
        );
        assert!(
            f.a.file_consent
                .lock()
                .unwrap()
                .received_control(manifest)
                .unwrap()
                .is_none()
        );
        f.transfer_tick().await;
        assert_eq!(f.b.file_progress(file).unwrap().unwrap().done, 0);
        assert!(f.b.read_file(file).is_err());
    })
    .await
    .expect("invalid group controls must not hold the retry worker");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authorized_group_file_card_surfaces_without_observing_the_senders_announcement() {
    let f = tokio::time::timeout(Duration::from_secs(30), GroupRelayFixture::new())
        .await
        .expect("group relay setup must finish before the history-only reception window");
    tokio::time::timeout(Duration::from_secs(10), async {
        let source = f.directory.path().join("historical-document.bin");
        std::fs::write(&source, b"group history can outlive the original sender").unwrap();
        let (manifest, file) =
            f.a.enqueue_file_channel_progress_expiring_if(
                f.group,
                &source,
                crate::file::FileKind::File,
                |_| {},
                None,
                |commit| commit(),
            )
            .await
            .unwrap();
        let unseen_sender_directory = f.directory.path().join("history-only-recipient");
        std::fs::create_dir(&unseen_sender_directory).unwrap();
        let unrelated = Announce::new_with_account(
            &DeviceIdentity::generate(),
            &Account::generate(),
            "An unrelated discovered device",
            f.ap.tcp_port,
        );
        let (recipient, _, mut offers) = node_with_files(
            &unseen_sender_directory,
            DeviceIdentity::from_secret_bytes(f.bkeys.0, f.bkeys.1),
            Account::from_secret_bytes(f.baccount),
            &unrelated,
        );
        assert!(recipient.historical_author(&f.ap.ed25519_pub).is_none());
        // Signed group authority and sender-key distributions authorize the
        // history card independently from any current discovery announcement.
        let history =
            f.a.log
                .lock()
                .unwrap()
                .events(&f.group)
                .unwrap()
                .into_iter()
                .collect::<Vec<_>>();
        for event in history {
            recipient.log.lock().unwrap().append_durable(event).unwrap();
        }
        settle_group_files(&recipient, f.group).await;
        let offer = offers
            .try_recv()
            .expect("missing discovery proof must not suppress an authorized group file card");
        assert_eq!(offer.event_id, manifest);
        assert_eq!(offer.file_conv, file);
        assert_eq!(offer.name, "historical-document.bin");
        assert!(offer.is_channel);
        assert!(recipient.historical_author(&f.ap.ed25519_pub).is_none());
        assert!(
            recipient
                .channel_history(f.group, 10)
                .unwrap()
                .into_iter()
                .any(|row| row.id == manifest && row.file.is_some()),
            "the history projection must retain the same exact signed file identity"
        );
        assert_eq!(recipient.file_progress(file).unwrap().unwrap().done, 0);
    })
    .await
    .expect("history-only group file reception must remain bounded");
}

#[tokio::test]
async fn invisible_group_permission_cannot_republish_revoked_private_file_consent() {
    tokio::time::timeout(Duration::from_secs(10), async {
        let f = GroupRelayFixture::new().await;
        f.b.configure_privacy(
            &f.directory.path().join("b"),
            "pw",
            &f.bp,
            Arc::new(crate::discovery::DiscoveryVisibility::new(true)),
        )
        .unwrap();
        f.b.initiate_contact_locally(&f.a.account_id())
            .await
            .unwrap();
        let source = f.directory.path().join("private-document.bin");
        std::fs::write(
            &source,
            b"this offer belongs only to the private conversation",
        )
        .unwrap();
        let (manifest, file) =
            f.a.enqueue_file_to_account(&f.b.account_id(), &source, crate::file::FileKind::File)
                .await
                .unwrap();
        let event =
            f.a.log
                .lock()
                .unwrap()
                .get(&manifest)
                .unwrap()
                .unwrap()
                .clone();
        let private_scope = event.conversation_id;
        f.b.log.lock().unwrap().append_durable(event).unwrap();
        f.b.process_file_events(private_scope);
        f.b.decide_attachment(file, true).unwrap();
        assert!(
            f.b.file_consent_events(&f.ap.public())
                .unwrap()
                .iter()
                .any(|event| {
                    super::file_consent::Decision::open(event)
                        .is_some_and(|decision| decision.manifest == manifest)
                }),
            "the authorized private offer must have a publishable control before revocation"
        );
        f.b.set_invisible(true).await.unwrap();
        f.b.set_allowed(&f.a.account_id(), false).await.unwrap();
        assert!(!f.b.known_account_allowed(&f.ap.public()));
        assert!(f.b.group_member(&f.ap.public()).unwrap());
        assert!(
            f.b.file_consent_events(&f.ap.public())
                .unwrap()
                .iter()
                .all(|event| {
                    super::file_consent::Decision::open(event)
                        .is_none_or(|decision| decision.manifest != manifest)
                }),
            "sharing a group must not republish a revoked private file's decision"
        );
        assert!(
            f.b.direct_file_consent_control(&f.ap.public(), file, manifest)
                .unwrap()
                .is_none(),
            "an exact direct query must enforce the same private permission boundary"
        );
    })
    .await
    .expect("private consent revocation must not wait for a direct route");
}

#[tokio::test]
async fn offline_group_file_is_deposited_before_consent_and_received_after_sender_stops() {
    verify_offline_encrypted_group_file(crate::file::CHUNK_SIZE * 2 + 73, Duration::from_secs(20))
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "transfers a production-sized encrypted attachment through two relays"]
async fn large_encrypted_group_file_recovers_from_short_custody_after_sender_stops() {
    verify_offline_encrypted_group_file(
        crate::postoffice::LARGE_ATTACHMENT_BYTES as usize + 1,
        Duration::from_secs(600),
    )
    .await;
}

async fn verify_offline_encrypted_group_file(size: usize, watchdog: Duration) {
    use crate::eventlog::sync::network::NetworkSyncStore;
    use crate::postoffice::{
        IndexedPostOffice,
        federation::{IndexedRelayEndpoint, IndexedRelayTrust},
        opaque::RelayMailbox,
    };
    use crate::storage::profile::ProfileStorageLease;
    let phase = std::cell::Cell::new("prepare the encrypted offer");
    let received = std::cell::Cell::new(None);
    let started = std::time::Instant::now();
    let next_phase = |next| {
        if size as u64 > crate::postoffice::LARGE_ATTACHMENT_BYTES {
            eprintln!("elapsed {:?}: {}", started.elapsed(), phase.get());
        }
        phase.set(next);
    };
    tokio::time::timeout(watchdog, Box::pin(async {
        let mut f = GroupRelayFixture::new().await;
        let indexed = if size as u64 > crate::postoffice::LARGE_ATTACHMENT_BYTES {
            let p = DeviceIdentity::generate();
            let q = DeviceIdentity::generate();
            let mut relays = Vec::new();
            for (name, identity, peer, member) in [
                ("indexed-p", &p, &q, &f.a),
                ("indexed-q", &q, &p, &f.b),
            ] {
                let root = f.directory.path().join(name);
                std::fs::create_dir(&root).unwrap();
                let office = IndexedPostOffice::open_with_lease(
                    ProfileStorageLease::acquire(&root).unwrap(),
                    &root.join("relay.log"),
                    "pw",
                    duplicate(identity),
                ).unwrap();
                let endpoint = IndexedRelayEndpoint::new(
                    office.clone(),
                    None,
                    Some(IndexedRelayTrust::Pinned(Arc::new(HashSet::from([peer.user_id()])))),
                );
                let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
                let addr = listener.local_addr().unwrap();
                let proof = Announce::new_post_office(identity, name, addr.port());
                member.roster.lock().unwrap().update(&proof, addr.ip(), &member.user_id());
                member.set_bridge_hub_id(Some(&proof.user_id)).unwrap();
                let observation = Arc::downgrade(member);
                let announcer = duplicate(identity);
                f.tasks.push(tokio::spawn(async move {
                    loop {
                        tokio::time::sleep(Duration::from_secs(3)).await;
                        let Some(member) = observation.upgrade() else { break; };
                        let fresh = Announce::new_post_office(&announcer, name, addr.port());
                        member.roster.lock().unwrap().update(&fresh, addr.ip(), &member.user_id());
                    }
                }));
                let server = endpoint.clone();
                let signer = Arc::new(duplicate(identity));
                f.tasks.push(tokio::spawn(async move {
                    let mut sessions = tokio::task::JoinSet::new();
                    loop {
                        tokio::select! {
                            accepted = listener.accept() => {
                                let (stream, _) = accepted.unwrap();
                                let signer = signer.clone();
                                let server = server.clone();
                                sessions.spawn(async move {
                                    if let Ok(channel) = super::transport::secure_accept(stream, &signer).await {
                                        let _ = server.serve_tcp_connection_checked(channel, &signer).await;
                                    }
                                });
                            }
                            _ = sessions.join_next(), if !sessions.is_empty() => {}
                        }
                    }
                }));
                let worker = office.clone();
                f.tasks.push(tokio::spawn(async move {
                    let (_stop, mode) = tokio::sync::watch::channel(false);
                    worker.run_maintenance(mode).await.unwrap();
                }));
                relays.push((office, endpoint, addr));
            }
            let (qoffice, _, qaddr) = relays.pop().unwrap();
            let (poffice, pendpoint, _) = relays.pop().unwrap();
            Some((p, q, poffice, qoffice, pendpoint, qaddr))
        } else {
            None
        };
        // The recipient has not polled its mailbox, observed the card, or
        // issued a receive decision while the sender uploads encrypted custody.
        let (manifest, file, payload) = f.enqueue_offer_with_size(None, size).await;
        assert!(f.b.file_progress(file).unwrap().is_none());
        assert!(f.b.log.lock().unwrap().events(&file).unwrap().is_empty());
        let last_chunk = f
            .a
            .log
            .lock()
            .unwrap()
            .events(&file).unwrap()
            .into_iter()
            .last()
            .unwrap()
            .clone();
        let expiry = f.a.short_attachment_deadline(file, manifest).unwrap();
        let sender_status = f.a.attachment_card_status(file).unwrap().unwrap();
        assert_eq!(sender_status.transfer_mode, crate::file::TransferMode::Encrypted);
        assert_eq!(sender_status.short_custody_deadline_ms, expiry.map(|value| value * 1000));
        assert!(!sender_status.short_custody_elapsed);
        assert!(!sender_status.custody_confirmed);
        let ordinary = RelayMailbox::federated(&f.a.identity, &f.b.identity.public()).unwrap();
        let ordinary_outer = ordinary.wrap(&last_chunk).unwrap().id;
        let wrapper = if indexed.is_some() {
            RelayMailbox::short_attachment(
                &f.a.identity,
                &f.b.identity.public(),
                None,
                file,
                expiry.expect("large file needs a short custody scope"),
            )
            .unwrap()
            .wrap(&last_chunk)
            .unwrap()
        } else {
            assert_eq!(expiry, None);
            ordinary.wrap(&last_chunk).unwrap()
        };
        let outer = wrapper.id;
        let has = |sender: bool| {
            if let Some((_, _, p, q, _, _)) = &indexed {
                let office = if sender { p } else { q };
                office.durable_have(&wrapper.conversation_id, &outer).unwrap()
            } else if sender {
                f.ps.lock().unwrap().has(&outer)
            } else {
                f.qs.lock().unwrap().has(&outer)
            }
        };
        next_phase("deposit the encrypted body");
        loop {
            f.a.pull_pending_files().await;
            if has(true) && f.a.attachment_card_status(file).unwrap().unwrap().custody_confirmed {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            f.a.file_consent
                .lock()
                .unwrap()
                .received_control(manifest).unwrap()
                .is_none(),
            "offline ciphertext custody cannot depend on a recipient control"
        );
        if let Some((_, _, office, _, _, _)) = &indexed {
            assert!(!office.durable_have(&ordinary.id(), &ordinary_outer).unwrap());
        } else {
            assert!(!f.ps.lock().unwrap().has(&last_chunk.id));
        }
        // There is no sender accept loop in this fixture. Drop its only Node
        // owner as well, so subsequent progress can only come from the relays.
        let stopped_sender = std::mem::replace(&mut f.a, f.b.clone());
        drop(stopped_sender);
        next_phase("replicate to the recipient's post office");
        if let Some((p, q, _, _, endpoint, addr)) = &indexed {
            while !has(false) {
                let _ = endpoint.sync_with_relay_checked(*addr, p, &q.public()).await;
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        } else {
            f.federate().await;
        }
        assert!(has(false));
        next_phase("receive the file card");
        while f.b.file_progress(file).unwrap().is_none() {
            f.b.drain_from_post_office().await;
            settle_group_files(&f.b, f.group).await;
            tokio::task::yield_now().await;
        }
        let offer = f
            .offers
            .try_recv()
            .expect("the offline recipient must recover the group file card after the sender stops");
        assert_eq!(offer.event_id, manifest);
        assert_eq!(offer.file_conv, file);
        assert_eq!(
            f.b.file_progress(file).unwrap().unwrap().done,
            0,
            "encrypted post-office custody must not bypass the recipient's local receive decision"
        );
        let saved = f.directory.path().join("received-after-sender-stopped.bin");
        assert!(f.b.save_file(file, &saved).is_err());
        assert!(!saved.exists());
        f.b.decide_attachment(file, true).unwrap();
        next_phase("receive and verify the body after consent");
        while !f.b.file_ready_to_save(file).unwrap() {
            received.set(f.b.file_progress(file).unwrap().map(|p| (p.done, p.total)));
            if expiry.is_some() {
                f.b.pull_pending_files().await;
            } else {
                f.b.drain_from_post_office().await;
            }
            settle_group_files(&f.b, f.group).await;
            tokio::task::yield_now().await;
        }
        next_phase("export the recovered file to disk");
        f.b.save_file(file, &saved)
            .expect("a later approval must recover retained ciphertext without waking the sender");
        assert_eq!(std::fs::read(saved).unwrap(), payload);
    }))
    .await
    .unwrap_or_else(|_| {
        panic!(
            "offline group file watchdog expired while trying to {}; durable chunks: {:?}",
            phase.get(),
            received.get(),
        )
    });
}

#[tokio::test]
async fn group_file_settles_while_another_relay_is_stalled() {
    let f = GroupRelayFixture::new().await;
    let (manifest, file, _) = f.enqueue_offer_expiring(None).await;
    let blackhole = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = blackhole.local_addr().unwrap();
    let stalled = DeviceIdentity::generate();
    let proof = Announce::new_post_office(&stalled, "Unresponsive relay", address.port());
    f.a.roster
        .lock()
        .unwrap()
        .update(&proof, address.ip(), &f.a.user_id());
    f.a.set_bridge_hub_id(Some(&f.p.user_id())).unwrap();
    let settled = || {
        f.a.files
            .lock()
            .unwrap()
            .attachment_custody_settled(file, manifest, &f.bp.public(), None)
            .unwrap()
    };
    tokio::time::timeout(Duration::from_secs(3), async {
        while !settled() {
            f.a.retry_group_file_delivery().await;
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the successful relay owns custody before another relay times out");
    assert!(settled());
    drop(blackhole);
}

#[tokio::test]
async fn participant_outgoing_custody_runs_without_manual_pull_or_incoming_work() {
    use crate::node::{ParticipantConfig, PreparedParticipant};
    let f = GroupRelayFixture::new().await;
    let path = f.directory.path().join("runtime-custody.bin");
    std::fs::write(&path, vec![19; crate::file::CHUNK_SIZE + 31]).unwrap();
    let (_, file) =
        f.a.enqueue_file_channel_progress_expiring_if(
            f.group,
            &path,
            crate::file::FileKind::File,
            |_| {},
            None,
            |commit| commit(),
        )
        .await
        .unwrap();
    f.a.await_channel_metadata(f.group).await.unwrap();
    let final_chunk =
        f.a.log
            .lock()
            .unwrap()
            .events(&file)
            .unwrap()
            .into_iter()
            .last()
            .unwrap();
    let outer =
        crate::postoffice::opaque::RelayMailbox::federated(&f.a.identity, &f.b.identity.public())
            .unwrap()
            .wrap(&final_chunk)
            .unwrap()
            .id;
    assert!(
        !f.ps.lock().unwrap().has(&outer),
        "fixture must owe actual relay custody"
    );
    // The relay fixture has no discovery daemon. Refresh only its identical
    // availability proof; these renewals must not act as file-work notifications.
    let heartbeat = {
        let node = f.a.clone();
        let proof = f.pproof.clone();
        tokio::spawn(async move {
            loop {
                node.roster.lock().unwrap().update(
                    &proof,
                    "127.0.0.1".parse().unwrap(),
                    &node.user_id(),
                );
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    };
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let running = PreparedParticipant::prepare(
        f.a.clone(),
        listener,
        Arc::new(crate::discovery::DiscoveryVisibility::new(false)),
        ParticipantConfig {
            discovery_port: 0,
            candidate_source: None,
        },
    )
    .unwrap()
    .launch("Runtime custody sender");
    let delivered = tokio::time::timeout(Duration::from_secs(30), async {
        while !f.ps.lock().unwrap().has(&outer) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    heartbeat.abort();
    let _ = heartbeat.await;
    running.stop().await;
    assert!(
        delivered.is_ok(),
        "the owned outgoing producer must deposit the exact final chunk without any manual file pull"
    );
}

#[tokio::test]
async fn managed_plaintext_without_retained_ciphertext_cannot_authorize_group_custody() {
    tokio::time::timeout(Duration::from_secs(20), async {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let f = GroupRelayFixture::new().await;
        let (manifest, file, payload) = f.enqueue_offer_expiring(None).await;
        let ready = || {
            for _ in 0..4096 {
                match f
                    .a
                    .group_file_custody_ready_for_test(f.group, file, manifest, &f.bp.public())
                {
                    Err(crate::eventlog::LogError::StaleCursor) => continue,
                    result => return result.unwrap(),
                }
            }
            panic!("bounded group authorization must finish");
        };
        assert!(ready(), "current original ciphertext must remain eligible");
        let chunks = f.a.log.lock().unwrap().events(&file).unwrap();
        assert!(!chunks.is_empty());
        let stored = f.a.files.lock().unwrap().manifest(file).unwrap().unwrap();
        let source = f.directory.path().join("ordinary-document.bin");
        f.a.media
            .store_from_path(file, stored.name(), &source)
            .unwrap();
        assert_eq!(
            f.a.log.lock().unwrap().drop_conversation(&file).unwrap(),
            chunks.len()
        );
        let progress = f.a.file_progress(file).unwrap().unwrap();
        assert_eq!(
            progress.done, progress.total,
            "UI completeness may use retained managed plaintext"
        );
        let saved = f.directory.path().join("export-after-raw-retirement.bin");
        f.a.save_file(file, &saved).unwrap();
        assert_eq!(std::fs::read(saved).unwrap(), payload);
        assert!(
            f.a.group_file_offer(file, manifest, &f.bp.public())
                .unwrap()
                .is_some(),
            "the exact manifest and group grant remain current"
        );
        assert!(
            !ready(),
            "managed plaintext cannot authorize custody of absent signed ciphertext"
        );
        let attempts = Arc::new(AtomicUsize::new(0));
        let observed = attempts.clone();
        *f.a.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
            if phase == "group_file_relay_attempt" {
                observed.fetch_add(1, Ordering::SeqCst);
            }
        }));
        f.a.retry_group_file_delivery().await;
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            0,
            "an absent ciphertext source must not dial a relay"
        );
        assert!(
            !f.a.files
                .lock()
                .unwrap()
                .attachment_custody_settled(file, manifest, &f.bp.public(), None)
                .unwrap(),
            "local export must never certify remote custody"
        );
        for chunk in chunks {
            f.a.log.lock().unwrap().append_durable(chunk).unwrap();
        }
        assert!(
            ready(),
            "a later restored signed ciphertext source must become eligible"
        );
        // The owning queue, rather than only the isolated predicate, must
        // reconstruct dispatch after a valid source becomes available again.
        f.a.queue_group_file_delivery(file, manifest).unwrap();
        f.a.retry_group_file_delivery().await;
        assert!(
            attempts.load(Ordering::SeqCst) > 0,
            "restored retained ciphertext must admit a real relay attempt"
        );
    })
    .await
    .expect("retained ciphertext qualification must stay bounded");
}
