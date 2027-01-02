use super::{DriveAction::*, *};
use crate::{discovery::Roster, identity::device::DeviceIdentity};
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc::unbounded_channel;
pub(super) fn open(root: &Path) -> Arc<Node> {
    Node::open(
        DeviceIdentity::from_secret_bytes([13; 32], [42; 32]),
        Arc::new(Mutex::new(Roster::default())),
        unbounded_channel().0,
        unbounded_channel().0,
        unbounded_channel().0,
        &root.join("events.log"),
        &root.join("sent.log"),
        "pw",
    )
    .unwrap()
}
pub(super) fn run(node: &Node, action: DriveAction) -> Result<DrivePage, NodeError> {
    node.drive(action, |commit| commit())
}
pub(super) fn list(node: &Node, trash: bool) -> Vec<DriveEntry> {
    run(
        node,
        List {
            parent: String::new(),
            offset: 0,
            trash,
            query: String::new(),
        },
    )
    .unwrap()
    .entries
}
#[test]
fn encrypted_import_reopen_verify_and_purge() {
    let root = tempfile::tempdir().unwrap();
    let p = root.path().join("sample.txt");
    let bytes = vec![77; 300_001];
    std::fs::write(&p, &bytes).unwrap();
    let n = open(root.path());
    let import = || Import {
        parent: String::new(),
        path: p.clone(),
    };
    run(&n, import()).unwrap();
    assert!(run(&n, import()).is_err());
    let id = list(&n, false).remove(0).id;
    let object = n.drive_root().join(&id);
    assert!(
        !std::fs::read(&object)
            .unwrap()
            .windows(32)
            .any(|w| w == [77; 32])
    );
    drop(n);
    let n = open(root.path());
    let export = || Export {
        id: id.clone(),
        revision: 1,
        path: p.clone(),
    };
    assert!(run(&n, export()).is_err());
    std::fs::remove_file(&p).unwrap();
    run(&n, export()).unwrap();
    assert_eq!(std::fs::read(&p).unwrap(), bytes);
    std::fs::remove_file(&p).unwrap();
    std::fs::write(&object, [0; 20]).unwrap();
    assert!(run(&n, export()).is_err());
    assert!(!p.exists());
    run(
        &n,
        Trash {
            id: id.clone(),
            revision: 1,
        },
    )
    .unwrap();
    assert!(list(&n, false).is_empty());
    assert_eq!(list(&n, true).len(), 1);
    run(
        &n,
        Restore {
            id: id.clone(),
            revision: 2,
        },
    )
    .unwrap();
    assert!(
        run(
            &n,
            Trash {
                id: id.clone(),
                revision: 1
            }
        )
        .is_err()
    );
    run(
        &n,
        Trash {
            id: id.clone(),
            revision: 3,
        },
    )
    .unwrap();
    run(&n, Purge { id, revision: 4 }).unwrap();
    assert!(!object.exists());
}
#[test]
fn denies_stale_publication_and_directory_cycles() {
    let root = tempfile::tempdir().unwrap();
    let n = open(root.path());
    let path = root.path().join("empty");
    std::fs::write(&path, []).unwrap();
    assert!(
        n.drive(
            Import {
                parent: String::new(),
                path
            },
            |_| Err(NodeError::RequestConflict)
        )
        .is_err()
    );
    assert!(list(&n, false).is_empty());
    let folder = |parent: String, name: &str| Folder {
        parent,
        name: name.into(),
    };
    assert!(run(&n, folder(String::new(), "../escape")).is_err());
    run(&n, folder(String::new(), "Parent")).unwrap();
    let id = list(&n, false).remove(0).id;
    run(&n, folder(id.clone(), "Child")).unwrap();
    let mut children = run(
        &n,
        List {
            parent: id.clone(),
            query: String::new(),
            offset: 0,
            trash: false,
        },
    )
    .unwrap();
    assert_eq!(children.trail, vec![(id.clone(), "Parent".to_owned())]);
    let child = children.entries.remove(0).id;
    let results = run(
        &n,
        List {
            parent: String::new(),
            query: "Child".into(),
            offset: 0,
            trash: false,
        },
    )
    .unwrap();
    assert_eq!(results.folders[&id], "Parent");
    assert!(
        run(
            &n,
            Move {
                id: id.clone(),
                revision: 1,
                parent: child
            }
        )
        .is_err()
    );
    assert!(run(&n, Trash { id, revision: 1 }).is_err());
}

