//! Image display geometry and bounded device-specific wire capability selection.
use super::{FileManifestV3, MessageProtection, Node, preview_pixel_budget};
use crate::identity::device::PublicIdentity;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(in crate::node) struct ImageFrameCapabilities {
    entries: VecDeque<(PublicIdentity, Instant, bool)>,
}

pub(in crate::node) const IMAGE_FRAME_PROBE: &[u8] = b"MT-IMAGE-FRAME?1";
pub(in crate::node) const IMAGE_FRAME_SUPPORTED: &[u8] = b"MT-IMAGE-FRAME!1";

impl Node {
    /// Device-local presentation geometry, independent of wire capability negotiation.
    /// Read at most one MiB of a regular source file; never decode image pixels.
    pub fn local_image_dimensions(path: &std::path::Path) -> Option<[u32; 2]> {
        use std::io::Read;
        if !std::fs::metadata(path).ok()?.is_file() {
            return None;
        }
        let file = std::fs::File::open(path).ok()?;
        let mut header = Vec::new();
        file.take(1024 * 1024).read_to_end(&mut header).ok()?;
        let format = image::guess_format(&header).ok()?;
        display_dimensions(&header, format.to_mime_type())
    }

    /// Probe only on an active image send, outside admission locks. A whole fanout
    /// shares one deadline; offline, unknown and large audiences keep legacy bytes.
    pub(in crate::node) async fn select_image_manifest(
        &self,
        manifest: &mut FileManifestV3,
        peers: &[crate::discovery::PeerRecord],
        protection: Option<MessageProtection>,
    ) {
        if manifest.image_dimensions.is_none() {
            return;
        }
        if protection.is_some() || !self.confirm_image_audience(peers).await {
            manifest.image_dimensions = None;
        }
    }

    async fn confirm_image_audience(&self, peers: &[crate::discovery::PeerRecord]) -> bool {
        !peers.is_empty()
            && peers.len() <= 4
            && peers.iter().all(|p| p.has_direct_route())
            && futures_util::future::try_join_all(peers.iter().map(|p| self.image_frame_support(p)))
                .await
                .is_ok()
    }

    pub(in crate::node) async fn confirm_channel_image_audience(
        &self,
        group: crate::eventlog::ConversationId,
    ) -> bool {
        let own = self.identity.public();
        let members = {
            let book = self.channels.lock().expect("channels lock");
            let Some(state) = book.state(&group) else {
                return false;
            };
            if state.members().len() > 5 || !state.members().contains(&own) {
                return false;
            }
            state.members().to_vec()
        };
        let Some(mut peers) = members
            .iter()
            .filter(|p| **p != own)
            .map(|identity| {
                self.routing_peer(&identity.user_id())
                    .filter(|p| p.public == *identity)
            })
            .collect::<Option<Vec<_>>>()
        else {
            return false;
        };
        for peer in self.account_fanout_targets(&self.account_id()) {
            if !peers.iter().any(|p| p.public == peer.public) {
                peers.push(peer);
            }
        }
        self.confirm_image_audience(&peers).await
    }

    /// Membership is authoritative only under the final channel commit lock.
    pub(in crate::node) fn channel_image_frame_current(&self, members: &[PublicIdentity]) -> bool {
        let own = self.identity.public();
        let cache = self
            .image_frame_capabilities
            .lock()
            .expect("image capability lock");
        let now = Instant::now();
        members.len() <= 5
            && members.iter().all(|member| {
                member == &own
                    || cache
                        .entries
                        .iter()
                        .any(|(id, until, supported)| id == member && *supported && *until > now)
            })
    }

    async fn image_frame_support(&self, peer: &crate::discovery::PeerRecord) -> Result<(), ()> {
        let now = Instant::now();
        {
            let mut cache = self
                .image_frame_capabilities
                .lock()
                .expect("image capability lock");
            if let Some((_, _, supported)) = cache
                .entries
                .iter()
                .find(|(id, until, _)| id == &peer.public && *until > now)
            {
                return if *supported { Ok(()) } else { Err(()) };
            }
            cache
                .entries
                .retain(|(id, until, _)| id != &peer.public && *until > now);
            if cache.entries.len() >= 64 {
                cache.entries.pop_front();
            }
            // Concurrent sends and canceled probes take the compatible path.
            cache
                .entries
                .push_back((peer.public.clone(), now + Duration::from_secs(10), false));
        }
        let probe = async {
            let mut channel = self.privacy_dial(peer.addr, &peer.public).await.ok()?;
            channel.send(IMAGE_FRAME_PROBE).await.ok()?;
            (channel.recv().await.ok()?.as_slice() == IMAGE_FRAME_SUPPORTED).then_some(())
        };
        tokio::time::timeout(Duration::from_millis(350), probe)
            .await
            .ok()
            .flatten()
            .ok_or(())?;
        let mut cache = self
            .image_frame_capabilities
            .lock()
            .expect("image capability lock");
        if let Some(entry) = cache
            .entries
            .iter_mut()
            .find(|(id, _, _)| id == &peer.public)
        {
            entry.1 = now + Duration::from_secs(60);
            entry.2 = true;
        }
        Ok(())
    }
}

// Inspect only the first already-staged chunk. Incomplete headers use the legacy frame.
pub(super) fn display_dimensions(header: &[u8], mime: &str) -> Option<[u32; 2]> {
    use image::ImageDecoder;
    use image::metadata::Orientation::*;
    if !mime.starts_with("image/") {
        return None;
    }
    let format = image::ImageFormat::from_mime_type(mime)?;
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(header), format);
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    preview_pixel_budget(w, h).ok()?;
    Some(match decoder.orientation().ok()? {
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH => [h, w],
        _ => [w, h],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discovery::Announce;
    use crate::file::FileKind;
    use crate::identity::{account::Account, device::DeviceIdentity};
    use crate::transport::SecureChannel;

    #[tokio::test]
    async fn old_peer_closing_optional_exchange_keeps_ordinary_image_receivable() {
        let dir = tempfile::tempdir().unwrap();
        let legacy = DeviceIdentity::generate();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proof = Announce::new_with_account(
            &legacy,
            &Account::generate(),
            "legacy",
            listener.local_addr().unwrap().port(),
        );
        let (node, _, _) = crate::node::test_support::node_with_files(
            dir.path(),
            DeviceIdentity::generate(),
            Account::generate(),
            &proof,
        );
        let peer = node.routing_peer(&legacy.user_id()).unwrap();
        let src = dir.path().join("wide.png");
        image::DynamicImage::new_rgba8(160, 20).save(&src).unwrap();
        let (mut staged, _) = node.stage_file(&src, FileKind::Media, |_| {}).unwrap();
        assert_eq!(staged.image_dimensions, Some([160, 20]));
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut channel = SecureChannel::accept(stream, &legacy).await.unwrap();
            assert_eq!(channel.recv().await.unwrap(), IMAGE_FRAME_PROBE);
            // A pre-MFM5 application closes an unrecognized request.
        });
        node.select_image_manifest(&mut staged, &[peer], None).await;
        tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(staged.image_dimensions.is_none());
        let wire =
            crate::file::manifest::encode_image_frame(staged.encode(), staged.image_dimensions);
        assert_eq!(FileManifestV3::decode(&wire), Some(staged));
    }
}
