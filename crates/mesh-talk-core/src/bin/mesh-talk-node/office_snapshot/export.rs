//! Produce a private, signed handoff from the stopped native writer.
use super::*;
use std::{collections::BTreeMap, io::Write, path::Path};

fn credential(
    key: Passkey,
    origin: Option<String>,
    origins: &PwaOrigins,
) -> std::io::Result<String> {
    use serde_cbor_2::Value::{Bytes, Integer};
    let c = Credential::from(key);
    let COSEKeyType::EC_EC2(point) = c.cred.key else {
        return Err(invalid());
    };
    if point.curve != ECDSACurve::SECP256R1 || c.cred.type_ != COSEAlgorithm::ES256 {
        return Err(invalid());
    }
    let cose = BTreeMap::from([
        (Integer(1), Integer(2)),
        (Integer(3), Integer(-7)),
        (Integer(-1), Integer(1)),
        (Integer(-2), Bytes(point.x)),
        (Integer(-3), Bytes(point.y)),
    ]);
    let encoded = serde_json::to_string(&OfficeCredential {
        origin,
        id: URL_SAFE_NO_PAD.encode(c.cred_id),
        public_key: serde_cbor_2::to_vec(&cose).map_err(|_| invalid())?,
        counter: c.counter,
        user_verified: c.user_verified,
        backup_eligible: c.backup_eligible,
        backup_state: c.backup_state,
    })?;
    import_passkey(&encoded, origins)?;
    Ok(encoded)
}

fn project(
    policy: Authority,
    rows: RetainedRows,
    origins: &PwaOrigins,
) -> std::io::Result<SnapshotState> {
    let mut state = SnapshotState::default();
    let multiple = origins.iter_origins().nth(1).is_some();
    if policy.disabled {
        state.settings.push((1,));
    }
    if policy.account_access {
        state.account_access.push((1,));
    }
    let pair =
        |(device, mailbox): ([u8; 32], [u8; 32])| (hex::encode(device), hex::encode(mailbox));
    state.grants = policy
        .grants
        .into_iter()
        .chain(policy.bridges.iter().copied())
        .map(pair)
        .collect();
    state.bridges = policy.bridges.into_iter().map(pair).collect();
    state.paired_access = policy.paired_access.into_iter().map(pair).collect();
    state.account_bridges = policy
        .account_bridges
        .into_iter()
        .map(|d| (hex::encode(d),))
        .collect();
    let denied: HashSet<_> = policy.revoked.into_iter().collect();
    for row in rows.alerts {
        if denied.contains(&row.device) {
            continue;
        }
        let mut subscription: Value = serde_json::from_str(&row.subscription)?;
        let data = subscription.as_object_mut().ok_or_else(invalid)?;
        if multiple {
            data.insert("origin".into(), Value::String(row.origin));
        } else {
            data.remove("origin");
        }
        state.alerts.push(vec![
            json!(hex::encode(row.device)),
            json!(hex::encode(row.mailbox)),
            json!(subscription.to_string()),
            json!(row.token),
            json!(row.due),
            json!(row.attempts),
            json!(row.revision),
        ]);
    }
    state.revoked = denied.iter().map(|d| (hex::encode(d),)).collect();
    state.routes = rows
        .routes
        .into_iter()
        .map(|(m, t)| (hex::encode(m), t))
        .collect();
    for mail in rows.mail {
        state.mail.push((
            mail.cursor,
            hex::encode(mail.mailbox),
            hex::encode(mail.wire.get(..32).ok_or_else(invalid)?),
            hex::encode(mail.wire),
            mail.expires,
        ));
    }
    for item in rows.directory {
        if !denied.contains(&item.device) {
            state.directory.push((
                hex::encode(item.device),
                hex::encode(item.mailbox),
                item.revision,
                item.data,
            ));
        }
    }
    let mut ids = HashSet::new();
    for (device, origin, key) in rows.passkeys {
        if denied.contains(&device) {
            continue;
        }
        if !ids.insert(key.cred_id().clone()) {
            return Err(invalid());
        }
        state.passkey.push((
            hex::encode(device),
            credential(key, multiple.then_some(origin), origins)?,
        ));
    }
    state.grants.sort();
    state.bridges.sort();
    state.paired_access.sort();
    state.account_bridges.sort();
    state.revoked.sort();
    Ok(state)
}

