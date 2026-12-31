//! Portable mailbox signing inputs and device certificate checks. No storage or host keys.
pub mod availability;
pub mod notes;
use crate::{
    legacy_event::Event,
    mailbox::{
        RelayMailbox,
        capacity::{Admission, CapacityLimits},
        envelope_shape,
    },
};
use bincode::Options;
use mesh_mailbox::admission::{self, DepositDecision, LeaseUpdate};

/// Admission policy for the ordered origin list. Hosts additionally compare
/// each URL with their platform's canonical origin serialization.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn pwa_origin_list_allowed(value: &str) -> bool {
    if value.len() > 2048 || !value.is_ascii() {
        return false;
    }
    let mut seen = [""; 8];
    for (i, origin) in value.split(',').enumerate() {
        let Some(host) = origin.strip_prefix("https://") else {
            return false;
        };
        if i >= seen.len()
            || host.is_empty()
            || host.contains(['*', '/', '@', '?', '#', '\\'])
            || host.bytes().any(|b| !b.is_ascii_graphic())
            || seen[..i].contains(&origin)
        {
            return false;
        }
        seen[i] = origin;
    }
    true
}

/// Extra actions on an authenticated phone socket, scoped to a subscribed
/// mailbox. Each still requires its own signed proof and current grant.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn phone_socket_action(action: &str) -> bool {
    matches!(action, "directory" | "presence" | "live")
}

/// A read may start at zero. A sealed write must have a positive revision.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn directory_entry_allowed(revision: u64, bytes: Option<u32>) -> bool {
    revision < (1_u64 << 53) && bytes.is_none_or(|n| revision > 0 && n <= directory_max_bytes())
}

/// Decide whether a new listen registration retires an active permit.
/// Socket ownership is exclusive, while peer offers replace only matching scopes.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn replace_live_permit(
    same_socket: bool,
    same_scope: bool,
    same_visit: bool,
    prior_offer: bool,
    new_offer: bool,
) -> bool {
    same_socket || (same_scope && (same_visit || (prior_offer && new_offer)))
}

/// After selecting a reciprocal peer in the same account and mailbox, only
/// signed offers may be disclosed. A sealed delivery needs the exact visit.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn live_permit_matches(
    answer: bool,
    offer: bool,
    same_visit: bool,
    now: u64,
    expires: u64,
) -> bool {
    now < expires && if answer { offer } else { same_visit }
}

/// Exact v1 request signing input after host validation. Keep the original
/// wire spelling. In particular, the page prefix is part of the payload.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn office_request_text(
    action: &str,
    account: &str,
    device: &str,
    mailbox: &str,
    nonce: &str,
    payload: &str,
) -> String {
    [
        "mesh-talk-public-office-v1",
        action,
        account,
        device,
        mailbox,
        nonce,
        payload,
    ]
    .join("\n")
}

/// Cursor and expiry are decimal strings to avoid a lossy JS number conversion.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn custody_text(account: &str, mailbox: &str, id: &str, cursor: &str, expires: &str) -> String {
    [
        "mesh-talk-public-office-custody-v1",
        account,
        mailbox,
        id,
        cursor,
        expires,
    ]
    .join("\n")
}

/// Validate signed public custody fields on both receiving clients. The caller
/// binds the event ID to its upload and rechecks expiry after verification.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_custody_signature(
    office: &[u8],
    signature: &[u8],
    account: &str,
    mailbox: &str,
    id: &str,
    cursor: i64,
    expires: i64,
) -> bool {
    const SAFE: std::ops::RangeInclusive<i64> = 1..=((1_i64 << 53) - 1);
    let (Ok(office), Ok(signature)) = (office.try_into(), signature.try_into()) else {
        return false;
    };
    if !SAFE.contains(&cursor) || !SAFE.contains(&expires) {
        return false;
    }
    let signed = custody_text(
        account,
        mailbox,
        id,
        &cursor.to_string(),
        &expires.to_string(),
    );
    crate::device::DeviceIdentity::verify(office, signed.as_bytes(), signature)
}

