//! Async authenticated, encrypted channel over any byte stream.
//!
//! Wire format per message: a 4-byte big-endian length prefix followed by the
//! Noise blob. The same framing carries handshake messages, the encrypted auth
//! exchange, and application messages.

use crate::discovery::Announce;
use crate::identity::account_transition::AccountBindingTransition;
use crate::identity::device::{DeviceIdentity, PublicIdentity};
#[cfg(test)]
use crate::transport::MAX_FRAME;
#[cfg(test)]
use crate::transport::auth::build_auth;
use crate::transport::handshake::{Handshake, HandshakeOutput};
use crate::transport::presence_auth;
use crate::transport::session::Session;
use crate::transport::{TransportError, VerifiedPeer};
pub(crate) use mesh_connect::frame::{read_frame, write_frame};
#[cfg(test)]
use tokio::io::AsyncWriteExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};

#[cfg(test)]
type TestFrameObserver = dyn Fn(bool, &[u8]) + Send + Sync;

/// An established, authenticated, encrypted channel to one peer.
pub struct SecureChannel<S> {
    _diagnostics: super::diagnostics::ChannelLifetime,
    // An interrupted native send takes the stream out of service permanently.
    stream: Option<S>,
    session: Session,
    peer: VerifiedPeer,
    pub(crate) bulk_upload: Option<std::sync::Arc<super::bulk::BulkUpload>>,
    io_admission: Option<IoAdmission>,
    sent_frame_bytes: u64,
    connection_permits: Vec<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>>,
    host_generation: Option<u64>,
    small_request_window: bool,
    pairing_only: bool,
    #[cfg(test)]
    test_frame_observer: Option<std::sync::Arc<TestFrameObserver>>,
}

#[derive(Clone)]
struct IoAdmission {
    gate: std::sync::Arc<tokio::sync::RwLock<()>>,
    check: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
}

impl<S: AsyncRead + AsyncWrite + Unpin> SecureChannel<S> {
    /// Observe completed application frames without changing their serving owner.
    #[cfg(test)]
    pub(crate) fn set_test_frame_observer(&mut self, observer: std::sync::Arc<TestFrameObserver>) {
        self.test_frame_observer = Some(observer);
    }

    #[cfg(test)]
    fn observe_test_frame(&self, sent: bool, plaintext: &[u8]) {
        if let Some(observer) = &self.test_frame_observer {
            observer(sent, plaintext);
        }
    }