#[tokio::test]
async fn loopback_lists_only_granted_files_and_rechecks_on_download() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = open(a.path());
    let c = tempfile::tempdir().unwrap();
    let peer = |root: &Path| {
        Node::open(
            DeviceIdentity::generate(),
            Arc::new(Mutex::new(Roster::default())),
            unbounded_channel().0,
            unbounded_channel().0,
            unbounded_channel().0,
            &root.join("events.log"),
            &root.join("sent.log"),
            "pw",
        )
        .unwrap()
    };
    let bob = peer(b.path());
    let charlie = peer(c.path());
    let third = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unlocked = Arc::new(std::sync::atomic::AtomicBool::new(true));
    let guard = unlocked.clone();
    alice.set_direct_host_guard(move || guard.load(std::sync::atomic::Ordering::Acquire));
    for (node, dir, socket) in [
        (&alice, &a, &listener),
        (&bob, &b, &other),
        (&charlie, &c, &third),
    ] {
        let announce = node.signed_announce("peer", socket.local_addr().unwrap().port());
        node.configure_privacy(
            dir.path(),
            "pw",
            &announce,
            Arc::new(crate::discovery::DiscoveryVisibility::with_inventory(
                true,
                || {
                    vec![crate::discovery::scope::LanInterface {
                        address: std::net::Ipv4Addr::LOCALHOST.into(),
                        prefix: 8,
                        index: Some(1),
                    }]
                },
            )),
        )
        .unwrap();
    }
    for (receiver, sender, port) in [
        (&bob, &alice, listener.local_addr().unwrap().port()),
        (&charlie, &alice, listener.local_addr().unwrap().port()),
        (&charlie, &bob, other.local_addr().unwrap().port()),
        (&alice, &charlie, third.local_addr().unwrap().port()),
        (&bob, &charlie, third.local_addr().unwrap().port()),
        (&alice, &bob, other.local_addr().unwrap().port()),
    ] {
        receiver.roster.lock().unwrap().update(
            &sender.signed_announce("peer", port),
            "127.0.0.1".parse().unwrap(),
            &receiver.user_id(),
        );
    }
    let routed = charlie.signed_announce("peer", third.local_addr().unwrap().port());
    {
        let mut roster = alice.roster.lock().unwrap();
        roster.forget(&routed.public());
        roster.update_routed(
            &routed,
            std::net::Ipv4Addr::LOCALHOST.into(),
            &alice.user_id(),
        );
    }
    let servers = [
        (listener, alice.clone()),
        (other, bob.clone()),
        (third, charlie.clone()),
    ]
    .map(|(listener, service)| {
        tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let service = service.clone();
                connections.spawn(async move {
                    if let Ok(channel) = service.privacy_accept(stream).await {
                        service.serve_connection(channel).await;
                    }
                });
                while connections.try_join_next().is_some() {}
            }
        })
    });
    let source = alice.account_id();
    let device = alice.user_id();
    let bytes = vec![51; 320_001];
    for name in ["visible", "private"] {
        let path = a.path().join(name);
        std::fs::write(&path, &bytes).unwrap();
        run(
            &alice,
            Import {
                parent: String::new(),
                path,
            },
        )
        .unwrap();
    }
    let id = list(&alice, false)
        .into_iter()
        .find(|e| e.name == "visible")
        .unwrap()
        .id;
    let public_id = list(&alice, false)
        .into_iter()
        .find(|e| e.name == "private")
        .unwrap()
        .id;
    let shared = || run(&alice, SharedList { offset: 0 }).unwrap().entries;
    assert!(shared().is_empty());
    let publish = |scope: &str| {
        run(
            &alice,
            Grant {
                id: public_id.clone(),
                revision: 1,
                account: scope.into(),
                expires: catalog::UNTIL_REVOKED,
            },
        )
        .unwrap()
    };
    publish("public:lan");
    assert_eq!(shared().len(), 1);
    use crate::node::OptionalFeature;
    alice.set_optional_feature(OptionalFeature::DriveSharing, false);
    let old = bob.drive_reader(&source, &device, None).unwrap();
    bob.set_optional_feature(OptionalFeature::Drive, false);
    assert!(bob.drive_reader(&source, &device, None).is_none());
    bob.set_optional_feature(OptionalFeature::Drive, true);
    assert!(old.page(0).await.is_err());
    let disabled = bob.drive_browse(&source, &device, 0).await.unwrap();
    assert!(disabled.sharing_disabled);
    assert!(disabled.entries.is_empty() && !disabled.more);
    assert_eq!(
        serde_json::to_value(&disabled).unwrap()["sharing_disabled"],
        true
    );
    let paused_target = b.path().join("paused-download");
    assert!(
        bob.drive_download(
            &source,
            &device,
            public_id.clone(),
            1,
            &paused_target,
            |f| f()
        )
        .await
        .is_err()
    );
    assert!(!paused_target.exists());
    assert_eq!(shared().len(), 1);
    alice.set_optional_feature(OptionalFeature::Forum, false);
    alice.set_optional_feature(OptionalFeature::DriveSharing, true);
    assert_eq!(
        bob.drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(
        charlie
            .drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    publish("public:reachable");
    let discovered = charlie.drive_browse(&source, &device, 0).await.unwrap();
    assert_eq!(discovered.entries.len(), 1);
    assert_eq!(discovered.entries[0].id, public_id);
    assert_eq!(discovered.entries[0].access_mask, 4);
    let target = c.path().join("public-download");
    let host = DriveSource {
        source: source.clone(),
        device: device.clone(),
        id: public_id.clone(),
        revision: 1,
    };
    assert!(
        charlie
            .drive_fetch(host.clone(), vec![], Some("00".repeat(32)), &target, |f| f(
            ))
            .await
            .is_err()
    );
    assert!(!target.exists());
    let selected = &discovered.entries[0];
    let expected = selected.sha256.clone().unwrap();
    let exact = c.path().join("selected-copy");
    // A listing with the correct digest but a smaller size cannot authorize
    // staging more bytes than a reader reviewed.
    assert!(
        charlie
            .drive_fetch_exact(
                host.clone(),
                expected.clone(),
                selected.size - 1,
                &exact,
                |commit| commit()
            )
            .await
            .is_err()
    );
    assert!(!exact.exists());
    charlie
        .drive_fetch_exact(host.clone(), expected, selected.size, &exact, |commit| {
            commit()
        })
        .await
        .unwrap();
    assert_eq!(std::fs::metadata(&exact).unwrap().len(), selected.size);
    // A guard can return the same public message as an unavailable source.
    // Never fall through to a second network request on that basis.
    let mut calls = 0;
    let result = charlie
        .drive_fetch(
            host.clone(),
            vec![host.clone()],
            discovered.entries[0].sha256.clone(),
            &target,
            |commit| {
                calls += 1;
                if calls == 2 {
                    return Err(invalid("Drive source unavailable or access expired"));
                }
                commit()
            },
        )
        .await;
    assert!(result.is_err());
    assert_eq!(calls, 2);
    assert!(!target.exists());
    charlie
        .drive_fetch(
            DriveSource {
                device: "unavailable".into(),
                ..host.clone()
            },
            vec![host],
            discovered.entries[0].sha256.clone(),
            &target,
            |f| f(),
        )
        .await
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    std::fs::remove_file(&target).unwrap();
    // Observe the publication guard without depending on the chunk size.
    let mut checkpoints = 0;
    charlie
        .drive_download(&source, &device, public_id.clone(), 1, &target, |f| {
            checkpoints += 1;
            f()
        })
        .await
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    std::fs::remove_file(&target).unwrap();
    let mut observed = 0;
    let stale = charlie
        .drive_download(&source, &device, public_id.clone(), 1, &target, |commit| {
            observed += 1;
            if observed == checkpoints {
                charlie.set_optional_feature(OptionalFeature::Drive, false);
                charlie.set_optional_feature(OptionalFeature::Drive, true);
            }
            commit()
        })
        .await;
    assert_eq!(observed, checkpoints);
    assert!(stale.is_err());
    assert!(!target.exists());
    unlocked.store(false, std::sync::atomic::Ordering::Release);
    assert!(
        charlie
            .drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(
        charlie
            .drive_download(&source, &device, public_id.clone(), 1, &target, |f| f())
            .await
            .is_err()
    );
    unlocked.store(true, std::sync::atomic::Ordering::Release);
    publish("public:lan");
    assert!(
        charlie
            .drive_download(&source, &device, public_id.clone(), 1, &target, |f| f())
            .await
            .is_err()
    );
    run(
        &alice,
        RemoveGrant {
            id: public_id.clone(),
            revision: 1,
            account: "public:lan".into(),
            expires: catalog::UNTIL_REVOKED,
        },
    )
    .unwrap();
    assert!(shared().is_empty());
    assert!(
        bob.drive_download(&source, &device, public_id.clone(), 1, &target, |f| f())
            .await
            .is_err()
    );
    let make = |recipient, once, ttl| {
        run(
            &alice,
            CreateLink {
                id: id.clone(),
                revision: 1,
                recipient,
                once,
                expires: super::super::node::now_millis() as i64 + ttl,
            },
        )
    };
    assert!(make(None, true, -10).is_err());
    let restricted = make(Some(charlie.account_id()), false, 60000)
        .unwrap()
        .link
        .unwrap();
    let once = make(Some(bob.account_id()), true, 60000)
        .unwrap()
        .link
        .unwrap();
    let link = make(None, false, 60000).unwrap().link.unwrap();
    let destination = b.path().join("via-link");
    assert!(
        bob.drive_open_link(&restricted, &destination, |commit| commit())
            .await
            .is_err()
    );
    bob.set_optional_feature(OptionalFeature::Drive, false);
    assert!(
        bob.drive_open_link(&once, &destination, |_| panic!("disabled link attempted"))
            .await
            .is_err()
    );
    assert!(!destination.exists());
    bob.set_optional_feature(OptionalFeature::Drive, true);
    bob.drive_open_link(&once, &destination, |commit| commit())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), bytes);
    std::fs::remove_file(&destination).unwrap();
    assert!(
        bob.drive_open_link(&once, &destination, |commit| commit())
            .await
            .is_err()
    );
    bob.drive_open_link(&link, &destination, |commit| commit())
        .await
        .unwrap();
    std::fs::remove_file(&destination).unwrap();
    assert!(
        bob.drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    run(
        &alice,
        Grant {
            id: id.clone(),
            revision: 1,
            account: bob.account_id(),
            expires: super::super::node::now_millis() as i64 + 60_000,
        },
    )
    .unwrap();
    let entries = bob.drive_browse(&source, &device, 0).await.unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].id, id);
    assert_eq!(entries[0].access_mask, 1);
    let target = b.path().join("received");
    bob.drive_download(&source, &device, id.clone(), 1, &target, |commit| commit())
        .await
        .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), bytes);
    std::fs::remove_file(&target).unwrap();
    run(
        &alice,
        Revoke {
            id: id.clone(),
            revision: 1,
        },
    )
    .unwrap();
    assert!(
        bob.drive_download(&source, &device, id, 1, &target, |commit| commit())
            .await
            .is_err()
    );
    assert!(!target.exists());
    assert!(
        bob.drive_open_link(&link, &destination, |commit| commit())
            .await
            .is_err()
    );
    let group = alice
        .create_channel(
            "Drive group",
            vec![bob.identity.public(), charlie.identity.public()],
        )
        .await
        .unwrap();
    crate::node::test_support::complete_group_fanout(&alice, group, &[&bob, &charlie]).await;
    let mut work = crate::node::channel_account_maintenance::ChannelAccountMaintenance::default();
    for _ in 0..12 {
        alice.maintain_account_channels(&mut work).await;
        crate::node::test_support::settle_group_metadata(&alice, group);
        if alice.channel_owner_account_id(group).is_some() {
            break;
        }
    }
    assert_eq!(
        alice.channel_owner_account_id(group),
        Some(alice.account_id())
    );
    run(
        &alice,
        Grant {
            id: entries[0].id.clone(),
            revision: 2,
            account: hex::encode(group.as_bytes()),
            expires: super::super::node::now_millis() as i64 + 60_000,
        },
    )
    .unwrap();
    assert_eq!(
        bob.drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    for (filter, count) in [(hex::encode(group.as_bytes()), 1), ("a".repeat(64), 0)] {
        assert_eq!(
            bob.drive_browse_scope(&source, &device, 0, Some(filter))
                .await
                .unwrap()
                .entries
                .len(),
            count
        );
    }
    let group_id = hex::encode(group.as_bytes());
    let original = c.path().join("published");
    std::fs::write(&original, b"offline contribution").unwrap();
    run(
        &charlie,
        Import {
            parent: String::new(),
            path: original,
        },
    )
    .unwrap();
    let contributor = list(&charlie, false).remove(0);
    run(
        &charlie,
        Grant {
            id: contributor.id.clone(),
            revision: 1,
            account: source.clone(),
            expires: super::super::node::now_millis() as i64 + 60_000,
        },
    )
    .unwrap();
    let stage = a.path().join("retained");
    alice
        .drive_download(
            &charlie.account_id(),
            &charlie.user_id(),
            contributor.id.clone(),
            1,
            &stage,
            |commit| commit(),
        )
        .await
        .unwrap();
    servers[2].abort();
    run(
        &alice,
        ArchiveImport {
            group: group_id.clone(),
            path: stage.clone(),
        },
    )
    .unwrap();
    std::fs::remove_file(stage).unwrap();
    let local = run(
        &alice,
        ArchiveList {
            group: group_id.clone(),
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(local.entries.len(), 1);
    assert_eq!(list(&alice, false).len(), 2);
    let archived = local.entries[0].id.clone();
    assert!(alice.drive_object(&archived, 1).is_err());
    let shared = bob
        .drive_browse_scope(&source, &device, 0, Some(group_id.clone()))
        .await
        .unwrap();
    assert!(
        shared
            .entries
            .iter()
            .any(|e| e.id == archived && e.parent == group_id)
    );
    let copy = shared
        .entries
        .iter()
        .find(|entry| entry.id == archived)
        .unwrap();
    assert_eq!(copy.access_mask, 8);
    // The contributor is offline. Only Alice's independently authorized group
    // publication can satisfy this request, under its own object ID.
    bob.drive_fetch(
        DriveSource {
            source: charlie.account_id(),
            device: charlie.user_id(),
            id: contributor.id,
            revision: 1,
        },
        vec![DriveSource {
            source: source.clone(),
            device: device.clone(),
            id: archived.clone(),
            revision: 1,
        }],
        copy.sha256.clone(),
        &target,
        |commit| commit(),
    )
    .await
    .unwrap();
    assert_eq!(std::fs::read(&target).unwrap(), b"offline contribution");
    std::fs::remove_file(&target).unwrap();
    alice
        .remove_channel_account_members_if(group, &bob.account_id(), |commit| commit())
        .await
        .unwrap();
    assert!(
        bob.drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(
        bob.drive_download(
            &source,
            &device,
            entries[0].id.clone(),
            2,
            &target,
            |commit| commit()
        )
        .await
        .is_err()
    );
    assert!(!target.exists());
    assert!(
        bob.drive_download(&source, &device, archived.clone(), 1, &target, |commit| {
            commit()
        })
        .await
        .is_err()
    );
    assert!(!target.exists());
    assert!(
        run(
            &alice,
            ArchiveRemove {
                group: "b".repeat(64),
                id: archived.clone()
            }
        )
        .is_err()
    );
    run(
        &alice,
        ArchiveRemove {
            group: group_id,
            id: archived.clone(),
        },
    )
    .unwrap();
    assert!(!alice.drive_root().join(archived).exists());
    for server in servers {
        server.abort();
        let _ = server.await;
    }
}

#[test]
fn cleanup_reclaims_interrupted_import_without_touching_published_objects() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let src = root.path().join("original");
    std::fs::write(&src, b"protected by catalog").unwrap();
    run(
        &node,
        Import {
            parent: String::new(),
            path: src,
        },
    )
    .unwrap();
    let live = list(&node, false).remove(0).id;
    let orphan = Uuid::new_v4().to_string();
    let path = node.drive_root().join(&orphan);
    std::fs::write(&path, b"abandoned").unwrap();
    node.storage
        .database()
        .transaction(|c| {
            c.execute(
                "INSERT INTO drive_pending_v1 VALUES(?,?,'previous-process')",
                params![node.account_id(), orphan],
            )?;
            Ok(())
        })
        .unwrap();
    assert_eq!(list(&node, false).len(), 1);
    assert!(!path.exists());
    assert!(node.drive_root().join(live).is_file());
}

#[test]
fn stale_authority_after_staging_never_publishes() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let src = root.path().join("new");
    std::fs::write(&src, b"staged").unwrap();
    let mut calls = 0;
    let result = node.drive(
        Import {
            parent: String::new(),
            path: src,
        },
        |commit| {
            calls += 1;
            if calls == 3 {
                return Err(NodeError::RequestConflict);
            }
            commit()
        },
    );
    assert!(result.is_err());
    assert!(list(&node, false).is_empty());
    assert_eq!(std::fs::read_dir(node.drive_root()).unwrap().count(), 0);
}

#[test]
fn folder_import_is_atomic_and_never_follows_links() {
    let dir = tempfile::tempdir().unwrap();
    let node = open(dir.path());
    let folder = dir.path().join("documents");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("sample"), b"one").unwrap();
    let import = || Import {
        path: folder.clone(),
        parent: String::new(),
    };
    #[cfg(unix)]
    {
        let alias = folder.join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        assert!(run(&node, import()).is_err());
        assert!(list(&node, false).is_empty());
        std::fs::remove_file(alias).unwrap();
    }
    run(&node, import()).unwrap();
    assert!(run(&node, import()).is_err());
    let entries = list(&node, false);
    assert_eq!(entries.len(), 1);
    assert!(entries[0].folder);
    let result = run(
        &node,
        List {
            parent: entries[0].id.clone(),
            query: String::new(),
            trash: false,
            offset: 0,
        },
    )
    .unwrap();
    assert_eq!(result.entries.len(), 1);
    assert_eq!(result.entries[0].name, "sample");
    assert_eq!(result.bytes, 3);
    assert_eq!(std::fs::read_dir(node.drive_root()).unwrap().count(), 1);
}

