export type MessageProtection = "click" | "authenticate";
export type AttachmentTransferMode = "encrypted" | "plainTcp";
export type AttachmentPayloadMode = AttachmentTransferMode | "raw";

// TypeScript mirrors of the Rust IPC structs (serde serializes field names as-is,
// so these are snake_case). Keep in sync with src-tauri/src/chat_commands.rs + events.rs.

export interface UserInfo {
  id: string;
  /** The canonical account login name. */
  username: string;
  /** The editable, peer-facing display name (nickname). Equals `username` until changed. */
  display_name: string;
}

export type SavedSessionStatus = "saved" | "failed" | "disabled";

export interface LoginResult {
  registration_unconfirmed?: boolean;
  saved_session?: SavedSessionStatus;
  success: boolean;
  token?: string;
  user?: UserInfo;
}

export interface RegisterResult {
  success: boolean;
  user?: UserInfo;
}

export interface LogoutResult {
  success: boolean;
}

export interface PeerInfo {
  /** Current public presence; absent only with an older desktop backend. */
  online?: boolean;
  user_id: string;
  name: string;
  addr: string;
  post_office: boolean;
  /** Directly discovered LAN route; absent only with an older desktop backend. */
  discovered_on_lan?: boolean;
  /** Known direct application route; transport rechecks connectivity and identity. */
  directly_reachable?: boolean;
  relay_call_available?: boolean;
  account_id: string | null;
}

export interface HistoryFileInfo {
  transfer_mode?: AttachmentPayloadMode;
  image_dimensions?: [number, number];
  file_conv: string; // hex — pass to read_file/save_file
  name: string;
  size: number;
  mime: string;
  media: boolean; // inline media (media button) vs attachment (attach button), by intent
}

export interface CallSummary {
  call_id?: string;
  outgoing: boolean;
  video: boolean;
  outcome: "completed" | "interrupted" | "failed";
  seconds: number | null;
}
export interface HistoryItem {
  call?: CallSummary;
  received_via?: ReceivedVia;
  file_message_aliases?: string[];
  protection?: MessageProtection | null;
  expires_at_ms?: number | null;
  id: string | null; // null when there is no stable event id yet
  from_me: boolean;
  who: string;
  text: string;
  wall_clock: number;
  reply_to: string | null;
  file: HistoryFileInfo | null; // present when this line is a file/media message
  unlimited_recall?: boolean;
  recalled: boolean; // true when recalled → render a placeholder, no content
  recalled_text: string | null; // our own recalled text, for "re-edit" (null otherwise)
  sticker: string | null; // animated-sticker id when this message is a sticker
  forwarded?: {
    title: string;
    messages: Array<{
      sender_id: string;
      sender_name: string;
      wall_clock: number;
      text: string;
      sticker: string | null;
      attachment?: { name: string; mime: string; bytes: number[] } | null;
    }>;
  } | null;
}

export interface ReactionInfo {
  target: string;
  emoji: string;
  count: number;
  from_me: boolean;
}

export interface ReactionSummaryPage {
  items: ReactionInfo[];
  next: string | null;
  pending: boolean;
}

/** Owner-scoped invalidation; null requests a full repair after event-buffer lag. */
export interface ChannelChangedEvent {
  owner: string;
  account_id: string;
  device_id: string;
  channel_id: string | null;
}

export interface ChannelMemberInfo {
  user_id: string;
  name: string;
  account_id?: string | null;
  pending?: boolean;
  replica_enabled?: boolean;
  replica_declared?: boolean;
  /** Local device observation only; remote members do not disclose network cost. */
  file_sharing?: {
    network_cost: "unknown" | "unrestricted" | "restricted";
    paused: boolean;
    override_enabled: boolean;
  };
}

export interface ChannelActivityInfo {
  kind:
    | "created"
    | "joined"
    | "removed"
    | "renamed"
    | "transferred"
    | "left"
    | "accepted";
  actor: string;
  target: string | null;
  wall_clock: number;
}

// Channel membership and native owner-account authority. Legacy owner device IDs
// remain available for compatibility; roster identity never grants management rights.
export type ChannelHistoryPolicy =
  "off" | "last_ten" | "last_three_days" | "last_ten_within_three_days";

