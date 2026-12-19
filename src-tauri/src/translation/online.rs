use super::{Direction, Policy, Provider};
const TARGETS: &str = "af am ar az be bg bn bs ca ceb co cs cy da de el en eo es et eu fa fi fil fr fy ga gd gl gu ha haw he hi hmn hr ht hu hy id ig is it ja jv ka kk km kn ko ku ky la lb lo lt lv mg mi mk ml mn mr ms mt my ne nl no ny pa pl ps pt ro ru sd si sk sl sm sn so sq sr st su sv sw ta te tg th tk tr uk ur uz vi xh yi yo zh-CN zh-TW zu";

pub(super) fn target(code: &str) -> Option<&str> {
    let code = match code {
        "zh" | "zh-Hans" => "zh-CN",
        "zh-Hant" => "zh-TW",
        "pt-BR" | "pt-PT" => "pt",
        other => other,
    };
    TARGETS.split_ascii_whitespace().find(|&item| item == code)
}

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
    const LIMIT: usize = 256 * 1024;
    if response.content_length().is_some_and(|n| n > LIMIT as u64) {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > LIMIT - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}