#[test]
fn incoming_names_must_be_portable_single_components() {
    for name in [
        "../outside",
        "CON",
        "nul.txt",
        "lpt1.txt",
        "a:b",
        "aux .zip",
        "bad.",
        "folder/file",
    ] {
        assert!(DriveEntry::validate_name(name).is_err(), "{name}");
    }
    assert!(DriveEntry::validate_name("草稿.txt").is_ok());
}

#[test]
fn public_grant_precedes_paginated_individual_access() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let path = root.path().join("doc");
    std::fs::write(&path, b"text").unwrap();
    run(
        &node,
        Import {
            path,
            parent: String::new(),
        },
    )
    .unwrap();
    let id = list(&node, false).remove(0).id;
    let expires = super::super::node::now_millis() as i64 + 60_000;
    let url = run(
        &node,
        CreateLink {
            id: id.clone(),
            revision: 1,
            recipient: None,
            once: true,
            expires,
        },
    )
    .unwrap()
    .link
    .unwrap();
    assert!(list(&node, false)[0].shared);
    let secret = url.split_once('#').unwrap().1;
    node.claim_link(&id, &"b".repeat(32), secret).unwrap();
    assert!(!list(&node, false)[0].shared);
    assert!(
        run(&node, SharedList { offset: 0 })
            .unwrap()
            .entries
            .is_empty()
    );
    let history = run(
        &node,
        Access {
            id: id.clone(),
            revision: 1,
            offset: 0,
        },
    )
    .unwrap();
    assert!(history.access[0].0.starts_with("used:"));
    for account in (1..=50)
        .map(|i| format!("{i:032x}"))
        .chain(["public:lan".to_owned()])
    {
        run(
            &node,
            Grant {
                id: id.clone(),
                revision: 1,
                account,
                expires,
            },
        )
        .unwrap();
    }
    let page = run(
        &node,
        Access {
            id,
            revision: 1,
            offset: 0,
        },
    )
    .unwrap();
    assert!(page.more);
    assert_eq!(page.access[0].0, "public:lan");
}

