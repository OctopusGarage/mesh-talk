//! This file references native identity proofs. tsnet alone owns login material.
use super::{Error, Result, failed};
use crate::config_store;
use mesh_talk_core::node::TailscalePin;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub(super) fn path(root: &Path, owner: &str, account: &str, device: &str) -> Option<PathBuf> {
    if [account, device]
        .iter()
        .any(|id| id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()))
    {
        return None;
    }
    config_store::account_path(root, owner, &format!("tailscale-{account}-{device}.json"))
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    version: u8,
    pub enabled: bool,
    pub configured: bool,
    pub scope: String,
    pub pins: Vec<TailscalePin>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            version: 1,
            enabled: false,
            configured: false,
            scope: String::new(),
            pins: Vec::new(),
        }
    }
}

impl Profile {
    pub fn load(path: &Path) -> Result<Self> {
        let profile = config_store::read_optional_json::<Self>(path, 128 * 1024)
            .map_err(|_| failed())?
            .unwrap_or_default();
        if profile.version != 1
            || profile.pins.len() > 256
            || (!profile.pins.is_empty() && profile.scope.len() != 64)
        {
            return Err(failed());
        }
        let mut peers = std::collections::HashSet::new();
        let mut devices = std::collections::HashSet::new();
        for pin in &profile.pins {
            if pin.peer.is_empty()
                || pin.peer.len() > 128
                || pin.device.is_empty()
                || pin.device.len() > 128
                || pin.fingerprint.len() != 64
                || !peers.insert(&pin.peer)
                || !devices.insert(&pin.device)
            {
                return Err(failed());
            }
        }
        Ok(profile)
    }
    pub fn add(&mut self, scope: &str, pin: TailscalePin) -> Result<()> {
        if scope.len() != 64
            || (!self.pins.is_empty() && self.scope != scope)
            || self.pins.len() >= 256
            || self
                .pins
                .iter()
                .any(|p| p.peer == pin.peer || p.device == pin.device)
        {
            return Err(Error::InvalidInput("Conflicting Tailscale binding".into()));
        }
        self.scope = scope.into();
        self.pins.push(pin);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_pins_survive_disconnect_without_reassigning_devices() {
        let dir = tempfile::tempdir().unwrap();
        let file = |o, a, d| path(dir.path(), o, a, d).unwrap();
        let location = file("owner", "account", "device");
        assert!(path(dir.path(), "../bad", "a", "b").is_none());
        let mut p = Profile::load(&location).unwrap();
        let pin = TailscalePin {
            peer: "peer".into(),
            device: "id".into(),
            fingerprint: "f".repeat(64),
        };
        let scope = "a".repeat(64);
        p.add(&scope, pin.clone()).unwrap();
        let mut other = pin.clone();
        other.peer = "second".into();
        assert!(p.add(&scope, other.clone()).is_err());
        other.device = "new".into();
        assert!(p.add(&"b".repeat(64), other).is_err());
        config_store::prepare_account_write(&location, &p)
            .unwrap()
            .commit_durable()
            .unwrap();
        let saved = Profile::load(&location).unwrap();
        assert_eq!(saved.pins, vec![pin]);
        assert!(!saved.enabled);
        for alternate in [
            file("other", "account", "device"),
            file("owner", "a", "device"),
            file("owner", "account", "d"),
        ] {
            assert!(Profile::load(&alternate).unwrap().pins.is_empty());
        }
        std::fs::write(
            &location,
            br#"{"version":2,"enabled":true,"scope":"","pins":[]}"#,
        )
        .unwrap();
        assert!(Profile::load(&location).is_err());
        std::fs::write(&location, vec![b' '; 128 * 1024 + 1]).unwrap();
        assert!(Profile::load(&location).is_err());
    }
}