export type AccountGroupOperationKind =
  | "text"
  | "sticker"
  | "file"
  | "reaction"
  | "recall"
  | "invite"
  | "accept_invitation"
  | "decline_invitation"
  | "rename"
  | "remove_account"
  | "transfer_ownership"
  | "dissolve"
  | "history_policy"
  | "leave_account";

export type AccountGroupOperationRejection =
  | "not_authorized"
  | "owner_must_transfer"
  | "membership_changed"
  | "original_signer_no_longer_authorized"
  | "invalid_target"
  | "expired"
  | "invalid_payload"
  | "operation_id_conflict"
  | "resource_limit";

export type AccountGroupOperationPhase =
  | {
      kind:
        | "waiting_for_executor"
        | "awaiting_acceptance"
        | "accepted"
        | "executing"
        | "reconciling"
        | "cancellation_requested"
        | "cancelled"
        | "committed";
    }
  | {
      kind: "action_required" | "rejected";
      reason: AccountGroupOperationRejection;
    };

/** Lifecycle metadata only; request content and public event identity stay separate. */
export interface AccountGroupOperationStatus {
  id: string;
  account_id: string;
  group: string;
  kind: AccountGroupOperationKind;
  phase: AccountGroupOperationPhase;
  executions: Array<{
    device_id: string;
    phase: AccountGroupOperationPhase;
    committed_events: string[];
  }>;
  committed_events: string[];
  primary_event: string | null;
  /** Host-owned cleanup choice; absent for older or restored unknown tickets. */
  delete_history?: boolean | null;
  /** Private account cleanup acknowledged for this exact leave operation. */
  history_cleanup_complete?: boolean | null;
}

export type AccountGroupControlRequest =
  | { kind: "rename"; name: string }
  | {
      kind: "invite" | "remove_account" | "transfer_ownership";
      target_account_id: string;
    }
  | { kind: "set_history_policy"; policy: ChannelHistoryPolicy }
  | {
      kind: "accept_invitation" | "decline_invitation" | "dissolve";
    }
  | { kind: "leave_account"; delete_history?: boolean }
  | { kind: "react"; target: string; emoji: string; remove: boolean }
  | { kind: "recall"; target: string };

export interface AccountGroupAccessInfo {
  account_id: string;
  role: "invited" | "member" | "owner" | "left" | "dissolved" | "unknown";
  execution:
    | { kind: "local" }
    | { kind: "via_device"; device_id: string }
    | { kind: "waiting_for_device" }
    | { kind: "requires_upgrade" }
    | { kind: "reconciling" };
}

export interface ChannelMembersInfo {
  /** Absent on older hosts; false means the displayed policy is not yet observed. */
  history_policy_known?: boolean;
  directory_reconciling?: boolean;
  account_access?: AccountGroupAccessInfo | null;
  /** Native authorization for the current certified device/account. */
  can_manage?: boolean;
  owner_account_id?: string | null;
  history_policy: ChannelHistoryPolicy;
  owner: string;
  members: ChannelMemberInfo[];
}

export interface AccountInfo {
  account_id: string;
  /** Native deadline for rechecking a discovered contact with no chat history. */
  contact_expires_at_ms?: number | null;
  device_count: number;
  names: string[];
}

export interface HiddenContact {
  account_id: string;
  name: string;
}

/** Exact-runtime observations of account-personal conversation controls. */
export interface PersonalConversationState {
  conversation: { kind: "account" | "channel"; id: string };
  hidden: boolean;
  history_floor: string | null;
  local_cleanup_complete: boolean;
}

export interface HiddenContactsSnapshot {
  /** Personal contact removals; ordinary presence discovery does not undo them. */
  deleted?: string[];
  owner: string;
  contacts: HiddenContact[];
}

export interface ChannelRecovery {
  phase: "waiting_for_peer" | "catching_up" | "peer_checked";
  checked_at?: number | null;
}
export type TemporaryChat =
  | { mode: "idle"; duration_ms: number; max_lifetime_ms?: number }
  | { mode: "duration"; duration_ms: number }
  | { mode: "until"; at_ms: number };
export interface TemporaryChatInfo {
  fixed_pair?: boolean;
  created_at_ms: number;
  idle_ms: number | null;
  hard_deadline_ms: number | null;
  expires_at_ms: number;
}

