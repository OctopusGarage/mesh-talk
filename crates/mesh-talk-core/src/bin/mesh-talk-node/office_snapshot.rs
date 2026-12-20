//! Offline verification and restore for the logical account snapshot shared by the public hosts.
#[path = "office_snapshot/export.rs"]
mod export;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::Parser;
use mesh_talk_core::browser_gateway::PwaOrigins;
use mesh_talk_core::postoffice::public_custody::directory::DirectoryEntry;
use mesh_talk_core::postoffice::public_custody::restore::{
    Authority, RetainedAlert, RetainedMail, RetainedRows,
};
use mesh_talk_protocol::{
    device::DeviceIdentity,
    mailbox::browser::{
        mobile_record_limit, public_custody_allows, public_writer, restore_alert_allowed,
        verify_envelope,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, ffi::OsString, fs::File, io::Read, path::PathBuf};
use webauthn_rs::prelude::Passkey;
use webauthn_rs_core::proto::{
    AttestationFormat, AttestationMetadata, COSEAlgorithm, COSEKey, COSEKeyType, Credential,
    ECDSACurve, ParsedAttestation, ParsedAttestationData, RegisteredExtensions,
    UserVerificationPolicy,
};
use zeroize::Zeroizing;

const DOMAIN: &str = "mesh-talk-public-office-snapshot-v1\n";
const MAX_PAYLOAD: usize = 20 * 1024 * 1024;
const MAX_FILE: u64 = (2 * MAX_PAYLOAD + 4096) as u64;
const MAX_CURSOR: u64 = (1 << 53) - 1;
const MAX_ROWS: usize = 4096;

#[derive(Parser)]
#[command(about = "Verify, restore or export a signed public office snapshot")]
struct Verify {
    /// Snapshot file. Export requires a new path.
    snapshot: PathBuf,
    /// Expected account public key in hex.
    #[arg(long)]
    account: String,
    /// Original pinned office signing public key in hex.
    #[arg(long)]
    office_key: String,
    /// Ordered, comma-separated exact HTTPS origins recorded by the source.
    #[arg(long)]
    origin: PwaOrigins,
    /// Original push public key, when enabled.
    #[arg(long)]
    push_key: Option<String>,
    /// Restore into the stopped relay profile with this keystore path.
    #[arg(long, requires = "password_file")]
    restore_keystore: Option<PathBuf>,
    /// Export from the stopped relay using its current grant file.
    #[arg(long, requires_all=["password_file","grants"],conflicts_with="restore_keystore")]
    export_keystore: Option<PathBuf>,
    #[arg(long, requires = "export_keystore")]
    grants: Option<PathBuf>,
    /// Private password file for the relay identity.
    #[arg(long)]
    password_file: Option<PathBuf>,
    /// Provision an absent profile directory from a private NODE_SIGNING_PKCS8 file.
    #[arg(long, requires = "restore_keystore")]
    provision_signing_key_file: Option<PathBuf>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SignedSnapshot {
    payload: String,
    signature: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct AccountSnapshot {
    version: u8,
    account: String,
    identity: String,
    origin: String,
    push_key: Option<String>,
    cursor: u64,
    state: SnapshotState,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct SnapshotState {
    account_access: Vec<(u8,)>,
    account_bridges: Vec<(String,)>,
    alerts: Vec<Vec<Value>>,
    bridges: Vec<(String, String)>,
    directory: Vec<(String, String, u64, String)>,
    grants: Vec<(String, String)>,
    mail: Vec<(u64, String, String, String, u64)>,
    paired_access: Vec<(String, String)>,
    passkey: Vec<(String, String)>,
    revoked: Vec<(String,)>,
    routes: Vec<(String, u64)>,
    settings: Vec<(u8,)>,
}

// Only the pinned office may supply registration evidence. No challenge or
// private authenticator material crosses the offline snapshot boundary.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct OfficeCredential {
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "explicit_origin"
    )]
    origin: Option<String>,
    id: String,
    public_key: Vec<u8>,
    counter: u32,
    user_verified: bool,
    backup_eligible: bool,
    backup_state: bool,
}

// Only an absent tag selects the source's primary origin. Explicit null,
// empty strings and lookalikes must fail before opening the target store.
fn explicit_origin<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

fn owner(origins: &PwaOrigins, tag: Option<&str>) -> std::io::Result<String> {
    let mut values = origins.iter_origins();
    match tag {
        None => values.next(),
        Some(tag) => values.find(|&value| value == tag),
    }
    .map(str::to_owned)
    .ok_or_else(invalid)
}

fn import_passkey(encoded: &str, origins: &PwaOrigins) -> std::io::Result<(String, Passkey)> {
    if encoded.len() > 8192 {
        return Err(invalid());
    }
    let row: OfficeCredential = serde_json::from_str(encoded).map_err(|_| invalid())?;
    let cred_id = URL_SAFE_NO_PAD.decode(&row.id).map_err(|_| invalid())?;
    if !(1..=1023).contains(&cred_id.len())
        || !row.user_verified
        || row.public_key.len() > 1024
        || (row.backup_state && !row.backup_eligible)
    {
        return Err(invalid());
    }
    let cbor: serde_cbor_2::Value =
        serde_cbor_2::from_slice(&row.public_key).map_err(|_| invalid())?;
    let cred = COSEKey::try_from(&cbor).map_err(|_| invalid())?;
    if cred.type_ != COSEAlgorithm::ES256
        || !matches!(&cred.key, COSEKeyType::EC_EC2(k) if k.curve == ECDSACurve::SECP256R1)
    {
        return Err(invalid());
    }
    Ok((
        owner(origins, row.origin.as_deref())?,
        Passkey::from(Credential {
            cred_id,
            cred,
            counter: row.counter,
            transports: None,
            user_verified: row.user_verified,
            registration_policy: UserVerificationPolicy::Required,
            backup_eligible: row.backup_eligible,
            backup_state: row.backup_state,
            extensions: RegisteredExtensions::none(),
            attestation: ParsedAttestation {
                data: ParsedAttestationData::None,
                metadata: AttestationMetadata::None,
            },
            attestation_format: AttestationFormat::None,
        }),
    ))
}

fn invalid() -> std::io::Error {
    std::io::Error::other("invalid or incompatible public office snapshot")
}

fn decode<const N: usize>(input: &str) -> std::io::Result<[u8; N]> {
    let mut output = [0; N];
    if input.bytes().any(|v| v.is_ascii_uppercase()) {
        return Err(invalid());
    }
    hex::decode_to_slice(input, &mut output).map_err(|_| invalid())?;
    Ok(output)
}

fn verify_snapshot(bytes: &[u8], expected: &Verify) -> std::io::Result<(Value, AccountSnapshot)> {
    let signed: SignedSnapshot = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    decode::<32>(&expected.account)?;
    if signed.payload.len() > MAX_PAYLOAD
        || !signed.payload.is_ascii()
        || !DeviceIdentity::verify(
            &decode::<32>(&expected.office_key)?,
            format!("{DOMAIN}{}", signed.payload).as_bytes(),
            &decode::<64>(&signed.signature)?,
        )
    {
        return Err(invalid());
    }
    let snapshot: AccountSnapshot = serde_json::from_str(&signed.payload).map_err(|_| invalid())?;
    if snapshot.version != 1
        || snapshot.account != expected.account
        || snapshot.identity != expected.office_key
        || snapshot.origin != expected.origin.iter_origins().collect::<Vec<_>>().join(",")
        || snapshot.push_key != expected.push_key
        || snapshot.cursor >= MAX_CURSOR
    {
        return Err(invalid());
    }

    if let Some(key) = &snapshot.push_key {
        let point = URL_SAFE_NO_PAD.decode(key).map_err(|_| invalid())?;
        if point.len() != 65
            || point[0] != 4
            || web_push_native::p256::PublicKey::from_sec1_bytes(&point).is_err()
        {
            return Err(invalid());
        }
    }
    let state = &snapshot.state;
    if [
        state.account_access.len(),
        state.account_bridges.len(),
        state.alerts.len(),
        state.bridges.len(),
        state.directory.len(),
        state.grants.len(),
        state.mail.len(),
        state.paired_access.len(),
        state.passkey.len(),
        state.revoked.len(),
        state.routes.len(),
        state.settings.len(),
    ]
    .into_iter()
    .any(|rows| rows > MAX_ROWS)
    {
        return Err(invalid());
    }
    if state.routes.len() > mesh_talk_protocol::mailbox::browser::account_route_limit() as usize
        || state.account_bridges.len() > 4
    {
        return Err(invalid());
    }
    let mut bridge_ids = HashSet::new();
    for (device,) in &state.account_bridges {
        if !bridge_ids.insert(decode::<32>(device)?) {
            return Err(invalid());
        }
    }
    let mut route_ids = HashSet::new();
    for (mailbox, expires) in &state.routes {
        let id = decode::<32>(mailbox)?;
        if !id.starts_with(b"MTF3")
            || id[4..] == [0; 28]
            || !(1..=MAX_CURSOR).contains(expires)
            || !route_ids.insert(id)
        {
            return Err(invalid());
        }
    }
    let mut scopes = HashSet::new();
    if state.directory.len() > mesh_talk_protocol::mailbox::browser::directory_max_rows() as usize {
        return Err(invalid());
    }
    for (device, mailbox, version, data) in &state.directory {
        if !decode::<32>(mailbox)?.starts_with(b"MTF3")
            || !scopes.insert((decode::<32>(device)?, mailbox))
            || !(1..=MAX_CURSOR).contains(version)
            || data.len() > mesh_talk_protocol::mailbox::browser::directory_max_bytes() as usize
        {
            return Err(invalid());
        }
    }
    let mut ids = HashSet::new();
    let mut cursors = HashSet::new();
    let mut ciphertext_bytes = 0;
    for (cursor, mailbox, id, wire, expires) in &state.mail {
        let bytes = wire.len() / 2;
        if *cursor == 0
            || *cursor > snapshot.cursor
            || *expires == 0
            || *expires > MAX_CURSOR
            || !wire.len().is_multiple_of(2)
            || bytes > 65_519
            || !public_custody_allows(ids.len() as u32, ciphertext_bytes, bytes as u32)
        {
            return Err(invalid());
        }
        let decoded = hex::decode(wire).map_err(|_| invalid())?;
        let expected_id = decode::<32>(id)?;
        if decoded.get(..32) != Some(expected_id.as_slice())
            || !verify_envelope(&decoded, &decode::<32>(mailbox)?)
            || !ids.insert(expected_id)
            || !cursors.insert(*cursor)
        {
            return Err(invalid());
        }
        ciphertext_bytes += bytes as u32;
    }
    Ok((
        json!({
            "cursor": snapshot.cursor,
            "retainedEnvelopes": state.mail.len(),
            "ciphertextBytes": ciphertext_bytes,
        }),
        snapshot,
    ))
}

// Accept only the exact WebCrypto Ed25519 PrivateKeyInfo encoding emitted by
// the office setup tool. Generate a fresh, independent native transport key.
fn provision_identity(
    path: &std::path::Path,
    expected: [u8; 32],
) -> std::io::Result<DeviceIdentity> {
    if std::fs::metadata(path)?.len() > 98 {
        return Err(invalid());
    }
    let encoded = Zeroizing::new(super::read_password_file(path)?);
    let seed = Zeroizing::new(decode::<32>(
        encoded
            .strip_prefix("302e020100300506032b657004220420")
            .ok_or_else(invalid)?,
    )?);
    let mut transport = Zeroizing::new([0; 32]);
    use rand_core::RngCore;
    rand_core::OsRng.fill_bytes(&mut *transport);
    let identity = DeviceIdentity::from_secret_bytes(*seed, *transport);
    if identity.public().ed25519_pub != expected {
        return Err(invalid());
    }
    Ok(identity)
}

// Verification and restore must reject the same source rows before creating
// a profile. An operator can then retry with a corrected snapshot in place.
fn validate_and_restore(snapshot: AccountSnapshot, expected: &Verify) -> std::io::Result<()> {
    let state = snapshot.state;
    if (snapshot.push_key.is_none() && !state.alerts.is_empty())
        || state.alerts.len() > mobile_record_limit() as usize
        || state.passkey.len() > mobile_record_limit() as usize
        || !matches!(state.settings.as_slice(), [] | [(1,)])
        || !matches!(state.account_access.as_slice(), [] | [(1,)])
    {
        return Err(std::io::Error::other(
            "snapshot contains unsupported native account state",
        ));
    }
    let keys = |rows: Vec<(String,)>| {
        rows.into_iter()
            .map(|(key,)| decode(&key))
            .collect::<std::io::Result<Vec<_>>>()
    };
    let scopes = |rows: Vec<(String, String)>| {
        rows.into_iter()
            .map(|(device, mailbox)| {
                let mailbox = decode::<32>(&mailbox)?;
                if !mailbox.starts_with(b"MTF3") {
                    return Err(invalid());
                }
                Ok((decode(&device)?, mailbox))
            })
            .collect::<std::io::Result<Vec<_>>>()
    };
    let mut policy = Authority {
        disabled: !state.settings.is_empty(),
        account_access: !state.account_access.is_empty(),
        account_bridges: keys(state.account_bridges)?,
        revoked: keys(state.revoked)?,
        grants: scopes(state.grants)?,
        bridges: scopes(state.bridges)?,
        paired_access: scopes(state.paired_access)?,
    };
    // The source stores a bridge as a grant with a narrower role.
    let bridges: HashSet<_> = policy.bridges.iter().copied().collect();
    let grants: HashSet<_> = policy.grants.iter().copied().collect();
    if !bridges.is_subset(&grants)
        || policy
            .paired_access
            .iter()
            .any(|pair| !bridges.contains(pair))
    {
        return Err(invalid());
    }
    policy.grants.retain(|pair| !bridges.contains(pair));
    let mut alerts = Vec::new();
    let mut subscriptions = HashSet::new();
    for row in state.alerts {
        let [
            device,
            mailbox,
            subscription,
            token,
            due,
            attempts,
            revision,
        ] = row.as_slice()
        else {
            return Err(invalid());
        };
        let device = decode::<32>(device.as_str().ok_or_else(invalid)?)?;
        let mailbox = decode::<32>(mailbox.as_str().ok_or_else(invalid)?)?;
        if !subscriptions.insert((device, mailbox))
            || !mailbox.starts_with(b"MTF3")
            || !restore_alert_allowed(
                policy.disabled,
                policy.revoked.contains(&device),
                public_writer(
                    policy.account_bridges.contains(&device),
                    bridges.contains(&(device, mailbox)),
                    policy.account_access,
                ),
                grants.contains(&(device, mailbox)),
                policy.paired_access.iter().any(|(_, m)| *m == mailbox),
            )
        {
            return Err(invalid());
        }
        let subscription: Value = serde_json::from_str(subscription.as_str().ok_or_else(invalid)?)
            .map_err(|_| invalid())?;
        let origin = owner(
            &expected.origin,
            subscription
                .get("origin")
                .map(|v| v.as_str().ok_or_else(invalid))
                .transpose()?,
        )?;
        let packet = json!({"subscription":subscription,"token":token});
        let (subscription, token) =
            super::office_http::push::registration(&packet).map_err(|_| invalid())?;
        let attempts = attempts
            .as_i64()
            .filter(|n| (-1..=5).contains(n))
            .ok_or_else(invalid)?;
        let due = if due.is_null() {
            None
        } else {
            Some(due.as_i64().ok_or_else(invalid)?)
        };
        if due.is_some_and(|time| !(1..=MAX_CURSOR as i64).contains(&time) || attempts > 4) {
            return Err(invalid());
        }
        let revision = revision
            .as_str()
            .filter(|value| (1..=64).contains(&value.len()))
            .ok_or_else(invalid)?
            .to_owned();
        alerts.push(RetainedAlert {
            origin,
            device,
            mailbox,
            provider: snapshot.push_key.clone().ok_or_else(invalid)?,
            subscription,
            token: token.to_owned(),
            due,
            attempts: attempts as i32,
            revision,
        });
    }
    let mut devices = HashSet::new();
    let mut ids = HashSet::new();
    let mut passkeys = Vec::new();
    for (device, encoded) in state.passkey {
        let device = decode::<32>(&device)?;
        let (origin, key) = import_passkey(&encoded, &expected.origin)?;
        if policy.disabled
            || policy.revoked.contains(&device)
            || !devices.insert(device)
            || !ids.insert(key.cred_id().clone())
        {
            return Err(invalid());
        }
        passkeys.push((device, origin, key));
    }
    let routes = state
        .routes
        .into_iter()
        .map(|(mailbox, expires)| Ok((decode(&mailbox)?, expires)))
        .collect::<std::io::Result<Vec<_>>>()?;
    let directory = state
        .directory
        .into_iter()
        .map(|(device, mailbox, revision, data)| {
            Ok(DirectoryEntry {
                device: decode(&device)?,
                mailbox: decode(&mailbox)?,
                revision,
                data,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    let mail = state
        .mail
        .into_iter()
        .map(|(cursor, mailbox, _, wire, expires)| {
            Ok(RetainedMail {
                cursor,
                mailbox: decode(&mailbox)?,
                wire: hex::decode(wire).map_err(|_| invalid())?,
                expires,
            })
        })
        .collect::<std::io::Result<Vec<_>>>()?;
    if policy.disabled
        && (policy.account_access
            || !policy.account_bridges.is_empty()
            || !policy.revoked.is_empty()
            || !policy.grants.is_empty()
            || !policy.bridges.is_empty()
            || !policy.paired_access.is_empty()
            || !directory.is_empty()
            || !routes.is_empty())
        || directory
            .iter()
            .any(|row| policy.revoked.contains(&row.device))
        || serde_json::to_vec(&policy).map_err(|_| invalid())?.len() > 128 * 1024
    {
        return Err(invalid());
    }
    let (Some(keystore), Some(password_file)) =
        (&expected.restore_keystore, &expected.password_file)
    else {
        return Ok(());
    };
    let provision = expected.provision_signing_key_file.as_deref();
    let password = Zeroizing::new(super::read_password_file(password_file)?);
    let root = keystore.parent().ok_or_else(invalid)?;
    let initial = if let Some(path) = provision {
        let identity = provision_identity(path, decode(&snapshot.identity)?)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(root)?;
        }
        #[cfg(not(unix))]
        std::fs::create_dir(root)?;
        Some(identity)
    } else {
        None
    };
    let lease = super::ProfileStorageLease::acquire(root).map_err(std::io::Error::other)?;
    lease
        .validate_identity_sources(keystore)
        .map_err(std::io::Error::other)?;
    if let Some(identity) = initial {
        if keystore.try_exists()? || keystore.with_extension("tmp").try_exists()? {
            return Err(invalid());
        }
        mesh_talk_core::identity::keystore::save(keystore, &password, &identity)
            .map_err(|_| invalid())?;
    }
    let identity =
        mesh_talk_core::identity::keystore::load(keystore, &password).map_err(|_| invalid())?;
    if identity.public().ed25519_pub != decode(&snapshot.identity)? {
        return Err(invalid());
    }
    let store = super::IndexedPostOffice::open_with_lease(
        lease,
        &root.join("relay.log"),
        &password,
        identity,
    )
    .map_err(std::io::Error::other)?;
    store
        .restore_public_account(
            decode(&snapshot.account)?,
            &snapshot.origin,
            snapshot.cursor,
            policy,
            RetainedRows {
                alerts,
                passkeys,
                mail,
                directory,
                routes,
            },
        )
        .map_err(std::io::Error::other)
}

pub(super) fn run_cli(args: impl Iterator<Item = OsString>) -> std::io::Result<()> {
    let expected = Verify::parse_from(args);
    if let (Some(path), Some(password), Some(grants)) = (
        &expected.export_keystore,
        &expected.password_file,
        &expected.grants,
    ) {
        return export::run(&expected, path, password, grants);
    }
    if expected.restore_keystore.is_none() && expected.password_file.is_some() {
        return Err(invalid());
    }
    if !std::fs::metadata(&expected.snapshot)?.is_file() {
        return Err(invalid());
    }
    let file = File::open(&expected.snapshot)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid());
    }
    let (mut summary, snapshot) = verify_snapshot(&bytes, &expected)?;
    validate_and_restore(snapshot, &expected)?;
    if expected.restore_keystore.is_some() {
        summary["restored"] = Value::Bool(true);
    }
    println!("{summary}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_snapshot_verification_pins_account_origin_and_high_water() {
        let office = DeviceIdentity::generate();
        let mut expected = Verify {
            snapshot: PathBuf::new(),
            account: "24".repeat(32),
            office_key: hex::encode(office.public().ed25519_pub),
            origin: "https://example.org".parse().unwrap(),
            push_key: None,
            restore_keystore: None,
            export_keystore: None,
            grants: None,
            password_file: None,
            provision_signing_key_file: None,
        };
        let payload = json!({
            "version": 1,
            "account": expected.account,
            "identity": expected.office_key,
            "origin": "https://example.org",
            "pushKey": null,
            "cursor": 42,
            "state": {
                "account_access": [[1]],
                "account_bridges": [],
                "alerts": [],
                "bridges": [],
                "directory": [],
                "grants": [],
                "mail": [],
                "paired_access": [],
                "passkey": [],
                "revoked": [["1a".repeat(32)]],
                "routes": [],
                "settings": [],
            },
        })
        .to_string();
        let signature = hex::encode(office.sign(format!("{DOMAIN}{payload}").as_bytes()));
        let envelope = json!({"payload":payload,"signature":signature}).to_string();
        assert_eq!(
            verify_snapshot(envelope.as_bytes(), &expected).unwrap().0,
            json!({"cursor":42,"retainedEnvelopes":0,"ciphertextBytes":0}),
        );
        let tampered = json!({"payload":format!("{payload} "),"signature":signature}).to_string();
        assert!(verify_snapshot(tampered.as_bytes(), &expected).is_err());
        expected.account = "42".repeat(32);
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_err());
        expected.account = "24".repeat(32);
        expected.origin = "https://moved.example.org".parse().unwrap();
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_err());

        let ordered = "https://example.org,https://preview.example.org";
        let payload = payload.replace("https://example.org", ordered);
        let signature = hex::encode(office.sign(format!("{DOMAIN}{payload}").as_bytes()));
        let envelope = json!({"payload":payload,"signature":signature}).to_string();
        expected.origin = ordered.parse().unwrap();
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_ok());
        assert_eq!(
            owner(&expected.origin, None).unwrap(),
            "https://example.org"
        );
        assert_eq!(
            owner(&expected.origin, Some("https://preview.example.org")).unwrap(),
            "https://preview.example.org"
        );
        assert!(owner(&expected.origin, Some("https://example.org.evil")).is_err());
        expected.origin = "https://preview.example.org,https://example.org"
            .parse()
            .unwrap();
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_err());
    }
}