/// After authorization, reuse the account's receipt for this event only
/// while it is live. A replay neither extends custody nor consumes quota.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn reuse_public_receipt(now_ms: i64, expires_ms: i64) -> bool {
    admission::receipt_live(now_ms, expires_ms)
}

fn public_limits() -> CapacityLimits {
    CapacityLimits::new(256, 0, 4 * 1024 * 1024, 0).expect("fixed public custody limits fit u64")
}

/// Decide admission of new public custody from the account's retained usage.
/// The host owns expiry, duplicate receipt lookup and the write transaction.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn public_custody_allows(rows: u32, bytes: u32, incoming_bytes: u32) -> bool {
    public_limits()
        .admit(rows.into(), bytes.into(), incoming_bytes.into())
        .is_ok_and(|decision| decision == Admission::Accept)
}

/// Classify already authorized requests. A bridge grant never creates a phone route.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicWriter {
    AccountBridge,
    ScopedBridge,
    AccountPhone,
    Scoped,
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn public_writer(
    account_bridge: bool,
    scoped_bridge: bool,
    account_access: bool,
) -> PublicWriter {
    match (account_bridge, scoped_bridge, account_access) {
        (true, _, _) => PublicWriter::AccountBridge,
        (_, true, _) => PublicWriter::ScopedBridge,
        (_, _, true) => PublicWriter::AccountPhone,
        _ => PublicWriter::Scoped,
    }
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PublicDeposit {
    Reuse,
    CheckUsage,
    Full,
    Append,
    AppendAndNotify,
}

/// Classify phone-only capabilities after the host authorizes the scope.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn public_phone_writer(writer: PublicWriter) -> bool {
    matches!(writer, PublicWriter::AccountPhone | PublicWriter::Scoped)
}

/// Run inside the authorized transaction. Live retries avoid the usage scan,
/// preserve the original deadline and never enqueue another alert.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn public_deposit(
    now: i64,
    expiry: Option<i64>,
    rows: Option<u32>,
    bytes: Option<u32>,
    incoming: u32,
    scoped_bridge: bool,
) -> PublicDeposit {
    let usage = rows
        .zip(bytes)
        .map(|(count, size)| (count.into(), size.into()));
    match admission::deposit(public_limits(), now, expiry, usage, incoming.into()) {
        Ok(DepositDecision::Reuse) => PublicDeposit::Reuse,
        Ok(DepositDecision::CheckUsage) if rows.is_none() && bytes.is_none() => {
            PublicDeposit::CheckUsage
        }
        Ok(DepositDecision::New(Admission::Accept)) if scoped_bridge => {
            PublicDeposit::AppendAndNotify
        }
        Ok(DepositDecision::New(Admission::Accept)) => PublicDeposit::Append,
        _ => PublicDeposit::Full,
    }
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MobileStep {
    Status,
    Apply,
    Challenge,
    Verify,
    BadRequest,
    Conflict,
    Forbidden,
    Unavailable,
}

/// Determine the next step only after authenticating the phone. The host
/// validates subscription data and consumes the exact one-use challenge.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn mobile_step(op: &str, registered: bool, push: bool, response: bool) -> MobileStep {
    use MobileStep::*;
    match op {
        "status" => return Status,
        "register" if registered => return Conflict,
        "remove" if !registered => return Conflict,
        "subscribe" if !push => return BadRequest,
        "test" if !push => return Unavailable,
        "register" | "remove" | "subscribe" | "test" | "unsubscribe" => {}
        _ => return BadRequest,
    }
    let proof = op == "register" || (registered && op != "unsubscribe");
    match (proof, response) {
        (true, false) => Challenge,
        (true, true) => Verify,
        (false, false) => Apply,
        (false, true) => Forbidden,
    }
}

/// UTC fixed window for public mailbox proofs, independent of passkey ceremonies.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn challenge_window_ms() -> u32 {
    60_000
}