    /// Cancellation-safe terminal read for a dedicated outstanding watch. Any
    /// byte or EOF terminates the connection; framing must never resume after it.
    pub(crate) async fn watch_disconnect(&mut self) -> Result<(), TransportError> {
        let mut byte = [0u8; 1];
        match self.stream_mut()?.read(&mut byte).await? {
            0 => Ok(()),
            _ => Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                "unexpected input during mailbox change wait",
            )
            .into()),
        }
    }

    /// Dial: perform the XX handshake as initiator, then authenticate.
    /// If `expected_peer` is set, the authenticated identity must match it.
    pub async fn connect(
        stream: S,
        identity: &DeviceIdentity,
        expected_peer: Option<&PublicIdentity>,
    ) -> Result<Self, TransportError> {
        Self::connect_with_presence(stream, identity, expected_peer, None).await
    }

    /// Dial with an optional device-signed account announcement bound to this
    /// Noise session. Without a presence proof the emitted auth bytes are legacy.
    /// Supplied own proofs are validated before any handshake traffic is sent.
    pub async fn connect_with_presence(
        stream: S,
        identity: &DeviceIdentity,
        expected_peer: Option<&PublicIdentity>,
        presence: Option<&Announce>,
    ) -> Result<Self, TransportError> {
        Self::connect_with_visibility(stream, identity, expected_peer, presence, true).await
    }

    pub async fn connect_with_visibility(
        stream: S,
        identity: &DeviceIdentity,
        expected_peer: Option<&PublicIdentity>,
        presence: Option<&Announce>,
        publicly_visible: bool,
    ) -> Result<Self, TransportError> {
        Self::connect_with_transitions(
            stream,
            identity,
            expected_peer,
            presence,
            publicly_visible,
            &[],
        )
        .await
    }

    pub(crate) async fn connect_with_transitions(
        mut stream: S,
        identity: &DeviceIdentity,
        expected_peer: Option<&PublicIdentity>,
        presence: Option<&Announce>,
        publicly_visible: bool,
        transitions: &[AccountBindingTransition],
    ) -> Result<Self, TransportError> {
        presence_auth::validate_own(identity, presence)?;
        let mut hs = Handshake::device_initiator(identity.foundation_identity())?;

        // XX: -> e ; <- e, ee, s, es ; -> s, se
        let m1 = hs.write_message()?;
        write_frame(&mut stream, &m1).await?;
        let m2 = read_frame(&mut stream).await?;
        hs.read_message(&m2)?;
        // Pin the Noise-authenticated static key before disclosing our static
        // key or Ed25519 auth to an endpoint reached through a stale/spoofed
        // discovery address. The full identity is still checked below.
        if let Some(expected) = expected_peer
            && hs.remote_static()? != expected.x25519_pub
        {
            return Err(TransportError::UnexpectedPeer);
        }
        let m3 = hs.write_message()?;
        write_frame(&mut stream, &m3).await?;

        let out = hs.into_session()?;
        // Initiator authenticates first, then reads the peer's auth.
        let (session, peer) = auth_exchange(
            &mut stream,
            identity,
            presence,
            publicly_visible,
            transitions,
            out,
            AuthOrder::SendFirst,
            |_| true,
        )
        .await?;

        if let Some(expected) = expected_peer
            && expected != peer.public_identity()
        {
            return Err(TransportError::UnexpectedPeer);
        }
        Ok(Self {
            _diagnostics: super::diagnostics::ChannelLifetime::new(),
            stream: Some(stream),
            session,
            peer,
            bulk_upload: None,
            io_admission: None,
            sent_frame_bytes: 0,
            connection_permits: Vec::new(),
            host_generation: None,
            small_request_window: false,
            pairing_only: false,
            #[cfg(test)]
            test_frame_observer: None,
        })
    }

    /// Accept: perform the XX handshake as responder, then authenticate.
    ///
    /// Unlike [`connect`](Self::connect), this accepts ANY peer that
    /// authenticates successfully — the responder does not know the caller in
    /// advance. Callers that care which peer connected must inspect
    /// [`peer_identity`](Self::peer_identity) after this returns.
    pub async fn accept(stream: S, identity: &DeviceIdentity) -> Result<Self, TransportError> {
        Self::accept_with_admission(stream, identity, |_| true).await
    }

    /// Authenticate the caller, then consult `admit` before sending our own
    /// identity auth or returning an application channel. The predicate sees
    /// only a cryptographically verified device identity, not an account ID;
    /// the host must bind it to a verified device-signed announcement matching
    /// this exact identity, not an account certificate alone.
    ///
    /// Denial closes the stream. Noise XX still exposes the responder's static
    /// X25519 key during the handshake: this is not network anonymity. The
    /// predicate is a connection gate, not revocation or event-author filtering;
    /// hosts must enforce their policy on subsequent application traffic too.
    pub async fn accept_with_admission<F>(
        stream: S,
        identity: &DeviceIdentity,
        admit: F,
    ) -> Result<Self, TransportError>
    where
        F: FnOnce(&PublicIdentity) -> bool,
    {
        Self::accept_with_presence(stream, identity, None, |peer| admit(peer.public_identity()))
            .await
    }

    /// Authenticate the caller's device and optional signed account proof before
    /// consulting admission and sending our own identity/presence auth.
    /// Noise XX still exposes the responder's static key; this is not anonymity.
    /// Hosts must enforce revocation and author admission on application traffic.
    pub async fn accept_with_presence<F>(
        stream: S,
        identity: &DeviceIdentity,
        presence: Option<&Announce>,
        admit: F,
    ) -> Result<Self, TransportError>
    where
        F: FnOnce(&VerifiedPeer) -> bool,
    {
        Self::accept_with_visibility(stream, identity, presence, true, admit).await
    }

    pub async fn accept_with_visibility<F>(
        stream: S,
        identity: &DeviceIdentity,
        presence: Option<&Announce>,
        publicly_visible: bool,
        admit: F,
    ) -> Result<Self, TransportError>
    where
        F: FnOnce(&VerifiedPeer) -> bool,
    {
        Self::accept_with_transitions(stream, identity, presence, publicly_visible, &[], admit)
            .await
    }

    pub(crate) async fn accept_with_transitions<F>(
        mut stream: S,
        identity: &DeviceIdentity,
        presence: Option<&Announce>,
        publicly_visible: bool,
        transitions: &[AccountBindingTransition],
        admit: F,
    ) -> Result<Self, TransportError>
    where
        F: FnOnce(&VerifiedPeer) -> bool,
    {
        presence_auth::validate_own(identity, presence)?;
        let mut hs = Handshake::device_responder(identity.foundation_identity())?;

        let m1 = read_frame(&mut stream).await?;
        hs.read_message(&m1)?;
        let m2 = hs.write_message()?;
        write_frame(&mut stream, &m2).await?;
        let m3 = read_frame(&mut stream).await?;
        hs.read_message(&m3)?;

        let out = hs.into_session()?;
        // Responder reads the peer's auth first, then sends its own.
        let (session, peer) = auth_exchange(
            &mut stream,
            identity,
            presence,
            publicly_visible,
            transitions,
            out,
            AuthOrder::ReceiveFirst,
            admit,
        )
        .await?;

        Ok(Self {
            _diagnostics: super::diagnostics::ChannelLifetime::new(),
            stream: Some(stream),
            session,
            peer,
            bulk_upload: None,
            io_admission: None,
            sent_frame_bytes: 0,
            connection_permits: Vec::new(),
            host_generation: None,
            small_request_window: false,
            pairing_only: false,
            #[cfg(test)]
            test_frame_observer: None,
        })
    }

    pub(crate) fn retain_connection_permits(
        &mut self,
        permits: Vec<tokio::sync::OwnedSemaphorePermit>,
    ) {
        self.connection_permits = permits.into_iter().map(std::sync::Arc::new).collect();
    }

    pub(crate) fn reception_capacity(
        &self,
    ) -> Vec<std::sync::Arc<tokio::sync::OwnedSemaphorePermit>> {
        self.connection_permits.clone()
    }

    pub(crate) fn supports_small_request_window(&self) -> bool {
        self.small_request_window
    }

    pub(crate) fn set_host_generation(&mut self, generation: u64) {
        self.host_generation = Some(generation);
    }

    pub(crate) fn host_generation(&self) -> Option<u64> {
        self.host_generation
    }

    pub(crate) fn restrict_to_pairing(&mut self) {
        self.pairing_only = true;
    }

    pub(crate) fn pairing_only(&self) -> bool {
        self.pairing_only
    }

    /// The cryptographically authenticated identity of the peer.
    pub fn peer_identity(&self) -> &PublicIdentity {
        self.peer.public_identity()
    }

    /// Session-verified account announcement, when the peer supplied one.
    /// The announcement contains no observed IP address or endpoint freshness.
    pub fn peer_announcement(&self) -> Option<&Announce> {
        self.peer.announcement()
    }

    pub fn peer_publicly_visible(&self) -> bool {
        self.peer.publicly_visible()
    }

    /// Install a host policy gate. Sends hold the shared read gate across the
    /// bounded frame write; reads recheck admission after awaiting peer traffic.
    /// Hosts may capture a policy generation to invalidate old prepared frames.
    pub fn set_io_admission(
        &mut self,
        gate: std::sync::Arc<tokio::sync::RwLock<()>>,
        check: std::sync::Arc<dyn Fn() -> bool + Send + Sync>,
    ) {
        self.io_admission = Some(IoAdmission { gate, check });
    }
    /// Recheck a host-installed admission predicate after an external await.
    pub fn io_admitted(&self) -> bool {
        self.io_admission.as_ref().is_none_or(|a| (a.check)())
    }
    fn stream_mut(&mut self) -> std::io::Result<&mut S> {
        self.stream.as_mut().ok_or_else(retired_stream)
    }

    /// Encrypted application-frame bytes written on this connection, including
    /// the four-byte length prefix. The Noise handshake is excluded.
    pub fn sent_frame_bytes(&self) -> u64 {
        self.sent_frame_bytes
    }

    /// Encrypt and send one application message.
    pub async fn send(&mut self, plaintext: &[u8]) -> Result<(), TransportError> {
        self.send_if(plaintext, |commit| commit()).await
    }

    /// Admit encryption only after any policy wait. A denied operation consumes
    /// no Noise nonce; accepted bounded writes may finish after host revocation.
    pub(crate) async fn send_if(
        &mut self,
        plaintext: &[u8],
        mut authorize: impl FnMut(
            &mut dyn FnMut() -> Result<(), TransportError>,
        ) -> Result<(), TransportError>
        + Send,
    ) -> Result<(), TransportError> {
        self.stream.as_ref().ok_or_else(retired_stream)?;
        if let Some(admission) = self.io_admission.clone() {
            let bytes = tokio::time::timeout(std::time::Duration::from_secs(10), async {
                let _guard = admission.gate.read().await;
                if !(admission.check)() {
                    return Err(TransportError::AdmissionDenied);
                }
                let ct = self.encrypt_if(plaintext, &mut authorize)?;
                write_frame(self.stream_mut()?, &ct).await?;
                Ok(ct.len() as u64 + 4)
            })
            .await
            .map_err(|_| TransportError::Noise("policy-gated send timed out".into()))?;
            let bytes = bytes?;
            self.sent_frame_bytes = self.sent_frame_bytes.saturating_add(bytes);
            super::diagnostics::frame(true, bytes as usize);
            #[cfg(test)]
            self.observe_test_frame(true, plaintext);
            return Ok(());
        }
        let ct = self.encrypt_if(plaintext, &mut authorize)?;
        write_frame(self.stream_mut()?, &ct).await?;
        self.sent_frame_bytes = self.sent_frame_bytes.saturating_add(ct.len() as u64 + 4);
        super::diagnostics::frame(true, ct.len() + 4);
        #[cfg(test)]
        self.observe_test_frame(true, plaintext);
        Ok(())
    }

    fn encrypt_if(
        &mut self,
        plaintext: &[u8],
        authorize: &mut impl FnMut(
            &mut dyn FnMut() -> Result<(), TransportError>,
        ) -> Result<(), TransportError>,
    ) -> Result<Vec<u8>, TransportError> {
        let mut ciphertext = None;
        authorize(&mut || {
            if ciphertext.is_some() {
                return Err(TransportError::AdmissionDenied);
            }
            ciphertext = Some(self.session.encrypt(plaintext)?);
            Ok(())
        })?;
        ciphertext.ok_or(TransportError::AdmissionDenied)
    }

    /// Receive and decrypt one application message.
    pub async fn recv(&mut self) -> Result<Vec<u8>, TransportError> {
        if self.io_admission.as_ref().is_some_and(|a| !(a.check)()) {
            return Err(TransportError::AdmissionDenied);
        }
        let ct = read_frame(self.stream_mut()?).await?;
        if self.io_admission.as_ref().is_some_and(|a| !(a.check)()) {
            return Err(TransportError::AdmissionDenied);
        }
        let plaintext = self.session.decrypt(&ct)?;
        super::diagnostics::frame(false, ct.len() + 4);
        #[cfg(test)]
        self.observe_test_frame(false, &plaintext);
        Ok(plaintext)
    }
}

