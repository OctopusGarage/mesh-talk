//! Explicitly selected copies. All profiles are separate disposable SQLite files.
#[path = "relay/exchange.rs"]
mod exchange;
#[path = "relay/model.rs"]
mod model;
#[path = "relay/store.rs"]
mod store;

use exchange::{Node, exchange, pull};
use model::*;
use store::{Keep, Offer};
use tempfile::TempDir;

const AUTHOR: Device = Device(1, 1);
const WRITER: Device = Device(2, 1);
const CARRIER: Device = Device(3, 1);
const READER: Device = Device(4, 1);
const TOPIC: Topic = Topic(AUTHOR, 42);
const POST: Scope = Scope::Post;

fn node(dir: &TempDir, device: Device) -> Node {
    Node::open(
        &dir.path().join(format!("{}-{}.db", device.0, device.1)),
        device,
        TOPIC,
    )
    .unwrap()
}

fn joined(dir: &TempDir, author: &Node, device: Device) -> Node {
    let mut peer = node(dir, device);
    pull(author, &mut peer, POST, 0).unwrap();
    peer
}

fn live(id: Id) -> Offer {
    Offer { id, control: false }
}
fn proof(id: Id) -> Offer {
    Offer { id, control: true }
}

struct Forum {
    author: Node,
    writer: Node,
    carrier: Node,
    reader: Node,
    scope: Scope,
    post: Object,
    comments: Vec<Object>,
    dir: TempDir,
}

fn forum(n: u32) -> Forum {
    let dir = tempfile::tempdir().unwrap();
    let mut author = node(&dir, AUTHOR);
    let post = Object::post(TOPIC, 1, b"original post", true);
    author.publish(&post).unwrap();
    author.share(true);
    let mut writer = joined(&dir, &author, WRITER);
    let grant = writer.store.grant().unwrap().unwrap();
    let scope = Scope::Comments(grant);
    let mut carrier = joined(&dir, &author, CARRIER);
    let reader = joined(&dir, &author, READER);
    let mut comments = Vec::new();
    for nonce in 1..=n {
        let comment = Object::comment(
            TOPIC,
            grant,
            WRITER,
            nonce,
            None,
            format!("body-{nonce:03}-end").as_bytes(),
        );
        writer.publish(&comment).unwrap();
        comments.push(comment);
    }
    writer.share(true);
    let received = pull(&writer, &mut carrier, scope, 0).unwrap();
    assert_eq!(received.bodies, n as usize);
    Forum {
        author,
        writer,
        carrier,
        reader,
        scope,
        post,
        comments,
        dir,
    }
}

fn selected() -> (Forum, Id) {
    let mut f = forum(1);
    let id = f.comments[0].id();
    f.carrier.keep(id, Keep::Relay).unwrap();
    f.carrier.share(true);
    (f, id)
}

fn loopback(transcript: &mut Vec<u8>) -> impl FnMut(bool, &[u8]) -> Vec<u8> {
    use std::{
        io::{Read, Write},
        net::{TcpListener, TcpStream},
        time::Duration,
    };
    // Send the actual serialized summary, ID page, request and reply over loopback.
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut server, _) = listener.accept().unwrap();
    for stream in [&client, &server] {
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(5)))
            .unwrap();
    }
    move |to_reader: bool, bytes: &[u8]| {
        let (tx, rx) = if to_reader {
            (&mut server, &mut client)
        } else {
            (&mut client, &mut server)
        };
        tx.write_all(&(bytes.len() as u32).to_be_bytes()).unwrap();
        tx.write_all(bytes).unwrap();
        let mut len = [0; 4];
        rx.read_exact(&mut len).unwrap();
        let len = u32::from_be_bytes(len) as usize;
        assert!(len <= FRAME);
        let mut buf = vec![0; len];
        rx.read_exact(&mut buf).unwrap();
        transcript.extend_from_slice(&buf);
        buf
    }
}

