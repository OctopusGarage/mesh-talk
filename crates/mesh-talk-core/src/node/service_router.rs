//! Built-in service probes on an already admitted connection. Recognition
//! never grants a lease or bypasses the destination's disclosure policy.
use super::feature_registry::{self, OptionalFeature};
use mesh_talk_protocol::forum;
use tokio::sync::watch;

/// Acquired once at dispatch. Never acquire a new generation for an old request.
pub(super) enum Admission {
    Handler,
    Leased(watch::Receiver<bool>),
}

impl Admission {
    pub async fn run(self, work: impl Future<Output = ()>) {
        match self {
            Self::Handler => work.await,
            Self::Leased(lease) => feature_registry::serve(lease, work).await,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ServiceRequest<'a> {
    Browser { submit: bool, body: &'a [u8] },
    Thumbnail,
    ImageProbe,
    PersonalPull(&'a [u8]),
    LiveFile(&'a [u8]),
    ForumReplica,
    ForumHint,
    Discussion,
    SelectiveHistory,
    SelectiveRelay { batch: bool },
    DiscussionExchange { carry: bool },
    Moments,
    Forum { v2: bool },
    Drive(&'a [u8]),
    PeerMailbox,
}

impl<'a> ServiceRequest<'a> {
    /// A denied recognized request must not fall through to another protocol.
    /// Drive must authenticate before returning its explicit sharing-off response.
    pub fn admit(
        &self,
        is_relay: bool,
        lease: impl FnOnce(OptionalFeature) -> Option<watch::Receiver<bool>>,
    ) -> Option<Admission> {
        match self {
            Self::PersonalPull(_) | Self::LiveFile(_) => (!is_relay).then_some(Admission::Handler),
            Self::DiscussionExchange { .. }
            | Self::SelectiveHistory
            | Self::SelectiveRelay { .. }
                if is_relay =>
            {
                None
            }
            Self::ForumHint
            | Self::Discussion
            | Self::SelectiveHistory
            | Self::SelectiveRelay { .. }
            | Self::DiscussionExchange { .. }
            | Self::Forum { .. } => lease(OptionalFeature::Forum).map(Admission::Leased),
            Self::Moments => lease(OptionalFeature::Moments).map(Admission::Leased),
            Self::Browser { .. }
            | Self::Thumbnail
            | Self::ImageProbe
            | Self::ForumReplica
            | Self::Drive(_)
            | Self::PeerMailbox => Some(Admission::Handler),
        }
    }

    pub fn decode(frame: &'a [u8]) -> Option<Self> {
        for (prefix, submit) in [
            (super::browser_access::SUBMIT, true),
            (super::browser_access::PULL, false),
        ] {
            if let Some(body) = frame.strip_prefix(prefix) {
                return Some(Self::Browser { submit, body });
            }
        }
        if let Some(body) = frame.strip_prefix(super::account_sync::personal_pull::PREFIX) {
            return Some(Self::PersonalPull(body));
        }
        if let Some(body) = frame.strip_prefix(super::direct_file::PREFIX) {
            return Some(Self::LiveFile(body));
        }
        if frame.starts_with(super::account_sync::forum::PROBE) {
            return Some(Self::ForumReplica);
        }
        if let Some(body) = frame.strip_prefix(super::drive::PREFIX) {
            return Some(Self::Drive(body));
        }
        match frame {
            forum::discussion::exchange::PROBE => Some(Self::DiscussionExchange { carry: false }),
            forum::discussion::exchange::CARRY_PROBE => {
                Some(Self::DiscussionExchange { carry: true })
            }
            forum::discussion::PROBE => Some(Self::Discussion),
            forum::discussion::selective::PROBE => Some(Self::SelectiveHistory),
            forum::discussion::selective::relay::PROBE => {
                Some(Self::SelectiveRelay { batch: false })
            }
            forum::discussion::selective::relay::BATCH_PROBE => {
                Some(Self::SelectiveRelay { batch: true })
            }
            forum::INDEX_CHANGED => Some(Self::ForumHint),
            forum::MOMENTS_PROBE => Some(Self::Moments),
            forum::PROBE | forum::PROBE_V2 => Some(Self::Forum {
                v2: frame == forum::PROBE_V2,
            }),
            _ if frame.starts_with(mesh_talk_protocol::mailbox::peer::PREFIX) => {
                Some(Self::PeerMailbox)
            }
            _ if frame.starts_with(super::serving::THUMBNAIL) => Some(Self::Thumbnail),
            super::files::IMAGE_FRAME_PROBE => Some(Self::ImageProbe),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ServiceRequest::*;

    #[tokio::test]
    async fn dispatch_separates_participant_requests_and_feature_hints() {
        let registry = feature_registry::FeatureRegistry::default();
        let lease = |feature| registry.lease(feature);
        for request in [LiveFile(b"x"), PersonalPull(b"x")] {
            assert!(request.admit(true, lease).is_none());
            assert!(request.admit(false, lease).is_some());
        }
        for request in [
            Discussion,
            SelectiveHistory,
            SelectiveRelay { batch: false },
            SelectiveRelay { batch: true },
            DiscussionExchange { carry: false },
            DiscussionExchange { carry: true },
            ForumHint,
            Forum { v2: false },
            Forum { v2: true },
            Moments,
        ] {
            if matches!(
                request,
                DiscussionExchange { .. } | SelectiveHistory | SelectiveRelay { .. }
            ) {
                assert!(request.admit(true, lease).is_none());
            }
            let feature = if request == Moments {
                OptionalFeature::Moments
            } else {
                OptionalFeature::Forum
            };
            let old = request.admit(false, lease).unwrap();
            registry.set(feature, false);
            assert!(request.admit(false, lease).is_none());
            registry.set(feature, true);
            old.run(async { panic!("stale request ran") }).await;
            let mut ran = false;
            request
                .admit(false, lease)
                .unwrap()
                .run(async { ran = true })
                .await;
            assert!(ran);
        }
        for request in [PeerMailbox, Drive(b"x"), ForumReplica] {
            assert!(matches!(
                request.admit(true, |_| None),
                Some(Admission::Handler)
            ));
        }
    }

    #[tokio::test]
    async fn disabling_a_service_cancels_an_in_flight_handler() {
        let registry = feature_registry::FeatureRegistry::default();
        let admission = Moments.admit(false, |f| registry.lease(f)).unwrap();
        let (resume, blocked) = tokio::sync::oneshot::channel::<()>();
        let mut work = std::pin::pin!(admission.run(async {
            blocked.await.unwrap();
            panic!("retired handler resumed");
        }));
        tokio::select! {
            biased;
            _ = &mut work => panic!("handler did not block"),
            _ = std::future::ready(()) => {}
        }
        registry.set(OptionalFeature::Moments, false);
        registry.set(OptionalFeature::Moments, true);
        resume.send(()).unwrap();
        work.await;
    }

    #[test]
    fn exact_probes_reject_extensions_and_payload_routes_preserve_bytes() {
        for (probe, expected) in [
            (crate::node::files::IMAGE_FRAME_PROBE, ImageProbe),
            (
                forum::discussion::exchange::PROBE,
                DiscussionExchange { carry: false },
            ),
            (
                forum::discussion::exchange::CARRY_PROBE,
                DiscussionExchange { carry: true },
            ),
            (forum::discussion::PROBE, Discussion),
            (forum::discussion::selective::PROBE, SelectiveHistory),
            (
                forum::discussion::selective::relay::PROBE,
                SelectiveRelay { batch: false },
            ),
            (
                forum::discussion::selective::relay::BATCH_PROBE,
                SelectiveRelay { batch: true },
            ),
            (forum::PROBE, Forum { v2: false }),
            (forum::PROBE_V2, Forum { v2: true }),
            (forum::INDEX_CHANGED, ForumHint),
            (forum::MOMENTS_PROBE, Moments),
        ] {
            assert_eq!(ServiceRequest::decode(probe), Some(expected));
            assert_eq!(ServiceRequest::decode(&[probe, b"x"].concat()), None);
            assert_eq!(ServiceRequest::decode(&probe[..probe.len() - 1]), None);
        }
        let body = b"\x00payload";
        for (prefix, expected) in [
            (
                crate::node::browser_access::SUBMIT,
                Browser { submit: true, body },
            ),
            (
                crate::node::browser_access::PULL,
                Browser {
                    submit: false,
                    body,
                },
            ),
            (crate::node::serving::THUMBNAIL, Thumbnail),
            (crate::node::drive::PREFIX, Drive(body)),
            (crate::node::direct_file::PREFIX, LiveFile(body)),
            (
                crate::node::account_sync::personal_pull::PREFIX,
                PersonalPull(body),
            ),
            (crate::node::account_sync::forum::PROBE, ForumReplica),
            (mesh_talk_protocol::mailbox::peer::PREFIX, PeerMailbox),
        ] {
            assert_eq!(
                ServiceRequest::decode(&[prefix, body].concat()),
                Some(expected)
            );
        }
        assert_eq!(ServiceRequest::decode(b"unknown"), None);
    }
}
