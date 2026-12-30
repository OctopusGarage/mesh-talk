//! Concrete startup ownership. Completion covers the root construction future
//! and every admitted blocking child, even when the awaiting host is canceled.
use super::{
    runtime::{RuntimeConfig, RuntimeEvents, RuntimeNetworkOptions},
    runtime_work::{RuntimeWork, WorkPermit},
};
use crate::discovery::visibility::DiscoveryPreferences;
use crate::storage::profile::ProfileStorageLease;
use std::sync::Arc;

pub struct RuntimeStartup<'a> {
    pub(super) config: RuntimeConfig<'a>,
    pub(super) events: Option<RuntimeEvents>,
    pub(super) discovery: DiscoveryPreferences,
    pub(super) network: RuntimeNetworkOptions,
    pub(super) peer_mailbox: super::PeerMailboxPolicy,
    pub(super) assistance: super::NetworkAssistance,
    pub(super) features: Option<[(super::OptionalFeature, bool); 5]>,
    pub(super) network_cost: super::NetworkCost,
    pub(super) discovery_socket: Option<tokio::net::UdpSocket>,
    pub(super) lease: Option<ProfileStorageLease>,
    pub(super) work: Arc<RuntimeWork>,
    pub(super) root: WorkPermit,
}

impl<'a> RuntimeStartup<'a> {
    pub fn new(config: RuntimeConfig<'a>, events: RuntimeEvents) -> Self {
        Self::configured(config, Some(events))
    }
    /// Production startup without collecting payload callback queues. Observe
    /// the node's coalesced watch and read bounded durable reception pages.
    pub fn bounded(config: RuntimeConfig<'a>) -> Self {
        Self::configured(config, None)
    }
    fn configured(config: RuntimeConfig<'a>, events: Option<RuntimeEvents>) -> Self {
        let work = Arc::new(RuntimeWork::default());
        let root = work.admit().expect("fresh startup admission");
        Self {
            config,
            events,
            discovery: DiscoveryPreferences::default(),
            network: RuntimeNetworkOptions::default(),
            peer_mailbox: Default::default(),
            assistance: Default::default(),
            features: None,
            network_cost: super::NetworkCost::Unknown,
            discovery_socket: None,
            lease: None,
            work,
            root,
        }
    }
    /// Apply device discovery preferences before the first packet.
    pub fn with_discovery_preferences(mut self, preferences: DiscoveryPreferences) -> Self {
        self.discovery = preferences;
        self
    }
    pub fn with_network(mut self, network: RuntimeNetworkOptions) -> Self {
        self.network = network;
        self
    }
    pub fn with_peer_mailbox(mut self, policy: super::PeerMailboxPolicy) -> Self {
        self.peer_mailbox = policy;
        self
    }

    pub fn with_assistance(mut self, policy: super::NetworkAssistance) -> Self {
        self.assistance = policy;
        self
    }
    /// Install host policy before accept, replication and profile delivery start.
    pub fn with_optional_features(mut self, features: [(super::OptionalFeature, bool); 5]) -> Self {
        self.features = Some(features);
        self
    }
    pub fn with_network_cost(mut self, cost: super::NetworkCost) -> Self {
        self.network_cost = cost;
        self
    }
    /// Transfer an already bound IPv4 discovery socket to the runtime.
    pub fn with_discovery_socket(mut self, socket: tokio::net::UdpSocket) -> Self {
        self.discovery_socket = Some(socket);
        self
    }
    pub fn with_lease(mut self, lease: ProfileStorageLease) -> Self {
        self.lease = Some(lease);
        self
    }
    pub fn completion(&self) -> StartupCompletion {
        StartupCompletion(self.work.clone())
    }
}

/// A host may retain its own replacement guard until this completion resolves.
/// It carries no identity, keystore, connection, callback or runtime authority.
pub struct StartupCompletion(Arc<RuntimeWork>);
impl StartupCompletion {
    pub async fn wait(self) {
        self.0.drain().await;
    }
}