impl SecureChannel<tokio::net::TcpStream> {
    /// A narrow generic duplex stream can block both peers when they write
    /// before reading. Opt in only on host TCP sockets with bounded frames.
    pub(crate) fn enable_small_request_window(&mut self) {
        self.small_request_window = true;
    }

    /// One bounded body block on a dedicated live transfer. After a partial
    /// operation the caller must retire the connection, never resume framing.
    pub(crate) async fn direct_file_block(
        &mut self,
        block: &mut [u8],
        sending: bool,
    ) -> std::io::Result<()> {
        use tokio::io::AsyncWriteExt;
        if !self.io_admitted() || self.pairing_only() || block.len() > 512 * 1024 {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        if sending {
            self.stream_mut()?.write_all(block).await?;
        } else {
            self.stream_mut()?.read_exact(block).await?;
        }
        if !self.io_admitted() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    /// Read the exact payload length negotiated by the authenticated file protocol.
    pub(crate) async fn read_plain_file_chunk<'a>(
        &mut self,
        receiver: &'a mut super::plain_file::ReceiveFile,
        file: &std::fs::File,
        offset: u64,
        len: usize,
    ) -> Result<&'a [u8], super::plain_file::ReceiveError> {
        use super::plain_file::ReceiveError;
        if !self.io_admitted() {
            return Err(ReceiveError::Channel(TransportError::AdmissionDenied));
        }
        let stream = self
            .stream_mut()
            .map_err(|error| ReceiveError::Channel(error.into()))?;
        let bytes = receiver.receive(stream, file, offset, len).await?;
        if !self.io_admitted() {
            return Err(ReceiveError::Channel(TransportError::AdmissionDenied));
        }
        Ok(bytes)
    }