#[test]
fn only_one_of_a_hundred_is_disclosed_even_to_a_reader_who_guesses_other_ids() -> Result<()> {
    let mut f = forum(100);
    let id = f.comments[99].id();
    f.carrier.keep(id, Keep::Relay)?;
    f.carrier.keep(f.comments[0].id(), Keep::Private)?;
    f.carrier.share(true);
    let (ticket, catalog) = f.carrier.start(&f.reader, f.scope)?;
    assert_eq!(catalog, [live(id)]);
    assert!(f.carrier.offers(POST)?.is_empty());

    let mut transcript = Vec::new();
    let t = exchange(
        &f.carrier,
        &mut f.reader,
        f.scope,
        1,
        loopback(&mut transcript),
    )?;

    assert_eq!((t.ids, t.bodies, t.proofs, t.frames), (1, 1, 0, 4));
    assert_eq!(t.bytes, transcript.len());
    assert!(transcript.windows(12).any(|v| v == b"body-100-end"));
    assert!(f.reader.store.has(live(id))?);
    for (index, hidden) in f.comments[..99].iter().enumerate() {
        let body = format!("body-{:03}-end", index + 1);
        assert!(!transcript.windows(body.len()).any(|v| v == body.as_bytes()));
        assert!(!transcript.windows(32).any(|v| v == hidden.id()));
        assert!(!f.reader.store.has(live(hidden.id()))?);
        assert_eq!(
            f.carrier
                .release(&f.reader, ticket, &[live(hidden.id())])
                .unwrap_err(),
            Error::Denied
        );
    }
    println!("one of 100 over TCP, excluding length prefixes: {t:?}");
    // Even when the newest comment arrived first, no author watermark hides #1.
    f.carrier.keep(f.comments[0].id(), Keep::Relay)?;
    let late = pull(&f.carrier, &mut f.reader, f.scope, 2)?;
    assert_eq!((late.ids, late.bodies), (2, 1));
    assert!(f.reader.store.has(live(f.comments[0].id()))?);
    Ok(())
}

#[test]
fn authors_offline_and_a_reply_without_its_parent_from_a_second_carrier() -> Result<()> {
    let mut f = forum(1);
    let grant = f.writer.store.grant()?.unwrap();
    let parent = f.comments[0].id();
    let reply = Object::comment(TOPIC, grant, WRITER, 2, Some(parent), b"reply");
    f.writer.publish(&reply)?;
    pull(&f.writer, &mut f.carrier, f.scope, 0)?;
    f.carrier.keep(reply.id(), Keep::Relay)?;
    assert_eq!(f.carrier.clear_cache()?, 2); // parent and original post
    f.reader.keep(f.post.id(), Keep::Relay)?;
    drop((f.author, f.writer, f.carrier, f.reader));

    let mut posts = node(&f.dir, READER);
    let mut comments = node(&f.dir, CARRIER);
    posts.share(true);
    comments.share(true);
    assert!(posts.offers(f.scope)?.is_empty());
    assert!(comments.offers(POST)?.is_empty());
    let mut fresh = node(&f.dir, Device(5, 1));
    assert_eq!(
        pull(&comments, &mut fresh, f.scope, 1).unwrap_err(),
        Error::Denied
    );
    assert_eq!(pull(&posts, &mut fresh, POST, 1)?.bodies, 1);
    assert_eq!(fresh.store.grant()?, Some(grant));
    assert_eq!(
        pull(&comments, &mut fresh, Scope::Comments([7; 32]), 1).unwrap_err(),
        Error::Denied
    );
    assert_eq!(pull(&comments, &mut fresh, f.scope, 2)?.bodies, 1);
    assert!(!fresh.store.has(live(parent))?);
    assert_eq!(
        encode(&fresh.store.read(live(reply.id()))?.unwrap()),
        encode(&reply)
    );
    fresh.share(true);
    assert!(fresh.offers(f.scope)?.is_empty() && fresh.offers(POST)?.is_empty());
    Ok(())
}

