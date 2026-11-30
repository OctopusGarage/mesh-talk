use mesh_talk_protocol::device::DeviceIdentity;
use mesh_talk_protocol::legacy_event::{ConversationId, Event, EventKind};
use mesh_talk_protocol::mailbox::{
    RelayMailbox,
    capacity::CapacityLimits,
    rpc::{Frame, decode_frame, encode_frame, make_get_request},
    service::{MailboxStore, dispatch},
    spool::{Deposit, Spool, SpoolError},
};
use std::num::NonZeroU64;

#[test]
fn durable_spool_reopens_resumes_and_rejects_stale_bodies() {
    let path = tempfile::tempdir().unwrap();
    let file = path.path().join("mailbox");
    let source = DeviceIdentity::generate();
    let reader = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&source, &reader.public()).unwrap();
    let scope = mailbox.id();
    let wrap = |seq| {
        mailbox
            .wrap(&Event::new(
                &source,
                ConversationId::new([3; 32]),
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![seq as u8],
            ))
            .unwrap()
    };
    let first = wrap(1);
    let second = wrap(2);
    let third = wrap(3);
    let limits = CapacityLimits::new(2, 0, 128 * 1024, 0).unwrap();
    let open = || {
        Spool::open(
            &file,
            "test password",
            scope,
            limits,
            NonZeroU64::new(10).unwrap(),
        )
        .unwrap()
    };
    let old;
    {
        let mut spool = open();
        assert_eq!(spool.deposit(first.clone(), 10).unwrap(), Deposit::Stored);
        assert_eq!(
            spool.deposit(first.clone(), 11).unwrap(),
            Deposit::AlreadyStored
        );
        assert_eq!(spool.deposit(second.clone(), 11).unwrap(), Deposit::Stored);
        assert_eq!(
            spool.deposit(third.clone(), 12).unwrap(),
            Deposit::CapacityUnavailable
        );
        assert!(!spool.durable_have(&third.id, 12));
        let page = spool.view(12).delta(&scope, None, 1).unwrap();
        assert_eq!(page.ids, [first.id]);
        assert!(!page.complete);
        assert!(
            spool
                .view(12)
                .bodies(&scope, &page.cursor, &[second.id], 65519)
                .is_err()
        );
        old = page.cursor;
    }
    let mut spool = open();
    let next = spool.view(13).delta(&scope, Some(&old), 1).unwrap();
    assert!(next.complete && !next.reset);
    assert_eq!(next.ids, [second.id]);
    let exact_wire_bytes = bincode::serialized_size(&first).unwrap() as usize;
    assert_eq!(
        spool
            .view(13)
            .bodies(&scope, &old, &[first.id], exact_wire_bytes)
            .unwrap()
            .as_slice(),
        std::slice::from_ref(&first)
    );
    assert!(matches!(
        spool
            .view(13)
            .bodies(&scope, &old, &[first.id], exact_wire_bytes - 1),
        Err(SpoolError::Limit)
    ));
    let request = make_get_request(scope, &old, &[first.id]).unwrap();
    let reply = dispatch(&spool.view(13), Some(scope), &request).unwrap();
    let Frame::Events { events, .. } = decode_frame(&reply.bytes).unwrap() else {
        panic!("expected envelope body")
    };
    assert_eq!(events.as_slice(), std::slice::from_ref(&first));

    assert!(!spool.durable_have(&first.id, 20));
    assert!(matches!(
        spool.view(20).bodies(&scope, &old, &[first.id], 65519),
        Err(SpoolError::StaleCursor)
    ));
    let before = spool.usage();
    assert_eq!(before.envelopes, 2);
    let mut expiry = None;
    assert_eq!(
        spool
            .deposit_observed(third.clone(), 20, |report| expiry = Some(report))
            .unwrap(),
        Deposit::Stored
    );
    assert_eq!(expiry.unwrap().removed, before);
    assert_eq!(spool.usage().envelopes, 1);
    assert!(spool.expire_report(20).unwrap().is_none());
    drop(spool);
    let spool = open();
    let request = encode_frame(&Frame::Delta {
        conversation: scope,
        prior: Some(old),
    })
    .unwrap();
    let reply = dispatch(&spool.view(21), Some(scope), &request).unwrap();
    let Frame::Page(page) = decode_frame(&reply.bytes).unwrap() else {
        panic!("expected reset page")
    };
    assert!(page.reset && page.complete);
    assert_eq!(page.ids, [third.id]);
    assert!(!spool.durable_have(&first.id, 21));
    assert!(spool.durable_have(&third.id, 21));
}

#[test]
fn bad_scope_and_signature_do_not_consume_spool_capacity() {
    let path = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let reader = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&source, &reader.public()).unwrap();
    let scope = mailbox.id();
    let mut spool = Spool::open(
        &path.path().join("spool"),
        "pw",
        scope,
        CapacityLimits::new(1, 0, 65519, 0).unwrap(),
        NonZeroU64::new(50).unwrap(),
    )
    .unwrap();
    let inner = Event::new(
        &source,
        ConversationId::new([3; 32]),
        1,
        vec![],
        1,
        0,
        EventKind::Message,
        vec![1],
    );
    let event = mailbox.wrap(&inner).unwrap();
    let mut corrupt = event.clone();
    corrupt.sig[0] ^= 1;
    assert!(matches!(
        spool.deposit(inner, 1),
        Err(SpoolError::InvalidRecord)
    ));
    assert!(matches!(
        spool.deposit(corrupt.clone(), 1),
        Err(SpoolError::InvalidRecord)
    ));
    assert_eq!(spool.deposit(event, 2).unwrap(), Deposit::Stored);
    assert!(matches!(
        spool.deposit(corrupt, 3),
        Err(SpoolError::InvalidRecord)
    ));
}