    /// Send one negotiated file range. Like a Noise frame, this write holds
    /// admission for only one bounded transfer unit.
    pub(crate) async fn send_plain_file_chunk(
        &mut self,
        file: &std::fs::File,
        offset: u64,
        len: usize,
    ) -> Result<(), TransportError> {
        self.send_file_block(
            file,
            offset,
            len,
            std::time::Duration::from_secs(10),
            || Ok(()),
        )
        .await
    }

    /// Recheck the live sender after waiting for the policy gate and before
    /// submitting a bounded native write. Cancellation retires this socket.
    pub(crate) async fn send_file_block(
        &mut self,
        file: &std::fs::File,
        offset: u64,
        len: usize,
        limit: std::time::Duration,
        authorize: impl FnOnce() -> std::io::Result<()> + Send,
    ) -> Result<(), TransportError> {
        if self.pairing_only() {
            return Err(TransportError::AdmissionDenied);
        }
        let admission = self.io_admission.clone();
        tokio::time::timeout(limit, async {
            let _guard = match &admission {
                Some(admission) => Some(admission.gate.read().await),
                None => None,
            };
            if !self.io_admitted() {
                return Err(TransportError::AdmissionDenied);
            }
            authorize()?;
            let stream = self.stream.take().ok_or_else(retired_stream)?;
            #[cfg(windows)]
            let stream = super::plain_file::transmit_file(
                stream,
                file,
                offset,
                len,
                self.reception_capacity(),
            )
            .await?;
            #[cfg(not(windows))]
            let stream = {
                let mut stream = stream;
                send_file_range(&mut stream, file, offset, len).await?;
                stream
            };
            self.stream = Some(stream);
            Ok(())
        })
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "file chunk write"))?
    }

    #[cfg(test)]
    pub(crate) fn tcp_keepalive_enabled(&self) -> bool {
        socket2::SockRef::from(self.stream.as_ref().unwrap())
            .keepalive()
            .unwrap()
    }

    /// Observe inbound bytes without consuming any encrypted frame. Once data
    /// is ready the owner leaves idle state before starting framed reception.
    pub(crate) async fn inbound_frame_ready(&self) -> std::io::Result<()> {
        let mut byte = [0u8; 1];
        self.stream
            .as_ref()
            .ok_or_else(retired_stream)?
            .peek(&mut byte)
            .await
            .map(|_| ())
    }

    pub(crate) fn tcp_local_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.stream
            .as_ref()
            .ok_or_else(retired_stream)?
            .local_addr()
    }

    pub(crate) fn tcp_peer_addr(&self) -> std::io::Result<std::net::SocketAddr> {
        self.stream.as_ref().ok_or_else(retired_stream)?.peer_addr()
    }

    /// A reusable session has no unsolicited bytes. EOF, pending frames and
    pub(crate) fn verified_peer(&self) -> &VerifiedPeer {
        &self.peer
    }

    /// socket errors all require a fresh handshake rather than nonce reuse.
    pub(crate) fn idle_tcp_alive(&self) -> bool {
        let mut byte = [0u8; 1];
        self.stream.as_ref().is_some_and(|stream| {
            matches!(stream.try_read(&mut byte), Err(error) if error.kind() == std::io::ErrorKind::WouldBlock)
        })
    }
}