export interface ChannelInfo {
  temporary?: TemporaryChatInfo | null;
  temporary_peer?: string | null;
  account_access?: AccountGroupAccessInfo | null;
  /** Historical local membership belonging to an account other than the active one. */
  previous_account?: string | null;
  metadata?: ChannelMetadata | null;
  /** Informational account inventory; never grants membership or management. */
  shared_reference?: boolean;
  legacy_membership?: boolean;
  reference_members_complete?: boolean;
  directory_reconciling?: boolean;
  /** Native authorization; false overrides legacy device ownership. */
  can_manage?: boolean;
  owner_account_id?: string | null;
  recovery?: ChannelRecovery | null;
  channel_id: string;
  name: string;
  member_count: number;
  // Legacy signed owner device user_id. Use can_manage for current account rights.
  owner: string;
  archived?: boolean;
  dissolved?: boolean;
  left?: boolean;
  pending_invite?: boolean;
}

/** Validated shared group content; private photo overrides have a separate owner. */
export interface ChannelMetadataValue {
  revision: string;
  content: string | null;
  author: string;
  authored_at: number;
}
export interface ChannelMetadata {
  /** The bounded authority/history query is incomplete; values are not yet available. */
  query_pending?: boolean;
  /** A publication is known, but its authorized content key is still catching up. */
  cover_pending?: boolean;
  announcement_pending?: boolean;
  cover: ChannelMetadataValue | null;
  announcement: ChannelMetadataValue | null;
  announcement_history: ChannelMetadataValue[];
}

export interface SearchHitInfo {
  is_channel: boolean;
  /** Account binding at search time, retained even if the live device leaves. */
  account_id?: string | null;
  target: string;
  label: string;
  from_me: boolean;
  who: string;
  text: string;
  wall_clock: number;
}

// --- Diagnostics / discovery (src-tauri/src/chat_commands.rs) ---

export interface RelayDiagnostics {
  routes: {
    endpoint: string;
    gateway: boolean;
    cost_basis: boolean;
    cost_ms: number | null;
    authenticated_secs: number | null;
  }[];
  directory: {
    requested: string;
    age_secs: number;
    failure: "invalid" | "unsupported" | "unavailable" | null;
    failures: number;
    retry_secs: number;
    reply_endpoint: string | null;
    reply_age_secs: number | null;
    ignored_gateway: string | null;
  } | null;
  delivery_backoff: boolean;
}

export interface DiagPeerInfo {
  relay?: RelayDiagnostics;
  via_office?: boolean;
  origin_hops?: number | null;
  user_id: string;
  name: string;
  ip: string;
  tcp_port: number;
  via_gateway?: boolean;
  post_office: boolean;
  account_id: string | null;
  last_seen_secs: number;
  routed_latency?: { round_trip_ms: number; age_secs: number } | null;
}

export interface DiagNetworkInfo {
  own_user_id: string;
  own_name: string;
  account_id: string;
  listen_tcp_port: number;
  discovery_port: number;
  multicast_group: string;
  interfaces: string[];
}

// --- Presence (online / last-seen) (src-tauri/src/chat_commands.rs) ---

export interface PresenceEvidence {
  source:
    "local" | "routed" | "directory" | "authenticated" | "unscoped" | "self";
  last_seen_secs: number;
  expires_in_secs: number;
  /** Trusted directory distance from direct registration; absent for legacy relays. */
  origin_hops?: number;
  /** Immediate introducing office, not the member's location or a delivery path. */
  post_office?: {
    endpoint: string;
    user_id?: string;
    name?: string;
  };
  /** Consented registration office, independently verified and expiring. */
  registration_origin?: {
    user_id: string;
    name: string;
    expires_in_secs: number;
  };
}
export interface PresenceDevice {
  user_id: string;
  evidence: PresenceEvidence[];
}
export interface PresenceInfo {
  /** Person has eligible public presence or bounded cross-network tolerance. */
  online: boolean;
  devices?: PresenceDevice[];
  /** Latency-tolerant online observation; present as online with a weak connection. */
  connection_weak?: boolean;
  /** Remaining nonrenewing grace, never fresh Online evidence. */
  reconnect_expires_in_secs?: number;
  /** Host-owned presentation expiry; fresh device evidence remains separate. */
  online_expires_in_secs?: number;
  member_count?: number;
  online_count?: number;
  unbound_member_count?: number;
  member_keys?: string[];
  /** Whole seconds since the most-recently-seen relevant device (null = never seen). */
  last_seen_secs: number | null;
}

