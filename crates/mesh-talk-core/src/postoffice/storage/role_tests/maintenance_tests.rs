use super::super::role::maintenance::RelayMaintenanceBudget;
use super::policy_tests::scoped;
use super::*;
fn assert_physical(profile: &ProfileStorage) {
    profile.database().read(|c| {
        let actual:(i64,i64)=c.query_row("SELECT count(*),coalesce(sum(ciphertext_bytes+32*parent_count+256),0) FROM retained_events WHERE domain=?1",[RELAY_EVENTS.0.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        let charged:(i64,i64)=c.query_row("SELECT event_count,estimated_bytes FROM event_domains WHERE domain=?1",[RELAY_EVENTS.0.as_slice()],|r|Ok((r.get(0)?,r.get(1)?)))?;
        assert_eq!(actual,charged);assert!(c.prepare("PRAGMA foreign_key_check")?.query([])?.next()?.is_none());Ok(())
    }).unwrap();
}
#[test]
fn begin_gc_and_real_commit_faults_preserve_coupled_role_authority_on_reopen() {
    let age = super::super::super::MAX_RELAY_AGE.as_secs();
    for point in ["begin", "reclaim", "commit"] {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let profile = open(&root, &identity);
        let mut state = relay(profile.clone());
        state.set_ingest_observation_for_test(true);
        let e = scoped(&identity, 1);
        state.record(&e, 0, None).unwrap();
        state.next_work_at(age).unwrap();
        let watch = state.subscribe_changes();
        let generation = *watch.borrow();
        CUT.with(|v| v.set(Some(point)));
        assert!(
            state
                .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
                .is_err(),
            "{point}"
        );
        CUT.with(|v| v.set(None));
        assert_eq!(*watch.borrow(), generation);
        assert_eq!(
            state.counters.as_ref().unwrap().snapshot(),
            Default::default()
        );
        if point == "commit" {
            assert!(state.physical_charge().is_err());
        }
        drop(state);
        drop(profile);
        let profile = open(&root, &identity);
        let state = relay(profile.clone());
        let m = state.mailbox_metadata(&e.conversation_id).unwrap().unwrap();
        assert!(!m.retained.retiring);
        assert_eq!(m.retained.count, 1);
        assert_physical(&profile);
        assert!(matches!(
            state.retained_event_at(&e.id, age),
            Err(LogError::RelayMailboxUnavailable)
        ));
    }
}
#[test]
fn finalization_and_arrival_removal_are_atomic_and_old_token_cannot_erase_recreation() {
    let age = super::super::super::MAX_RELAY_AGE.as_secs();
    for point in ["finalize", "commit"] {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let profile = open(&root, &identity);
        let mut state = relay(profile.clone());
        state.set_ingest_observation_for_test(true);
        let e = scoped(&identity, 1);
        state.record(&e, 0, None).unwrap();
        let mut ready = false;
        for _ in 0..100 {
            let p = state
                .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
                .unwrap();
            assert_physical(&profile);
            let reclaim = p.reclaim.unwrap();
            assert!(!reclaim.complete);
            if reclaim.phase == 7 {
                ready = true;
                break;
            }
        }
        assert!(ready);
        let observed = state.counters.as_ref().unwrap().snapshot();
        assert_eq!(
            (observed.expired, observed.pressure, observed.retired),
            (1, 0, 0)
        );
        assert_eq!(state.physical_charge().unwrap().event_count, 0);
        assert!(matches!(
            state.durable_have_at(&e.conversation_id, &e.id, age),
            Err(LogError::ConversationRetiring)
        ));
        let watch = state.subscribe_changes();
        let generation = *watch.borrow();
        CUT.with(|v| v.set(Some(point)));
        assert!(
            state
                .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
                .is_err()
        );
        CUT.with(|v| v.set(None));
        assert_eq!(*watch.borrow(), generation);
        assert_eq!(state.counters.as_ref().unwrap().snapshot(), observed);
        drop(state);
        drop(profile);
        let profile = open(&root, &identity);
        let mut state = relay(profile.clone());
        state.set_ingest_observation_for_test(true);
        assert!(
            state
                .mailbox_metadata(&e.conversation_id)
                .unwrap()
                .unwrap()
                .retained
                .retiring
        );
        assert_physical(&profile);
        let repo = profile.events().unwrap();
        let old = repo.resume_retirement(&e.conversation_id).unwrap().unwrap();
        assert!(
            state
                .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
                .unwrap()
                .reclaim
                .unwrap()
                .complete
        );
        let resumed = state.counters.as_ref().unwrap().snapshot();
        assert_eq!(
            (resumed.expired, resumed.pressure, resumed.retired),
            (0, 0, 1)
        );
        assert!(
            state
                .mailbox_metadata(&e.conversation_id)
                .unwrap()
                .is_none()
        );
        state.record(&e, age + 1, None).unwrap();
        assert!(matches!(
            repo.reclaim_retirement(&old, Default::default()),
            Err(LogError::StaleCursor)
        ));
        assert!(
            state
                .durable_have_at(&e.conversation_id, &e.id, age + 1)
                .unwrap()
        );
        assert_physical(&profile);
    }
}
#[test]
fn capacity_request_faults_do_not_insert_or_notify_and_true_commit_failure_faults_handle() {
    for point in ["drain", "commit"] {
        let root = tempfile::tempdir().unwrap();
        let identity = DeviceIdentity::generate();
        let profile = open(&root, &identity);
        let mut state = relay(profile.clone());
        state.set_limits_for_test(1, 0, 1_000_000, 0).unwrap();
        state.record(&scoped(&identity, 1), 100, None).unwrap();
        let e = scoped(&identity, 2);
        let watch = state.subscribe_changes();
        let generation = *watch.borrow();
        CUT.with(|v| v.set(Some(point)));
        let error = state.record(&e, 100, None).unwrap_err();
        CUT.with(|v| v.set(None));
        assert!(!matches!(error, LogError::RelayCapacityUnavailable));
        assert_eq!(*watch.borrow(), generation);
        if point == "commit" {
            assert!(state.physical_charge().is_err());
        }
        drop(state);
        drop(profile);
        let profile = open(&root, &identity);
        let state = relay(profile.clone());
        assert!(!state.next_work_at(100).unwrap().drain_requested);
        assert_physical(&profile);
        assert!(state.retained_event_at(&e.id, 100).unwrap().is_none());
    }
}
#[test]
fn expired_scopes_precede_fifo_and_many_mailboxes_do_not_over_retire() {
    let root = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let profile = open(&root, &identity);
    let mut state = relay(profile.clone());
    state.set_limits_for_test(63, 1, 1_000_000, 0).unwrap();
    for key in 1..=64 {
        state.record(&scoped(&identity, key), 100, None).unwrap();
    }
    assert!(matches!(
        state.record(&scoped(&identity, 65), 100, None),
        Err(LogError::RelayCapacityUnavailable)
    ));
    for _ in 0..4 {
        state
            .maintenance_step_at(100, RelayMaintenanceBudget::tiny())
            .unwrap();
        assert_physical(&profile);
    }
    profile
        .database()
        .read(|c| {
            let pending: i64 = c.query_row(
                "SELECT count(*) FROM relay_mailboxes WHERE pending=1",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(pending, 1);
            let retiring: i64 = c.query_row(
                "SELECT count(*) FROM event_conversations WHERE lifecycle=1",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(retiring, 1);
            Ok(())
        })
        .unwrap();
    assert_eq!(state.physical_charge().unwrap().event_count, 64);
    let root = tempfile::tempdir().unwrap();
    let profile = open(&root, &identity);
    let mut state = relay(profile.clone());
    state.set_limits_for_test(1, 1, 1_000_000, 0).unwrap();
    let recent = scoped(&identity, 1);
    let expired = scoped(&identity, 2);
    state.record(&recent, 1000, None).unwrap();
    state.record(&expired, 0, None).unwrap();
    assert!(state.record(&scoped(&identity, 3), 1000, None).is_err());
    let age = super::super::super::MAX_RELAY_AGE.as_secs();
    state
        .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
        .unwrap();
    assert!(
        !state
            .mailbox_metadata(&recent.conversation_id)
            .unwrap()
            .unwrap()
            .retained
            .retiring
    );
    assert!(
        state
            .mailbox_metadata(&expired.conversation_id)
            .unwrap()
            .unwrap()
            .retained
            .retiring
    );
}

#[test]
fn pressure_evicts_only_the_oldest_opaque_copy_and_preserves_other_heads() {
    let root = tempfile::tempdir().unwrap();
    let sender = DeviceIdentity::generate();
    let wrap = |peer: &DeviceIdentity, seq| {
        crate::postoffice::opaque::RelayMailbox::federated(&sender, &peer.public())
            .unwrap()
            .wrap(&event(&sender, seq, vec![]))
            .unwrap()
    };
    let peer = DeviceIdentity::generate();
    let a = wrap(&peer, 1);
    let b = wrap(&DeviceIdentity::generate(), 2);
    let c = wrap(&peer, 3);
    let incoming = wrap(&peer, 4);
    let now = crate::postoffice::network::unix_now();
    let profile = open(&root, &sender);
    let mut state =
        IndexedRelayState::from_profile(profile.clone(), RelayAdmission::OpaqueOnly).unwrap();
    state.set_limits_for_test(1, 2, 1_000_000, 0).unwrap();
    state.record(&a, now, None).unwrap();
    // A remote custody origin is older, but its local commit is newer.
    state.record(&b, now, Some(now - 10)).unwrap();
    state.record(&c, now, None).unwrap();
    let original = state
        .browser_mail_receipt(&c.conversation_id, &c.id)
        .unwrap()
        .unwrap();
    assert!(matches!(
        state.record(&incoming, now, None),
        Err(LogError::RelayCapacityUnavailable)
    ));
    CUT.with(|p| p.set(Some("reclaim")));
    assert!(
        state
            .maintenance_step_at(now, RelayMaintenanceBudget::tiny())
            .is_err()
    );
    CUT.with(|p| p.set(None));
    assert_eq!(state.physical_charge().unwrap().event_count, 3);
    assert!(state.retained_event(&a.id).unwrap().is_some());
    let p = state
        .maintenance_step_at(now, RelayMaintenanceBudget::tiny())
        .unwrap();
    // Pending job, expiry candidate, pressure candidate and selected mailbox.
    assert_eq!(p.examined, 4);
    assert_eq!(p.reclaim.unwrap().deleted_vertices, 1);
    assert!(!state.next_work_at(now).unwrap().has_work());
    assert_physical(&profile);
    assert!(state.retained_event(&a.id).unwrap().is_none());
    assert!(state.retained_event(&b.id).unwrap().is_some());
    assert_eq!(
        state
            .browser_mail_receipt(&c.conversation_id, &c.id)
            .unwrap(),
        Some(original)
    );
    state.record(&incoming, now, None).unwrap();
    assert_physical(&profile);
    drop(state);
    drop(profile);
    let profile = open(&root, &sender);
    let mut reopened =
        IndexedRelayState::from_profile(profile.clone(), RelayAdmission::OpaqueOnly).unwrap();
    assert!(matches!(
        reopened.record(&a, now, None),
        Err(LogError::RelayCopyRetired)
    ));
    let ingress = crate::postoffice::office_ingress::OfficeIngress::open(
        profile.clone(),
        [4; 32],
        [6; 32],
        *a.conversation_id.as_bytes(),
    )
    .unwrap();
    let expires = (now + 86400) * 1000;
    reopened
        .record_upstream(&ingress, &a, 0, 7, expires)
        .unwrap();
    assert_eq!(ingress.cursor().unwrap(), 7);
    assert!(
        reopened
            .browser_mail_receipt(&a.conversation_id, &a.id)
            .unwrap()
            .is_none()
    );
    assert!(matches!(
        reopened.record_upstream(&ingress, &a, 0, 9, expires),
        Err(LogError::StaleCursor)
    ));
    let page = reopened.browser_mail_page(&c.conversation_id, 0).unwrap();
    assert_eq!(
        page.items.iter().map(|m| m.id).collect::<Vec<_>>(),
        [*c.id.as_bytes(), *incoming.id.as_bytes()]
    );
    assert!(page.items[1].cursor > original.0);
    // A same-sized direct deposit needs one turn, even after restart.
    reopened.set_limits_for_test(1, 2, 1_000_000, 0).unwrap();
    let next = wrap(&peer, 5);
    assert!(matches!(
        reopened.record_with_reclaim(&next, None),
        Ok(AppendOutcome::Appended)
    ));
    assert!(reopened.retained_event(&b.id).unwrap().is_none());
    assert!(reopened.retained_event(&c.id).unwrap().is_some());
    assert_eq!(reopened.physical_charge().unwrap().event_count, 3);
}
#[test]
fn oversized_corrupt_body_is_not_decoded_and_reports_atomic_gc_exception() {
    let root = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let profile = open(&root, &identity);
    let state = relay(profile.clone());
    let e = Event::new(
        &identity,
        ConversationId::new([1; 32]),
        1,
        vec![],
        1,
        1,
        EventKind::Message,
        vec![7; 8 * 1024 * 1024],
    );
    state.record(&e, 0, None).unwrap();
    profile
        .database()
        .transaction(|c| {
            c.execute("UPDATE retained_events SET body=zeroblob(length(body))", [])?;
            Ok(())
        })
        .unwrap();
    let age = super::super::super::MAX_RELAY_AGE.as_secs();
    assert!(matches!(
        state.retained_event_at(&e.id, age),
        Err(LogError::RelayMailboxUnavailable)
    ));
    let mut oversized = false;
    let mut completed = false;
    for _ in 0..100 {
        let p = state
            .maintenance_step_at(age, RelayMaintenanceBudget::tiny())
            .unwrap();
        assert_physical(&profile);
        if let Some(reclaim) = p.reclaim {
            if let Some(bytes) = reclaim.oversized_body_bytes {
                assert!(bytes > 8 * 1024 * 1024);
                oversized = true;
            }
            if reclaim.complete {
                completed = true;
                break;
            }
        }
    }
    assert!(oversized);
    assert!(completed);
    assert_eq!(state.physical_charge().unwrap().event_count, 0);
}

#[test]
fn short_attachment_expiry_reclaims_only_its_mailbox_and_cannot_be_replayed() {
    use crate::postoffice::opaque::RelayMailbox;
    let root = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let recipient = DeviceIdentity::generate();
    let sender = DeviceIdentity::generate();
    let profile = open(&root, &identity);
    let state =
        IndexedRelayState::from_profile(profile.clone(), RelayAdmission::OpaqueOnly).unwrap();
    let initial = crate::postoffice::MAX_RELAY_AGE.as_secs() + 500;
    let expires = initial + crate::postoffice::SHORT_ATTACHMENT_AGE.as_secs();
    let sweep = crate::postoffice::custody_sweep_at(expires);
    let inner = event(&sender, 1, vec![]);
    let short = RelayMailbox::short_attachment(
        &sender,
        &recipient.public(),
        None,
        inner.conversation_id,
        expires,
    )
    .unwrap()
    .wrap(&inner)
    .unwrap();
    let ordinary = RelayMailbox::federated(&sender, &recipient.public())
        .unwrap()
        .wrap(&inner)
        .unwrap();
    let expiry_one_second_too_far = state.record(&short, initial - 1, None);
    assert!(matches!(
        expiry_one_second_too_far,
        Err(LogError::RelayMailboxUnavailable)
    ));
    state.record(&ordinary, initial, None).unwrap();
    let origin = crate::postoffice::federation_retention_origin(&short.conversation_id, initial);
    state.record(&short, initial + 60, Some(origin)).unwrap();
    assert_eq!(
        state.next_work_at(initial + 60).unwrap().next_expiry,
        Some(sweep)
    );
    state
        .check_mailbox_probe_at(&short.conversation_id, expires - 1)
        .unwrap();
    assert!(
        state
            .durable_have_at(&short.conversation_id, &short.id, expires - 1)
            .unwrap()
    );
    assert!(matches!(
        state.durable_have_at(&short.conversation_id, &short.id, expires),
        Err(LogError::RelayMailboxUnavailable)
    ));
    assert!(matches!(
        state.check_mailbox_probe_at(&short.conversation_id, expires),
        Err(LogError::RelayMailboxUnavailable)
    ));
    state
        .check_mailbox_probe_at(&ordinary.conversation_id, expires)
        .unwrap();
    assert!(
        state
            .durable_have_at(&ordinary.conversation_id, &ordinary.id, expires)
            .unwrap()
    );
    assert!(!state.next_work_at(sweep - 1).unwrap().has_work());
    assert_eq!(state.physical_charge().unwrap().event_count, 2);
    for _ in 0..80 {
        if !state.next_work_at(sweep).unwrap().has_work() {
            break;
        }
        state
            .maintenance_step_at(sweep, RelayMaintenanceBudget::tiny())
            .unwrap();
        assert_physical(&profile);
    }
    assert_eq!(state.physical_charge().unwrap().event_count, 1);
    drop(state);
    drop(profile);
    let reopened =
        IndexedRelayState::from_profile(open(&root, &identity), RelayAdmission::OpaqueOnly)
            .unwrap();
    assert!(matches!(
        reopened.record(&short, expires - 1, None),
        Err(LogError::RelayMailboxUnavailable)
    ));
    assert!(
        reopened
            .durable_have_at(&ordinary.conversation_id, &ordinary.id, expires)
            .unwrap()
    );
}

#[test]
fn full_attachment_budget_recovers_before_another_append() {
    let root = tempfile::tempdir().unwrap();
    let identity = DeviceIdentity::generate();
    let profile = open(&root, &identity);
    let mut state = relay(profile.clone());
    state.set_limits_for_test(100, 0, 1536, 384).unwrap();
    for key in 1..=3 {
        state.record(&scoped(&identity, key), 100, None).unwrap();
    }
    assert!(!state.next_work_at(100).unwrap().has_work());
    state.record(&scoped(&identity, 4), 100, None).unwrap();
    assert!(state.next_work_at(100).unwrap().drain_requested);
    drop(state);
    drop(profile);
    let profile = open(&root, &identity);
    let mut state = relay(profile.clone());
    state.set_limits_for_test(100, 0, 1536, 384).unwrap();
    for _ in 0..32 {
        if !state.next_work_at(100).unwrap().has_work() {
            break;
        }
        let progress = state
            .maintenance_step_at(100, RelayMaintenanceBudget::default())
            .unwrap();
        assert!(progress.selected_scopes <= 1);
    }
    assert!(!state.next_work_at(100).unwrap().has_work());
    assert_eq!(state.physical_charge().unwrap().estimated_bytes, 1152);
    assert_physical(&profile);
    state.record(&scoped(&identity, 5), 101, None).unwrap();
}
