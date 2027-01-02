//! The node: the explicit app context that wires identity, discovery, transport, the
//! event log, and DM/group crypto into a runnable peer.
//!
//! The submodules are crate-internal implementation detail; the crate's public SDK
//! surface is exactly the curated re-export block below. Keeping the modules
//! `pub(crate)` (rather than `pub`) means an external consumer's semver contract is the
//! re-exports, not every internal type.

mod browser_access;
mod catalog;
mod content;
mod content_flights;
mod direct_service;
mod feature_registry;
mod resource_access;
pub use resource_access::{DriveReader, ForumReader, MomentsReader, ResourceSubscription};
mod service_router;
pub use browser_access::{BrowserAccess, LanOfficeDirectory};
mod peer_mailbox;
mod public_mailbox;
pub use mesh_talk_protocol::forum::{
    MAX_IMAGE_BYTES as FORUM_MAX_IMAGE_BYTES, MAX_IMAGES as FORUM_MAX_IMAGES,
};
pub use peer_mailbox::PeerMailboxPolicy;
mod enrollment;
pub use enrollment::{DeviceEnrollment, EnrolledDevice, EnrollmentReceipt, EnrollmentSource};
mod account_access;
mod account_group;
pub use account_access::{
    AccountAccessSnapshot, AccountAccessSyncFailure, AccountAccessSyncPhase,
    AccountAccessSyncStatus,
};
pub use account_group::{
    AccountGroupAccess, AccountGroupExecution, AccountGroupOperation,
    AccountGroupOperationExecution, AccountGroupOperationId, AccountGroupOperationKind,
    AccountGroupOperationPhase, AccountGroupOperationQuery, AccountGroupOperationRejection,
    AccountGroupOperationStatus, AccountGroupRole, AccountGroupSource, AccountGroupStickerInput,
    AccountGroupTextInput, AuthorityExpectation, MembershipLifetime, PreparedAccountGroupMessage,
};
pub(crate) mod account_devices;
mod account_documents;
#[cfg(test)]
pub(crate) mod account_file_proofs;
mod account_file_repository;
pub(crate) mod account_preferences;
mod account_profile;
mod account_session;
pub(crate) mod file_message_identity;
pub use account_documents::{
    AccountDocument, AccountDocumentDomain, AccountDocumentKey, AccountDocumentMeta,
    AccountDocumentPage, CallOutcome, CallSummary, ConversationPersonalState, DeviceDirectory,
    DeviceInfo, DocumentConversation, DocumentVersion, GroupInventoryMember,
    GroupInventoryReference,
};
pub(crate) mod account_suppression;
pub(crate) mod account_sync;
pub(crate) mod account_sync_policy;
pub(crate) mod account_sync_wire;
mod account_transition_adoption;
mod account_transition_runtime;
mod account_transition_store;
pub(crate) mod attachment_consent;
mod bridge_client;
pub use bridge_client::RelayDiagnostics;
pub(crate) mod bridge_directory;
pub(crate) mod call;
pub(crate) mod channel;
pub(crate) mod channel_account_authority;
mod channel_account_bootstrap;
mod channel_account_controls;
mod channel_account_maintenance;
pub(crate) mod channel_custody;
mod channel_projection_cache;
pub(crate) mod channel_senders;
pub(crate) mod channels;
pub(crate) mod conversation;
mod delivery_observation;
pub(crate) mod delivery_receipt;
mod delivery_replay;
mod delivery_retry;
mod delivery_runtime;
#[cfg(test)]
mod delivery_runtime_tests;
pub(crate) mod delivery_store;
pub mod direct_file;
pub use delivery_store::REQUEST_RETRY_WINDOW_DAYS;
pub(crate) mod discovery_origin;
pub(crate) mod dm;
pub(crate) mod dm_envelope;
pub(crate) mod dm_ratchet;
pub(crate) mod drive;
pub(crate) mod expiry_policy;
pub use drive::{DriveAction, DriveEntry, DrivePage, DriveSource, ReplicaAction};
pub(crate) mod favorites;
mod forum;
pub use forum::discussions::{DiscussionSession, DiscussionTurn};
mod forum_catalog;
mod forum_local;
pub use forum_store::moments::{Moment, MomentBody};
mod forum_saved_sync;
mod forum_store;
pub use forum_store::ForumSharingScope;
pub use forum_store::NearbyConflict;
pub use forum_store::discussion::{
    DiscussionChoices, DiscussionComment, DiscussionIntent, DiscussionPage, DiscussionParent,
    DiscussionSnapshot, DiscussionState, PostSelection, RelayChange, RelayEntry, Retention,
    SelectiveItem, SelectiveSnapshot,
};
pub use mesh_talk_protocol::forum::discussion;
mod forwarding;
pub use forum_local::{NearbyEntry, NearbyFavorite, NearbyPost, NearbyWorkspace};
pub(crate) mod relay_call;
pub use forwarding::{
    ForwardBatch, ForwardInspection, ForwardItem, ForwardRequest, ForwardResult, ForwardTarget,
};
mod file_completion;
mod file_consent;
mod file_consent_store;
#[cfg(test)]
mod file_consent_tests;
pub(crate) mod filebook;
pub(crate) mod files;
#[cfg(test)]
mod group_chain_tests;
mod group_file_delivery;
#[cfg(test)]
mod group_file_delivery_tests;
mod group_metadata;
mod join_history;
pub use group_metadata::{ChannelMetadata, ChannelMetadataValue};
pub(crate) mod lifecycle;
pub(crate) mod linking;
pub(crate) mod media_store;
pub(crate) mod message;
mod message_actions;
pub(crate) mod name_directory;
mod network_cost;
pub use network_cost::{AssistanceStatus, GroupFileSharingStatus, NetworkAssistance, NetworkCost};
mod host_reception;
pub(crate) mod node;
mod opaque_receive_cache;
mod opaque_relay;
pub(crate) mod pairing;
mod participant_runtime;
#[cfg(test)]
mod participant_runtime_tests;
pub(crate) mod peer_directory;
pub(crate) mod postbox;
pub(crate) mod privacy;
pub(crate) mod privacy_routes;
mod privacy_routing;
pub(crate) mod privacy_runtime;
pub(crate) mod privacy_sync;
pub(crate) mod profile;
pub(crate) mod profile_io;
mod profile_receive_work;
pub(crate) mod profile_store;
pub(crate) mod queries;
pub(crate) mod ratchet_sessions;
pub(crate) mod raw_receive_store;
mod raw_source_store;
pub(crate) mod reaction;
mod reaction_store;
pub(crate) mod reactions;
pub(crate) mod recall;
mod temporary;
pub use recall::policy::{RecallDecision, RecallPolicy};
pub use temporary::{TemporaryChat, TemporaryChatInfo};
mod receive_waits;
pub(crate) mod received_log;
pub(crate) mod recovered_sent_ids;
pub(crate) mod recovery;
mod relay_policy;
mod route_timing;
pub(crate) mod runtime;
mod runtime_delivery;
mod work_observation;
pub use host_reception::{
    CurrentProfilePage, HostReception, HostReceptionPage, ReceptionConsumer, ReceptionCursor,
    ReceptionLimit,
};
mod runtime_startup;
mod runtime_work;
pub use runtime_startup::{RuntimeStartup, StartupCompletion};
pub(crate) mod received_store;
pub(crate) mod reception_effects;
pub use reception_effects::ReceivedVia;
mod search;
pub(crate) mod sent_store;
pub(crate) mod sentlog;
pub(crate) mod serving;
pub(crate) mod session;
mod session_pool;
mod sticker_media;
#[cfg(test)]
mod sticker_media_tests;
#[cfg(test)]
mod test_support;
pub(crate) mod transcript_repository;
pub(crate) mod transport;
mod ui_state;
#[cfg(test)]
mod unrestricted_messages_tests;
pub(crate) mod wire;

