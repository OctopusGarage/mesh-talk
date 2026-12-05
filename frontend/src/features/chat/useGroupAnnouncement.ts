import { useEffect, useSyncExternalStore } from "react";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import {
  announcementSeen,
  loadAnnouncementSeen,
  dismissAnnouncement,
  subscribeAnnouncementSeen,
} from "@/lib/groupAnnouncements";
import { captureRuntimeOwner } from "@/store/ownership";
import { errorMessage } from "@/lib/error";
import { useTranslation } from "react-i18next";
import { displayIdentity } from "@/lib/displayIdentity";

/** Reuse ordinary account labels and private aliases without displaying a raw key. */
export function useAnnouncementAuthor(author: string | null | undefined) {
  const ownName = useAuth(
    (s) => s.user?.display_name || s.user?.username || "",
  );
  return useChat((s) => {
    if (!author) return "";
    if (author === s.myAccountId) return ownName;
    return displayIdentity({
      accountId: author,
      fallbackName: s.members?.find(
        (m) => m.account_id === author || m.user_id === author,
      )?.name,
      accounts: s.accounts,
      peers: s.peers,
      favorites: s.favorites,
    }).name;
  });
}

export function useDismissAnnouncement(channelId: string) {
  const owner = useAuth((s) => s.user?.id ?? "");
  const account = useChat((s) => s.myAccountId);
  const { t } = useTranslation();
  return (revision: string) => {
    const lease = captureRuntimeOwner();
    void dismissAnnouncement(owner, account, channelId, revision).catch(
      (error: unknown) => {
        if (lease.current() && useChat.getState().myAccountId === account)
          useChat.setState({
            error: t("settings.saveFailed", { error: errorMessage(error) }),
          });
      },
    );
  };
}

export function useNewGroupAnnouncement(channelId: string) {
  const owner = useAuth((s) => s.user?.id ?? "");
  const account = useChat((s) => s.myAccountId);
  const channel = useChat((s) =>
    s.channels.find((entry) => entry.channel_id === channelId),
  );
  const run = useChat((s) => s.runEpoch);
  const identity = useChat((s) => s.identityEpoch);
  const generation = useAuth((s) => s.generation);
  const hasReminder =
    !!channel?.metadata?.announcement?.content &&
    channel.metadata.announcement.author !== account;
  useEffect(() => {
    if (hasReminder)
      void loadAnnouncementSeen(owner, account).catch(() => {
        /* The reminder stays visible; dismissal retries the load and reports failure. */
      });
  }, [owner, account, run, identity, generation, hasReminder]);
  const seen = useSyncExternalStore(
    subscribeAnnouncementSeen,
    () => announcementSeen(owner, account, channelId),
    () => "",
  );
  const value = channel?.metadata?.announcement;
  return (
    !!owner &&
    !!account &&
    !channel?.shared_reference &&
    !channel?.pending_invite &&
    !channel?.left &&
    !channel?.dissolved &&
    !channel?.archived &&
    !!value?.content &&
    seen !== null &&
    value.revision !== seen &&
    value.author !== account
  );
}
