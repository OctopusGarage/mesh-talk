//! Receiver-selected transport for a retained, signed Message Yourself card.
//! No filesystem path is accepted from the other device.
use super::*;
use crate::node::direct_file::{Authority, Protection};
use std::io;
use tokio::{io::AsyncWriteExt, time::timeout};

pub(in crate::node) const PREFIX: &[u8] = b"mesh-talk-personal-pull-v1\0";
const BLOCK: usize = 512 * 1024;
const FRAME: usize = 32 * 1024;
const IDLE: Duration = Duration::from_secs(30);
fn denied() -> io::Error {
    io::ErrorKind::PermissionDenied.into()
}
fn mode_byte(mode: Protection) -> u8 {
    u8::from(mode == Protection::Plaintext)
}

impl Node {
    pub fn personal_download_request(
        &self,
        file: ConversationId,
        wanted: Option<bool>,
    ) -> io::Result<bool> {
        let _commit = self.account_sync_commit.lock().unwrap();
        if wanted == Some(true) {
            let own = self.account_id();
            let headers = self
                .received_files
                .lock()
                .unwrap()
                .file_headers(
                    &file,
                    None,
                    super::super::transcript_repository::TranscriptPageLimit::default(),
                )
                .map_err(io::Error::other)?;
            if !headers
                .rows
                .iter()
                .any(|h| h.conversation == account_conversation_id(&own, &own))
                || self.account_file_recalled(file).map_err(io::Error::other)?
                || !self
                    .has_live_local_file_card(file)
                    .map_err(io::Error::other)?
                || self.media.contains(file)
            {
                return Err(denied());
            }
        }
        let mut policy = self.account_sync_policy.lock().unwrap();
        let current = policy.transfer.requests.contains(file.as_bytes());
        let Some(wanted) = wanted else {
            return Ok(current);
        };
        if wanted
            && (!policy.current().attachments || !current && policy.transfer.requests.len() >= 128)
        {
            return Err(denied());
        }
        policy
            .request_transfer(*file.as_bytes(), wanted)
            .map_err(io::Error::other)?;
        drop(policy);
        drop(_commit);
        if wanted != current {
            self.account_sync_notify.notify_one();
            self.note_account_local_change();
        }
        Ok(wanted)
    }

    pub(in crate::node) fn offers_personal_file(
        &self,
        file: ConversationId,
        peer: &PublicIdentity,
    ) -> bool {
        self.device_sync_policy().attachments
            && self.personal_selection(file, peer).is_ok()
            && self.file_ready_to_save(file).unwrap_or(false)
    }

    fn personal_selection(
        &self,
        file: ConversationId,
        peer: &PublicIdentity,
    ) -> io::Result<SelectedAttachment> {
        let own = self.account_id();
        let selected = self
            .select_attachment_for_sibling(file, peer, None)
            .map_err(io::Error::other)?
            .ok_or_else(denied)?;
        if selected.row.conversation != account_conversation_id(&own, &own)
            || selected.manifest.protection().is_some()
            || selected.manifest.uses_verified_ranges()
            || self.account_file_recalled(file).map_err(io::Error::other)?
        {
            return Err(denied());
        }
        Ok(selected)
    }

    pub(in crate::node) async fn serve_personal_pull(
        self: &Arc<Self>,
        mut channel: SecureChannel<TcpStream>,
        request: &[u8],
    ) -> io::Result<()> {
        let mode = match request.first() {
            Some(0) => Protection::Encrypted,
            Some(1) => Protection::Plaintext,
            _ => return Err(denied()),
        };
        let file = ConversationId::new(request[1..].try_into().map_err(|_| denied())?);
        let account = self.account_id();
        self.check_direct(&channel, &account)?;
        let peer = channel.peer_identity().clone();
        let (policy, revision) = self.device_sync_policy_snapshot();
        if !policy.attachments {
            return Err(denied());
        }
        let controls = self.private_dm_control_revision();
        let _turn = super::super::session::raw_file::FileTurn::try_acquire(
            &self.raw_send_claims,
            (file, peer.ed25519_pub),
            super::super::delivery_runtime::MAX_FILE_TRANSFERS,
        )
        .ok_or_else(denied)?;
        let target = peer.clone();
        let (dir, selected) = self
            .account_blocking(move |node| {
                let selected = node
                    .personal_selection(file, &target)
                    .map_err(|_| NodeError::Authorization("personal file unavailable".into()))?;
                let dir = tempfile::tempdir().map_err(|e| NodeError::File(e.to_string()))?;
                node.save_directory_archive(file, &dir.path().join("verified"))?;
                Ok((dir, selected))
            })
            .await
            .map_err(io::Error::other)?;
        let mut input = tokio::fs::File::open(dir.path().join("verified")).await?;
        let current = || {
            if self.device_sync_policy_snapshot().1 != revision
                || self.private_dm_control_revision() != controls
                || !self
                    .select_attachment_for_sibling(file, &peer, Some(&selected))
                    .is_ok_and(|s| s.is_some())
            {
                return Err(denied());
            }
            Ok(())
        };
        current()?;
        let digest = selected.manifest.checksum();
        channel.send(&digest).await.map_err(io::Error::other)?;
        if timeout(IDLE, channel.recv())
            .await?
            .map_err(io::Error::other)?
            != b"ready"
        {
            return Err(denied());
        }
        let mut left = selected.manifest.size();
        let mut block = vec![0; BLOCK];
        while left > 0 {
            let part = &mut block[..left.min(BLOCK as u64) as usize];
            input.read_exact(part).await?;
            current()?;
            self.check_direct(&channel, &account)?;
            if mode == Protection::Encrypted {
                for frame in part.chunks(FRAME) {
                    timeout(
                        IDLE,
                        channel.send_if(frame, |commit| {
                            if self.device_sync_policy_snapshot().1 != revision
                                || self.private_dm_control_revision() != controls
                            {
                                return Err(denied().into());
                            }
                            commit()
                        }),
                    )
                    .await?
                    .map_err(io::Error::other)?;
                }
            } else {
                timeout(IDLE, channel.direct_file_block(part, true)).await??;
            }
            left -= part.len() as u64;
        }
        current()?;
        channel.send(b"complete").await.map_err(io::Error::other)
    }

