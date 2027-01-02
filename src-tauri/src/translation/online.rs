use super::{Direction, Policy, Provider};
pub(super) use mesh_talk_app::translation::target;
use mesh_talk_app::translation::{MAX_RESPONSE_BYTES, TARGETS};

pub(super) fn inventory() -> String {
    let languages: std::collections::BTreeMap<_, _> = TARGETS
        .split_ascii_whitespace()
        .map(|code| (code, true))
        .collect();
    serde_json::to_string(&languages).unwrap_or_default()
}

#[derive(Clone, Copy, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Purpose {
    Manual,
    Selection {
        provider: Provider,
    },
    // Explicit one-message confirmation, never inferred from automatic policy.
    Compare {
        primary: Provider,
        provider: Provider,
    },
    Parallel {
        primary: Provider,
        outgoing: bool,
    },
    Incoming,
    Outgoing,
    Draft,
    #[serde(rename = "draft_once")]
    DraftOnce,
    #[serde(rename = "draft_retry")]
    DraftRetry,
}

pub(super) fn authorized(
    policy: &Policy,
    provider: Provider,
    code: &str,
    purpose: Purpose,
) -> bool {
    let target = match purpose {
        Purpose::Draft | Purpose::DraftRetry | Purpose::DraftOnce => {
            policy.draft_target.as_ref().unwrap_or(&policy.target)
        }
        _ => &policy.target,
    };
    if provider == Provider::System || target != code {
        return false;
    }
    match purpose {
        Purpose::Selection { .. } => false,
        Purpose::Compare {
            primary,
            provider: confirmed,
        } => primary == policy.provider && confirmed == provider && primary != provider,
        Purpose::Parallel { primary, outgoing } => {
            primary == policy.provider
                && primary != provider
                && policy.enabled
                && policy.compare.contains_key(&provider)
                && matches!(
                    (&policy.direction, outgoing),
                    (Direction::Both, _)
                        | (Direction::Incoming, false)
                        | (Direction::Outgoing, true)
                )
        }
        _ if policy.provider != provider => false,
        Purpose::Manual | Purpose::DraftOnce => true,
        Purpose::Draft => policy.preview,
        Purpose::DraftRetry => provider.relay_index().is_some() && policy.preview,
        Purpose::Incoming => policy.enabled && !matches!(policy.direction, Direction::Outgoing),
        Purpose::Outgoing => policy.enabled && !matches!(policy.direction, Direction::Incoming),
    }
}

pub(super) async fn bounded(response: reqwest::Response) -> Option<Vec<u8>> {
    if !response.status().is_success() {
        return None;
    }
    bounded_body(response).await
}

pub(super) async fn bounded_body(mut response: reqwest::Response) -> Option<Vec<u8>> {
    if response
        .content_length()
        .is_some_and(|n| n > MAX_RESPONSE_BYTES as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > MAX_RESPONSE_BYTES - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}