/// Charge authorized attempts even when outstanding nonces exhaust capacity.
/// A zero count denotes a device not yet present in this account's window.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn challenge_attempt(devices: u32, attempts: u32) -> Option<u32> {
    (attempts < 60 && (attempts != 0 || devices < 256)).then(|| attempts + 1)
}

/// Outstanding proofs are scoped to the account and exact device/mailbox.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn challenge_lifetime_ms(account_pending: u32, scope_pending: u32) -> Option<u32> {
    (account_pending < 128 && scope_pending < 16).then_some(30_000)
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn ceremony_lifetime_ms() -> u32 {
    120_000
}

/// Per account, independently for subscriptions and passkeys.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn mobile_record_limit() -> u32 {
    256
}

/// Restored subscriptions require the same phone authority as a live write.
/// Host adapters supply facts from the signed account snapshot.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn restore_alert_allowed(
    disabled: bool,
    revoked: bool,
    writer: PublicWriter,
    granted: bool,
    paired: bool,
) -> bool {
    !disabled
        && !revoked
        && match writer {
            PublicWriter::AccountBridge | PublicWriter::ScopedBridge => false,
            PublicWriter::AccountPhone => true,
            PublicWriter::Scoped => granted || paired,
        }
}

/// The pending challenge is keyed by account and device. Replacing it
/// invalidates the previous proof without taking another slot.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn ceremony_allows(active: u32, replacing: bool) -> bool {
    replacing || active < 256
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresenceUpdate {
    Reject,
    Full,
    Keep,
    Replace,
}

/// Signed presence deadlines are whole Unix seconds. Count only live slots.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn presence_update(
    now: u64,
    expires: u64,
    current: Option<u64>,
    active: u32,
) -> PresenceUpdate {
    match admission::lease_update(now, expires, current, active, 256, 15) {
        LeaseUpdate::Reject => PresenceUpdate::Reject,
        LeaseUpdate::Full => PresenceUpdate::Full,
        LeaseUpdate::Keep => PresenceUpdate::Keep,
        LeaseUpdate::Replace => PresenceUpdate::Replace,
    }
}

fn lower_hex(value: &str) -> bool {
    value
        .bytes()
        .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}

/// A live visit uses milliseconds and may only target another device.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn live_visit_allowed(device: &str, peer: &str, visit: &str, now: u64, expires: u64) -> bool {
    peer != device
        && peer.len() == 64
        && visit.len() == 64
        && lower_hex(peer)
        && lower_hex(visit)
        && admission::within_window(now, expires, 20_000)
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn live_sealed_allowed(sealed: &str) -> bool {
    !sealed.is_empty()
        && sealed.len() <= 96 * 1024
        && sealed.len().is_multiple_of(2)
        && lower_hex(sealed)
}

/// A gone endpoint retires the subscription (None). Zero finishes this
/// alert. A positive delay schedules the next attempt in milliseconds.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn alert_retry_ms(status: u16, attempts: u32) -> Option<u32> {
    match status {
        404 | 410 => None,
        200..=299 => Some(0),
        _ if attempts < 4 => Some(5000 << attempts),
        _ => Some(0),
    }
}

/// Account mail and authenticated phone routes have the same lifetime.
pub const PUBLIC_RETENTION_MS: u32 = 7 * 86_400_000;

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn public_retention_ms() -> u32 {
    PUBLIC_RETENTION_MS
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhoneRoute {
    CheckCapacity,
    Full,
    Add,
    Renew,
    Keep,
}

/// Only for authenticated phone activity. A missing or expired route must
/// pass the account capacity check. An active route never consumes a new slot.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn phone_route(now_ms: i64, expires_ms: Option<i64>, active: Option<u32>) -> PhoneRoute {
    match expires_ms {
        Some(expiry) if reuse_public_receipt(now_ms, expiry) => {
            if expiry.saturating_sub(now_ms) >= i64::from(public_retention_ms()) - 3_600_000 {
                PhoneRoute::Keep
            } else {
                PhoneRoute::Renew
            }
        }
        _ => match active {
            None => PhoneRoute::CheckCapacity,
            Some(n) if n < account_route_limit() => PhoneRoute::Add,
            Some(_) => PhoneRoute::Full,
        },
    }
}