    pub async fn download_personal_file(
        self: &Arc<Self>,
        file: ConversationId,
        mode: Option<Protection>,
        auth: Authority,
    ) -> io::Result<()> {
        auth(&mut || Ok(()))?;
        let account = self.account_id();
        let (policy, revision) = self.device_sync_policy_snapshot();
        if !policy.attachments {
            return Err(denied());
        }
        let network = *self.network_changes.borrow();
        let controls = self.private_dm_control_revision();
        let peers = self.roster.lock().unwrap().peers();
        for peer in peers
            .into_iter()
            .filter(|p| {
                p.account_id.as_deref() == Some(&account)
                    && self.certified_sibling(&p.public)
                    && !p.post_office
            })
            .take(8)
        {
            auth(&mut || Ok(()))?;
            if self.device_sync_policy_snapshot().1 != revision
                || self.private_dm_control_revision() != controls
            {
                return Err(denied());
            }
            let Ok(selected) = self.personal_selection(file, &peer.public) else {
                continue;
            };
            let Some(mode) = mode else {
                if self
                    .pull_account_attachment_inner(&peer, file, AccountSyncVersion::V2, true)
                    .await
                    .is_ok()
                    && self.media.contains(file)
                {
                    self.note_file_progress_change();
                    return Ok(());
                }
                continue;
            };
            let Some(route) = peer.routes.iter().find(|r| {
                peer.direct_discovery_deadline(r.addr)
                    .is_some_and(|d| d > std::time::Instant::now())
            }) else {
                continue;
            };
            let Ok(Ok(mut channel)) = timeout(
                Duration::from_secs(8),
                self.privacy_dial_direct_file(route.addr, &peer.public, &account, network),
            )
            .await
            else {
                continue;
            };
            self.check_direct(&channel, &account)?;
            if !self.direct_file_endpoint(&peer.public, &account, channel.tcp_peer_addr()?, network)
            {
                continue;
            }
            let request = [PREFIX, &[mode_byte(mode)], file.as_bytes()].concat();
            channel.send(&request).await.map_err(io::Error::other)?;
            let Ok(Ok(digest)) = timeout(
                attachment_deadline(selected.manifest.size()),
                channel.recv(),
            )
            .await
            else {
                continue;
            };
            let manifest = selected.manifest;
            if digest != manifest.checksum() {
                return Err(denied());
            }
            let cut = self.capture_personal_history_cut(&peer.public);
            let dir = tempfile::tempdir()?;
            let mut output = tokio::fs::File::create(dir.path().join("incoming")).await?;
            auth(&mut || Ok(()))?;
            channel.send(b"ready").await.map_err(io::Error::other)?;
            let mut left = manifest.size();
            let mut hash = Sha256::new();
            let mut block = vec![0; BLOCK];
            while left > 0 {
                auth(&mut || Ok(()))?;
                self.check_direct(&channel, &account)?;
                if self.device_sync_policy_snapshot().1 != revision
                    || self.private_dm_control_revision() != controls
                    || *self.network_changes.borrow() != network
                {
                    return Err(denied());
                }
                let part = &mut block[..left.min(BLOCK as u64) as usize];
                if mode == Protection::Encrypted {
                    use crate::node::content::{FrameReader, ReadError};
                    let mut frames = FrameReader::fixed(part.len() as u64, FRAME as u64);
                    for frame in part.chunks_mut(FRAME) {
                        let data = timeout(IDLE, frames.next(&mut channel))
                            .await?
                            .map_err(|err| match err {
                                ReadError::Transport(err) => io::Error::other(err),
                                ReadError::Framing => denied(),
                            })?
                            .ok_or_else(denied)?;
                        frame.copy_from_slice(&data);
                    }
                } else {
                    timeout(IDLE, channel.direct_file_block(part, false)).await??;
                }
                hash.update(&*part);
                output.write_all(part).await?;
                left -= part.len() as u64;
            }
            let actual: [u8; 32] = hash.finalize().into();
            if actual != manifest.checksum()
                || timeout(IDLE, channel.recv())
                    .await?
                    .map_err(io::Error::other)?
                    != b"complete"
            {
                return Err(denied());
            }
            output.sync_all().await?;
            drop(output);
            auth(&mut || Ok(()))?;
            self.account_blocking(move |node| {
                node.commit_account_attachment(file, revision, controls, &manifest, dir, &cut)
            })
            .await
            .map_err(io::Error::other)?;
            self.note_file_progress_change();
            return Ok(());
        }
        Err(io::ErrorKind::NotConnected.into())
    }
}