#[test]
fn toggling_or_restarting_cannot_restore_authority_to_in_flight_requests() -> Result<()> {
    let (mut f, id) = selected();
    let (old, want) = f.carrier.start(&f.reader, f.scope)?;
    f.carrier.share(false);
    assert_eq!(f.carrier.offers(f.scope), Err(Error::Denied));
    f.carrier.share(true);
    assert_eq!(
        f.carrier.release(&f.reader, old, &want).unwrap_err(),
        Error::Stale
    );
    let (ticket, _) = f.carrier.start(&f.reader, f.scope)?;
    f.carrier.keep(id, Keep::Private)?;
    f.carrier.keep(id, Keep::Relay)?;
    assert_eq!(
        f.carrier.release(&f.reader, ticket, &want).unwrap_err(),
        Error::Stale
    );
    let (ticket, _) = f.carrier.start(&f.reader, f.scope)?;
    drop(f.carrier);
    f.carrier = node(&f.dir, CARRIER);
    f.carrier.share(true);
    assert_eq!(
        f.carrier.release(&f.reader, ticket, &want).unwrap_err(),
        Error::Stale
    );
    let (ticket, _) = f.carrier.start(&f.reader, f.scope)?;
    let released = f.carrier.release(&f.reader, ticket, &want)?;
    f.reader.share(true);
    f.reader.share(false);
    assert_eq!(
        f.reader.commit(CARRIER, ticket, &want, &released),
        Err(Error::Stale)
    );
    assert!(!f.reader.store.has(live(id))?);
    assert_eq!(pull(&f.carrier, &mut f.reader, f.scope, 2)?.bodies, 1);
    Ok(())
}

#[test]
fn deduplicate_across_sources_stop_locally_and_count_only_observed_devices() -> Result<()> {
    let (mut f, id) = selected();
    assert_eq!(pull(&f.writer, &mut f.reader, f.scope, 1)?.bodies, 1);
    let before = f.reader.store.db.total_changes();
    assert_eq!(pull(&f.carrier, &mut f.reader, f.scope, 2)?.bodies, 0);
    assert_eq!(pull(&f.carrier, &mut f.reader, f.scope, 3)?.bodies, 0);
    assert_eq!(f.reader.store.db.total_changes(), before);
    assert_eq!(f.reader.sources(id, 3), 2);
    let count: u32 =
        f.reader
            .store
            .db
            .query_row("SELECT count(*) FROM objects WHERE NOT post", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 1);
    assert_eq!(f.reader.sources(id, 61), 1);
    f.reader.disconnect(CARRIER);
    assert_eq!(f.reader.sources(id, 61), 0);
    f.reader.keep(id, Keep::Relay)?;
    f.reader.share(true);
    pull(&f.carrier, &mut f.reader, f.scope, 62)?;
    f.carrier.keep(id, Keep::Private)?;
    assert!(f.carrier.offers(f.scope)?.is_empty());
    pull(&f.carrier, &mut f.reader, f.scope, 63)?;
    assert_eq!(f.reader.sources(id, 63), 0);
    assert_eq!(f.reader.offers(f.scope)?, [live(id)]);
    f.carrier.clear_cache()?;
    assert!(f.carrier.store.has(live(id))?);
    let mut downstream = joined(&f.dir, &f.author, Device(3, 2));
    assert_eq!(pull(&f.reader, &mut downstream, f.scope, 64)?.bodies, 1);
    assert_eq!(downstream.sources(id, 64), 1);
    downstream.share(true);
    assert!(downstream.offers(f.scope)?.is_empty());
    Ok(())
}