/// Maximum number of forwarding routes per public account.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn account_route_limit() -> u32 {
    256
}

/// Retain one sealed contact list per device and mailbox within this account budget.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn directory_max_rows() -> u32 {
    64
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn directory_max_bytes() -> u32 {
    120 * 1024
}

/// Maximum envelope count in a browser mailbox page.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn browser_mail_page_max_rows() -> u32 {
    8
}

/// Bound opaque wire bytes before hex encoding. Leave the first excluded
/// envelope readable from the last cursor the page actually returned.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn browser_mail_page_allows(rows: u32, bytes: u32, incoming_bytes: u32) -> bool {
    CapacityLimits::new(browser_mail_page_max_rows().into(), 0, 64 * 1024, 0)
        .expect("fixed page limits fit u64")
        .admit(rows.into(), bytes.into(), incoming_bytes.into())
        .is_ok_and(|decision| decision == Admission::Accept)
}

/// Verified envelope classification. A quiet envelope has exactly the same
/// storage, authorization, replication and cursor semantics as normal mail.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EnvelopeClass {
    Invalid,
    Normal,
    Quiet,
}

/// Validate the untrusted outer event only. Admission still requires a grant.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_envelope(wire: &[u8], mailbox: &[u8]) -> bool {
    classify_envelope(wire, mailbox) != EnvelopeClass::Invalid
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn classify_envelope(wire: &[u8], mailbox: &[u8]) -> EnvelopeClass {
    const LIMIT: usize = 65_519;
    if wire.len() > LIMIT || mailbox.len() != 32 {
        return EnvelopeClass::Invalid;
    }
    let Ok(event) = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(LIMIT as u64)
        .reject_trailing_bytes()
        .deserialize::<Event>(wire)
    else {
        return EnvelopeClass::Invalid;
    };
    if event.conversation_id.as_bytes() == mailbox
        && RelayMailbox::is_federated_id(&event.conversation_id)
        && envelope_shape(&event)
        && event.verify_signed_event()
    {
        if event.lamport == super::QUIET {
            EnvelopeClass::Quiet
        } else {
            EnvelopeClass::Normal
        }
    } else {
        EnvelopeClass::Invalid
    }
}

/// Verify account ownership only. The host still checks the authenticated
/// request, account policy, mailbox grant and device revocation.
#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn verify_certificate(account: &[u8], device: &[u8], signature: &[u8]) -> bool {
    let (Ok(account_ed25519_pub), Ok(device_ed25519_pub), Ok(signature)) =
        (account.try_into(), device.try_into(), signature.try_into())
    else {
        return false;
    };
    crate::account::DeviceCertificate {
        account_ed25519_pub,
        device_ed25519_pub,
        signature,
    }
    .verify()
}

#[cfg(test)]
mod tests {
    use super::{custody_text, office_request_text, public_custody_allows, verify_certificate};
    use crate::{account::Account, device::DeviceIdentity};

    #[test]
    fn sealed_directory_reads_and_writes_bind_revision_and_budget() {
        assert!(super::directory_entry_allowed(0, None));
        assert!(!super::directory_entry_allowed(0, Some(1)));
        assert!(super::directory_entry_allowed(
            1,
            Some(super::directory_max_bytes())
        ));
        assert!(!super::directory_entry_allowed(
            1,
            Some(super::directory_max_bytes() + 1)
        ));
        assert!(!super::directory_entry_allowed(1 << 53, None));
    }

    #[test]
    fn live_permits_isolate_replacement_disclosure_and_consumption() {
        use super::{live_permit_matches as accepts, replace_live_permit as replace};
        assert!(replace(true, false, false, false, false));
        assert!(!replace(false, false, true, true, true));
        assert!(!replace(false, true, false, false, true));
        assert!(replace(false, true, false, true, true));
        assert!(accepts(true, true, false, 1, 2));
        assert!(!accepts(true, false, true, 1, 2));
        assert!(!accepts(false, true, false, 1, 2));
        assert!(accepts(false, false, true, 1, 2));
        assert!(!accepts(false, true, true, 2, 2));
    }