#[test]
fn spool_rejects_second_writer_and_releases_lease_on_drop() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("mailbox");
    let open = || {
        Spool::open(
            &path,
            "test password",
            ConversationId::new([3; 32]),
            CapacityLimits::new(2, 0, 128 * 1024, 0).unwrap(),
            NonZeroU64::new(10).unwrap(),
        )
    };

    let first = open().unwrap();
    assert!(open().is_err(), "two writers opened the same spool");
    drop(first);
    assert!(open().is_ok());
}

#[test]
fn a_paged_backlog_finishes_its_snapshot_before_delivering_new_arrivals() {
    use mesh_storage::EncryptionKey;

    let directory = tempfile::tempdir().unwrap();
    let source = DeviceIdentity::generate();
    let reader = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&source, &reader.public()).unwrap();
    let scope = mailbox.id();
    let mut spool = Spool::open_with_key_provider(
        &directory.path().join("spool"),
        scope,
        CapacityLimits::new(256, 0, 1024 * 1024, 0).unwrap(),
        NonZeroU64::new(60).unwrap(),
        |_| Ok(EncryptionKey::from_derived_key([7; 32])),
    )
    .unwrap();
    let mut ids = Vec::new();
    let mut deposit = |spool: &mut Spool, seq| {
        let event = mailbox
            .wrap(&Event::new(
                &source,
                ConversationId::new([3; 32]),
                seq,
                vec![],
                seq,
                0,
                EventKind::Message,
                vec![seq as u8],
            ))
            .unwrap();
        ids.push(event.id);
        assert_eq!(spool.deposit(event, 1).unwrap(), Deposit::Stored);
    };

    for seq in 1..=128 {
        deposit(&mut spool, seq);
    }
    let first = spool.view(1).delta(&scope, None, 50).unwrap();
    assert!(!first.complete);
    for seq in 129..=160 {
        deposit(&mut spool, seq);
    }
    let middle = spool
        .view(1)
        .delta(&scope, Some(&first.cursor), 50)
        .unwrap();
    let last = spool
        .view(1)
        .delta(&scope, Some(&middle.cursor), 50)
        .unwrap();
    assert!(!middle.complete);
    assert!(last.complete && !last.reset);
    assert_eq!([first.ids, middle.ids, last.ids].concat(), ids[..128]);

    let tail = spool.view(1).delta(&scope, Some(&last.cursor), 50).unwrap();
    assert!(tail.complete && !tail.reset);
    assert_eq!(tail.ids, ids[128..]);
    for _ in 0..16 {
        let idle = spool.view(1).delta(&scope, Some(&tail.cursor), 50).unwrap();
        assert!(idle.complete && !idle.reset);
        assert!(idle.ids.is_empty());
        assert_eq!(idle.cursor, tail.cursor);
    }
}

#[cfg(unix)]
#[test]
fn failed_append_and_expiry_leave_the_prior_generation_retryable() {
    let root = tempfile::tempdir().unwrap();
    let active = root.path().join("active");
    let offline = root.path().join("offline");
    let file = active.join("mailbox");
    let sender = DeviceIdentity::generate();
    let reader = DeviceIdentity::generate();
    let mailbox = RelayMailbox::federated(&sender, &reader.public()).unwrap();
    let scope = mailbox.id();
    let wrap = |sequence| {
        mailbox
            .wrap(&Event::new(
                &sender,
                ConversationId::new([3; 32]),
                sequence,
                vec![],
                sequence,
                0,
                EventKind::Message,
                vec![sequence as u8],
            ))
            .unwrap()
    };
    let first = wrap(1);
    let second = wrap(2);
    let open = || {
        Spool::open(
            &file,
            "test password",
            scope,
            CapacityLimits::new(2, 0, 128 * 1024, 0).unwrap(),
            NonZeroU64::new(10).unwrap(),
        )
        .unwrap()
    };
    let mut spool = open();
    assert_eq!(spool.deposit(first.clone(), 10).unwrap(), Deposit::Stored);
    let before = spool.usage();
    let prior = spool.view(11).delta(&scope, None, 2).unwrap().cursor;

    // The existing Unix file handle stays open, but parent sync and replacement
    // staging both fail while the original directory pathname is unavailable.
    std::fs::rename(&active, &offline).unwrap();
    assert!(matches!(
        spool.deposit(second.clone(), 11),
        Err(SpoolError::Storage(_))
    ));
    assert!(!spool.durable_have(&second.id, 11));
    assert_eq!(spool.usage(), before);
    let mut expiries = 0;
    assert!(matches!(
        spool.deposit_observed(second.clone(), 20, |_| expiries += 1),
        Err(SpoolError::Storage(_))
    ));
    assert_eq!(expiries, 0);
    assert_eq!(spool.usage(), before);

    std::fs::rename(&offline, &active).unwrap();
    drop(spool);
    let mut spool = open();
    assert_eq!(spool.usage(), before);
    let recovered = spool.view(11).delta(&scope, None, 2).unwrap();
    assert_eq!(recovered.ids, [first.id]);
    assert_eq!(recovered.cursor, prior);

    assert_eq!(
        spool
            .deposit_observed(second.clone(), 20, |expiry| {
                assert_eq!(expiry.removed, before);
                expiries += 1;
            })
            .unwrap(),
        Deposit::Stored
    );
    assert_eq!(expiries, 1);
    drop(spool);

    let spool = open();
    let after = spool.view(20).delta(&scope, Some(&prior), 2).unwrap();
    assert!(after.reset && after.complete);
    assert_eq!(after.cursor.epoch, prior.epoch + 1);
    assert_eq!(after.ids, [second.id]);
    assert!(!spool.durable_have(&first.id, 20));
    assert!(spool.durable_have(&second.id, 20));
}
