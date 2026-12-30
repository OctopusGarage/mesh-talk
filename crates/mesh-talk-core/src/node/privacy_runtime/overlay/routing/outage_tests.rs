//! Drive the normal outbox and delivery worker. Only the stream supplier
//! simulates loss. Every successful exchange uses authenticated loopback TCP.
use super::{tests::allow_pair, *};
use tokio::sync::mpsc;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Disruption {
    CachedTimeout,
    LostStream,
    InterfaceChanged,
    Blackout(&'static [(u64, u64)]),
}

// Give each scenario its own runtime. Opening another pair's durable store
// on the same thread would consume the first pair's simulated outage time.
#[tokio::test]
#[ignore = "wall-clock outage coverage, run the embedded blackout checks explicitly"]
async fn embedded_blackout_recovers_after_20_seconds() {
    interrupted_send(Disruption::Blackout(&[(0, 20)])).await;
}

#[tokio::test]
#[ignore = "wall-clock outage coverage, run the embedded blackout checks explicitly"]
async fn embedded_blackout_recovers_after_60_seconds() {
    interrupted_send(Disruption::Blackout(&[(0, 60)])).await;
}

#[tokio::test]
#[ignore = "wall-clock outage coverage, run the embedded blackout checks explicitly"]
async fn embedded_blackout_recovers_after_two_interruptions() {
    interrupted_send(Disruption::Blackout(&[(0, 10), (20, 40)])).await;
}

#[tokio::test]
async fn cached_endpoint_cannot_hide_an_embedded_dial_deadline() {
    interrupted_send(Disruption::CachedTimeout).await;
}

#[tokio::test]
async fn broken_embedded_stream_retries_without_claiming_a_timeout() {
    interrupted_send(Disruption::LostStream).await;
}

#[tokio::test]
async fn network_change_during_embedded_dial_preserves_the_claimed_event() {
    interrupted_send(Disruption::InterfaceChanged).await;
}

async fn interrupted_send(failure: Disruption) {
    use super::super::tests::{open, pair};
    use crate::node::{DeliveryObservationKind, DeliveryRecoveryReason, DeliveryStatus};
    let dir = tempfile::tempdir().unwrap();
    let (sender, _out) = open(&dir.path().join("sender"));
    let (peer, mut inbox) = open(&dir.path().join("peer"));
    allow_pair(&sender, &peer).await;
    let device = peer.identity.public();
    let account = peer.account_id();
    if failure == Disruption::CachedTimeout {
        sender
            .privacy
            .state
            .write()
            .unwrap()
            .as_mut()
            .unwrap()
            .routes
            .record(&device, std::net::Ipv4Addr::LOCALHOST.into())
            .unwrap();
        assert!(sender.routing_peer(&peer.user_id()).is_some());
    }
    let (tx, mut dials) = mpsc::unbounded_channel();
    let owner = Arc::new(Bindings(Mutex::new(vec![Binding {
        revision: 1,
        device,
        account: account.clone(),
        peer: "peer".into(),
        lifetime: watch::channel(()).0,
        dial: Arc::new(move || {
            let (give, take) = oneshot::channel();
            tx.send((crate::node::session_pool::is_live_chat(), give))
                .unwrap();
            Ok(take)
        }),
    }])));
    *sender.privacy.overlay.0.lock().unwrap() = Arc::downgrade(&owner);
    let id = sender
        .enqueue_to_account(&account, b"one event", None)
        .await
        .unwrap();
    let worker = tokio::spawn(sender.clone().run_delivery_loop());
    let (live, mut first) = timeout(Duration::from_secs(5), dials.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(live);
    let started = tokio::time::Instant::now();
    match failure {
        Disruption::InterfaceChanged => {
            sender.network_changes.send_modify(|n| *n += 1);
            timeout(Duration::from_secs(3), first.closed())
                .await
                .unwrap();
        }
        Disruption::CachedTimeout => first.send(Err(io::ErrorKind::TimedOut.into())).unwrap(),
        Disruption::Blackout(_) => first.send(Err(io::ErrorKind::NotConnected.into())).unwrap(),
        Disruption::LostStream => {
            let (client, server) = pair().await;
            first.send(Ok(client)).unwrap();
            let mut channel = peer
                .overlay_channel(server, &sender.identity.public(), Purpose::Serve)
                .await
                .unwrap();
            let dm = super::super::dm_conversation_id(
                &sender.identity.public(),
                &peer.identity.public(),
            );
            assert!(crate::node::session::is_followup(
                &channel.recv().await.unwrap(),
                dm
            ));
            // Drop the authenticated stream before any durable Have.
        }
    }
    if failure != Disruption::InterfaceChanged {
        timeout(Duration::from_secs(3), async {
            loop {
                if let Some(fact) = sender.account_delivery_observations(&account, &[id])[0].2
                    && fact.kind != DeliveryObservationKind::Attempting
                {
                    assert_eq!(fact.kind, DeliveryObservationKind::EmbeddedRetryScheduled);
                    assert_eq!(
                        fact.reason,
                        (failure == Disruption::CachedTimeout)
                            .then_some(DeliveryRecoveryReason::AttemptTimedOut)
                    );
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
    assert_eq!(sender.delivery_status(id), Some(DeliveryStatus::Awaiting));
    let mut serving = tokio::task::JoinSet::new();
    let outages: &[(u64, u64)] = match failure {
        Disruption::Blackout(ranges) => ranges,
        _ => &[],
    };
    let mut lost = vec![false; outages.len()];
    let limit = outages.last().map_or(9, |(_, end)| end + 40);
    let recover = async {
        while sender.delivery_status(id) != Some(DeliveryStatus::Delivered) {
            let (live, give) = tokio::select! {
                Some(dial) = dials.recv() => dial,
                _ = tokio::time::sleep(Duration::from_millis(20)) => continue,
            };
            assert!(!live, "repair must not consume foreground priority");
            let elapsed = started.elapsed().as_secs();
            if let Some(i) = outages
                .iter()
                .position(|&(start, end)| (start..end).contains(&elapsed))
            {
                lost[i] = true;
                let _ = give.send(Err(io::ErrorKind::NotConnected.into()));
                continue;
            }
            let (client, server) = pair().await;
            if give.send(Ok(client)).is_ok() {
                let peer = peer.clone();
                let author = sender.identity.public();
                serving.spawn(async move {
                    let _ = peer.serve_overlay(server, &author).await;
                });
            }
        }
        let dm = inbox.recv().await.unwrap();
        assert_eq!(dm.message_id, Some(id));
        assert_eq!(dm.text, b"one event");
    };
    timeout(Duration::from_secs(limit), recover)
        .await
        .expect("the original message must recover without a rebind or new send");
    if !outages.is_empty() {
        eprintln!(
            "outages {outages:?}, original receipt after {:?}",
            started.elapsed()
        );
    }
    assert!(lost.into_iter().all(|hit| hit));
    worker.abort();
    let _ = worker.await;
    serving.shutdown().await;
    assert!(inbox.try_recv().is_err());
    assert!(sender.roster.lock().unwrap().peers().is_empty());
}
