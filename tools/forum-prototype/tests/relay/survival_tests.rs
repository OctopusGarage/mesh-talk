use super::*;

#[test]
fn no_contact_is_not_extinction_and_a_private_copy_needs_explicit_reselection() -> Result<()> {
    let mut n = Network::new(&[BOTH, NEITHER])?;
    n.step(&[pair(0, 1)], Transport::Tcp)?;
    n.step(&[pair(0, 2)], Transport::Tcp)?;
    assert_eq!(n.peers[2].node.clear_cache()?, 2);
    n.replace(0, NEITHER)?;
    for _ in 0..60 {
        n.step(&[], Transport::Encoded)?;
    }
    assert!(can_bootstrap(inventory(&n)?));
    assert_eq!(n.peers[0].first, [None; 2]);
    for id in n.ids {
        n.peers[1].node.keep(id, Keep::Private)?;
    }
    n.peers[1].node.clear_cache()?;
    super::super::tests::reopen(&mut n, 1)?;
    let hidden = Copies {
        private: 1,
        ..Copies::default()
    };
    assert_eq!(inventory(&n)?, [hidden; 2]);
    n.step(&[pair(0, 1)], Transport::Tcp)?;
    assert_eq!(n.peers[0].first, [None; 2]);
    n.peers[1].node.keep(n.ids[COMMENT], Keep::Relay)?;
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert_eq!(n.peers[0].first, [None; 2]);
    // The same supplier can still repair a previous participant's comment
    // because clearing its cache preserved the verified grant.
    n.step(&[pair(1, 2)], Transport::Tcp)?;
    assert!(n.peers[2].node.store.read(live(n.ids[ARTICLE]))?.is_none());
    assert!(n.peers[2].node.store.read(live(n.ids[COMMENT]))?.is_some());
    assert!(!can_bootstrap(inventory(&n)?));
    n.peers[1].node.keep(n.ids[ARTICLE], Keep::Relay)?;
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert!(n.peers[0].first.iter().all(Option::is_some));
    Ok(())
}

#[test]
fn losing_the_last_provider_does_not_erase_private_or_cached_bodies() -> Result<()> {
    let mut n = Network::new(&[BOTH, NEITHER, NEITHER])?;
    for i in 1..=3 {
        n.step(&[pair(0, i)], Transport::Encoded)?;
    }
    n.replace(0, NEITHER)?;
    for id in n.ids {
        n.peers[2].node.keep(id, Keep::Private)?;
    }
    let all = Copies {
        public: 1,
        private: 1,
        cache: 1,
    };
    assert_eq!(inventory(&n)?, [all; 2]);
    n.replace(1, BOTH)?;
    assert!(n.peers[1].node.store.grant()?.is_none());
    let hidden = Copies { public: 0, ..all };
    assert_eq!(inventory(&n)?, [hidden; 2]);
    for i in 1..=3 {
        n.step(&[pair(i, 0)], Transport::Tcp)?;
    }
    assert_eq!(n.peers[0].first, [None; 2]);
    assert_eq!(n.peers[2].node.clear_cache()?, 0);
    assert_eq!(n.peers[3].node.clear_cache()?, 2);
    assert!(n.peers[3].node.store.grant()?.is_some());
    assert_eq!(
        inventory(&n)?,
        [Copies {
            private: 1,
            ..Copies::default()
        }; 2]
    );
    n.replace(2, NEITHER)?;
    assert_eq!(inventory(&n)?, [Copies::default(); 2]);
    let before = n.usage.bodies;
    for _ in 0..12 {
        n.step(&[pair(0, 3), pair(1, 2)], Transport::Encoded)?;
    }
    assert_eq!(n.usage.bodies, before);
    assert_eq!(inventory(&n)?, [Copies::default(); 2]);
    Ok(())
}

#[test]
fn clearing_cache_and_redownloading_does_not_restore_a_cancelled_choice() -> Result<()> {
    let mut n = Network::new(&[BOTH, BOTH])?;
    n.step(&[pair(0, 1)], Transport::Encoded)?;
    n.step(&[pair(0, 2)], Transport::Encoded)?;
    n.replace(0, NEITHER)?;
    let id = n.ids[COMMENT];
    n.peers[1].node.keep(id, Keep::Private)?;
    n.peers[1].node.keep(id, Keep::Cache)?;
    assert_eq!(n.peers[1].node.clear_cache()?, 1);
    n.step(&[pair(2, 1)], Transport::Tcp)?;
    assert_eq!(
        inventory(&n)?[COMMENT],
        Copies {
            public: 1,
            private: 0,
            cache: 1
        }
    );
    n.replace(2, NEITHER)?;
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert!(n.peers[0].node.store.read(live(id))?.is_none());
    n.peers[1].node.keep(id, Keep::Relay)?;
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert!(n.peers[0].node.store.read(live(id))?.is_some());
    Ok(())
}

#[test]
fn terminal_proof_survives_cleanup_but_never_counts_as_a_body() -> Result<()> {
    let mut n = Network::new(&[BOTH])?;
    n.step(&[pair(0, 1)], Transport::Encoded)?;
    n.replace(0, NEITHER)?;
    let id = n.ids[COMMENT];
    let peer = &mut n.peers[1];
    let body = peer.node.store.read(live(id))?.unwrap();
    peer.node.store.apply(WRITER, &[body.control(WRITER)])?;
    peer.node.clear_cache()?;
    super::super::tests::reopen(&mut n, 1)?;
    assert_eq!(inventory(&n)?[COMMENT], Copies::default());
    assert!(n.peers[1].node.store.has(proof(id))?);
    assert_eq!(n.peers[1].node.keep(id, Keep::Relay), Err(Error::Denied));
    n.step(&[pair(1, 0)], Transport::Tcp)?;
    assert!(n.peers[0].node.store.has(proof(id))?);
    assert!(n.peers[0].node.store.read(live(id))?.is_none());
    Ok(())
}
