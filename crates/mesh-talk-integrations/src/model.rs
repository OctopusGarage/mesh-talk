//! Transport-independent commands and safe errors.
use mesh_talk_core::eventlog::event::{ConversationId, EventId};
use mesh_talk_core::node::{MessageDestination, NodeError};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

pub(crate) const STORAGE_RECOVERY: &str = "Local operation failed. For a send, query get_send_result with the original key before retrying.";

pub const MAX_TEXT_BYTES: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationError {
    pub code: String,
    pub message: String,
    pub retryable: bool,
}
impl IntegrationError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            retryable: false,
        }
    }
}
impl std::fmt::Display for IntegrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for IntegrationError {}
impl From<std::io::Error> for IntegrationError {
    fn from(_: std::io::Error) -> Self {
        Self::new("IO_ERROR", "Local integration I/O failed")
    }
}
impl From<NodeError> for IntegrationError {
    fn from(error: NodeError) -> Self {
        match error {
            NodeError::Authorization(_) => Self::new(
                "SCOPE_DENIED",
                "The current grant or host session does not allow this operation",
            ),
            NodeError::UnknownPeer(_) | NodeError::CallRouteUnavailable => {
                Self::new("DESTINATION_UNAVAILABLE", "Destination unavailable")
            }
            NodeError::RequestConflict => Self::new(
                "IDEMPOTENCY_CONFLICT",
                "This retry key was already used for different content",
            ),
            NodeError::InvalidInput(_) => Self::new(
                "INVALID_INPUT",
                "The message does not satisfy messaging limits",
            ),
            NodeError::Channel(_) => Self::new(
                "DESTINATION_UNAVAILABLE",
                "Channel unavailable or invitation not accepted",
            ),
            NodeError::Log(_)
            | NodeError::Session(_)
            | NodeError::File(_)
            | NodeError::Linking(_)
            | NodeError::Seal(_) => Self::new("STORAGE_FAILURE", STORAGE_RECOVERY),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Destination {
    Account { id: String },
    Channel { id: String },
}
impl Destination {
    pub fn validate(&self) -> Result<(), IntegrationError> {
        self.core().map(|_| ())
    }
    pub fn core(&self) -> Result<MessageDestination, IntegrationError> {
        let invalid = || {
            IntegrationError::new(
                "INVALID_INPUT",
                "Use a full lowercase destination fingerprint",
            )
        };
        match self {
            Self::Account { id } if exact_hex(id, 32) => {
                Ok(MessageDestination::Account(id.clone()))
            }
            Self::Channel { id } => decode_id(id)
                .map(|bytes| MessageDestination::Channel(ConversationId::new(bytes)))
                .map_err(|_| invalid()),
            Self::Account { .. } => Err(invalid()),
        }
    }
}
pub(crate) fn exact_hex(value: &str, length: usize) -> bool {
    value.len() == length
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn decode_id(value: &str) -> Result<[u8; 32], IntegrationError> {
    if !exact_hex(value, 64) {
        return Err(IntegrationError::new(
            "INVALID_INPUT",
            "Use a full lowercase event fingerprint",
        ));
    }
    let mut out = [0; 32];
    hex::decode_to_slice(value, &mut out)
        .map_err(|_| IntegrationError::new("INVALID_INPUT", "Invalid fingerprint"))?;
    Ok(out)
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SendMessage {
    /// Destination with a full hexadecimal account or channel identifier.
    pub destination: Destination,
    /// Plain text message to send. This action has an external effect.
    pub text: String,
    /// Optional event identifier being replied to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    /// Optional absolute message expiry, in Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// Unique logical request key. Reuse exactly this key and payload on retry.
    pub idempotency_key: String,
}
/// The retry receipt query shared by all integration adapters.
#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusRequest {
    /// Logical request key previously used by this integration client.
    pub idempotency_key: String,
}

pub(crate) fn validate_retry_key(key: &str) -> Result<(), IntegrationError> {
    if key.is_empty() || key.len() > 256 || key.chars().any(char::is_control) {
        return Err(IntegrationError::new(
            "INVALID_INPUT",
            "Retry key must contain 1–256 bytes without control characters",
        ));
    }
    Ok(())
}

impl SendMessage {
    pub fn validate(&self) -> Result<(), IntegrationError> {
        self.validated_target().map(|_| ())
    }
    pub(crate) fn validated_target(
        &self,
    ) -> Result<(MessageDestination, Option<EventId>), IntegrationError> {
        let destination = self.destination.core()?;
        if self.text.len() > MAX_TEXT_BYTES {
            return Err(IntegrationError::new(
                "PAYLOAD_TOO_LARGE",
                "Message text exceeds 8192 UTF-8 bytes",
            ));
        }
        if self.text.trim().is_empty() {
            return Err(IntegrationError::new(
                "INVALID_INPUT",
                "Nonblank text is required",
            ));
        }
        validate_retry_key(&self.idempotency_key)?;
        Ok((destination, self.reply()?))
    }
    pub fn reply(&self) -> Result<Option<EventId>, IntegrationError> {
        self.reply_to
            .as_deref()
            .map(|id| decode_id(id).map(EventId::new))
            .transpose()
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GrantSpec {
    pub client_id: String,
    pub destinations: Vec<Destination>,
    #[serde(default)]
    pub describe: bool,
    pub expires_at_ms: u64,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn destination_requires_exact_typed_lowercase_fingerprint() {
        let account = Destination::Account {
            id: "ab".repeat(16),
        };
        assert!(account.validate().is_ok());
        assert!(
            Destination::Channel {
                id: "cd".repeat(32)
            }
            .validate()
            .is_ok()
        );
        assert!(
            Destination::Account { id: "ab".repeat(4) }
                .validate()
                .is_err()
        );
        assert!(
            Destination::Channel {
                id: "CD".repeat(32)
            }
            .validate()
            .is_err()
        );
    }
    #[test]
    fn send_rejects_blank_content_and_missing_retry_key() {
        let mut request = SendMessage {
            destination: Destination::Account {
                id: "ab".repeat(16),
            },
            text: "Build finished".into(),
            reply_to: None,
            expires_at_ms: None,
            idempotency_key: "build:1".into(),
        };
        assert!(request.validate().is_ok());
        request.text = " \n ".into();
        assert_eq!(request.validate().unwrap_err().code, "INVALID_INPUT");
        request.text = "ok".into();
        request.idempotency_key.clear();
        assert!(request.validate().is_err());
    }
    #[test]
    fn send_rejects_oversized_utf8_and_unknown_json_fields() {
        let value = serde_json::json!({"destination":{"kind":"account","id":"ab".repeat(16)},"text":"ok","idempotency_key":"one","author":"someone else"});
        assert!(serde_json::from_value::<SendMessage>(value).is_err());
        let request = SendMessage {
            destination: Destination::Account {
                id: "ab".repeat(16),
            },
            text: "界".repeat(3000),
            reply_to: None,
            expires_at_ms: None,
            idempotency_key: "build:1".into(),
        };
        assert_eq!(request.validate().unwrap_err().code, "PAYLOAD_TOO_LARGE");
    }
}
