//! Built-in service probes on an already admitted connection. Recognition
//! never grants a lease or bypasses the destination's disclosure policy.
use mesh_talk_protocol::forum;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum ServiceRequest<'a> {
    Browser { submit: bool, body: &'a [u8] },
    Thumbnail,
    ImageProbe,
    PersonalPull(&'a [u8]),
    LiveFile(&'a [u8]),
    ForumReplica,
    ForumHint,
    Moments,
    Forum { v2: bool },
    Drive(&'a [u8]),
    PeerMailbox,
}

impl<'a> ServiceRequest<'a> {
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

    #[test]
    fn exact_probes_reject_extensions_and_payload_routes_preserve_bytes() {
        for (probe, expected) in [
            (crate::node::files::IMAGE_FRAME_PROBE, ImageProbe),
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
