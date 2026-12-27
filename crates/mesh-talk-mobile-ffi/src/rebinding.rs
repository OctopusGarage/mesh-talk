//! Explicitly change the account of the current local user. A second local
//! user has a separate device and must use signed-out enrollment instead.
use super::{LinkSource, MobileError, MobileSession, Result, State};
use mesh_talk_app::AccountLogin;
use mesh_talk_core::{
    discovery::{PeerRecord, roster::RouteSource},
    identity::{device::PublicIdentity, keystore},
    node::{Node, NodeError, PairingCode},
};
use std::{
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    time::Instant,
};
use tokio::{runtime::Runtime, sync::Notify};
use zeroize::Zeroizing;

#[derive(uniffi::Object)]
pub struct MobileAccountSwitch {
    owner: Weak<Node>,
    target: String,
    device: PublicIdentity,
    finished: AtomicBool,
    canceled: Notify,
}

#[uniffi::export]
impl MobileAccountSwitch {
    /// Cancellation never waits for a KDF, network operation or profile lock.
    pub fn cancel(&self) {
        self.finished.store(true, Ordering::Release);
        self.canceled.notify_one();
    }
}

impl MobileAccountSwitch {
    fn active(&self) -> Result<()> {
        if self.finished.load(Ordering::Acquire) {
            Err(MobileError::Locked)
        } else {
            Ok(())
        }
    }
}

impl State {
    fn candidates(&self) -> Result<Vec<PeerRecord>> {
        if self.lan.is_none() || self.node.privacy_snapshot().invisible {
            return Err(MobileError::Network);
        }
        if self.node.native_link_pending() {
            return Err(MobileError::Busy);
        }
        let now = Instant::now();
        let own = self.node.account_id();
        let mut results = self
            .node
            .cached_peer_snapshot()
            .map_err(|_| MobileError::Profile)?;
        results.retain(|peer| {
            !peer.post_office
                && peer.account_id.as_ref().is_some_and(|id| id != &own)
                && peer.presence_routes(now).any(|(route, _, _)| {
                    matches!(
                        route.source,
                        RouteSource::Lan
                            | RouteSource::Discovery
                            | RouteSource::RoutedQuery
                            | RouteSource::Authenticated
                    )
                })
        });
        results.sort_by_cached_key(|peer| (peer.name.clone(), peer.public.user_id()));
        Ok(results)
    }

    fn resolve_target(&self, account: &str, device: &str) -> Result<PeerRecord> {
        let peer = self
            .candidates()?
            .into_iter()
            .find(|p| p.public.user_id() == device && p.account_id.as_deref() == Some(account))
            .ok_or(MobileError::Unavailable)?;
        self.profile
            .store
            .available(Some(&self.profile.directory), None, Some(account))?;
        Ok(peer)
    }