    #[test]
    fn phone_actions_exclude_administration_and_bridge_inventory() {
        for allowed in ["directory", "presence", "live"] {
            assert!(super::phone_socket_action(allowed));
        }
        for denied in [
            "presence-bridge",
            "mobile",
            "deny",
            "grant",
            "revoke",
            "disable",
            "",
        ] {
            assert!(!super::phone_socket_action(denied));
        }
    }

    #[test]
    fn ordered_origin_policy_rejects_the_entire_ambiguous_list() {
        let mut values = (0..8)
            .map(|i| format!("https://{i}.test"))
            .collect::<Vec<_>>();
        assert!(super::pwa_origin_list_allowed(&values.join(",")));
        values.push("https://extra.test".into());
        assert!(!super::pwa_origin_list_allowed(&values.join(",")));
        for invalid in [
            "",
            "https://",
            "https://a.test",
            "https://*.test",
            "http://b.test",
            "https://name@b.test",
            "https://b.test/",
            " https://b.test",
            "https://b.test#x",
        ] {
            assert!(!super::pwa_origin_list_allowed(&format!(
                "https://a.test,{invalid}"
            )));
        }
        assert!(super::pwa_origin_list_allowed(&format!(
            "https://{}",
            "a".repeat(2040)
        )));
        assert!(!super::pwa_origin_list_allowed(&format!(
            "https://{}",
            "a".repeat(2041)
        )));
    }

    #[test]
    fn signed_custody_binds_scope_and_rejects_out_of_range_fields_even_when_signed() {
        let office = DeviceIdentity::generate();
        let key = office.public().ed25519_pub;
        let max = (1_i64 << 53) - 1;
        for (cursor, expires, valid) in [
            (1, max, true),
            (max, 1, true),
            (0, 1, false),
            (1, -1, false),
            (max + 1, 1, false),
            (1, max + 1, false),
        ] {
            let text = custody_text("a", "m", "i", &cursor.to_string(), &expires.to_string());
            let signature = office.sign(text.as_bytes());
            let check = |office: &[u8], proof: &[u8], mailbox| {
                super::verify_custody_signature(office, proof, "a", mailbox, "i", cursor, expires)
            };
            assert_eq!(check(&key, &signature, "m"), valid);
            assert!(!check(&key, &signature, "other"));
            assert!(!check(&key[..31], &signature, "m"));
            assert!(!check(&key, &signature[..63], "m"));
        }
    }

    #[test]
    fn phone_only_capabilities_exclude_both_bridge_roles() {
        use super::{PublicWriter::*, public_phone_writer};
        assert!(public_phone_writer(Scoped));
        assert!(public_phone_writer(AccountPhone));
        assert!(!public_phone_writer(AccountBridge));
        assert!(!public_phone_writer(ScopedBridge));
    }

    #[test]
    fn public_challenges_bound_attempts_and_outstanding_scopes_independently() {
        use super::{challenge_attempt, challenge_lifetime_ms, challenge_window_ms};
        assert_eq!(challenge_window_ms(), 60_000);
        assert_eq!(challenge_attempt(255, 0), Some(1));
        assert_eq!(challenge_attempt(256, 0), None);
        assert_eq!(challenge_attempt(256, 59), Some(60));
        assert_eq!(challenge_attempt(1, 60), None);
        assert_eq!(challenge_attempt(1, u32::MAX), None);
        assert_eq!(challenge_lifetime_ms(127, 15), Some(30_000));
        assert_eq!(challenge_lifetime_ms(128, 0), None);
        assert_eq!(challenge_lifetime_ms(16, 16), None);
    }

