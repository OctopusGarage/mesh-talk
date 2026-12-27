use super::*;

#[test]
fn one_authorized_address_discovers_a_signed_peer_without_a_shared_multicast_port() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = create(&a, "Alice");
    let bob = create(&b, "Bob");
    assert!(alice.set_routed_discovery(true).is_err());
    let connect = |phone: &MobileSession| {
        phone
            .access(|s, runtime| {
                s.connect(runtime, 0)?;
                Ok(s.lan.as_ref().unwrap().discovery_port())
            })
            .unwrap()
    };
    let local = connect(&alice);
    let remote = connect(&bob);
    assert_ne!(local, remote);
    let endpoint = format!("127.0.0.1:{remote}");
    let by_address = || alice.find_device(endpoint.clone());
    assert!(by_address().is_err());
    assert!(alice.set_routed_discovery(true).unwrap().routed);
    assert!(bob.set_routed_discovery(true).unwrap().routed);
    for address in [
        "",
        "127.0.0.1:0",
        "::",
        "[ff02::1]:47474",
        "224.0.0.167",
        "255.255.255.255",
        "0.0.0.0",
        "192.168.1.1/24",
        "https://example.invalid",
    ] {
        assert!(matches!(
            alice.find_device(address.into()),
            Err(MobileError::InvalidInput)
        ));
    }
    alice.set_invisible(true).unwrap();
    assert!(by_address().is_err());
    alice.set_invisible(false).unwrap();
    let recipient = bob.identity().unwrap().account_id;
    let sender = alice.identity().unwrap().account_id;
    by_address().unwrap();
    wait_for(|| {
        alice
            .inbox_page(true, None, None)
            .unwrap()
            .people
            .iter()
            .any(|peer| peer.account_id == recipient && peer.nearby)
    });
    let sent = alice
        .send(
            recipient.clone(),
            "Routed hello".into(),
            None,
            "8f".repeat(32),
        )
        .unwrap();
    wait_for(|| {
        bob.history(sender.clone(), 2)
            .unwrap()
            .iter()
            .any(|message| message.id == sent && message.text == "Routed hello")
    });
    bob.find_device(format!("127.0.0.1:{local}")).unwrap();
    wait_for(|| {
        bob.inbox_page(true, None, None)
            .unwrap()
            .people
            .iter()
            .any(|p| p.account_id == sender && p.nearby)
    });
    let reply = bob
        .send(
            sender,
            "Received".into(),
            Some(sent.clone()),
            "47".repeat(32),
        )
        .unwrap();
    wait_for(|| {
        alice
            .history(recipient.clone(), 4)
            .unwrap()
            .iter()
            .any(|m| m.id == reply && m.reply_to.as_ref() == Some(&sent))
    });
    assert!(!alice.set_routed_discovery(false).unwrap().routed);
    assert!(by_address().is_err());
    bob.disconnect().unwrap();
    assert!(!bob.identity().unwrap().routed);
    connect(&bob);
    assert!(!bob.identity().unwrap().routed);
    assert!(bob.find_device(format!("127.0.0.1:{local}")).is_err());
    alice.lock().unwrap();
    bob.lock().unwrap();
    assert!(by_address().is_err());
}
