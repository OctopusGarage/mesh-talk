//! Shared validation for site-managed WebRTC setup. The hosts own consent,
//! authenticated issuer selection, cancellation and disposal of credentials.
//! Never log these records or include them in history or other account data.
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct CallIceServer {
    pub urls: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
}

pub fn parse_call_ice_servers(raw: &str) -> Option<Vec<CallIceServer>> {
    if raw.len() > 8192 {
        return None;
    }
    let servers: Vec<CallIceServer> = serde_json::from_str(raw).ok()?;
    if servers.len() > 4 {
        return None;
    }
    for server in &servers {
        if !(1..=4).contains(&server.urls.len())
            || [server.username.as_deref(), server.credential.as_deref()]
                .into_iter()
                .flatten()
                .any(|text| text.chars().any(char::is_control))
        {
            return None;
        }
        for url in &server.urls {
            let (scheme, address) = url.split_once(':')?;
            if !matches!(scheme, "stun" | "turn" | "turns")
                || address.is_empty()
                || address.contains(['/', '@', '#'])
                || address.chars().any(|c| c.is_whitespace() || c.is_control())
                || (scheme != "stun"
                    && [server.username.as_deref(), server.credential.as_deref()]
                        .iter()
                        .any(|value| value.is_none_or(str::is_empty)))
            {
                return None;
            }
        }
    }
    Some(servers)
}

/// Keep each issuer independent and reserve capacity for its alternate.
pub fn available_ice_servers(replies: [Option<String>; 2]) -> Vec<CallIceServer> {
    replies
        .into_iter()
        .flatten()
        .filter_map(|raw| parse_call_ice_servers(&raw))
        .flat_map(|servers| servers.into_iter().take(2))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_combines_independent_issuers_with_one_fixed_budget() {
        let valid = |name: &str| {
            Some(format!(
                r#"[
          {{"urls":["turn:{name}"],"username":"user","credential":"temporary"}},
          {{"urls":["stun:{name}"]}},{{"urls":["stun:extra"]}}]"#
            ))
        };
        let all = available_ice_servers([valid("one"), valid("two")]);
        assert_eq!(all.len(), 4);
        assert_eq!(all[0].urls, ["turn:one"]);
        assert_eq!(all[2].urls, ["turn:two"]);
        for invalid in [
            None,
            Some("{".into()),
            Some(" ".repeat(8193)),
            Some(r#"[{"urls":["turn:o"]}]"#.into()),
        ] {
            let servers = available_ice_servers([invalid, valid("working")]);
            assert_eq!(servers.len(), 2);
            assert_eq!(servers[0].urls, ["turn:working"]);
        }
        assert!(available_ice_servers([None, None]).is_empty());
    }

    #[test]
    fn only_bounded_ice_urls_and_explicit_turn_credentials_reach_media() {
        assert!(parse_call_ice_servers("[]").unwrap().is_empty());
        for invalid in [
            r#"[{"urls":["http://example.invalid"]}]"#,
            r#"[{"urls":["stun:127.0.0.1/unsafe"]}]"#,
            r#"[{"urls":["stun:other@host"]}]"#,
            r#"[{"urls":["stun:host#fragment"]}]"#,
            r#"[{"urls":["stun:"]}]"#,
            r#"[{"urls":["stun:host\u0000hidden"]}]"#,
            r#"[{"urls":["turn:host"],"username":"alice","credential":"bad\u0000data"}]"#,
            r#"[{"urls":["stun:host"],"other":"bad"}]"#,
            r#"[{"urls":["turns:host"],"username":"alice","credential":""}]"#,
            r#"[{"urls":["stun:a","stun:b","stun:c","stun:d","stun:e"]}]"#,
            r#"[{"urls":[]}]"#,
        ] {
            assert!(parse_call_ice_servers(invalid).is_none());
        }
    }
}