#[test]
fn deletion_without_live_offers_reaches_an_offline_peer_and_fences_late_bodies() -> Result<()> {
    let (mut f, id) = selected();
    let (old, want) = f.writer.start(&f.reader, f.scope)?;
    let delayed = f.writer.release(&f.reader, old, &want)?;
    pull(&f.carrier, &mut f.reader, f.scope, 1)?;
    f.reader.keep(id, Keep::Relay)?;
    drop(f.reader);
    let mut late = joined(&f.dir, &f.author, Device(6, 1));
    let (ticket, keys) = f.writer.start(&late, f.scope)?;

    f.writer.publish(&f.comments[0].control(WRITER))?;
    let t = pull(&f.writer, &mut f.carrier, f.scope, 2)?;
    assert_eq!((t.proofs, t.bodies), (1, 0));
    assert_eq!(f.carrier.offers(f.scope)?, [proof(id)]);
    f.carrier.share(false);
    assert_eq!(
        pull(&f.carrier, &mut late, f.scope, 2).unwrap_err(),
        Error::Denied
    );
    f.carrier.share(true);
    drop((f.writer, f.author, f.carrier));
    let mut carrier = node(&f.dir, CARRIER);
    carrier.share(true);
    let mut reader = node(&f.dir, READER);
    reader.share(true);
    let mut wire = Vec::new();
    let t = exchange(&carrier, &mut reader, f.scope, 500, |_, bytes| {
        wire.extend_from_slice(bytes);
        bytes.to_vec()
    })?;
    assert_eq!((t.ids, t.proofs, t.bodies), (1, 1, 0));
    assert!(!wire.windows(12).any(|b| b == b"body-001-end"));
    assert!(reader.store.read(live(id))?.is_none());
    assert_eq!(reader.offers(f.scope)?, [proof(id)]);
    assert_eq!(pull(&carrier, &mut late, f.scope, 500)?.proofs, 1);
    let before = late.store.db.total_changes();
    late.commit(WRITER, ticket, &keys, &delayed)?;
    assert_eq!(late.store.db.total_changes(), before);
    assert!(late.store.read(live(id))?.is_none());
    late.share(true);
    assert!(late.offers(f.scope)?.is_empty()); // a passive reader never republishes
    Ok(())
}

#[test]
fn cache_eviction_rechecks_coverage_and_reopen_preserves_private_relay_and_proof() -> Result<()> {
    let mut f = forum(4);
    let ids: Vec<_> = f.comments.iter().map(Object::id).collect();
    f.carrier.keep(ids[0], Keep::Private)?;
    f.carrier.keep(ids[1], Keep::Relay)?;
    f.carrier.keep(ids[2], Keep::Relay)?;
    f.writer.publish(&f.comments[2].control(WRITER))?;
    pull(&f.writer, &mut f.carrier, f.scope, 1)?;
    assert_eq!(f.carrier.clear_cache()?, 2);
    assert!(!f.carrier.store.has(live(ids[3]))?);
    assert_eq!(pull(&f.writer, &mut f.carrier, f.scope, 2)?.bodies, 1);
    assert_eq!(f.carrier.clear_cache()?, 1);
    drop(f.carrier);
    let mut carrier = node(&f.dir, CARRIER);
    assert_eq!(carrier.sources(ids[1], 3), 0);
    carrier.share(true);
    assert_eq!(carrier.offers(f.scope)?, [proof(ids[2]), live(ids[1])]);
    assert!(carrier.store.read(live(ids[0]))?.is_some());
    assert!(carrier.store.read(live(ids[2]))?.is_none());
    assert!(carrier.store.read(live(ids[3]))?.is_none());
    assert!(carrier.store.read(proof(ids[2]))?.is_some());
    assert_eq!(pull(&f.writer, &mut carrier, f.scope, 3)?.bodies, 1);
    assert_eq!(f.writer.clear_cache()?, 1);
    assert_eq!(f.writer.offers(f.scope)?.len(), 4); // authored rows survive
    Ok(())
}