#[test]
fn individual_revocation_requires_current_expiry_and_preserves_other_grants() {
    let root = tempfile::tempdir().unwrap();
    let node = open(root.path());
    let path = root.path().join("doc");
    std::fs::write(&path, b"text").unwrap();
    run(
        &node,
        Import {
            path,
            parent: String::new(),
        },
    )
    .unwrap();
    let id = list(&node, false).remove(0).id;
    let expires = super::super::node::now_millis() as i64 + 60_000;
    for account in ["a".repeat(32), "b".repeat(32)] {
        run(
            &node,
            Grant {
                id: id.clone(),
                revision: 1,
                account,
                expires,
            },
        )
        .unwrap();
    }
    node.set_optional_feature(crate::node::OptionalFeature::DriveSharing, false);
    drop(node);
    let node = open(root.path());
    node.set_optional_feature(crate::node::OptionalFeature::DriveSharing, false);
    let remove = |expires| RemoveGrant {
        id: id.clone(),
        revision: 1,
        account: "a".repeat(32),
        expires,
    };
    let read = |revision| {
        run(
            &node,
            Access {
                id: id.clone(),
                revision,
                offset: 0,
            },
        )
    };
    assert!(run(&node, remove(expires - 1)).is_err());
    assert_eq!(read(1).unwrap().access.len(), 2);
    run(&node, remove(expires)).unwrap();
    assert!(read(1).is_err());
    assert_eq!(
        read(2).unwrap().access,
        vec![("b".repeat(32), Some(expires))]
    );
}