    #[test]
    fn push_retry_budget_and_terminal_responses() {
        use super::alert_retry_ms;
        for status in [0, 429, 503] {
            for (attempt, delay) in [5000, 10000, 20000, 40000, 0].into_iter().enumerate() {
                assert_eq!(alert_retry_ms(status, attempt as u32), Some(delay));
            }
        }
        for status in [404, 410] {
            assert_eq!(alert_retry_ms(status, 4), None);
        }
        for status in [200, 299] {
            assert_eq!(alert_retry_ms(status, 0), Some(0));
        }
    }

    #[test]
    fn public_receipt_expires_at_the_deadline() {
        let deadline = 1_800_000_000_000;
        assert!(super::reuse_public_receipt(deadline - 1, deadline));
        assert!(!super::reuse_public_receipt(deadline, deadline));
        assert!(!super::reuse_public_receipt(deadline + 1, deadline));
    }

    #[test]
    fn presence_and_live_limits_use_distinct_clocks_and_keep_newer_leases() {
        use super::{PresenceUpdate::*, live_sealed_allowed, live_visit_allowed, presence_update};
        assert_eq!(presence_update(10, 10, None, 0), Reject);
        assert_eq!(presence_update(10, 26, None, 0), Reject);
        assert_eq!(presence_update(10, 25, None, 256), Full);
        assert_eq!(presence_update(10, 24, Some(25), 256), Keep);
        assert_eq!(presence_update(10, 25, Some(25), 256), Replace);
        let peer = "a".repeat(64);
        let visit = "0".repeat(64);
        assert!(live_visit_allowed(&visit, &peer, &visit, 1, 20001));
        assert!(!live_visit_allowed(&visit, &peer, &visit, 1, 20002));
        assert!(!live_visit_allowed(&peer, &peer, &visit, 1, 10));
        assert!(!live_visit_allowed(
            &visit,
            &peer.to_uppercase(),
            &visit,
            1,
            10
        ));
        assert!(live_sealed_allowed(&"af".repeat(48 * 1024)));
        for invalid in ["", "f", "FF", "0g", &"af".repeat(48 * 1024 + 1)] {
            assert!(!live_sealed_allowed(invalid));
        }
    }

    #[test]
    fn mobile_steps_require_current_proof_and_bound_new_challenges() {
        use super::{MobileStep::*, ceremony_allows, mobile_step};
        assert_eq!(mobile_step("register", false, false, false), Challenge);
        assert_eq!(mobile_step("register", true, true, false), Conflict);
        assert_eq!(mobile_step("remove", false, true, false), Conflict);
        assert_eq!(mobile_step("remove", true, false, true), Verify);
        assert_eq!(mobile_step("unsubscribe", true, false, false), Apply);
        assert_eq!(mobile_step("unsubscribe", true, true, true), Forbidden);
        assert_eq!(mobile_step("subscribe", true, false, false), BadRequest);
        assert_eq!(mobile_step("test", false, false, false), Unavailable);
        for op in ["test", "subscribe"] {
            assert_eq!(mobile_step(op, false, true, false), Apply);
            assert_eq!(mobile_step(op, false, true, true), Forbidden);
            assert_eq!(mobile_step(op, true, true, false), Challenge);
            assert_eq!(mobile_step(op, true, true, true), Verify);
        }
        assert!(ceremony_allows(255, false));
        assert!(!ceremony_allows(256, false));
        assert!(ceremony_allows(256, true));
    }

    #[test]
    fn restored_alerts_need_phone_authority_even_with_a_valid_signature() {
        use super::{PublicWriter::*, mobile_record_limit, restore_alert_allowed};
        assert_eq!(mobile_record_limit(), 256);
        for role in [AccountBridge, ScopedBridge, AccountPhone, Scoped] {
            assert!(!restore_alert_allowed(true, false, role, true, true));
            assert!(!restore_alert_allowed(false, true, role, true, true));
            assert_eq!(
                restore_alert_allowed(false, false, role, true, true),
                matches!(role, AccountPhone | Scoped)
            );
        }
        assert!(restore_alert_allowed(
            false,
            false,
            AccountPhone,
            false,
            false
        ));
        assert!(!restore_alert_allowed(false, false, Scoped, false, false));
        assert!(restore_alert_allowed(false, false, Scoped, true, false));
        assert!(restore_alert_allowed(false, false, Scoped, false, true));
    }

