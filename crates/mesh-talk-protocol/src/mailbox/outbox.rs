//! Pure decisions for a durable send intent. The storage owner rechecks
//! authorization against the current row before committing its route.

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn outbox_route_allowed(
    route: &str,
    pinned: &str,
    receipt_owner: &str,
    fallback: &str,
    alternate: bool,
    destination: Option<String>,
    transfer: bool,
) -> bool {
    let Some(destination) = destination else {
        return route == "desktop" && pinned.is_empty() && receipt_owner.is_empty();
    };
    if destination.is_empty() {
        return false;
    }
    match route {
        "desktop" => {
            pinned.is_empty()
                && receipt_owner.is_empty()
                && !fallback.is_empty()
                && (fallback == destination || alternate)
        }
        // An ambiguous send is pinned even after a restart. Explicit copying
        // requires proof from that exact owner, never an older transfer.
        "office" => {
            !pinned.is_empty()
                && fallback.is_empty()
                && (pinned == destination || (transfer && receipt_owner == pinned))
        }
        _ => false,
    }
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
#[derive(Debug, PartialEq, Eq)]
pub enum RetryAction {
    Skip,
    StopRecovery,
    RequireRetry,
    Submit,
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn outbox_retry_action(
    live_custody: bool,
    transfer: bool,
    paused: bool,
    recovery: bool,
    explicit: bool,
) -> RetryAction {
    if live_custody && !transfer {
        RetryAction::Skip
    } else if paused && recovery {
        RetryAction::StopRecovery
    } else if paused && !explicit {
        RetryAction::RequireRetry
    } else {
        RetryAction::Submit
    }
}

#[cfg_attr(
    all(target_arch = "wasm32", target_os = "unknown"),
    wasm_bindgen::prelude::wasm_bindgen
)]
pub fn outbox_recovery_paused(temporary: bool, failures: u32) -> bool {
    !temporary || failures >= 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unattempted_desktop_work_may_switch_to_a_backup() {
        let backup = |fallback, alternate| {
            outbox_route_allowed(
                "desktop",
                "",
                "",
                fallback,
                alternate,
                Some("b".into()),
                false,
            )
        };
        assert!(backup("b", false));
        assert!(backup("a", true));
        assert!(!backup("", true));
        assert!(!backup("a", false));
        assert!(outbox_route_allowed(
            "desktop", "", "", "", false, None, false
        ));
        assert!(!outbox_route_allowed(
            "desktop",
            "a",
            "",
            "b",
            false,
            Some("b".into()),
            false
        ));
    }

    #[test]
    fn transfers_require_current_owner_proof_and_pin_the_new_attempt() {
        let send = |pin, proof, transfer| {
            outbox_route_allowed("office", pin, proof, "", false, Some("b".into()), transfer)
        };
        assert!(!send("", "", true));
        assert!(!send("a", "", true));
        assert!(!send("a", "a", false));
        assert!(send("a", "a", true));
        assert!(send("b", "a", false));
        assert!(!send("c", "a", true));
        assert!(!outbox_route_allowed(
            "office", "a", "", "", false, None, false
        ));
    }

    #[test]
    fn recovery_cannot_bypass_manual_pause_or_live_custody() {
        use RetryAction::*;
        assert_eq!(outbox_retry_action(true, false, true, false, true), Skip);
        assert_eq!(outbox_retry_action(true, true, false, false, true), Submit);
        assert_eq!(
            outbox_retry_action(false, false, true, true, true),
            StopRecovery
        );
        assert_eq!(
            outbox_retry_action(false, false, true, false, false),
            RequireRetry
        );
        assert_eq!(outbox_retry_action(false, false, true, false, true), Submit);
        assert!(!outbox_recovery_paused(true, 3));
        assert!(outbox_recovery_paused(true, 4));
        assert!(outbox_recovery_paused(false, 0));
    }
}
