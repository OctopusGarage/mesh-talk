import { useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  captureChatOwnership,
  convKey,
  useChat,
  type ChatMessage,
} from "@/store/chat";
import { openReplySource } from "./replyNavigation";

export function useConversationNavigation(
  key: string,
  conversationScope: string,
  messages: readonly ChatMessage[],
  viewport: { jumpToMessage(id: string): boolean },
) {
  const navigationRequests = useRef({ reply: 0, unread: 0 });
  const [replyNavigation, setReplyNavigation] = useState<{
    key: string;
    id: string | null;
    unavailable: boolean;
  } | null>(null);
  const navigateReply = async (id: string) => {
    const request = ++navigationRequests.current.reply;
    setReplyNavigation({ key, id, unavailable: false });
    const result = await openReplySource(
      id,
      viewport.jumpToMessage,
      () => navigationRequests.current.reply === request,
    );
    if (navigationRequests.current.reply !== request) return;
    setReplyNavigation({
      key,
      id: null,
      unavailable: result === "unavailable",
    });
  };

  const [unreadNavigation, setUnreadNavigation] = useState<{
    scope: string;
    id: string;
  } | null>(null);
  const [unavailableUnread, setUnavailableUnread] = useState<string | null>(
    null,
  );
  useLayoutEffect(() => {
    const requests = navigationRequests.current;
    setReplyNavigation(null);
    setUnavailableUnread(null);
    setUnreadNavigation(null);
    return () => {
      requests.reply++;
      requests.unread++;
    };
  }, [conversationScope]);
  useEffect(() => {
    if (
      unreadNavigation?.scope === conversationScope &&
      viewport.jumpToMessage(unreadNavigation.id)
    )
      setUnreadNavigation(null);
  }, [conversationScope, messages, unreadNavigation, viewport]);
  const navigateUnread = async (id: string) => {
    const request = ++navigationRequests.current.unread;
    const lease = captureChatOwnership();
    setUnreadNavigation(null);
    setUnavailableUnread(null);
    if (viewport.jumpToMessage(id)) return;
    const found = await useChat.getState().revealUnread(key, id);
    const current = useChat.getState().active;
    if (
      !current ||
      convKey(current) !== key ||
      !lease.current() ||
      navigationRequests.current.unread !== request
    )
      return;
    if (found) setUnreadNavigation({ scope: conversationScope, id });
    else setUnavailableUnread(id);
  };

  return {
    navigateReply,
    navigateUnread,
    replyNavigation,
    unavailableUnread,
    clearUnavailableUnread: () => setUnavailableUnread(null),
  };
}
