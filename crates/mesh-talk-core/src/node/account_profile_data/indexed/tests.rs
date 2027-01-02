use super::super::{AccountProfileStore, tests::profile};
use super::*;
use crate::identity::{account::Account, device::DeviceIdentity};
fn value(account: &Account, revision: u64, avatar: Option<Vec<u8>>) -> AccountProfile {
    AccountProfile::new(account, revision, "Person".into(), String::new(), avatar)
}
#[test]
fn indexed_signed_profiles_preserve_ties_dates_and_atomic_current_value() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("profiles");
    let account = Account::from_secret_bytes([3; 32]);
    let id = account.public().account_id();
    let mut old = AccountProfileStore::open(&path, "pw").unwrap();
    let photo = value(&account, 7, Some(vec![3; 128]));
    let clear = value(&account, 7, None);
    assert!(old.record(photo.clone()).unwrap());
    assert!(old.record(clear.clone()).unwrap());
    drop(old);
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store = IndexedAccountProfileStore::from_profile(owner.clone(), &path, "pw").unwrap();
    assert_eq!(store.get(&id).unwrap(), Some(clear));
    assert!(!store.accepts(&photo).unwrap());
    let mut changes = store.subscribe_own_changes(id.clone());
    let other = Account::from_secret_bytes([4; 32]);
    assert!(store.record(value(&other, 1, None)).unwrap());
    assert!(!changes.has_changed().unwrap());
    let mut dated = value(&account, 8, None);
    dated.created_at_ms = Some(42);
    dated.resign(&account);
    assert!(store.record(dated.clone()).unwrap());
    assert!(changes.has_changed().unwrap());
    changes.borrow_and_update();
    assert!(!store.record(dated.clone()).unwrap());
    assert!(!changes.has_changed().unwrap());
    let mut changed = dated.clone();
    changed.revision = 9;
    changed.created_at_ms = Some(43);
    changed.resign(&account);
    assert!(!store.record(changed).unwrap());
    let mut bad = dated.clone();
    bad.revision = 10;
    assert!(!store.record(bad).unwrap());
    let revision = store.revision().unwrap();
    owner.database().transaction(|c| {c.execute_batch("CREATE TEMP TRIGGER fail_current BEFORE INSERT ON current_account_profile_bodies BEGIN SELECT RAISE(ABORT,'failed'); END;")?;Ok(())}).unwrap();
    let mut next = dated.clone();
    next.revision = 11;
    next.resign(&account);
    assert!(store.record(next).is_err());
    assert!(!changes.has_changed().unwrap());
    assert_eq!(store.get(&id).unwrap(), Some(dated));
    assert_eq!(store.revision().unwrap(), revision);
}
#[test]
fn indexed_signed_profiles_page_bytes_and_reject_missing_body_before_hydration() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        IndexedAccountProfileStore::from_profile(owner.clone(), &dir.path().join("profiles"), "pw")
            .unwrap();
    for n in 1..=20 {
        store
            .record(value(
                &Account::from_secret_bytes([n; 32]),
                1,
                Some(vec![7; super::super::MAX_AVATAR_BYTES]),
            ))
            .unwrap();
    }
    reset_body_reads();
    let page = store.page(None).unwrap();
    assert!(page.rows.len() < 16);
    assert!(!page.complete);
    assert_eq!(body_reads(), page.rows.len());
    let mut count = 0;
    store
        .visit(|_| {
            count += 1;
            Ok(())
        })
        .unwrap();
    assert_eq!(count, 20);
    let id = page.rows[0].account_id();
    owner
        .database()
        .transaction(|c| {
            c.execute(
                "UPDATE current_account_profile_headers SET encoded_bytes=?1",
                [2 * 1024 * 1024],
            )?;
            Ok(())
        })
        .unwrap();
    reset_body_reads();
    assert!(matches!(
        store.page(None),
        Err(LogError::PageBudgetTooSmall { .. })
    ));
    assert_eq!(body_reads(), 0);
    owner
        .database()
        .transaction(|c| {
            c.execute(
                "DELETE FROM current_account_profile_bodies WHERE account=?1",
                [&id],
            )?;
            Ok(())
        })
        .unwrap();
    assert!(matches!(store.get(&id), Err(LogError::CorruptFile(_))));
    assert_eq!(body_reads(), 0);
}
#[test]
fn indexed_signed_profile_wire_quota_keeps_existing_value_replaceable() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        IndexedAccountProfileStore::from_profile(owner.clone(), &dir.path().join("profiles"), "pw")
            .unwrap();
    let mut accepted = 0;
    for n in 1u32..=256 {
        let mut seed = [7; 32];
        seed[..4].copy_from_slice(&n.to_be_bytes());
        accepted += usize::from(
            store
                .record(value(
                    &Account::from_secret_bytes(seed),
                    1,
                    Some(vec![1; super::super::MAX_AVATAR_BYTES]),
                ))
                .unwrap(),
        );
    }
    assert_eq!(
        accepted, 255,
        "existing 32 MiB wire-byte cap includes signed metadata"
    );
    let mut seed = [7; 32];
    seed[..4].copy_from_slice(&1u32.to_be_bytes());
    let account = Account::from_secret_bytes(seed);
    assert!(store.record(value(&account, 2, None)).unwrap());
    let mut seed = [7; 32];
    seed[..4].copy_from_slice(&256u32.to_be_bytes());
    assert!(
        store
            .record(value(
                &Account::from_secret_bytes(seed),
                2,
                Some(vec![1; super::super::MAX_AVATAR_BYTES])
            ))
            .unwrap()
    );
    let (_, count, bytes) = owner.database().read(state_on).unwrap();
    assert_eq!(count, 256);
    assert!(bytes <= MAX_STORE_BYTES);
}

