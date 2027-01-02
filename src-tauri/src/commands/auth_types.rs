//! Authentication command errors and serialized result models.
//!
//! Command orchestration remains in the parent module.
use super::*;

/// An IPC command error, serialized to the frontend as a tagged `{ kind, message }` object
/// so the UI can branch on the kind (e.g. route an `auth` failure to the login screen, or
/// label a failed message with a meaningful cause) instead of string-matching.
///
/// The `kind` is a stable, granular taxonomy that mirrors what the core can actually
/// distinguish — we only split a failure into a finer kind when the core error variants
/// genuinely tell us the cause; otherwise it stays `internal`. The serialized `kind`
/// strings (hyphenated where the frontend expects it) are:
/// - `peer-unknown`     — recipient/peer not yet discovered / not in roster
/// - `relay-unreachable`— sync transport / post-office / network couldn't carry the op
/// - `crypto`           — seal / ratchet / decrypt / at-rest crypto failure
/// - `auth`             — login / keystore / session authentication
/// - `authorization`    — permission denied
/// - `io`               — file / disk / log I/O failure
/// - `not-started`      — the node runtime isn't running yet
/// - `invalid-input`    — caller-supplied input was rejected
/// - `link-*`           — the core's explicit device-pairing stage/recovery cause
/// - `internal`         — anything not distinguishable as one of the above
/// - `compatibility`    — the peer is known but cannot participate in this protocol yet
#[derive(Debug, serde::Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum CommandError {
    #[serde(rename = "compatibility")]
    Compatibility(String),
    #[serde(rename = "link-no-direct-route")]
    LinkNoDirectRoute(String),
    #[serde(rename = "link-connection")]
    LinkConnection(String),
    #[serde(rename = "link-timeout")]
    LinkTimeout(String),
    #[serde(rename = "link-rejected")]
    LinkRejected(String),
    #[serde(rename = "link-upgrade-required")]
    LinkUpgradeRequired(String),
    #[serde(rename = "link-protocol")]
    LinkProtocol(String),
    #[serde(rename = "link-verification-required")]
    LinkVerificationRequired(String),
    #[serde(rename = "link-verification-invalid")]
    LinkVerificationInvalid(String),
    #[serde(rename = "link-login-changed")]
    LinkLoginChanged(String),
    #[serde(rename = "link-already-local")]
    LinkAlreadyLocal(String),
    #[serde(rename = "link-login-conflict")]
    LinkLoginConflict(String),
    #[serde(rename = "link-sign-in-required")]
    LinkSignInRequired(String),
    #[serde(rename = "peer-unknown")]
    PeerUnknown(String),
    #[serde(rename = "relay-unreachable")]
    RelayUnreachable(String),
    #[serde(rename = "crypto")]
    Crypto(String),
    #[serde(rename = "auth")]
    Auth(String),
    #[serde(rename = "totp-already-enabled")]
    TotpAlreadyEnabled(String),
    #[serde(rename = "enrollment-expired")]
    EnrollmentExpired(String),
    #[serde(rename = "invalid-enrollment-code")]
    InvalidEnrollmentCode(String),
    #[serde(rename = "authentication-required")]
    AuthenticationRequired(String),
    #[serde(rename = "authorization")]
    Authorization(String),
    #[serde(rename = "storage-full")]
    StorageFull(String),
    #[serde(rename = "io")]
    Io(String),
    #[serde(rename = "not-started")]
    NotStarted(String),
    #[serde(rename = "invalid-input")]
    InvalidInput(String),
    #[serde(rename = "history-pending")]
    HistoryPending(String),
    #[serde(rename = "internal")]
    Internal(String),
}

impl CommandError {
    /// The node runtime isn't running yet (no session / pre-login).
    pub fn not_started() -> Self {
        CommandError::NotStarted("node not started".into())
    }

    /// Construct a caller-input rejection. Named `Validation` historically; kept as a
    /// thin constructor so the many call sites read unchanged.
    #[allow(non_snake_case)]
    pub fn Validation(msg: String) -> Self {
        CommandError::InvalidInput(msg)
    }

    /// Construct an authentication failure (login/keystore/session).
    #[allow(non_snake_case)]
    pub fn Authentication(msg: String) -> Self {
        CommandError::Auth(msg)
    }