pub use crate::discovery::service::spawn_discovery;
pub use crate::transport::net::{
    DEFAULT_DISCOVERY_PORT, DISCOVERY_MULTICAST_GROUP, bind_dual_stack_listener, discovery_socket,
    ipv4_interface_addrs,
};
pub use account_devices::AccountDevice;
pub use account_preferences::AccountPreference;
pub use account_sync::{DeviceSyncStatus, SyncPhase};
pub use account_sync_policy::{DeviceLabel, DeviceSyncPolicy, SyncCategory};
pub use attachment_consent::ReceiveDecision;
pub use call::{
    CallSignal, ConferenceGrants, ConferenceHost, ConferenceMode, ConferenceScope,
    MeetingMediaGrant, ReceivedCallSignal,
};
pub use channel::checkpoint::activity::{
    ChannelActivityCursor, ChannelActivityPage, ChannelActivityPageLimit,
};
pub use channel::{ChannelActivity, ReceivedChannelMessage};
pub use delivery_observation::{
    DeliveryCustody, DeliveryObservation, DeliveryObservationKind, DeliveryRecoveryReason,
};
pub use delivery_store::{DeliveryStatus, DeliveryTiming};
pub use discovery_origin::{OriginConsent, RegistrationOrigin};
pub use dm_envelope::{DmEnvelope, DmRoute, ReactionEnvelope, RecallEnvelope};
pub use dm_ratchet::DmRatchet;
pub use filebook::{FileBook, ReceivedFile};
pub use files::{
    AttachmentCardStatus, AttachmentRelayNotice, FileProgress, ManualExportDestination,
    ManualExportSource, OutgoingFileProgress,
};
pub use group_file_delivery::{GroupAttachmentReceipt, GroupAttachmentReceipts};
pub use linking::LinkingError;
pub use message::{
    ForwardedAttachmentSnapshot, ForwardedCollection, ForwardedMessageSnapshot, MessageBody,
    MessageProtection,
};
pub use node::{
    BoundedNodeOpenRequest, ChannelSummary, FileHistoryInfo, HistoryEntry, LinkedAccount, Node,
    NodeError, NodeOpenRequest, OptionalFeature, ReceivedDm, ReceivedProfile, SearchHit,
};
pub use pairing::{BackfillRecord, PairingCode, PairingRequest, PairingResponse};
pub use participant_runtime::{
    ParticipantConfig, ParticipantRuntime, ParticipantWork, PreparedParticipant,
};
pub use postbox::{
    elected_post_office, run_bridge_relay_accept_loop,
    run_federated_relay_accept_loop_with_directory, run_network_relay_accept_loop_with_directory,
    run_relay_accept_loop,
};
pub use privacy::{AllowedAccount, PermissionSource, PrivacyPolicy, PrivacySnapshot};
pub use privacy_runtime::AccountBindingChange;
pub use profile::{MAX_AVATAR_BYTES, MAX_PUBLISHED_AVATAR_BYTES, ProfilePayload};
pub use ratchet_sessions::RatchetSessions;
pub use reaction::ReactionPayload;
#[cfg(test)]
pub use reaction::{ReactionView, aggregate};
pub use reactions::{ReactionSummary, ReactionSummaryPage};
pub use received_log::{ReceivedEntry, ReceivedLog};
pub use runtime::{
    NodeRuntime, RetiredNode, RuntimeConfig, RuntimeError, RuntimeEvents, RuntimeIdentity,
    RuntimeNetworkOptions,
};
pub use search::{RecentSearchResults, ReferencedSearchHit, SearchContext, SearchReference};
pub use session::request_round;
pub use ui_state::DesktopUiRevisions;

mod outgoing_message;
pub use outgoing_message::{MessageAcceptance, MessageDestination, OutgoingMessageRequest};
mod timeline;

pub use channels::ChannelRecovery;

mod trust_card;
pub use trust_card::{Introduction, TimestampWitness, TrustCard};

mod account_profile_data;
pub use account_profile_data::AccountProfile;
pub use account_profile_data::indexed::status::StatusText;

mod account_profile_io;
mod current_profile_page;

pub use favorites::{
    FavoriteFile, FavoriteInspection, FavoriteMessage, FavoriteMetadata, FavoriteSource,
    FavoriteStorage, LanReviewText, MessageFavorite, MessageFavoriteList,
};

mod remote_history;
pub use remote_history::{RemoteHistoryPage, RemoteHistoryStatus};