/** Accounts, explicit device:<id> legacy identities, and channel count summaries. */
export type PresenceMap = Record<string, PresenceInfo>;

// --- Background-presence settings (src-tauri/src/settings.rs) ---

import type { ChatLayout, NavigationMode, WorkspaceTool } from "./chatLayout";

export type VoiceRelay = "off" | "auto" | "always";

export interface NetworkAssistance {
  enabled: boolean;
  messages: boolean;
  files: boolean;
  metered_files: boolean;
  sharers_only?: boolean;
  receive_messages: boolean;
  receive_files: boolean;
  receive_calls: boolean;
}
export const defaultFeatures = {
  forum: true,
  moments: true,
  status: true,
  drive: true,
  driveSharing: true,
  remoteControl: false,
};
export type OptionalFeatures = typeof defaultFeatures;
export const disabledFeatures: OptionalFeatures = {
  forum: false,
  moments: false,
  drive: false,
  driveSharing: false,
  status: false,
  remoteControl: false,
};
export function readFeatures(
  value?: Partial<OptionalFeatures>,
): OptionalFeatures {
  const features = { ...defaultFeatures, ...value };
  if (!features.drive) features.driveSharing = false;
  return features;
}

export interface RemoteAccessSchedule {
  enabled: boolean;
  workday_start_minutes: number;
  workday_end_minutes: number;
  active_weekdays: [
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
  ];
}

export interface AppSettings extends Partial<ChatLayout> {
  optional_features?: OptionalFeatures;
  /** Account-owned device preferences; never synchronized to linked devices. */
  personal_chat_collapsed?: boolean;
  workspace_navigation?: NavigationMode;
  compact_split_navigation?: boolean;
  workspace_order?: WorkspaceTool[];
  conversation_list_collapsed?: boolean;
  speech_auto_transcribe?: boolean | null;
  speech_language?: string | null;
  speech_shortcut?: string | null;
  draft_translation_shortcut?: string | null;
  screenshot_shortcuts?: import("./screenshotShortcuts").ScreenshotShortcuts;
  /** Closing the window hides it to the tray instead of quitting. */
  minimize_to_tray: boolean;
  /** Native notification on incoming messages when the window isn't focused. */
  notifications: boolean;
  /** Remembered default folder received files save into ("" = always prompt). */
  download_dir: string;
  /** Save credentials for automatic sign-in using this installation’s storage policy. */
  stay_signed_in: boolean;
  /** macOS: verify identity before restoring a saved login; defaults to true. */
  startup_verification: boolean;
  /** The username to auto-login next launch (backend-managed; not set from the UI). */
  last_user: string | null;
  /** Keep chat history for at most this many days (0 = forever); older messages are erased. */
  retention_days: number;
  retention_seconds?: number;
  hidden_through_ms?: number;
  conversation_expiry?: Record<string, number>;
  message_sound?: boolean;
  sound_profile?: "original" | "quiet" | "classic";
  send_sound?: boolean;
  save_sound?: boolean;
  message_tone?: string;
  /** Direct voice/video and group voice. Defaults to true in native settings. */
  calls_enabled: boolean;
  /** Keep the host awake while a remote-access grant is active. */
  keep_awake_remote_access?: boolean;
  /** Restrict remote access to local scheduled hours. */
  remote_access_schedule?: RemoteAccessSchedule;
  /** Best-effort system wake before the next allowed remote-access window. */
  remote_access_wake_enabled?: boolean;
  /** Minutes before the allowed window to request wake. */
  remote_access_wake_lead_minutes?: number;
  voice_relay?: VoiceRelay;
  group_voice_opus?: boolean;
  assistance?: NetworkAssistance;
  peer_mailbox?: {
    helper: string;
    send: boolean;
    receive: boolean;
    correspondents: string[];
    host: boolean;
    clients: string[];
  };
  /** Use an available LAN post-office relay for offline delivery. */
  post_office_enabled: boolean;
  post_office_send_enabled: boolean;
  post_office_receive_enabled: boolean;
  physical_lan_only: boolean;
  discovery_port?: number | null;
  /** Share public presence through an opt-in post-office bridge. */
  bridge_discovery_enabled: boolean;
  /** Opt in to sharing this device's originating post office with directory viewers. */
  origin_sharing_enabled: boolean;
  /** Preferred directly reachable post-office fingerprint; empty selects automatically with eligible alternatives. */
  bridge_hub_id: string;
  call_turn_office?: string;
  alternate_turn_office?: string;
  /** Incoming-call ringtone id (see lib/ringtones.ts). Defaults to "classic". */
  ringtone: string;
  /** Preset name; custom means individual privacy controls differ from a preset. */
  privacy_level: "balanced" | "private" | "strict" | "custom";
  notification_preview: boolean;
  muted_groups?: string[];
  auto_lock_seconds: number;
  lock_when_hidden: boolean;
  confirm_sensitive_copy: boolean;
  clipboard_clear_seconds: number;
}