    /// Construct an operational/internal failure. Named `Service` historically.
    #[allow(non_snake_case)]
    pub fn Service(msg: String) -> Self {
        CommandError::Internal(msg)
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CommandError::Compatibility(msg)
            | CommandError::PeerUnknown(msg)
            | CommandError::LinkNoDirectRoute(msg)
            | CommandError::LinkConnection(msg)
            | CommandError::LinkTimeout(msg)
            | CommandError::LinkRejected(msg)
            | CommandError::LinkUpgradeRequired(msg)
            | CommandError::LinkProtocol(msg)
            | CommandError::LinkVerificationRequired(msg)
            | CommandError::LinkVerificationInvalid(msg)
            | CommandError::LinkLoginChanged(msg)
            | CommandError::LinkAlreadyLocal(msg)
            | CommandError::LinkLoginConflict(msg)
            | CommandError::LinkSignInRequired(msg)
            | CommandError::RelayUnreachable(msg)
            | CommandError::Crypto(msg)
            | CommandError::TotpAlreadyEnabled(msg)
            | CommandError::EnrollmentExpired(msg)
            | CommandError::InvalidEnrollmentCode(msg)
            | CommandError::Auth(msg)
            | CommandError::AuthenticationRequired(msg)
            | CommandError::Authorization(msg)
            | CommandError::StorageFull(msg)
            | CommandError::Io(msg)
            | CommandError::NotStarted(msg)
            | CommandError::InvalidInput(msg)
            | CommandError::HistoryPending(msg)
            | CommandError::Internal(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for CommandError {}

/// A bare string error is an operational/internal failure by default.
impl From<String> for CommandError {
    fn from(msg: String) -> Self {
        CommandError::Internal(msg)
    }
}

impl From<mesh_talk_core::eventlog::LogError> for CommandError {
    fn from(error: mesh_talk_core::eventlog::LogError) -> Self {
        mesh_talk_core::node::NodeError::Log(error).into()
    }
}

/// Map a node operation failure to the finest kind the core can actually distinguish.
/// Sends, file ops, channel ops and pairing all surface as `NodeError`, so this is the
/// single place that drives the user-visible failure reason for those paths.
impl From<mesh_talk_core::node::NodeError> for CommandError {
    fn from(e: mesh_talk_core::node::NodeError) -> Self {
        use mesh_talk_core::dm::DmError;
        use mesh_talk_core::eventlog::LogError;
        use mesh_talk_core::node::NodeError;

        let msg = e.to_string();
        match e {
            NodeError::Linking(error) => {
                use mesh_talk_core::node::LinkingError;
                match error {
                    LinkingError::NoDirectRoute => CommandError::LinkNoDirectRoute(msg),
                    LinkingError::Connection(_) => CommandError::LinkConnection(msg),
                    LinkingError::ResponseTimeout => CommandError::LinkTimeout(msg),
                    LinkingError::Closed => CommandError::LinkRejected(msg),
                    LinkingError::UpgradeRequired => CommandError::LinkUpgradeRequired(msg),
                    LinkingError::InvalidResponse | LinkingError::Protocol(_) => {
                        CommandError::LinkProtocol(msg)
                    }
                }
            }
            NodeError::InvalidInput(_) | NodeError::RequestConflict => {
                CommandError::InvalidInput(msg)
            }
            NodeError::Authorization(_) => CommandError::Authorization(msg),
            // Recipient not yet discovered / not in the roster.
            NodeError::UnknownPeer(_) => CommandError::PeerUnknown(msg),

            // Sealing/opening the payload failed → crypto (Encrypt/Decrypt); a malformed
            // envelope is an internal serialization bug, not a user-visible crypto cause.
            NodeError::Seal(DmError::Encrypt) | NodeError::Seal(DmError::Decrypt) => {
                CommandError::Crypto(msg)
            }
            NodeError::Seal(DmError::Serialization(_)) => CommandError::Internal(msg),

            // The networked sync session failed. SessionError is crate-private in core, so
            // we can't split its variants here — but a sync session is fundamentally a
            // network op, so a failure is overwhelmingly "couldn't reach the relay/peer".
            NodeError::Session(_) | NodeError::CallRouteUnavailable => {
                CommandError::RelayUnreachable(msg)
            }

            // Appending the event locally failed: I/O vs at-rest crypto vs everything else.
            NodeError::Log(LogError::Io(error))
                if error.kind() == std::io::ErrorKind::StorageFull =>
            {
                CommandError::StorageFull(msg)
            }
            NodeError::Log(LogError::Io(_)) | NodeError::Log(LogError::CorruptFile(_)) => {
                CommandError::Io(msg)
            }
            NodeError::Log(LogError::Storage(_))
            | NodeError::Log(LogError::CorruptId)
            | NodeError::Log(LogError::BadSignature) => CommandError::Crypto(msg),
            NodeError::Log(_) => CommandError::Internal(msg),

            // Channel/File carry only a string from the core; we can't reliably split them
            // further, so they stay internal rather than fabricating a distinction.
            NodeError::Channel(message)
                if message.starts_with("account invitation compatibility:") =>
            {
                CommandError::Compatibility(msg)
            }
            NodeError::Channel(_) | NodeError::File(_) => CommandError::Internal(msg),
        }
    }
}

pub type CommandResult<T> = Result<T, CommandError>;

#[derive(Clone, serde::Serialize)]
pub struct UserInfo {
    pub id: String,
    /// The shared account login name, or the legacy local login name.
    pub username: String,
    /// The editable, peer-facing display name (nickname). Equals `username` until changed.
    pub display_name: String,
}

impl From<User> for UserInfo {
    fn from(user: User) -> Self {
        let username = user.login_name().to_owned();
        Self {
            id: user.user_id,
            username,
            display_name: user.display_name,
        }
    }
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedSessionStatus {
    Saved,
    Failed,
    Disabled,
}

#[derive(serde::Serialize)]
pub struct LoginResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub registration_unconfirmed: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub saved_session: Option<SavedSessionStatus>,
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<UserInfo>,
}

#[derive(serde::Serialize)]
pub struct LogoutResult {
    pub success: bool,
}

#[derive(serde::Serialize)]
pub struct RegisterResult {
    pub success: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<UserInfo>,
}

// ---------------------------------------------------------------------------
// Auth commands
