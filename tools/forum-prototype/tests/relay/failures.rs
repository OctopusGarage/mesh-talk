use super::*;

#[test]
fn changing_a_page_rejects_the_old_suffix_and_refetches_a_new_earlier_id() -> Result<()> {
    let mut f = forum(6);
    let mut ids: Vec<Id> = f.comments.iter().map(Object::id).collect();
    ids.sort();
    f.carrier.share(true);
    for id in &ids[1..] {
        f.carrier.keep(*id, Keep::Relay)?;
    }
    let (ticket, offers) = f.carrier.start(&f.reader, f.scope)?;
    let first = f.carrier.release(&f.reader, ticket, &offers[..4])?;
    f.reader.commit(CARRIER, ticket, &offers[..4], &first)?;
    f.carrier.keep(ids[2], Keep::Private)?;
    f.carrier.keep(ids[0], Keep::Relay)?;
    assert_eq!(
        f.carrier
            .release(&f.reader, ticket, &offers[4..])
            .unwrap_err(),
        Error::Stale
    );
    let t = pull(&f.carrier, &mut f.reader, f.scope, 2)?;
    assert_eq!((t.ids, t.bodies), (5, 2));
    for id in ids {
        assert!(f.reader.store.has(live(id))?);
    }
    Ok(())
}

#[test]
fn a_failed_second_page_rolls_back_and_resume_only_requests_missing_rows() -> Result<()> {
    let mut f = forum(7);
    f.reader.store.db.execute_batch(
        "
        CREATE TEMP TRIGGER reject_sixth BEFORE INSERT ON objects
        WHEN (SELECT count(*) FROM objects WHERE NOT post)=5
        BEGIN SELECT RAISE(ABORT,'injected write failure'); END;",
    )?;
    assert_eq!(
        pull(&f.writer, &mut f.reader, f.scope, 1).unwrap_err(),
        Error::Database
    );
    let count: u32 =
        f.reader
            .store
            .db
            .query_row("SELECT count(*) FROM objects WHERE NOT post", [], |r| {
                r.get(0)
            })?;
    assert_eq!(count, 4);
    f.reader
        .store
        .db
        .execute_batch("DROP TRIGGER reject_sixth")?;
    let t = pull(&f.writer, &mut f.reader, f.scope, 2)?;
    assert_eq!((t.ids, t.bodies), (7, 3));
    assert_eq!(pull(&f.writer, &mut f.reader, f.scope, 3)?.ids, 0);
    Ok(())
}

#[test]
fn deleted_parent_is_committed_before_a_live_page_exhausts_capacity() -> Result<()> {
    let (mut f, id) = selected();
    pull(&f.carrier, &mut f.reader, f.scope, 0)?;
    f.reader.keep(id, Keep::Relay)?;
    f.reader.store.slots = 2; // original post + one comment or its proof
    let grant = f.writer.store.grant()?.unwrap();
    let reply = Object::comment(TOPIC, grant, WRITER, 2, Some(id), b"child");
    f.writer.publish(&reply)?;
    f.writer.publish(&f.comments[0].control(WRITER))?;
    assert_eq!(
        pull(&f.writer, &mut f.reader, f.scope, 1).unwrap_err(),
        Error::Full
    );
    assert!(f.reader.store.read(proof(id))?.is_some());
    assert!(f.reader.store.read(live(id))?.is_none());
    f.reader.store.slots += 1;
    let t = pull(&f.writer, &mut f.reader, f.scope, 2)?;
    assert_eq!((t.proofs, t.bodies), (0, 1));
    assert!(f.reader.store.read(live(reply.id()))?.is_some());
    f.reader.keep(reply.id(), Keep::Relay)?;
    f.reader.share(true);
    assert_eq!(f.reader.offers(f.scope)?, [proof(id), live(reply.id())]);
    Ok(())
}

#[test]
fn full_pin_budget_never_silently_replaces_an_earlier_selection() -> Result<()> {
    let mut f = forum(2);
    f.carrier.store.pins = 1;
    let (a, b) = (f.comments[0].id(), f.comments[1].id());
    f.carrier.keep(a, Keep::Relay)?;
    assert_eq!(f.carrier.keep(b, Keep::Relay), Err(Error::Full));
    f.carrier.share(true);
    assert_eq!(f.carrier.offers(f.scope)?, [live(a)]);
    f.carrier.keep(a, Keep::Private)?;
    assert_eq!(f.carrier.keep(b, Keep::Relay), Err(Error::Full));
    f.carrier.keep(a, Keep::Cache)?;
    f.carrier.keep(b, Keep::Relay)?;
    assert_eq!(f.carrier.offers(f.scope)?, [live(b)]);
    Ok(())
}