pub(super) fn run(
    expected: &Verify,
    keystore: &Path,
    password_file: &Path,
    grants: &Path,
) -> std::io::Result<()> {
    let account = decode(&expected.account)?;
    let origin = expected.origin.iter_origins().collect::<Vec<_>>().join(",");
    let root = keystore.parent().ok_or_else(invalid)?;
    let password = Zeroizing::new(super::super::read_password_file(password_file)?);
    let lease = super::super::ProfileStorageLease::acquire(root).map_err(std::io::Error::other)?;
    lease
        .validate_identity_sources(keystore)
        .map_err(std::io::Error::other)?;
    let identity =
        mesh_talk_core::identity::keystore::load(keystore, &password).map_err(|_| invalid())?;
    if identity.public().ed25519_pub != decode(&expected.office_key)? {
        return Err(invalid());
    }
    let store = super::super::IndexedPostOffice::open_with_lease(
        lease,
        &root.join("relay.log"),
        &password,
        &identity,
    )
    .map_err(std::io::Error::other)?;
    let policy = super::super::office_http::export_authority(&store, grants, &origin, account)?;
    let (cursor, rows) = store
        .export_public_rows(&account, &origin)
        .map_err(std::io::Error::other)?;
    if rows
        .alerts
        .iter()
        .any(|row| expected.push_key.as_ref() != Some(&row.provider))
    {
        return Err(invalid());
    }
    let snapshot = AccountSnapshot {
        version: 1,
        account: expected.account.clone(),
        identity: expected.office_key.clone(),
        origin,
        push_key: expected.push_key.clone(),
        cursor,
        state: project(policy, rows, &expected.origin)?,
    };
    // The shared signature covers ASCII JSON, including escaped UTF-16 pairs.
    let mut payload = String::new();
    for unit in serde_json::to_string(&snapshot)?.encode_utf16() {
        if unit <= 127 {
            payload.push(unit as u8 as char);
        } else {
            payload.push_str(&format!("\\u{unit:04x}"));
        }
        if payload.len() > MAX_PAYLOAD {
            return Err(invalid());
        }
    }
    let signature = hex::encode(identity.sign(format!("{DOMAIN}{payload}").as_bytes()));
    let output = serde_json::to_vec(&SignedSnapshot { payload, signature })?;
    let (summary, _) = verify_snapshot(&output, expected)?;
    let mut file =
        tempfile::NamedTempFile::new_in(expected.snapshot.parent().ok_or_else(invalid)?)?;
    file.write_all(&output)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(&expected.snapshot)
        .map_err(|e| e.error)?;
    println!("{summary}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_records_subscription_owner_only_when_the_header_is_ambiguous() {
        let owner = "https://preview.example.org";
        let project_subscription = |origins: &str| {
            let rows = RetainedRows {
                alerts: vec![RetainedAlert {
                    origin: owner.into(),
                    device: [1; 32],
                    mailbox: [2; 32],
                    provider: "provider".into(),
                    subscription: r#"{"endpoint":"https://example.org"}"#.into(),
                    token: "ab".repeat(16),
                    due: None,
                    attempts: 0,
                    revision: "one".into(),
                }],
                ..Default::default()
            };
            let state = project(Authority::default(), rows, &origins.parse().unwrap()).unwrap();
            serde_json::from_str::<Value>(state.alerts[0][2].as_str().unwrap()).unwrap()
        };
        assert!(project_subscription(owner).get("origin").is_none());
        let subscription = project_subscription("https://example.org,https://preview.example.org");
        assert_eq!(subscription["origin"], owner);
        assert_eq!(subscription["endpoint"], "https://example.org");
    }
}