#[test]
fn versions_keep_old_bytes_revoke_grants_and_reject_stale_restores() {
    let dir = tempfile::tempdir().unwrap();
    let n = open(dir.path());
    let path = dir.path().join("revision");
    std::fs::write(&path, b"one").unwrap();
    run(
        &n,
        Import {
            parent: String::new(),
            path: path.clone(),
        },
    )
    .unwrap();
    let id = list(&n, false).remove(0).id;
    run(
        &n,
        Grant {
            id: id.clone(),
            revision: 1,
            account: "b".repeat(32),
            expires: super::super::node::now_millis() as i64 + 60_000,
        },
    )
    .unwrap();
    std::fs::write(&path, b"second").unwrap();
    run(
        &n,
        Replace {
            id: id.clone(),
            revision: 1,
            path: path.clone(),
        },
    )
    .unwrap();
    let head = list(&n, false).remove(0);
    assert!(!head.shared);
    assert_ne!(head.id, id);
    assert_eq!(head.size, 6);
    assert_eq!(head.revision, 2);
    let old = run(
        &n,
        Versions {
            id: head.id.clone(),
            revision: 2,
        },
    )
    .unwrap()
    .entries;
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].id, id);
    assert!(n.drive_object(&id, 1).is_err());
    let restore = || RestoreVersion {
        id: head.id.clone(),
        revision: 2,
        old: id.clone(),
    };
    run(&n, restore()).unwrap();
    assert!(run(&n, restore()).is_err());
    assert_eq!(list(&n, false)[0].id, id);
    assert!(n.drive_object(&id, 1).is_err());
    let out = dir.path().join("restored");
    run(
        &n,
        Export {
            id: id.clone(),
            revision: 3,
            path: out.clone(),
        },
    )
    .unwrap();
    assert_eq!(std::fs::read(out).unwrap(), b"one");
    std::fs::write(n.drive_root().join(&head.id), b"damaged").unwrap();
    assert!(
        run(
            &n,
            RestoreVersion {
                id: id.clone(),
                revision: 3,
                old: head.id.clone()
            }
        )
        .is_err()
    );
    run(
        &n,
        DeleteVersion {
            id: id.clone(),
            revision: 3,
            old: head.id.clone(),
        },
    )
    .unwrap();
    assert!(!n.drive_root().join(head.id).exists());
    run(
        &n,
        Replace {
            id: id.clone(),
            revision: 3,
            path,
        },
    )
    .unwrap();
    let new_id = list(&n, false).remove(0).id;
    run(
        &n,
        Trash {
            id: new_id.clone(),
            revision: 4,
        },
    )
    .unwrap();
    run(
        &n,
        Purge {
            id: new_id.clone(),
            revision: 5,
        },
    )
    .unwrap();
    assert!(!n.drive_root().join(id).exists());
    assert!(!n.drive_root().join(new_id).exists());
}