#[test]
fn a_new_revision_needs_new_consent_and_an_exact_author_permission() -> Result<()> {
    let mut f = forum(0);
    let id = f.post.id();
    f.carrier.keep(id, Keep::Relay)?;
    f.carrier.share(true);
    assert_eq!(f.carrier.offers(POST)?, [live(id)]);
    let next = Object::post(TOPIC, 2, b"second revision", true);
    f.author.publish(&next)?;
    pull(&f.author, &mut f.carrier, POST, 1)?;
    assert!(f.carrier.offers(POST)?.is_empty());
    assert_eq!(f.carrier.keep(id, Keep::Relay), Err(Error::Denied));
    f.carrier.keep(next.id(), Keep::Relay)?;
    assert_eq!(f.carrier.offers(POST)?, [live(next.id())]);
    let private = Object::post(TOPIC, 3, b"no redistribution", false);
    f.author.publish(&private)?;
    pull(&f.author, &mut f.carrier, POST, 2)?;
    assert!(f.carrier.offers(POST)?.is_empty());
    assert_eq!(
        f.carrier.keep(private.id(), Keep::Relay),
        Err(Error::Denied)
    );
    f.carrier.clear_cache()?;
    assert!(f.carrier.store.read(live(id))?.is_some());
    assert_eq!(f.carrier.keep(next.id(), Keep::Relay), Err(Error::Denied));
    Ok(())
}

#[test]
fn withdrawal_closes_the_discussion_and_preserves_a_private_copy() -> Result<()> {
    let (mut f, id) = selected();
    let (old, want) = f.carrier.start(&f.reader, f.scope)?;
    let late = f.carrier.release(&f.reader, old, &want)?;
    f.carrier.keep(f.post.id(), Keep::Relay)?;
    f.author.publish(&f.post.control(AUTHOR))?;
    assert_eq!(pull(&f.author, &mut f.carrier, POST, 1)?.proofs, 1);
    assert_eq!(f.carrier.offers(POST)?, [proof(f.post.id())]);
    assert!(f.carrier.store.read(live(f.post.id()))?.is_some());
    assert_eq!(f.carrier.keep(id, Keep::Relay), Err(Error::Denied));
    let t = pull(&f.carrier, &mut f.reader, f.scope, 2)?;
    assert_eq!((t.proofs, t.bodies), (1, 0));
    assert!(f.reader.store.closed()?);
    assert_eq!(
        f.reader.commit(CARRIER, old, &want, &late),
        Err(Error::Denied)
    );
    assert!(!f.reader.store.has(live(id))?);
    assert_eq!(
        pull(&f.writer, &mut f.reader, f.scope, 3).unwrap_err(),
        Error::Denied
    );
    Ok(())
}

#[test]
fn forged_evidence_swapped_bodies_and_unrequested_objects_cannot_be_committed() -> Result<()> {
    let mut f = forum(2);
    let (ticket, ids) = f.writer.start(&f.reader, f.scope)?;
    let mut items = f.writer.release(&f.reader, ticket, &ids)?;
    let before = f.reader.store.db.total_changes();
    assert_eq!(
        f.reader.commit(WRITER, ticket, &ids[..1], &items),
        Err(Error::Invalid)
    );
    assert_eq!(
        f.reader.commit(CARRIER, ticket, &ids, &items),
        Err(Error::Stale)
    );
    let target = &f.comments[0];
    let fake = target.control(AUTHOR);
    assert_eq!(f.reader.store.apply(CARRIER, &[fake]), Err(Error::Invalid));
    let mut wrong_target = target.control(WRITER);
    wrong_target.data = f.comments[1].control(WRITER).data;
    assert_eq!(
        f.reader.store.apply(CARRIER, &[wrong_target]),
        Err(Error::Invalid)
    );
    items[1].data = Data::Comment(b"altered".to_vec());
    assert_eq!(
        f.reader.commit(WRITER, ticket, &ids, &items),
        Err(Error::Invalid)
    );
    let mut post = Object::post(TOPIC, 2, b"new", true);
    if let (
        Data::Post {
            permission: src, ..
        },
        Data::Post {
            permission: dest, ..
        },
    ) = (&f.post.data, &mut post.data)
    {
        dest.clone_from(src);
    }
    assert_eq!(f.reader.store.apply(CARRIER, &[post]), Err(Error::Invalid));
    let mut post = Object::post(TOPIC, 2, b"new", true);
    if let Data::Post { grant, .. } = &mut post.data {
        grant[0] ^= 1;
    }
    assert_eq!(f.reader.store.apply(CARRIER, &[post]), Err(Error::Invalid));
    assert_eq!(f.reader.store.db.total_changes(), before);
    assert_eq!(pull(&f.writer, &mut f.reader, f.scope, 1)?.bodies, 2);
    Ok(())
}

