//! Read-only handles for trusted in-process consumers. Keep the node, switches
//! and channel private. The protocol owner still checks live resource grants.
use super::{DrivePage, Node, NodeError, OptionalFeature, feature_registry::during};
use tokio::sync::{broadcast, watch};

struct Access<'a> {
    node: &'a Node,
    lease: watch::Receiver<bool>,
}

fn retired() -> NodeError {
    NodeError::Authorization("Resource service is no longer active".into())
}

impl<'a> Access<'a> {
    fn new(node: &'a Node, feature: OptionalFeature) -> Option<Self> {
        let lease = node.feature_lease(feature)?;
        Some(Self { node, lease })
    }

    async fn read<T>(
        &self,
        work: impl Future<Output = Result<T, NodeError>>,
    ) -> Result<T, NodeError> {
        let _permit = self.node.runtime_work.admit().ok_or_else(retired)?;
        during(&self.lease, work).await.ok_or_else(retired)?
    }

    fn peers(&self) -> Vec<String> {
        if self.lease.has_changed().unwrap_or(true) || self.node.runtime_work.is_closed() {
            return Vec::new();
        }
        let peers = self
            .node
            .direct_service_candidates(self.node.forum_effective_scope(false))
            .map(|(announce, _)| announce.user_id)
            .collect();
        if self.lease.has_changed().unwrap_or(true) {
            Vec::new()
        } else {
            peers
        }
    }
}

/// A lagged consumer must rebuild its snapshot. Closed includes feature retirement.
pub struct ResourceSubscription<T> {
    lease: watch::Receiver<bool>,
    receiver: Option<broadcast::Receiver<T>>,
}

impl<T: Clone> ResourceSubscription<T> {
    pub async fn recv(&mut self) -> Result<T, broadcast::error::RecvError> {
        use broadcast::error::RecvError::Closed;
        let receiver = self.receiver.as_mut().ok_or(Closed)?;
        let result = during(&self.lease, receiver.recv())
            .await
            .unwrap_or(Err(Closed));
        if matches!(result, Err(Closed)) {
            self.receiver = None;
        }
        result
    }
}

pub struct ForumReader<'a>(Access<'a>);
pub struct MomentsReader<'a>(Access<'a>);

/// The host fixes the account or office, device and optional group for all pages.
pub struct DriveReader<'a> {
    access: Access<'a>,
    source: &'a str,
    device: &'a str,
    group: Option<String>,
}

impl Node {
    pub fn forum_reader(&self) -> Option<ForumReader<'_>> {
        Access::new(self, OptionalFeature::Forum).map(ForumReader)
    }

    pub fn moments_reader(&self) -> Option<MomentsReader<'_>> {
        Access::new(self, OptionalFeature::Moments).map(MomentsReader)
    }

    pub fn drive_reader<'a>(
        &'a self,
        source: &'a str,
        device: &'a str,
        group: Option<String>,
    ) -> Option<DriveReader<'a>> {
        Some(DriveReader {
            access: Access::new(self, OptionalFeature::Drive)?,
            source,
            device,
            group,
        })
    }

    pub fn forum_peers(&self) -> Vec<String> {
        self.forum_reader()
            .map_or_else(Vec::new, |reader| reader.peers())
    }

    pub fn moment_peers(&self) -> Vec<String> {
        self.moments_reader()
            .map_or_else(Vec::new, |reader| reader.peers())
    }
}

impl ForumReader<'_> {
    pub(super) async fn saved_status(
        &self,
        device: &str,
        author: &str,
        known: Vec<mesh_talk_protocol::forum::KnownRevision>,
    ) -> Result<(), NodeError> {
        self.0
            .read(Box::pin(
                self.0.node.read_saved_status(device, author, known),
            ))
            .await
    }

    pub async fn fetch_body(&self, device: &str, id: [u8; 16]) -> Result<(), NodeError> {
        self.0
            .read(Box::pin(
                self.0.node.fetch_forum_body_for(device, id, None, false),
            ))
            .await
    }

    pub async fn read_author(
        &self,
        author: &str,
        id: [u8; 16],
    ) -> Result<super::NearbyEntry, NodeError> {
        self.0
            .read(Box::pin(self.0.node.read_author_entry(author, id, self)))
            .await
    }

    pub async fn refresh_favorites(&self, device: &str) -> Result<(), NodeError> {
        self.0
            .read(Box::pin(self.0.node.read_favorites(device)))
            .await
    }

    pub fn peers(&self) -> Vec<String> {
        self.0.peers()
    }

    pub fn subscribe(&self) -> ResourceSubscription<String> {
        ResourceSubscription {
            lease: self.0.lease.clone(),
            receiver: (!self.0.lease.has_changed().unwrap_or(true))
                .then(|| self.0.node.subscribe_forum_catalog_changes()),
        }
    }

    pub async fn page(&self, device: &str, before: Option<i64>) -> Result<Option<i64>, NodeError> {
        self.0
            .read(Box::pin(self.0.node.forum_refresh(device, before, false)))
            .await
    }

    pub async fn refresh(&self, device: &str) -> Result<Option<i64>, NodeError> {
        self.0
            .read(Box::pin(self.0.node.forum_refresh(device, None, true)))
            .await
    }
}

impl MomentsReader<'_> {
    pub fn peers(&self) -> Vec<String> {
        self.0.peers()
    }

    pub async fn refresh(&self, device: &str) -> Result<(bool, bool), NodeError> {
        self.0.read(self.0.node.read_moments(device)).await
    }
}

impl DriveReader<'_> {
    pub async fn page(&self, offset: u32) -> Result<DrivePage, NodeError> {
        self.access
            .read(self.access.node.read_drive_page(
                self.source,
                self.device,
                offset,
                self.group.clone(),
            ))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use broadcast::error::RecvError::{Closed, Lagged};

    #[tokio::test]
    async fn lag_recovers_but_retirement_discards_queued_events_and_detaches() {
        let (tx, rx) = broadcast::channel(1);
        let (switch, lease) = watch::channel(true);
        let mut events = ResourceSubscription {
            lease,
            receiver: Some(rx),
        };
        tx.send(1).unwrap();
        tx.send(2).unwrap();
        assert_eq!(events.recv().await, Err(Lagged(1)));
        assert_eq!(events.recv().await, Ok(2));
        tx.send(3).unwrap();
        switch.send(false).unwrap();
        switch.send(true).unwrap();
        assert_eq!(events.recv().await, Err(Closed));
        assert_eq!(events.recv().await, Err(Closed));
        assert_eq!(tx.receiver_count(), 0);
    }

    #[tokio::test]
    async fn retirement_during_the_final_poll_suppresses_the_result() {
        let (switch, lease) = watch::channel(true);
        assert_eq!(
            during(&lease, async {
                switch.send(false).unwrap();
                42
            })
            .await,
            None
        );
        drop(switch);
        assert_eq!(during(&lease, async { 42 }).await, None);
    }
}
