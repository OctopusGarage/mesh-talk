use super::*;

pub(super) fn reopen(n: &mut Network, index: usize) -> Result<()> {
    let Peer {
        node: old,
        select,
        first,
        ..
    } = n.peers.remove(index);
    let device = old.store.device;
    drop(old);
    let fresh = node(&n.dir, device);
    assert_eq!(fresh.offers(POST).unwrap_err(), Error::Denied);
    // Explicitly re-enable sharing after the device starts.
    let mut peer = Peer::new(fresh, select)?;
    peer.first = first;
    n.peers.insert(index, peer);
    Ok(())
}

#[test]
fn tcp_bridge_can_carry_a_comment_separately_from_its_grant() -> Result<()> {
    let mut n = Network::new(&[[true, false], [false, true], BOTH, NEITHER, NEITHER])?;
    let [post, comment] = n.ids;
    n.step(&[pair(0, 1)], Transport::Tcp)?;
    n.step(&[pair(0, 2)], Transport::Tcp)?;
    // The seed disappears. One isolated island has only a comment relay.
    n.step(&[pair(2, 3)], Transport::Tcp)?;
    assert_eq!(n.peers[3].first, [None; 2]);
    assert!(n.peers[3].node.store.grant()?.is_none());
    n.step(&[pair(1, 3)], Transport::Tcp)?;
    assert!(n.peers[3].node.store.read(live(post))?.is_some());
    assert!(n.peers[3].node.store.read(live(comment))?.is_none());
    n.step(&[pair(2, 3)], Transport::Tcp)?;
    assert_eq!(
        n.peers[3].first[COMMENT],
        Some(Arrival { round: 5, hops: 2 })
    );
    reopen(&mut n, 3)?;
    n.step(&[pair(3, 4)], Transport::Tcp)?;
    assert_eq!(
        n.peers[4].first[COMMENT],
        Some(Arrival { round: 6, hops: 3 })
    );
    // Reading alone cannot continue the chain.
    n.step(&[pair(4, 5)], Transport::Tcp)?;
    assert_eq!(n.peers[5].first, [None; 2]);
    assert_eq!(n.usage.bodies, [4, 4]);
    Ok(())
}

#[test]
fn tcp_interruption_reopens_with_only_committed_rows_and_retries_the_missing_body() -> Result<()> {
    let mut n = Network::new(&[BOTH, NEITHER])?;
    let [post, comment] = n.ids;
    n.step(
        &[Pair {
            limit: 5,
            ..pair(0, 1)
        }],
        Transport::Tcp,
    )?;
    assert_eq!((n.usage.interruptions, n.usage.bodies), (1, [1, 0]));
    reopen(&mut n, 1)?;
    let peer = &n.peers[1].node;
    assert!(peer.store.read(live(post))?.is_some());
    assert!(peer.store.read(live(comment))?.is_none());
    let changes = peer.store.db.total_changes();
    let before = n.usage;
    for _ in 0..60 {
        n.step(&[], Transport::Tcp)?;
    }
    assert_eq!(n.usage, before);
    assert_eq!(n.peers[1].node.store.db.total_changes(), changes);
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert_eq!(n.usage.bodies, [1, 1]);
    n.peers[1].node.keep(comment, Keep::Private)?;
    n.step(&[pair(1, 2)], Transport::Tcp)?;
    assert_eq!(n.usage.bodies, [2, 1]);
    assert!(n.peers[1].node.store.read(live(comment))?.is_some());
    assert!(n.peers[2].node.store.read(live(comment))?.is_none());
    Ok(())
}

#[test]
fn signed_deletion_crosses_a_partition_and_blocks_a_stale_copy() -> Result<()> {
    let mut n = Network::new(&[BOTH, BOTH, NEITHER])?;
    let id = n.ids[COMMENT];
    n.step(&[pair(0, 1)], Transport::Encoded)?;
    n.step(&[pair(0, 2)], Transport::Encoded)?;

    // The writer returns just once and sends a deletion to the seed.
    let mut writer = node(&n.dir, WRITER);
    let original = writer.store.read(live(id))?.unwrap();
    writer.publish(&original.control(WRITER))?;
    writer.share(true);
    multisource::install(&mut writer)?;
    let scope = Scope::Comments(writer.store.grant()?.unwrap());
    let seed = &mut n.peers[0];
    let r = multisource::visit(
        &mut writer,
        &mut seed.node,
        scope,
        &mut seed.session,
        3,
        |_, b| b.to_vec(),
    )?;
    assert_eq!(r.cost.proofs, 1);
    drop(writer);
    n.step(&[pair(0, 1)], Transport::Encoded)?;
    reopen(&mut n, 1)?;
    n.step(&[pair(1, 3)], Transport::Tcp)?;
    assert!(n.peers[3].node.store.has(proof(id))?);
    assert!(n.peers[2].node.store.read(live(id))?.is_some());
    // Peer 3 never selected this comment. Its proof protects its own copy
    // but cannot repair peer 2 on the return leg.
    n.step(&[pair(2, 3)], Transport::Tcp)?;
    assert!(n.peers[3].node.store.read(live(id))?.is_none());
    assert!(n.peers[2].node.store.read(live(id))?.is_some());
    n.step(&[pair(1, 2)], Transport::Tcp)?;
    assert_eq!(n.usage.proofs, 3);
    for p in &n.peers {
        assert!(p.node.store.read(live(id))?.is_none());
        assert!(p.node.store.has(proof(id))?);
    }
    Ok(())
}
