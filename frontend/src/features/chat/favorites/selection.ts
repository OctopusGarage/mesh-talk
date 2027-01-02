import type { ChatMessage, Conversation } from "@/store/conversationModel";
import type { FavoriteSource } from "@/lib/api/messageFavorites";
export const MAX_FAVORITE_MESSAGES = 100;
export function canCollect(message: ChatMessage, now = Date.now()) {
  return (
    !message.announcement &&
    !message.forwarded &&
    !!message.id &&
    message.id !== "0".repeat(64) &&
    !message.protection &&
    !message.pending &&
    !message.failed &&
    !message.metadataPending &&
    !message.recalled &&
    (message.expiresAtMs == null || message.expiresAtMs > now)
  );
}
/** Keep selected snapshots when virtualized rows or older history pages unmount. */
export function toggleSelection(
  selected: ChatMessage[],
  message: ChatMessage,
): ChatMessage[] {
  if (selected.some((item) => item.id === message.id))
    return selected.filter((item) => item.id !== message.id);
  if (!canCollect(message) || selected.length >= MAX_FAVORITE_MESSAGES)
    return selected;
  return [...selected, message];
}
/** Core resolves canonical history order; client click order carries no authority. */
export function selectionSource(
  conversation: Conversation,
  selected: ChatMessage[],
): FavoriteSource {
  if (selected.some((message) => message.protection))
    throw new Error("Protected messages cannot be added to Favorites.");
  return {
    kind: conversation.kind,
    target: conversation.id,
    message_ids: selected.flatMap((message) =>
      message.id ? [message.id] : [],
    ),
  };
}

/** Copy only current, visible text in log order. Never fall back to retained selection snapshots. */
export function copyableSelection(
  selected: readonly ChatMessage[],
  messages: readonly ChatMessage[],
  hidden: (id: string) => boolean,
): ChatMessage[] | null {
  if (!selected.length || selected.length > MAX_FAVORITE_MESSAGES) return null;
  const remaining = new Set(selected.map((m) => m.id));
  const rows: ChatMessage[] = [];
  for (const m of messages) {
    if (!m.id || !remaining.delete(m.id)) continue;
    if (
      !canCollect(m) ||
      hidden(m.id) ||
      !m.text ||
      m.file ||
      m.sticker ||
      m.call
    )
      return null;
    rows.push(m);
    if (!remaining.size) break;
  }
  return rows.length === selected.length ? rows : null;
}
