import type { ChannelInfo } from "@/lib/types";
import type { SendFailReason } from "@/lib/error";

export type ConvKind = "account" | "channel";

export interface Conversation {
  kind: ConvKind;
  id: string; // Kind-dependent account/channel ID; not a raw protocol ConversationId.
  name: string;
}

export function isChannelInvitation(
  channel:
    | Partial<
        Pick<
          ChannelInfo,
          "previous_account" | "account_access" | "pending_invite"
        >
      >
    | null
    | undefined,
): boolean {
  if (!channel || channel.previous_account) return false;
  if (channel.account_access !== undefined)
    return channel.account_access?.role === "invited";
  return channel.pending_invite === true;
}

export type SearchTarget =
  | {
      reference: import("@/lib/api/chat").SearchReference;
      /** Read-only context presentation, separate from canonical history and unread evidence. */
      context: ChatMessage[];
    }
  | {
      wallClock: number;
      text: string;
      fromMe: boolean;
    };

export interface ChatMessage {
  call?: import("@/lib/types").CallSummary;
  /** Group publication presentation; never an ordinary message or delivery receipt. */
  announcement?: import("@/lib/types").ChannelMetadataValue;
  fileMessageAliases?: string[];
  protection?: import("@/lib/types").MessageProtection | null;
  /** Authenticated absolute send-time deadline; null/absent means keep. */
  expiresAtMs?: number | null;
  custodyAt?: number;
  deliveryTiming?: { confirmed_at: number; receipt_received_at: number };
  receivedAt?: number;
  receivedVia?: import("@/lib/types").ReceivedVia;
  arrivalKind?: import("@/lib/types").ArrivalKind;
  delivery?: "awaiting" | "delivered";
  peerMailbox?: import("@/lib/api/chat").PeerMailboxDetail;
  deliveryCustody?: import("@/lib/api/chat").DeliveryCustody;
  /** Local runtime fact sampled at a monotonic response boundary; never persisted. */
  deliveryObservation?: {
    kind: "attempting" | "retry_scheduled";
    ageMs: number;
    sampledAt: number;
    reason?: "post_office_disabled" | "no_known_route" | "attempt_timed_out";
  };
  replicas?: number;
  postOfficeCopies?: number;
  metadataPending?: boolean;
  /** An outgoing group event appeared before its operation could be identified. */
  awaitingFileIdentity?: boolean;
  id: string | null; // hex EventId; null while pending
  fromMe: boolean;
  who: string;
  text: string;
  wallClock: number;
  replyTo: string | null;
  pending?: boolean;
  failed?: boolean; // a send that errored — kept visible (not silently dropped)
  failReason?: SendFailReason; // coarse, frontend-derived cause (drives the label + help)
  clientId?: string; // stable id for an optimistic bubble (survives a concurrent reload)
  unlimitedRecall?: boolean;
  recalled?: boolean; // true when recalled → render a placeholder, no content
  recalledText?: string | null; // our own recalled text, for "re-edit"
  sticker?: string | null; // animated-sticker id when this message is a sticker
  forwarded?: import("@/lib/types").HistoryItem["forwarded"];
  file?: {
    transferMode?: import("@/lib/types").AttachmentPayloadMode;
    imageDimensions?: [number, number];
    name: string;
    size: number;
    mime: string;
    fileConv: string;
    media: boolean;
  } | null;
}

export type SendPayload =
  | {
      kind: "text";
      protection?: import("@/lib/types").MessageProtection | null;
      text: string;
      replyTo: string | null;
      expiresAtMs?: number | null;
    }
  | {
      kind: "sticker";
      stickerId: string;
      fallback: string;
      expiresAtMs?: number | null;
    }
  | {
      kind: "file";
      path: string;
      /** Device-local source geometry prepared before optimistic publication. */
      imageDimensions?: [number, number];
      media: boolean;
      /** Selected sticker bytes retain their display metadata before manifest hydration. */
      stickerMedia?: { name: string; size: number; mime: string };
      transferMode?: import("@/lib/types").AttachmentTransferMode;
      expiresAtMs?: number | null;
      protection?: import("@/lib/types").MessageProtection | null;
    };
export interface SendIntent {
  /** Logical account operation ID, distinct from the eventual public EventId. */
  operationId?: string;
  conversation: Conversation;
  payload: SendPayload;
  message: ChatMessage;
  /** Consumed only on durable acceptance, including a later retry. */
  onAccepted?: () => void;
  /** Exact deletion protection owned by the bounded intent, never by an LRU scope. */
  deletedIds?: string[];
  /** Capacity fallback: accepted messages need canonical history, never an overlay. */
  acceptanceHistoryOnly?: boolean;
}