#[test]
fn portable_snapshot_rejects_wrong_keys_corruption_and_collisions_without_replacing_files() {
    let a = tempfile::tempdir().unwrap();
    let b = tempfile::tempdir().unwrap();
    let alice = open(a.path());
    let restored = open(b.path());
    let folder = a.path().join("tree");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("private-name.txt"), vec![77; 300_001]).unwrap();
    run(
        &alice,
        Import {
            parent: String::new(),
            path: folder,
        },
    )
    .unwrap();
    let key = run(&alice, GenerateKey).unwrap().recovery_key.unwrap();
    let path = a.path().join("copy.mtdrive");
    let backup = || Backup {
        path: path.clone(),
        key: key.clone(),
    };
    run(&alice, backup()).unwrap();
    assert!(run(&alice, backup()).is_err());
    let mut sealed = std::fs::read(&path).unwrap();
    assert!(
        !sealed
            .windows(16)
            .any(|w| w == b"private-name.txt" || w == [77; 16])
    );
    let recover = || Recover {
        path: path.clone(),
        key: key.clone(),
    };
    assert!(
        run(
            &restored,
            Recover {
                path: path.clone(),
                key: "0".repeat(64)
            }
        )
        .is_err()
    );
    *sealed.last_mut().unwrap() ^= 1;
    std::fs::write(&path, &sealed).unwrap();
    assert!(run(&restored, recover()).is_err());
    assert!(list(&restored, false).is_empty());
    assert_eq!(std::fs::read_dir(restored.drive_root()).unwrap().count(), 0);
    *sealed.last_mut().unwrap() ^= 1;
    std::fs::write(&path, sealed).unwrap();
    run(&restored, recover()).unwrap();
    assert!(run(&restored, recover()).is_err());
    let tree = list(&restored, false).remove(0);
    let file = run(
        &restored,
        List {
            parent: tree.id,
            query: String::new(),
            trash: false,
            offset: 0,
        },
    )
    .unwrap()
    .entries
    .remove(0);
    assert_eq!(file.name, "private-name.txt");
    assert!(!file.shared);
    let out = b.path().join("read");
    run(
        &restored,
        Export {
            id: file.id,
            revision: 1,
            path: out.clone(),
        },
    )
    .unwrap();
    assert_eq!(std::fs::read(out).unwrap(), vec![77; 300_001]);
    assert_eq!(std::fs::read_dir(restored.drive_root()).unwrap().count(), 1);
}