#[test]
fn unchanged_encounter_uses_one_summary_and_no_sql_writes_even_with_a_superset() -> Result<()> {
    let mut f = forum(5);
    f.carrier.share(true);
    f.carrier.keep(f.comments[0].id(), Keep::Relay)?;
    pull(&f.writer, &mut f.reader, f.scope, 1)?;
    assert_eq!(pull(&f.carrier, &mut f.reader, f.scope, 2)?.bodies, 0);
    let before = (
        f.reader.store.db.total_changes(),
        f.carrier.store.db.total_changes(),
    );
    for now in 3..=102 {
        let t = pull(&f.carrier, &mut f.reader, f.scope, now)?;
        assert_eq!((t.frames, t.ids, t.bodies, t.proofs), (1, 0, 0, 0));
        if now == 3 {
            println!("unchanged, per encounter: {t:?}");
        }
    }
    assert_eq!(
        before,
        (
            f.reader.store.db.total_changes(),
            f.carrier.store.db.total_changes()
        )
    );
    drop(f.reader);
    let mut reader = node(&f.dir, READER);
    let before = reader.store.db.total_changes();
    let t = pull(&f.carrier, &mut reader, f.scope, 103)?;
    assert_eq!(
        (t.ids, t.bodies, reader.store.db.total_changes()),
        (1, 0, before)
    );
    Ok(())
}

#[path = "relay/failures.rs"]
mod failures;

#[test]
fn source_observations_are_bounded_per_profile_and_never_forwarded() -> Result<()> {
    let mut f = forum(1);
    let id = f.comments[0].id();
    f.reader.share(true);
    pull(&f.writer, &mut f.reader, f.scope, 0)?;
    f.reader.keep(id, Keep::Relay)?;
    let before = f.reader.store.db.total_changes();
    for device in 1..=33 {
        let mut peer = joined(&f.dir, &f.author, Device(7, device));
        pull(&f.writer, &mut peer, f.scope, 0)?;
        peer.keep(id, Keep::Relay)?;
        peer.share(true);
        assert_eq!(pull(&peer, &mut f.reader, f.scope, 1)?.bodies, 0);
        assert_eq!(pull(&peer, &mut f.reader, f.scope, 2)?.ids, 0);
    }
    assert_eq!(f.reader.store.db.total_changes(), before);
    assert_eq!(f.reader.sources(id, 2), 32);
    let mut next = joined(&f.dir, &f.author, Device(8, 1));
    pull(&f.reader, &mut next, f.scope, 3)?;
    assert_eq!(next.sources(id, 3), 1);
    assert_eq!(f.reader.sources(id, 62), 0);
    assert!(matches!(
        Node::open(&f.dir.path().join("4-1.db"), Device(4, 2), TOPIC),
        Err(Error::Denied)
    ));
    Ok(())
}

#[test]
fn equal_relay_sets_reconcile_both_directions_without_writes() -> Result<()> {
    let (mut f, id) = selected();
    pull(&f.carrier, &mut f.reader, f.scope, 1)?;
    f.reader.keep(id, Keep::Relay)?;
    f.reader.share(true);
    assert_eq!(f.reader.offers(f.scope)?, f.carrier.offers(f.scope)?);
    let before = (
        f.reader.store.db.total_changes(),
        f.carrier.store.db.total_changes(),
    );
    for now in 2..=3 {
        let forward = pull(&f.carrier, &mut f.reader, f.scope, now)?;
        let reverse = pull(&f.reader, &mut f.carrier, f.scope, now)?;
        for t in [forward, reverse] {
            assert_eq!((t.bodies, t.proofs), (0, 0));
            if now == 3 {
                assert_eq!((t.frames, t.ids), (1, 0));
            }
        }
    }
    assert_eq!(
        before,
        (
            f.reader.store.db.total_changes(),
            f.carrier.store.db.total_changes()
        )
    );
    Ok(())
}

#[path = "relay/scale.rs"]
mod scale;
#[path = "relay/spread.rs"]
mod spread;
