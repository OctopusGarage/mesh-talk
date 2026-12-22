//! Refresh saved posts after an eligible route appears or an author invalidates its index.
use super::Node;
use std::collections::{BTreeMap, BTreeSet};
use tokio::sync::broadcast::error::RecvError;

impl Node {
    pub(super) async fn run_forum_saved_sync(self: &std::sync::Arc<Self>) {
        let mut previous = BTreeMap::new();
        let mut roster = self.subscribe_roster_changes();
        let mut authors = BTreeSet::new();
        let mut reload = true;
        let mut hints = None;
        let mut hinted = None;
        loop {
            if self.runtime_work.is_closed() {
                return;
            }
            if reload {
                if self.feature_enabled(crate::node::OptionalFeature::Forum)
                    && self.forum_host_available()
                {
                    authors = self.forum_store.watched_authors().unwrap_or_default();
                } else {
                    authors.clear();
                }
                previous.clear();
                hints = if authors.is_empty() {
                    None
                } else {
                    self.forum_reader().map(|reader| reader.subscribe())
                };
                reload = false;
            }
            if !authors.is_empty()
                && self.feature_enabled(crate::node::OptionalFeature::Forum)
                && self.forum_host_available()
            {
                let mut routes = BTreeMap::new();
                let Some(lease) = self.feature_lease(super::OptionalFeature::Forum) else {
                    reload = true;
                    continue;
                };
                for (announce, addr) in
                    self.direct_service_candidates(self.forum_effective_scope(false))
                {
                    if let Some(cert) = announce.account_cert {
                        let author = cert.account_id();
                        if authors.contains(&author) {
                            routes
                                .insert(announce.user_id, (author, cert.account_ed25519_pub, addr));
                        }
                    }
                }
                super::feature_registry::serve(lease, async {
                    for (device, route) in &routes {
                        if previous.get(device) == Some(route) && hinted.as_ref() != Some(device) {
                            continue;
                        }
                        let (author, key, _) = route;
                        let Ok(known) = self.forum_store.favorite_revisions(key) else {
                            continue;
                        };
                        if !known.is_empty()
                            && self
                                .refresh_saved_status(device, author, known)
                                .await
                                .is_ok()
                        {
                            let _ = self.refresh_nearby_favorites_for(device).await;
                        }
                    }
                })
                .await;
                previous = routes;
            } else {
                previous.clear();
            }
            hinted = None;
            tokio::select! {
                _=self.forum_saved_changed.notified()=>reload=true,
                state=roster.changed(), if !authors.is_empty()=>{if state.is_err(){return;}},
                hint=async {hints.as_mut().expect("active subscription").recv().await}, if hints.is_some()=>{
                    match hint {Ok(device)=>hinted=Some(device),Err(RecvError::Lagged(_))=>previous.clear(),Err(RecvError::Closed)=>reload=true}
                }
            }
        }
    }
}