#[test]
fn indexed_profile_projection_ack_is_exact_and_names_need_no_payload() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        IndexedAccountProfileStore::from_profile(owner, &dir.path().join("profiles"), "pw")
            .unwrap();
    let account = Account::generate();
    let id = account.account_id();
    store
        .record(value(&account, 1, Some(vec![7; 8192])))
        .unwrap();
    let old = store.projection_revision(&id).unwrap().unwrap();
    store.record(value(&account, 2, None)).unwrap();
    let current = store.projection_revision(&id).unwrap().unwrap();
    assert_ne!(old, current);
    reset_body_reads();
    store.acknowledge_projection(&id, old).unwrap();
    assert_eq!(
        store.pending_projection().unwrap(),
        vec![(id.clone(), current)]
    );
    assert_eq!(
        store.names_page(None).unwrap(),
        vec![(id.clone(), "Person".into())]
    );
    assert_eq!(store.version(&id).unwrap(), Some(2));
    assert_eq!(body_reads(), 0);
    store.acknowledge_projection(&id, current).unwrap();
    assert!(store.pending_projection().unwrap().is_empty());
}

#[test]
fn inventory_profile_name_page_rebinds_and_recovers_after_storage_failure() {
    use rusqlite::StatementStatus;
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        IndexedAccountProfileStore::from_profile(owner.clone(), &dir.path().join("profiles"), "pw")
            .unwrap();
    let account = Account::generate();
    let id = account.account_id();
    assert!(store.record(value(&account, 1, None)).unwrap());
    let runs = || {
        owner
            .database()
            .read(|c| {
                Ok(c.prepare_cached(name_page_sql(4))?
                    .get_status(StatementStatus::Run))
            })
            .unwrap()
    };
    let before = runs();
    let expected = vec![(id.clone(), "Person".to_owned())];
    assert_eq!(
        store.display_names_page(&["a", "b", "c", &id]).unwrap(),
        expected
    );
    assert!(
        store
            .display_names_page(&["a", "b", "c"])
            .unwrap()
            .is_empty()
    );
    assert_eq!(runs() - before, 2, "one SELECT per page, including misses");
    assert!(store.display_names_page(&[]).unwrap().is_empty());
    assert!(matches!(
        store.display_names_page(&["x"; NAME_PAGE + 1]),
        Err(LogError::InvalidPageBudget)
    ));
    owner
        .database()
        .read(|c| {
            let query = format!("EXPLAIN QUERY PLAN {}", name_page_sql(NAME_PAGE));
            let detail: String =
                c.query_row(&query, rusqlite::params_from_iter(["a"; NAME_PAGE]), |r| {
                    r.get(3)
                })?;
            assert!(
                detail.contains("SEARCH current_account_profile_headers USING PRIMARY KEY"),
                "{detail}"
            );
            Ok(())
        })
        .unwrap();
    // A bad header must fail the page rather than silently falling back
    // to a historical device name. The next lookup sees restored storage.
    owner.database().transaction(|c| {
        c.execute_batch("CREATE TEMP VIEW current_account_profile_headers AS SELECT account,NULL AS name FROM main.current_account_profile_headers")?;
        Ok(())
    }).unwrap();
    assert!(store.display_names_page(&[&id]).is_err());
    owner
        .database()
        .transaction(|c| {
            c.execute_batch("DROP VIEW temp.current_account_profile_headers")?;
            Ok(())
        })
        .unwrap();
    assert_eq!(store.display_names_page(&[&id]).unwrap(), expected);
}

#[test]
fn publication_revisions_seek_a_single_page_and_one_lookahead() {
    let dir = tempfile::tempdir().unwrap();
    let owner = profile(
        dir.path(),
        &DeviceIdentity::generate(),
        &Account::generate(),
    );
    let mut store =
        IndexedAccountProfileStore::from_profile(owner.clone(), &dir.path().join("profiles"), "pw")
            .unwrap();
    for _ in 0..PROFILE_REPAIR_PAGE + 3 {
        assert!(store.record(value(&Account::generate(), 1, None)).unwrap());
    }
    let page = store.publication_revisions_page(None).unwrap();
    assert_eq!(page.len(), PROFILE_REPAIR_PAGE + 1);
    let tail = store
        .publication_revisions_page(Some(&page[PROFILE_REPAIR_PAGE - 1].0))
        .unwrap();
    assert_eq!(tail.len(), 3);
    assert_eq!(tail[0], page[PROFILE_REPAIR_PAGE]);
    assert_eq!(store.change_revision(&tail[0].0).unwrap(), Some(tail[0].1));
    owner
        .database()
        .read(|c| {
            let detail: String = c.query_row(
                &format!("EXPLAIN QUERY PLAN {PUBLICATION_REVISIONS}"),
                params![&page[0].0, PROFILE_REPAIR_PAGE as i64 + 1],
                |r| r.get(3),
            )?;
            assert!(
                detail.contains(
                    "SEARCH current_account_profile_headers USING PRIMARY KEY (account>?)"
                ),
                "{detail}"
            );
            Ok(())
        })
        .unwrap();
}
