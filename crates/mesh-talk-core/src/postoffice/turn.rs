//! Issue coturn REST credentials only to enrolled, authenticated devices.
use base64::{Engine, engine::general_purpose::STANDARD};
use ring::hmac;
use serde::Deserialize;
use std::collections::HashSet;
use std::io::{self, Read};
use std::path::Path;
use zeroize::Zeroizing;

pub(crate) const REQUEST: &[u8] = b"MTTURN1";
pub(crate) const DENIED: &[u8] = b"MTTURN1-DENIED";

pub struct Issuer {
    key: hmac::Key,
    urls: Vec<String>,
    stun_urls: Vec<String>,
    devices: HashSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    urls: Vec<String>,
    #[serde(default)]
    stun_urls: Vec<String>,
    shared_secret: String,
    allowed_devices: HashSet<String>,
}

impl Issuer {
    pub(super) fn load(path: &Path) -> io::Result<Self> {
        let mut raw = Zeroizing::new(String::new());
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let file = options.open(path)?;
        if !file.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "TURN configuration must be a regular file",
            ));
        }
        file.take(65537).read_to_string(&mut raw)?;
        Self::parse(&raw).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid TURN issuer configuration",
            )
        })
    }

    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 65536 {
            return None;
        }
        let config: Config = serde_json::from_str(raw).ok()?;
        let secret = Zeroizing::new(config.shared_secret);
        if !(32..=512).contains(&secret.len())
            || !(1..=4).contains(&config.urls.len())
            || config.urls.iter().any(|url| {
                url.len() > 512
                    || !["turn:", "turns:"].iter().any(|p| {
                        url.strip_prefix(p).is_some_and(|s| {
                            !s.is_empty()
                                && !s.contains(['/', '@', '#'])
                                && !s.chars().any(char::is_whitespace)
                        })
                    })
            })
            || config.stun_urls.len() > 4
            || config.stun_urls.iter().any(|url| {
                url.len() > 512
                    || !url.strip_prefix("stun:").is_some_and(|address| {
                        !address.is_empty()
                            && !address.contains(['/', '@', '#', '?'])
                            && !address.chars().any(char::is_whitespace)
                    })
            })
            || !(1..=1024).contains(&config.allowed_devices.len())
            || config.allowed_devices.iter().any(|id| {
                id.len() != 32
                    || !id
                        .bytes()
                        .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
            })
        {
            return None;
        }
        Some(Self {
            key: hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, secret.as_bytes()),
            urls: config.urls,
            stun_urls: config.stun_urls,
            devices: config.allowed_devices,
        })
    }

    /// The caller verifies the device proof and live mailbox authority first.
    pub fn issue_for_key(&self, key: &[u8; 32], now: u64) -> Option<Vec<u8>> {
        self.issue(
            &crate::identity::device::PublicIdentity::user_id_from(key),
            now,
        )
    }

    pub(crate) fn issue(&self, device: &str, now: u64) -> Option<Vec<u8>> {
        if !self.devices.contains(device) {
            return None;
        }
        // coturn quotas apply per username. At most two usernames overlap per enrolled
        // device even if it requests a new grant on every call.
        const WINDOW: u64 = 1800;
        let expires = (now / WINDOW * WINDOW).checked_add(2 * WINDOW)?;
        let username = format!("{expires}:{device}");
        let credential = STANDARD.encode(hmac::sign(&self.key, username.as_bytes()).as_ref());
        let mut servers = vec![serde_json::json!({
            "urls": self.urls, "username": username, "credential": credential
        })];
        if !self.stun_urls.is_empty() {
            servers.push(serde_json::json!({"urls": self.stun_urls}));
        }
        let encoded = serde_json::to_vec(&servers).ok()?;
        (encoded.len() <= 8192).then_some(encoded)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn turn_issuer_binds_credentials_to_an_enrolled_device_and_expiry() {
        let device = "a".repeat(32);
        let config = serde_json::json!({"urls":["turn:office:3478"], "allowed_devices":[device], "shared_secret":"abcdefghijklmnopqrstuvwxyz012345"});
        let issuer = Issuer::parse(&config.to_string()).unwrap();
        assert!(issuer.issue(&"b".repeat(32), 120).is_none());
        let response = issuer.issue(&device, 120).unwrap();
        assert_eq!(issuer.issue(&device, 1799).unwrap(), response);
        assert_ne!(issuer.issue(&device, 1800).unwrap(), response);
        let parsed: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(parsed.as_array().unwrap().len(), 1);
        let mut combined = config.clone();
        combined["stun_urls"] = serde_json::json!(["stun:office:3478"]);
        let response = Issuer::parse(&combined.to_string())
            .unwrap()
            .issue(&device, 120)
            .unwrap();
        let both: serde_json::Value = serde_json::from_slice(&response).unwrap();
        assert_eq!(both[0], parsed[0]);
        assert_eq!(both[1], serde_json::json!({"urls":["stun:office:3478"]}));
        for bad in [
            "turn:office",
            "stun:",
            "stun:user@office",
            "stun:office?transport=tcp",
        ] {
            combined["stun_urls"] = serde_json::json!([bad]);
            assert!(Issuer::parse(&combined.to_string()).is_none());
        }
        assert_eq!(parsed[0]["username"], format!("3600:{device}"));
        assert_eq!(parsed[0]["credential"], "bzmALB032eyzdrnl4KS1dP4jimE=");
    }
}
