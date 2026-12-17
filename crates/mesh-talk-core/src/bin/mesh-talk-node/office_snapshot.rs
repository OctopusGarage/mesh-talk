//! Offline verification for the logical account snapshot shared by the public hosts.
use clap::Parser;
use mesh_talk_protocol::{
    device::DeviceIdentity,
    mailbox::browser::{public_custody_allows, verify_envelope},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::HashSet, ffi::OsString, fs::File, io::Read, path::PathBuf};

const DOMAIN: &str = "mesh-talk-public-office-snapshot-v1\n";
const MAX_PAYLOAD: usize = 20 * 1024 * 1024;
const MAX_FILE: u64 = (2 * MAX_PAYLOAD + 4096) as u64;
const MAX_CURSOR: u64 = (1 << 53) - 1;
const MAX_ROWS: usize = 4096;

#[derive(Parser)]
#[command(about = "Verify a signed public post-office snapshot without opening the store")]
struct Verify {
    /// Snapshot from the stopped source.
    snapshot: PathBuf,
    /// Expected account public key in hex.
    #[arg(long)]
    account: String,
    /// Original pinned office signing public key in hex.
    #[arg(long)]
    office_key: String,
    /// Exact origin recorded by the source.
    #[arg(long)]
    origin: url::Url,
    /// Original push public key, when enabled.
    #[arg(long)]
    push_key: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SignedSnapshot {
    payload: String,
    signature: String,
}

#[derive(Deserialize)]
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotState {
    account_access: Vec<(u8,)>,
    account_bridges: Vec<(String,)>,
    alerts: Vec<Vec<Value>>,
    bridges: Vec<(String, String)>,
    directory: Vec<Vec<Value>>,
    grants: Vec<(String, String)>,
    mail: Vec<(u64, String, String, String, u64)>,
    paired_access: Vec<(String, String)>,
    passkey: Vec<(String, String)>,
    revoked: Vec<(String,)>,
    routes: Vec<(String, u64)>,
    settings: Vec<(u8,)>,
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

fn verify_snapshot(bytes: &[u8], expected: &Verify) -> std::io::Result<Value> {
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
        || snapshot.origin != expected.origin.origin().ascii_serialization()
        || expected.origin.scheme() != "https"
        || snapshot.push_key != expected.push_key
        || snapshot.cursor >= MAX_CURSOR
    {
        return Err(invalid());
    }

    let state = snapshot.state;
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
    Ok(json!({
        "cursor": snapshot.cursor,
        "retainedEnvelopes": state.mail.len(),
        "ciphertextBytes": ciphertext_bytes,
    }))
}

pub(super) fn run_cli(args: impl Iterator<Item = OsString>) -> std::io::Result<()> {
    let expected = Verify::parse_from(args);
    if !std::fs::metadata(&expected.snapshot)?.is_file() {
        return Err(invalid());
    }
    let file = File::open(&expected.snapshot)?;
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_FILE {
        return Err(invalid());
    }
    println!("{}", verify_snapshot(&bytes, &expected)?);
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
            origin: url::Url::parse("https://example.org").unwrap(),
            push_key: None,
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
            verify_snapshot(envelope.as_bytes(), &expected).unwrap(),
            json!({"cursor":42,"retainedEnvelopes":0,"ciphertextBytes":0}),
        );
        let tampered = json!({"payload":format!("{payload} "),"signature":signature}).to_string();
        assert!(verify_snapshot(tampered.as_bytes(), &expected).is_err());
        expected.account = "42".repeat(32);
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_err());
        expected.account = "24".repeat(32);
        expected.origin = url::Url::parse("https://moved.example.org").unwrap();
        assert!(verify_snapshot(envelope.as_bytes(), &expected).is_err());
    }
}