    #[test]
    fn public_writers_and_deposits_preserve_scope_and_replay_precedence() {
        use super::{PublicDeposit::*, PublicWriter::*, public_deposit, public_writer};
        assert_eq!(public_writer(true, true, true), AccountBridge);
        assert_eq!(public_writer(false, true, true), ScopedBridge);
        assert_eq!(public_writer(false, false, true), AccountPhone);
        assert_eq!(public_writer(false, false, false), Scoped);
        for bridge in [false, true] {
            assert_eq!(
                public_deposit(1, Some(2), Some(256), Some(0), 1, bridge),
                Reuse
            );
            assert_eq!(
                public_deposit(2, Some(2), None, None, 1, bridge),
                CheckUsage
            );
            assert_eq!(public_deposit(2, None, Some(256), Some(0), 1, bridge), Full);
            assert_eq!(public_deposit(2, None, Some(0), None, 1, bridge), Full);
            assert_eq!(
                public_deposit(2, Some(2), Some(0), Some(0), 1, bridge),
                if bridge { AppendAndNotify } else { Append }
            );
        }
    }

    #[test]
    fn phone_route_renews_only_after_a_full_hour_and_readmits_at_expiry() {
        use super::{PhoneRoute, phone_route, public_retention_ms};
        let expires = i64::from(public_retention_ms());
        assert_eq!(phone_route(0, None, None), PhoneRoute::CheckCapacity);
        assert_eq!(
            phone_route(expires, Some(expires), Some(256)),
            PhoneRoute::Full
        );
        assert_eq!(
            phone_route(3_600_001, Some(expires), Some(256)),
            PhoneRoute::Renew
        );
        assert_eq!(phone_route(0, None, Some(0)), PhoneRoute::Add);
        assert_eq!(
            phone_route(3_600_000, Some(expires), Some(0)),
            PhoneRoute::Keep
        );
        assert_eq!(
            phone_route(3_600_001, Some(expires), Some(0)),
            PhoneRoute::Renew
        );
        assert_eq!(
            phone_route(expires, Some(expires), Some(0)),
            PhoneRoute::Add
        );
    }

    #[test]
    fn signing_inputs_preserve_the_v1_field_order_and_decimal_cursor() {
        assert_eq!(
            office_request_text("read", "A", "D", "M", "N", "page-v1:42"),
            "mesh-talk-public-office-v1\nread\nA\nD\nM\nN\npage-v1:42"
        );
        assert_eq!(
            custody_text("A", "M", "E", "9007199254740991", "1900000000123"),
            "mesh-talk-public-office-custody-v1\nA\nM\nE\n9007199254740991\n1900000000123"
        );
    }

    #[test]
    fn public_custody_admits_exact_limits_without_slack() {
        let limit = 4 * 1024 * 1024;
        assert!(public_custody_allows(255, limit - 1, 1));
        assert!(!public_custody_allows(256, limit - 1, 1));
        assert!(!public_custody_allows(255, limit, 1));
        assert!(!public_custody_allows(0, 0, limit + 1));
        assert!(!public_custody_allows(0, u32::MAX, 1));
    }

    #[test]
    fn certificate_binds_both_keys_and_requires_exact_lengths() {
        let device = DeviceIdentity::generate().public().ed25519_pub;
        let cert = Account::generate().certify(&device);
        let account = cert.account_ed25519_pub;
        let signature = cert.signature;
        assert!(verify_certificate(&account, &device, &signature));
        assert!(!verify_certificate(&device, &account, &signature));
        assert!(!verify_certificate(&account[..31], &device, &signature));
        assert!(!verify_certificate(&account, &device[..31], &signature));
        assert!(!verify_certificate(&account, &device, &signature[..63]));
        assert!(!verify_certificate(&account, &device, &[0; 65]));
        assert!(!verify_certificate(&account, &device, &[0; 64]));
    }
}