fn retired_stream() -> std::io::Error {
    std::io::Error::new(
        std::io::ErrorKind::NotConnected,
        "retired native file channel",
    )
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
async fn send_file_range(
    stream: &mut tokio::net::TcpStream,
    file: &std::fs::File,
    mut offset: u64,
    mut len: usize,
) -> std::io::Result<()> {
    while len != 0 {
        let written = stream
            .async_io(tokio::io::Interest::WRITABLE, || {
                super::plain_file::with_staged_file_io(|| {
                    loop {
                        match kernel_send_file_range(stream, file, offset, len) {
                            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {
                                continue;
                            }
                            result => break result,
                        }
                    }
                })
            })
            .await?;
        if written == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        offset += written as u64;
        len -= written;
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn kernel_send_file_range(
    stream: &tokio::net::TcpStream,
    file: &std::fs::File,
    offset: u64,
    len: usize,
) -> std::io::Result<usize> {
    use std::os::fd::AsRawFd as _;
    // Both descriptors remain open throughout the syscall. The offset and
    // count are local. Live transfers read the original file through an open handle.
    #[cfg(target_os = "linux")]
    {
        let mut offset = offset as libc::off_t;
        // SAFETY: the descriptors and offset pointer are valid for this call.
        let result =
            unsafe { libc::sendfile(stream.as_raw_fd(), file.as_raw_fd(), &mut offset, len) };
        if result >= 0 {
            return Ok(result as usize);
        }
    }
    #[cfg(target_os = "macos")]
    {
        let mut written = len as libc::off_t;
        // SAFETY: the descriptors and length pointer are valid. No headers or trailers.
        let result = unsafe {
            libc::sendfile(
                file.as_raw_fd(),
                stream.as_raw_fd(),
                offset as libc::off_t,
                &mut written,
                std::ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            return Ok(written as usize);
        }
        let error = std::io::Error::last_os_error();
        if written > 0
            && matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
            )
        {
            return Ok(written as usize);
        }
        Err(error)
    }
    #[cfg(target_os = "linux")]
    Err(std::io::Error::last_os_error())
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
async fn send_file_range(
    stream: &mut tokio::net::TcpStream,
    file: &std::fs::File,
    offset: u64,
    len: usize,
) -> std::io::Result<()> {
    use tokio::io::AsyncWriteExt as _;
    let mut bytes = vec![0; len];
    super::net::read_file_at(file, offset, &mut bytes)?;
    stream.write_all(&bytes).await
}

/// Whether this side sends or receives its auth message first.
///
/// The initiator sends first and the responder receives first, so the two
/// ends are always in complementary states — neither can block on a read while
/// the other also blocks on a read. Noise tracks send/receive nonce counters
/// independently per direction, so this single shared [`Session`] stays in sync.
enum AuthOrder {
    SendFirst,
    ReceiveFirst,
}

/// Build and encrypt our auth message using the current session state.
fn encrypt_auth(
    session: &mut Session,
    identity: &DeviceIdentity,
    handshake_hash: &[u8; 32],
    presence: Option<&Announce>,
    publicly_visible: bool,
    transitions: &[AccountBindingTransition],
) -> Result<Vec<u8>, TransportError> {
    let bytes = presence_auth::build_with_transitions(
        identity,
        handshake_hash,
        presence,
        publicly_visible,
        transitions,
    )?;
    session.encrypt(&bytes)
}

/// Exchange and verify identity-auth messages over the freshly-established
/// session. Returns the session and the verified peer identity.
#[allow(clippy::too_many_arguments)]
async fn auth_exchange<S, F>(
    stream: &mut S,
    identity: &DeviceIdentity,
    presence: Option<&Announce>,
    publicly_visible: bool,
    transitions: &[AccountBindingTransition],
    out: HandshakeOutput,
    order: AuthOrder,
    admit: F,
) -> Result<(Session, VerifiedPeer), TransportError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: FnOnce(&VerifiedPeer) -> bool,
{
    let HandshakeOutput {
        mut session,
        remote_static,
        handshake_hash,
    } = out;

    let peer = match order {
        AuthOrder::SendFirst => {
            let ct = encrypt_auth(
                &mut session,
                identity,
                &handshake_hash,
                presence,
                publicly_visible,
                transitions,
            )?;
            write_frame(stream, &ct).await?;
            let peer_ct = read_frame(stream).await?;
            verify_peer(&mut session, &peer_ct, &handshake_hash, &remote_static)?
        }
        AuthOrder::ReceiveFirst => {
            let peer_ct = read_frame(stream).await?;
            let peer = verify_peer(&mut session, &peer_ct, &handshake_hash, &remote_static)?;
            if !admit(&peer) {
                return Err(TransportError::AdmissionDenied);
            }
            let ct = encrypt_auth(
                &mut session,
                identity,
                &handshake_hash,
                presence,
                publicly_visible,
                transitions,
            )?;
            write_frame(stream, &ct).await?;
            peer
        }
    };
    Ok((session, peer))
}

fn verify_peer(
    session: &mut Session,
    peer_ct: &[u8],
    handshake_hash: &[u8; 32],
    remote_static: &[u8; 32],
) -> Result<VerifiedPeer, TransportError> {
    let bytes = session.decrypt(peer_ct)?;
    presence_auth::verify(&bytes, handshake_hash, remote_static)
}

#[cfg(test)]
#[path = "admission_tests.rs"]
mod admission_tests;

#[cfg(test)]
#[path = "presence_tests.rs"]
mod presence_tests;

impl<S: AsyncRead + AsyncWrite + Unpin> mesh_blob::session::BlobSession for SecureChannel<S> {
    async fn send(&mut self, frame: &[u8]) -> Result<(), mesh_connect::TransportError> {
        SecureChannel::send(self, frame)
            .await
            .map_err(blob_transport_error)
    }

    async fn recv(&mut self) -> Result<Vec<u8>, mesh_connect::TransportError> {
        SecureChannel::recv(self)
            .await
            .map_err(blob_transport_error)
    }
}

fn blob_transport_error(error: TransportError) -> mesh_connect::TransportError {
    match error {
        TransportError::Io(error) => mesh_connect::TransportError::Io(error),
        error => mesh_connect::TransportError::Io(std::io::Error::other(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;

    #[tokio::test]
    async fn read_frame_distinguishes_boundary_eof_from_truncated_frames() {
        let mut empty = &[][..];
        assert!(matches!(read_frame(&mut empty).await,
            Err(TransportError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof));
        let frame = [0, 0, 0, 3, 10, 11, 12];
        for length in 1..frame.len() {
            let mut truncated = &frame[..length];
            assert!(
                matches!(read_frame(&mut truncated).await,
                Err(TransportError::Io(error)) if error.kind() == std::io::ErrorKind::InvalidData),
                "partial frame of {length} bytes must not be a clean boundary close"
            );
        }
    }

    struct FragmentedFrame<'a> {
        bytes: &'a [u8],
        ending: Option<std::io::ErrorKind>,
    }

    impl AsyncRead for FragmentedFrame<'_> {
        fn poll_read(
            mut self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            output: &mut tokio::io::ReadBuf<'_>,
        ) -> std::task::Poll<std::io::Result<()>> {
            if output.remaining() == 0 {
                return std::task::Poll::Ready(Ok(()));
            }
            if let Some((first, rest)) = self.bytes.split_first() {
                output.put_slice(&[*first]);
                self.bytes = rest;
                std::task::Poll::Ready(Ok(()))
            } else if let Some(kind) = self.ending {
                std::task::Poll::Ready(Err(std::io::Error::new(kind, "frame read failed")))
            } else {
                std::task::Poll::Ready(Ok(()))
            }
        }
    }

    #[tokio::test]
    async fn read_frame_accepts_fragmented_frames_and_preserves_boundaries() {
        let mut source = FragmentedFrame {
            bytes: &[0, 0, 0, 3, 10, 11, 12, 0, 0, 0, 0],
            ending: None,
        };
        assert_eq!(read_frame(&mut source).await.unwrap(), vec![10, 11, 12]);
        assert!(read_frame(&mut source).await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn read_frame_classifies_partial_reset_and_preserves_other_errors() {
        use std::io::ErrorKind;
        for prefix in [&[0][..], &[0, 0, 0, 3][..], &[0, 0, 0, 3, 10][..]] {
            for ending in [ErrorKind::ConnectionReset, ErrorKind::ConnectionAborted] {
                let mut source = FragmentedFrame {
                    bytes: prefix,
                    ending: Some(ending),
                };
                assert!(matches!(read_frame(&mut source).await,
                    Err(TransportError::Io(error)) if error.kind() == ErrorKind::InvalidData));
            }
            let mut source = FragmentedFrame {
                bytes: prefix,
                ending: Some(ErrorKind::PermissionDenied),
            };
            assert!(matches!(read_frame(&mut source).await,
                Err(TransportError::Io(error)) if error.kind() == ErrorKind::PermissionDenied));
        }
        let mut boundary_reset = FragmentedFrame {
            bytes: &[],
            ending: Some(ErrorKind::ConnectionReset),
        };
        assert!(matches!(read_frame(&mut boundary_reset).await,
            Err(TransportError::Io(error)) if error.kind() == ErrorKind::ConnectionReset));
    }

    #[tokio::test]
    async fn channel_handshakes_authenticates_and_exchanges_messages() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let (a_pub, b_pub) = (a.public(), b.public());

        let server = tokio::spawn(async move {
            let mut ch = SecureChannel::accept(server_io, &b).await.expect("accept");
            // Server confirms it is talking to A.
            assert_eq!(ch.peer_identity(), &a_pub);
            let got = ch.recv().await.expect("recv");
            assert_eq!(got, b"ping");
            ch.send(b"pong").await.expect("send");
        });

        let mut ch = SecureChannel::connect(client_io, &a, Some(&b_pub))
            .await
            .expect("connect");
        // Client confirms it is talking to B.
        assert_eq!(ch.peer_identity(), &b_pub);
        assert_eq!(ch.sent_frame_bytes(), 0);
        ch.send(b"ping").await.expect("send");
        assert_eq!(ch.sent_frame_bytes(), 4 + 4 + 16);
        let got = ch.recv().await.expect("recv");
        assert_eq!(got, b"pong");

        server.await.expect("server task");
    }

    #[tokio::test]
    async fn authenticated_talk_channel_carries_sdk_chunk_requests() {
        use mesh_blob::{
            ChunkSource,
            session::{AuthenticatedChunkSource, respond_to_request},
        };

        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let reader = DeviceIdentity::generate();
        let holder = DeviceIdentity::generate();
        let reader_public = reader.public();
        let holder_public = holder.public();
        let object = [7; 32];

        let server = async {
            let mut channel = SecureChannel::accept(server_io, &holder).await.unwrap();
            for _ in 0..2 {
                let request = channel.recv().await.unwrap();
                let reply = respond_to_request(
                    &request,
                    channel.peer_identity(),
                    |peer, id, index, length| {
                        assert_eq!((peer, id, index, length), (&reader_public, object, 0, 2));
                        Some(b"ok".to_vec())
                    },
                    |peer, id, start, count| {
                        assert_eq!((peer, id, start, count), (&reader_public, object, 0, 1));
                        Some(vec![true])
                    },
                )
                .unwrap();
                channel.send(&reply).await.unwrap();
            }
        };
        let client = async {
            let channel = SecureChannel::connect(client_io, &reader, Some(&holder_public))
                .await
                .unwrap();
            let source = AuthenticatedChunkSource::discover(
                object,
                1,
                1,
                channel,
                std::time::Duration::from_secs(2),
            )
            .await
            .unwrap();
            assert_eq!(source.fetch(0, 2).await.unwrap(), b"ok");
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(client, server);
        })
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn connect_rejects_unexpected_peer() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let wrong = DeviceIdentity::generate().public();

        // Responder completes its side normally.
        let server = tokio::spawn(async move {
            let _ = SecureChannel::accept(server_io, &b).await;
        });

        // Initiator expects `wrong` but actually talks to B -> UnexpectedPeer.
        let result = SecureChannel::connect(client_io, &a, Some(&wrong)).await;
        assert!(matches!(result, Err(TransportError::UnexpectedPeer)));
        let _ = server.await;
    }

    #[tokio::test]
    async fn unexpected_peer_never_receives_our_authenticated_identity() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let caller = DeviceIdentity::generate();
        let responder = DeviceIdentity::generate();
        let expected = DeviceIdentity::generate().public();
        let server =
            tokio::spawn(async move { SecureChannel::accept(server_io, &responder).await.is_ok() });
        let _ = SecureChannel::connect(client_io, &caller, Some(&expected)).await;
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(2), server)
                .await
                .expect("server terminates")
                .unwrap(),
            "an unexpected peer must not obtain the caller's authenticated identity"
        );
    }

    #[tokio::test]
    async fn denied_peer_gets_no_responder_identity_or_channel() {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);
        let caller = DeviceIdentity::generate();
        let caller_public = caller.public();
        let responder = DeviceIdentity::generate();
        let responder_public = responder.public();
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let observed = calls.clone();
        let server = tokio::spawn(async move {
            SecureChannel::accept_with_admission(server_io, &responder, |peer| {
                assert_eq!(peer, &caller_public);
                observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                false
            })
            .await
            .is_ok()
        });
        let client = SecureChannel::connect(client_io, &caller, Some(&responder_public)).await;
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(2), server)
                .await
                .expect("denied server terminates")
                .unwrap(),
            "denied peer must not receive a channel"
        );
        assert!(matches!(client, Err(TransportError::Io(_))));
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn read_frame_rejects_oversized_length() {
        let (mut a, mut b) = tokio::io::duplex(64);
        // Write a length prefix far above MAX_FRAME, no body.
        let bogus = (MAX_FRAME as u32 + 1).to_be_bytes();
        a.write_all(&bogus).await.expect("write len");
        a.flush().await.expect("flush");
        let result = read_frame(&mut b).await;
        assert!(matches!(result, Err(TransportError::FrameTooLarge(_))));
    }

    #[tokio::test]
    async fn connect_fails_when_peer_drops_mid_handshake() {
        let (client_io, mut server_io) = tokio::io::duplex(64 * 1024);
        let a = DeviceIdentity::generate();

        let server = tokio::spawn(async move {
            // Read the initiator's first handshake message, then drop the
            // stream — the client's next read must hit EOF, not hang or panic.
            let _ = read_frame(&mut server_io).await;
        });

        let result = SecureChannel::connect(client_io, &a, None).await;
        assert!(matches!(result, Err(TransportError::Io(_))));
        let _ = server.await;
    }
}

#[cfg(all(test, windows))]
mod windows_file_tests {
    use super::*;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::Semaphore;
    use tokio::time::timeout;

    #[tokio::test]
    async fn cancelled_native_send_retires_the_channel_and_returns_capacity() {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let (connected, accepted) = tokio::join!(
            TcpStream::connect(listener.local_addr().unwrap()),
            listener.accept(),
        );
        let connected = connected.unwrap();
        let (accepted, _) = accepted.unwrap();
        socket2::SockRef::from(&connected)
            .set_send_buffer_size(4096)
            .unwrap();
        socket2::SockRef::from(&accepted)
            .set_recv_buffer_size(4096)
            .unwrap();
        let sender_id = DeviceIdentity::generate();
        let receiver_id = DeviceIdentity::generate();
        let (sender, receiver) = timeout(Duration::from_secs(5), async {
            tokio::join!(
                SecureChannel::connect(connected, &sender_id, None),
                SecureChannel::accept(accepted, &receiver_id),
            )
        })
        .await
        .unwrap();
        let mut sender = sender.unwrap();
        let receiver = receiver.unwrap();
        let capacity = Arc::new(Semaphore::new(1));
        sender.retain_connection_permits(vec![capacity.clone().acquire_owned().await.unwrap()]);
        let file = tempfile::tempfile().unwrap();
        let size = 16 * 1024 * 1024;
        file.set_len(size as u64).unwrap();
        let gate = Arc::new(tokio::sync::RwLock::new(()));
        sender.set_io_admission(gate.clone(), Arc::new(|| true));

        {
            let send = sender.send_plain_file_chunk(&file, 0, size);
            tokio::pin!(send);
            tokio::select! {
                result = &mut send => panic!("unread native send completed before cancellation: {result:?}"),
                result = timeout(Duration::from_secs(5), receiver.inbound_frame_ready()) => {
                    result.unwrap().unwrap();
                }
            }
            assert!(
                gate.try_write().is_err(),
                "readable bytes must not release admission during a pending native send"
            );
        }
        drop(gate.try_write().expect("cancelled send releases admission"));

        assert!(!sender.idle_tcp_alive());
        assert!(
            sender
                .send(b"must never follow a partial file")
                .await
                .is_err()
        );
        drop(sender);
        timeout(Duration::from_secs(5), capacity.acquire())
            .await
            .expect("Windows must reap the cancelled native send")
            .unwrap()
            .forget();
    }
}
