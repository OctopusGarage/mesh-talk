import { createContext, useContext } from "react";
import type { FollowUp } from "@/lib/api/followUps";
import type { ChatMessage, Conversation } from "@/store/conversationModel";
import { isTemporaryId } from "./temporaryLifetime";

export const markerKey = (r: FollowUp) =>
  [r.kind, r.target, r.message_id].join(":");

export type FollowUpSession = {
  items: FollowUp[] | null;
  keys: Set<string>;
  busy: boolean;
  failed: boolean;
  retry: () => void;
  change: (reference: FollowUp, flagged: boolean, canUndo?: boolean) => void;
};
export const FollowUpContext = createContext<FollowUpSession | null>(null);
export const useFollowUps = () => useContext(FollowUpContext);

export function useMessageFlag(
  conversation: Conversation | null,
  message: ChatMessage,
  hidden: boolean,
) {
  const session = useFollowUps();
  if (
    !session?.items ||
    !conversation ||
    !message.id ||
    message.id === "0".repeat(64) ||
    hidden ||
    message.protection ||
    message.announcement ||
    message.call ||
    message.pending ||
    message.failed ||
    message.metadataPending ||
    message.awaitingFileIdentity ||
    message.recalled ||
    (message.expiresAtMs != null && message.expiresAtMs <= Date.now()) ||
    (conversation.kind === "channel" && isTemporaryId(conversation.id))
  )
    return;
  const reference = {
    kind: conversation.kind,
    target: conversation.id,
    message_id: message.id,
  };
  const flagged = session.keys.has(markerKey(reference));
  return {
    flagged,
    busy: session.busy,
    toggle: () => session.change(reference, !flagged),
  };
}