#[tokio::test]
async fn sync_requires_both_certificates_and_imports_each_object_once() {
    use crate::identity::account::Account;
    use crate::node::account_devices::AccountDevice;
    let root = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let alice = open(root.path());
    let linked = Node::open_with_account(
        DeviceIdentity::generate(),
        Account::from_secret_bytes(alice.identity.secret_bytes().0),
        Arc::new(Mutex::new(Roster::default())),
        unbounded_channel().0,
        unbounded_channel().0,
        unbounded_channel().0,
        &other.path().join("events.log"),
        &other.path().join("sent.log"),
        "pw",
    )
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    for (to, from) in [(&alice, &linked), (&linked, &alice)] {
        to.roster.lock().unwrap().update(
            &from.signed_announce("device", port),
            "127.0.0.1".parse().unwrap(),
            &to.user_id(),
        );
    }
    let service = alice.clone();
    let server = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            if let Ok(ch) = service.privacy_accept(stream).await {
                service.serve_connection(ch).await;
            }
        }
    });
    let source = alice.account_id();
    let device = alice.user_id();
    let stage = other.path().join("shared");
    for name in ["shared", "private"] {
        let path = root.path().join(name);
        std::fs::write(&path, b"linked copy").unwrap();
        run(
            &alice,
            Import {
                parent: String::new(),
                path,
            },
        )
        .unwrap();
    }
    let id = list(&alice, false)
        .into_iter()
        .find(|e| e.name == "shared")
        .unwrap()
        .id;
    run(
        &alice,
        Grant {
            id: id.clone(),
            revision: 1,
            account: source.clone(),
            expires: super::super::node::now_millis() as i64 + 60_000,
        },
    )
    .unwrap();
    assert!(linked.drive_sync_received(&device, &id).is_err());
    let certify = |to: &Node, from: &Node| {
        to.account_devices
            .lock()
            .unwrap()
            .insert(AccountDevice {
                public: from.identity.public(),
                certificate: to.account.certify(&from.identity.public().ed25519_pub),
            })
            .unwrap();
    };
    certify(&linked, &alice);
    assert!(linked.drive_browse(&source, &device, 0).await.is_err());
    certify(&alice, &linked);
    let public = alice.identity.public();
    let mut held: Vec<_> = (0..4)
        .map(|_| linked.sessions.peer_socket(&public, false).unwrap())
        .collect();
    let (wake, mut waiting) = tokio::sync::mpsc::channel(1);
    let competitor = Arc::new(Mutex::new(None));
    let claim = competitor.clone();
    let client = Arc::downgrade(&linked);
    *linked.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |peer, phase| {
        if phase == "drive_peer_capacity" {
            wake.try_send(()).unwrap();
        } else if phase == "drive_peer_released" {
            let mut other = claim.lock().unwrap();
            if other.is_none() {
                *other = Some(
                    client
                        .upgrade()
                        .unwrap()
                        .sessions
                        .peer_socket(&peer, false)
                        .unwrap(),
                );
            }
        }
    }));
    let bounded = async {
        for replace in [true, false] {
            let browse = linked.drive_browse(&source, &device, 0);
            tokio::pin!(browse);
            tokio::select! {
                done = &mut browse => panic!("busy sibling must wait before listing: {}", done.is_ok()),
                phase = waiting.recv() => phase.unwrap(),
            }
            let edge = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let announce = |port| {
                linked.roster.lock().unwrap().update(
                    &alice.signed_announce("device", port),
                    "127.0.0.1".parse().unwrap(),
                    &linked.user_id(),
                )
            };
            if replace {
                announce(edge.local_addr().unwrap().port());
                assert_ne!(linked.routing_peer(&device).unwrap().addr.port(), port);
            }
            drop(held.pop().unwrap());
            if !replace {
                // A live sync can claim the released slot before our
                // waiter is scheduled. No Drive request has been sent.
                tokio::select! {
                    done = &mut browse => panic!("lost wake must not terminate a read: {}", done.is_ok()),
                    phase = waiting.recv() => phase.unwrap(),
                }
                drop(held.pop().unwrap());
            }
            let result = browse.await;
            if replace {
                assert!(result.is_err());
                announce(port);
                held.push(linked.sessions.peer_socket(&public, false).unwrap());
            } else {
                assert_eq!(result.unwrap().entries.len(), 1);
            }
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), bounded)
        .await
        .unwrap();
    drop(held);
    drop(competitor.lock().unwrap().take());
    // The remote end can deny inbound capacity after the client has
    // authenticated. Release the remote slots only after observing EOF.
    let incoming = (0..4)
        .map(|_| {
            alice
                .sessions
                .peer_socket(&linked.identity.public(), false)
                .unwrap()
        })
        .collect::<Vec<_>>();
    let incoming = Mutex::new(Some(incoming));
    let interrupted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed = interrupted.clone();
    *linked.account_client_test_hook.lock().unwrap() = Some(Arc::new(move |_, phase| {
        if phase == "drive_listing_interrupted" {
            observed.store(true, std::sync::atomic::Ordering::Release);
            incoming.lock().unwrap().take();
        }
    }));
    assert_eq!(
        linked
            .drive_browse(&source, &device, 0)
            .await
            .unwrap()
            .entries
            .len(),
        1
    );
    assert!(interrupted.load(std::sync::atomic::Ordering::Acquire));
    *linked.account_client_test_hook.lock().unwrap() = None;
    linked
        .drive_download(&source, &device, id.clone(), 1, &stage, |commit| commit())
        .await
        .unwrap();
    assert!(
        linked
            .drive_sync_import(&device, &id, &stage, |_| Err(NodeError::RequestConflict))
            .is_err()
    );
    assert!(!linked.drive_sync_received(&device, &id).unwrap());
    for _ in 0..2 {
        linked
            .drive_sync_import(&device, &id, &stage, |commit| commit())
            .unwrap();
    }
    let files = list(&linked, false);
    assert_eq!(files.len(), 1);
    assert!(!files[0].shared);
    assert!(linked.drive_sync_received(&device, &id).unwrap());
    run(
        &linked,
        Trash {
            id: files[0].id.clone(),
            revision: 1,
        },
    )
    .unwrap();
    assert!(linked.drive_sync_received(&device, &id).unwrap());
    run(
        &linked,
        Purge {
            id: files[0].id.clone(),
            revision: 2,
        },
    )
    .unwrap();
    assert!(!linked.drive_sync_received(&device, &id).unwrap());
    server.abort();
    let _ = server.await;
}