    pub(super) fn commit_switch(
        &mut self,
        runtime: &Runtime,
        attempt: &MobileAccountSwitch,
        previous: &str,
        password: &str,
        code: &str,
    ) -> Result<()> {
        attempt.active()?;
        if self.node.account_id() != previous
            || previous == attempt.target
            || PairingCode::from_hex(code).is_none()
        {
            return Err(MobileError::InvalidInput);
        }
        self.apply_login()?;
        let dir = &self.profile.directory;
        let root = dir.join("login");
        if let Some(login) = &self.login {
            login.verify_password(&root, password, &self.password)?;
        } else {
            keystore::load(&dir.join("identity.keystore"), password)
                .map_err(|_| MobileError::Profile)?;
        }
        let peer = self.resolve_target(&attempt.target, &attempt.device.user_id())?;
        if peer.public != attempt.device {
            return Err(MobileError::Unavailable);
        }
        attempt.active()?;
        let mut revision = None;
        let mut problem = MobileError::Pairing;
        let linked = runtime.block_on(async {
            tokio::select! {
                biased;
                _ = attempt.canceled.notified() => Err(MobileError::Locked),
                result = self.node.link_to_device_with_account_access_checked_if(
                    peer.addr,&peer.public,code,
                    |snapshot| {
                        let check = || -> Result<()> {
                            if snapshot.account_id() != attempt.target {return Err(MobileError::Pairing);}
                            let value = AccountLogin::decode(snapshot).map_err(|_|MobileError::Pairing)?;
                            self.profile.store.available(Some(dir),Some(&value.login_name),Some(&attempt.target))?;
                            if let Some(login) = &self.login {
                                login.check_security(&root,value.security.as_ref())?;
                            }
                            Ok(())
                        };
                        check().map_err(|e|{
                            problem=e;
                            NodeError::Authorization("account change declined".into())
                        })?;
                        revision=Some(snapshot.revision());
                        Ok(())
                    },
                    |commit| {
                        if attempt.finished.load(Ordering::Acquire) {return Err(NodeError::Authorization("canceled".into()));}
                        commit()
                    }
                ) => result.map_err(|_|MobileError::Pairing),
            }
        }).map_err(|e| if e==MobileError::Pairing {problem} else {e})?;
        if linked.account_id != attempt.target
            || !self
                .node
                .account_profile(&attempt.target)
                .map_err(|_| MobileError::Profile)?
                .is_some_and(|profile| !profile.display_name.trim().is_empty())
        {
            return Err(MobileError::Pairing);
        }
        attempt.active()?;
        self.record_switch(&attempt.target, revision.ok_or(MobileError::Pairing)?)?;
        // This is the only irreversible boundary. Finish retiring and
        // reconciling even if the app leaves the foreground after this point.
        self.node
            .adopt_linked_account_if(
                linked,
                &peer.public,
                &dir.join("account.keystore"),
                &self.password,
                |commit| {
                    if attempt.finished.swap(true, Ordering::AcqRel) {
                        return Err(NodeError::Authorization("canceled".into()));
                    }
                    commit()
                },
            )
            .map_err(|_| MobileError::Profile)?;
        Ok(())
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn switch_sources(&self) -> Result<Vec<LinkSource>> {
        self.access(|s, _| {
            Ok(s.candidates()?
                .into_iter()
                .filter_map(|p| {
                    Some(LinkSource {
                        display_name: p.name,
                        account_id: p.account_id?,
                        device_id: p.public.user_id(),
                    })
                })
                .collect())
        })
    }

    pub fn prepare_account_switch(
        &self,
        account_id: String,
        device_id: String,
    ) -> Result<Arc<MobileAccountSwitch>> {
        self.access(|s, _| {
            let peer = s.resolve_target(&account_id, &device_id)?;
            Ok(Arc::new(MobileAccountSwitch {
                owner: Arc::downgrade(&s.node),
                target: account_id,
                device: peer.public,
                finished: AtomicBool::new(false),
                canceled: Notify::new(),
            }))
        })
    }

    /// Claim only the generation from which the user chose a verified peer.
    /// No session mutex is held while waiting for another device. Once claimed,
    /// every exit is signed out, including ambiguous keystore write failures.
    pub fn switch_account(
        &self,
        attempt: Arc<MobileAccountSwitch>,
        previous_account: String,
        current_password: String,
        code: String,
    ) -> Result<String> {
        let password = Zeroizing::new(current_password);
        let code = Zeroizing::new(code);
        let _enter = self.runtime.enter();
        let mut state = {
            let mut slot = self.state.try_lock().map_err(|_| MobileError::Busy)?;
            if slot
                .as_ref()
                .is_none_or(|s| !attempt.owner.ptr_eq(&Arc::downgrade(&s.node)))
            {
                return Err(MobileError::Locked);
            }
            // A creation that won authorization may still be committing.
            // Its reservation dies only after Core returns. Keep the old
            // session intact instead of racing adoption with that writer.
            if slot
                .as_ref()
                .is_some_and(|s| s.group_creation.upgrade().is_some())
            {
                return Err(MobileError::Busy);
            }
            slot.take().ok_or(MobileError::Locked)?
        };
        let outcome =
            state.commit_switch(&self.runtime, &attempt, &previous_account, &password, &code);
        attempt.cancel();
        let (selected, storage, login) = state.retire(&self.runtime, false)?;
        if !super::adoption::pending(&selected.directory)? {
            return Err(outcome.err().unwrap_or(MobileError::Profile));
        }
        let reopened = State::resume(selected, storage, login)?;
        let identity = reopened.identity();
        reopened.stop(&self.runtime)?;
        if identity.account_id != attempt.target {
            return Err(outcome.err().unwrap_or(MobileError::Profile));
        }
        identity.login_name.ok_or(MobileError::Profile)
    }
}