// --- Environment / About (src-tauri/src/diagnostics.rs) ---

export interface EnvInfo {
  app_version: string;
  data_dir: string;
  logs_dir: string;
  os: string;
  arch: string;
  target: string;
  build_profile: string;
  desktop_ready_ms?: number | null;
  initial_interface_ms?: number | null;
}

export type UpdateChannel = "stable" | "nightly";

export type UpdateInstallPhase = "installing" | "restarting";

export interface UpdateCheck {
  automatic_install?: boolean;
  channel: UpdateChannel;
  current_version: string;
  latest_version: string;
  is_newer: boolean;
  release_url: string;
  notes: string;
  package_name: string | null;
  package_size: number | null;
  estimated_patch_size?: number | null;
  edition: "default";
}

export interface DownloadProgress {
  phase?: "preparing" | "fallback";
  downloaded: number;
  total: number;
}

export interface DownloadedUpdate {
  installable?: boolean;
  path: string;
  file_name: string;
}

// --- Contact trust / safety numbers (src-tauri/src/trust.rs + chat_commands.rs) ---

export interface TrustInfo {
  first_seen_at_ms?: number | null;
  device_changes?: Array<{
    previous_fingerprint: string;
    current_fingerprint: string;
    observed_at_ms: number;
  }>;
  account_id: string;
  /** The fingerprint pinned on first contact (the one to verify out-of-band). */
  first_seen_fingerprint: string;
  verified: boolean;
  /** A known contact's fingerprint changed since first contact — warn loudly. */
  fingerprint_changed: boolean;
  /** False = brand-new contact with no record yet. */
  known: boolean;
}

export interface SafetyNumber {
  grouped: string;
  words: string[];
}

// --- Favorites / pinned contacts (src-tauri/src/favorites.rs) ---

export interface FavoriteInfo {
  /** account_id (or channel_id) the preference is keyed by. */
  id: string;
  /** Pinned contacts sort to the top of the sidebar. */
  pinned: boolean;
  /** A user-set alias that overrides the announced name (null = use announced name). */
  custom_alias: string | null;
  hidden?: boolean;
}

// --- Tauri events (src-tauri/src/events.rs) ---

export interface DmReceivedEvent {
  authored_at?: number;
  received_via?: ReceivedVia;
  protection?: MessageProtection | null;
  /** Logical account message ID, matching history; legacy hosts may omit it. */
  message_id?: string | null;
  /** Account binding verified by the core, independent of roster arrival order. */
  from_account?: string | null;
  from: string;
  from_name: string;
  text: string;
  reply_to: string | null;
}

export interface ReceptionCursor {
  epoch: string;
  sequence: string;
}

export interface ReceptionScope {
  owner: string;
  account_id: string;
  device_id: string;
  runtime_id: string;
}

export interface ReceptionPage<Receipt> {
  scope: ReceptionScope;
  token: string;
  after: ReceptionCursor;
  next: ReceptionCursor;
  through: ReceptionCursor;
  complete: boolean;
  receipts: Receipt[];
}

/** Local first-ingress source; never a complete route or download source. */
export type ReceivedVia = "sender" | "member" | "post_office" | "linked_device";

export type ArrivalKind = "live" | "catch_up" | "history_sync";
export interface ReceptionMetadata {
  received_via?: ReceivedVia;
  expires_at_ms?: number | null;
  event_id?: string;
  authored_at?: number;
  received_at?: number;
  arrival_kind?: ArrivalKind;
  batch_id?: string | null;
  /** Batch control only: never index, reload, or count this as a message. */
  reception_only?: boolean;
  batch_complete?: boolean;
  batch_size?: number;
  own_device?: boolean;
}

