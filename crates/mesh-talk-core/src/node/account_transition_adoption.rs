//! Stages exact-device account transitions before authenticated keystore adoption.

use super::{Node, NodeError};
use crate::identity::{account::Account, account_transition::AccountBindingTransition};

impl Node {
    /// Replace a compromised account without signing continuity from it.
    /// Let the host durably bind its recovery intent to the generated target
    /// before any participant preparation. Reopen from the keystore on return,
    /// including after a possibly committed write error.
    pub fn rekey_account_if(
        &self,
        account_path: &std::path::Path,
        password: &str,
        authorize: impl FnOnce(&str) -> Result<(), NodeError>,
    ) -> Result<String, NodeError> {
        let account = Account::generate();
        let target = account.account_id();
        authorize(&target)?;
        self.persist_account_adoption(
            &account.public(),
            || {
                crate::identity::account_keystore::save(account_path, password, &account)
                    .map_err(|e| NodeError::Channel(format!("persist new account: {e}")))
            },
            || {
                crate::identity::account_keystore::load(account_path, password)
                    .map(|account| account.public())
                    .map_err(|e| NodeError::Channel(e.to_string()))
            },
        )?;
        Ok(target)
    }

    /// Keep the proof private until a subsequent startup loads the adopted root.
    /// A failed keystore write can already have replaced the file, so recovery
    /// must consult the loaded keystore rather than the write's return value.
    pub(in crate::node) fn prepare_account_transition(
        &self,
        account: &Account,
    ) -> Result<(), NodeError> {
        let current = self.account.public().ed25519_pub;
        if current == account.public().ed25519_pub {
            return Ok(());
        }
        let public = self.identity.public();
        let mut transitions = self
            .account_transitions
            .lock()
            .expect("account transition lock not poisoned");
        let previous = transitions
            .own_chain(&public, &current)
            .last()
            .map(AccountBindingTransition::id);
        transitions
            .prepare(AccountBindingTransition::create(
                &self.account,
                account,
                &self.identity,
                previous,
            ))
            .map_err(NodeError::Log)
    }

    /// Commit a verified pairing result to the current device's storage.
    /// The host must retire this node and reopen the profile after adoption.
    /// Keep membership, transition proof, and keystore ordering identical on
    /// every native host, including ambiguous failures after a file rename.
    pub fn adopt_linked_account_if(
        &self,
        linked: super::LinkedAccount,
        peer: &crate::identity::device::PublicIdentity,
        account_path: &std::path::Path,
        password: &str,
        mut authorize: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError>,
    ) -> Result<String, NodeError> {
        let mut adopted = false;
        authorize(&mut || {
            let account = crate::identity::account::Account::from_secret_bytes_with_created_at(
                linked.secret,
                linked.created_at_ms,
            )
            .ok_or_else(|| NodeError::InvalidInput("invalid linked creation metadata".into()))?;
            if account.account_id() != linked.account_id {
                return Err(NodeError::Linking(super::LinkingError::InvalidResponse));
            }
            let device_dir = account_path
                .parent()
                .ok_or_else(|| NodeError::Channel("account path has no parent".into()))?;
            let mut devices = super::account_devices::AccountDevices::open(
                &super::account_devices::file_path(device_dir, &linked.account_id),
                password,
                &linked.account_id,
            )
            .map_err(NodeError::Log)?;
            for public in [self.identity.public(), peer.clone()] {
                devices
                    .insert(super::account_devices::AccountDevice {
                        certificate: account.certify(&public.ed25519_pub),
                        public,
                    })
                    .map_err(NodeError::Log)?;
            }
            self.prepare_account_transition(&account)?;
            self.persist_account_adoption(
                &account.public(),
                || {
                    crate::identity::account_keystore::save(account_path, password, &account)
                        .map_err(|e| NodeError::Channel(format!("persist linked account: {e}")))
                },
                || {
                    crate::identity::account_keystore::load(account_path, password)
                        .map(|account| account.public())
                        .map_err(|e| NodeError::Channel(e.to_string()))
                },
            )?;
            adopted = true;
            Ok(())
        })?;
        if !adopted {
            return Err(NodeError::Authorization(
                "account adoption was not authorized".into(),
            ));
        }
        Ok(linked.account_id)
    }
}