#[test]
fn unseen_proofs_cannot_consume_the_slot_of_a_known_deleted_target() -> Result<()> {
    let mut f = forum(6);
    let mut ids: Vec<Id> = f.comments.iter().map(Object::id).collect();
    ids.sort();
    let last = *ids.last().unwrap();
    f.carrier.keep(last, Keep::Relay)?;
    f.carrier.share(true);
    pull(&f.carrier, &mut f.reader, f.scope, 0)?;
    f.reader.store.slots = 2;
    for comment in &f.comments {
        f.writer.publish(&comment.control(WRITER))?;
    }
    assert_eq!(
        pull(&f.writer, &mut f.reader, f.scope, 1).unwrap_err(),
        Error::Full
    );
    assert!(f.reader.store.read(proof(last))?.is_some());
    assert!(f.reader.store.read(live(last))?.is_none());
    f.reader.store.slots = 7;
    assert_eq!(pull(&f.writer, &mut f.reader, f.scope, 2)?.proofs, 5);
    Ok(())
}

#[test]
fn comment_only_carrier_never_announces_an_unselected_post_on_withdrawal() -> Result<()> {
    let (mut f, _) = selected();
    f.author.publish(&f.post.control(AUTHOR))?;
    pull(&f.author, &mut f.carrier, POST, 1)?;
    assert!(f.carrier.offers(POST)?.is_empty());
    assert_eq!(f.carrier.offers(f.scope)?, [proof(f.post.id())]);
    assert_eq!(pull(&f.carrier, &mut f.reader, f.scope, 2)?.proofs, 1);
    assert!(f.reader.store.closed()?);
    Ok(())
}

#[test]
fn full_size_comments_resume_across_bounded_turns_without_duplicate_payloads() -> Result<()> {
    let mut f = forum(0);
    let grant = f.writer.store.grant()?.unwrap();
    for nonce in 1..=100 {
        f.writer.publish(&Object::comment(
            TOPIC,
            grant,
            WRITER,
            nonce,
            None,
            &[42; 4096],
        ))?;
    }
    let first = pull(&f.writer, &mut f.reader, f.scope, 1)?;
    assert!(first.more && first.bytes <= exchange::TURN);
    let second = pull(&f.writer, &mut f.reader, f.scope, 2)?;
    assert!(!second.more && second.bytes <= exchange::TURN);
    assert_eq!(first.bodies + second.bodies, 100);
    assert_eq!(pull(&f.writer, &mut f.reader, f.scope, 3)?.ids, 0);
    println!("100 full-size comments: {first:?}, {second:?}");
    Ok(())
}

#[test]
fn every_selection_and_interruption_of_three_items_reconciles_the_current_set() -> Result<()> {
    let mut f = forum(3);
    f.carrier.share(true);
    let mut ids: Vec<Id> = f.comments.iter().map(Object::id).collect();
    ids.sort();
    let choose = |source: &mut Node, bits: u8| -> Result<Vec<Offer>> {
        let mut selected = Vec::new();
        for (bit, &id) in ids.iter().enumerate() {
            if bits & (1 << bit) != 0 {
                source.keep(id, Keep::Relay)?;
                selected.push(live(id));
            } else {
                source.keep(id, Keep::Private)?;
            }
        }
        Ok(selected)
    };
    let mut cases = 0;
    for initial in 0u8..8 {
        for offset in 0..=initial.count_ones() as usize {
            for next in 0u8..8 {
                f.reader.clear_cache()?;
                let initial_set = choose(&mut f.carrier, initial)?;
                let (ticket, offers) = f.carrier.start(&f.reader, f.scope)?;
                assert_eq!(offers, initial_set);
                let prefix = &offers[..offset];
                if !prefix.is_empty() {
                    let page = f.carrier.release(&f.reader, ticket, prefix)?;
                    f.reader.commit(CARRIER, ticket, prefix, &page)?;
                }
                let next_set = choose(&mut f.carrier, next)?;
                assert_eq!(f.carrier.offers(f.scope)?, next_set);
                let t = pull(&f.carrier, &mut f.reader, f.scope, 1)?;
                assert_eq!(
                    t.bodies,
                    next_set.iter().filter(|v| !prefix.contains(v)).count()
                );
                for &id in &ids {
                    assert_eq!(
                        f.reader.store.has(live(id))?,
                        prefix.contains(&live(id)) || next_set.contains(&live(id))
                    );
                }
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 160);
    Ok(())
}