export interface ChannelMessageEvent extends ReceptionMetadata {
  protection?: MessageProtection | null;
  channel_id: string;
  channel_name: string;
  from: string;
  text: string;
  reply_to: string | null;
}

/** Content-free notice: read accepted outgoing content through guarded history APIs. */
export interface IntegrationMessageAcceptedEvent {
  owner: string;
  account_id: string;
  destination: { kind: "account" | "channel"; id: string };
}

export interface FileReceivedEvent extends ReceptionMetadata {
  image_dimensions?: [number, number];
  protection?: MessageProtection | null;
  expires_at_ms?: number | null;
  conv: string;
  is_channel: boolean; // emitted by the same installed native app, not over the network
  from: string;
  name: string;
  size: number;
  mime: string;
  file_conv: string;
  media: boolean; // inline media (media button) vs attachment (attach button), by intent
}

export interface FileProgressEvent {
  file_conv: string; // per-file id for saves, optimistic message key for sends
  direction: "prepare" | "send" | "save";
  done: number;
  total: number;
}

export interface OutgoingFileStatus {
  done: number;
  total: number;
  delivered: boolean;
  consent?: "pending" | "accepted" | "declined" | "mixed";
}

export interface GroupAttachmentReceiptPage {
  entries: Array<{
    device_id: string;
    state: "pending" | "accepted" | "declined" | "completed";
    progress?: { done: number; total: number };
  }>;
  next_cursor: string | null;
}

export interface FileStatus {
  receive_space_shortfall?: number;
  transfer_mode?: AttachmentPayloadMode;
  short_custody_deadline_ms?: number;
  short_custody_elapsed?: boolean;
  custody_confirmed?: boolean;
  group_custody_pending?: boolean;
  relay_notice?:
    | "capacityUnavailable"
    | "shortCustodyUnsupported"
    | "plainCustodyUnavailable";
  /** A previously complete local manifest has expired or been removed. */
  unavailable?: boolean;
  file_conv: string;
  done: number;
  total: number;
  ready: boolean;
  consent?: "pending" | "accepted" | "declined" | null;
}

export interface AttachmentReceivePolicy {
  global_auto: boolean;
  video_auto: boolean;
  contact_auto: boolean | null;
  group_auto: boolean | null;
  max_mib: number | null;
}

export interface ProfileReceivedEvent {
  account_id: string;
  avatar: string | null; // data-URL, or null when the peer cleared their avatar
}

export interface CallSignalEvent {
  from: string; // authenticated sender device user_id (bound to the Noise channel)
  payload: string; // opaque signaling JSON (call id, kind, SDP) — see store/calls.ts
}
export interface PrivacySnapshot {
  owner: string;
  version: number;
  invisible: boolean;
  contacts_only?: boolean;
  blocked_accounts?: string[];
  allowed_accounts: {
    id: string;
    name: string;
    source: "Manual" | "Initiated";
  }[];
}

/** Invalidation only. Read snapshots through the authorized IPC adapters. */
export interface NodeStateChangedEvent {
  owner: string;
  account_id: string;
  device_id: string;
  kind:
    | "state"
    | "roster"
    | "delivery"
    | "private_delivery"
    | "files"
    | "documents"
    | "sync_status"
    | "read_receipts";
}

export interface PresenceDelta {
  people: PresenceMap;
  groups?: PresenceMap;
  groups_revision: string;
}

/** Existing pending download metadata; candidates confer no delivery authority. */
export interface PendingStickerSource {
  checksum?: string;
  file_conv: string;
  name: string;
  mime: string;
  size: number;
}
export interface PendingStickerSourcesPage {
  items: PendingStickerSource[];
  /** Continue even when items is empty. Null ends this traversal. */
  next_cursor: string | null;
}

/** Identity returned by queries admitted to a specific desktop runtime. */
export interface NodeIdentity {
  owner: string;
  device_id: string;
  account_id: string;
  display_name?: string;
  history_revision?: number;
  supports_push_state?: boolean;
  supports_bounded_delivery?: boolean;
  runtime_id?: string | null;
}

/** Authorized source identity accompanying a single roster observation. */
export interface RosterObservation {
  identity: NodeIdentity;
  peers: PeerInfo[];
  people: PresenceMap;
}
