import { stopLinkedView } from "@/store/linkedView";
import { revokePreparedView } from "@/store/preparedView";
import { DesktopWorkspaces, type Destination } from "./DesktopWorkspaces";
import { PreparedViewBanner } from "./settings/PreparedViewSettings";
import { DirectTransfers } from "./DirectTransfer";
import { FollowUpProvider } from "./FollowUps";
import { startConcealment } from "@/store/messageConcealment";
import { errorMessage } from "@/lib/error";
import { rosterProjection } from "@/lib/rosterProjection";
import { startRecoveryRefresh } from "@/lib/recoveryRefresh";
import { useMessageFavorites } from "@/store/messageFavorites";
import {
  startAutomaticDownloads,
  useAutomaticDownloads,
} from "@/lib/automaticDownloads";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useState,
  useRef,
} from "react";
import { AnimatePresence, motion } from "framer-motion";
import { CircleAlert, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { AccountProtectionNotice } from "./AccountProtectionNotice";
import { SidebarContactDialogs } from "./HiddenContactsDialog";
import type { ForumDraft } from "./nearby/ForumEditor";
import { restorePageFocus } from "@/components/ui/focus-restoration";
import { ForumPage } from "./nearby/NearbyDialog";
import { Sidebar } from "./Sidebar";
import { SidebarUtilities } from "./sidebar/SidebarUtilities";
import { ConversationView } from "./ConversationView";
import { CallDialog } from "./CallDialog";
import { GroupVoiceControls } from "./GroupVoiceControls";
import { chat as chatApi } from "@/lib/api";
import { startUnreadBadge } from "@/store/unreadBadge";
import { useChat } from "@/store/chat";
import { usePresence } from "@/store/presence";
import { useSettings } from "@/store/settings";
import { useAuth } from "@/store/auth";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";
import { ease, useMotionOK } from "@/lib/motion";
import { startLinkedContacts } from "@/lib/linkedDevices/contacts";
import { useDrafts } from "@/store/drafts";
import { startLinkedReadReceipts } from "@/lib/linkedDevices/readReceipts";
import { subscribeDocumentInvalidation } from "@/lib/syncInvalidation";

import { PairingFeedbackProvider } from "./LinkDeviceDialog";
import { DeliveryRecoveryProvider } from "./DeliveryRecoveryProvider";

export function ChatApp() {
  const recoveryFocus = useRef<HTMLDivElement>(null);
  const { t, i18n } = useTranslation();
  const motionOK = useMotionOK();
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  useEffect(() => {
    if (owner)
      return startConcealment(owner, (error) =>
        useChat.getState().setError(errorMessage(error)),
      );
  }, [owner, generation]);
  const draftError = useDrafts((s) => s.error);
  const ready = useChat((s) => s.ready);
  const presenceRun = useChat((s) => s.runEpoch);
  const presenceIdentity = useChat((s) => s.identityEpoch);
  const scope = JSON.stringify([
    owner,
    generation,
    presenceRun,
    presenceIdentity,
  ]);
  const [place, setPlace] = useState<{
    scope: string;
    active: Destination;
    split: boolean;
  }>();
  const [focusScope, setFocusScope] = useState<string>();
  const focused = focusScope === scope && ready;
  if (focusScope && !focused) setFocusScope(undefined);
  const [utilitiesHost, setUtilitiesHost] = useState<HTMLDivElement | null>(
    null,
  );
  const [wide, setWide] = useState(false);
  useLayoutEffect(() => {
    const shell = recoveryFocus.current;
    if (!ready || !shell || typeof ResizeObserver === "undefined") return;
    const rail = shell.querySelector<HTMLElement>(".workspace-navigation");
    // 400px chat + 420px workspace + separator and percentage rounding.
    const measure = () =>
      setWide(shell.clientWidth - (rail?.offsetWidth ?? 0) >= 840);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(shell);
    if (rail) observer.observe(rail);
    return () => observer.disconnect();
  }, [ready, scope]);
  const features = useSettings((s) => s.local.features);
  useEffect(() => {
    if (!features.remoteControl) {
      stopLinkedView();
      revokePreparedView();
    }
  }, [features.remoteControl]);
  const available =
    ready &&
    place?.scope === scope &&
    (place.active === "favorites" ||
      place.active === "chat" ||
      features[place.active]);
  if (place && !available) setPlace(undefined);
  const active = available ? place.active : "chat";
  const split = !!(active !== "chat" && wide && !focused && place?.split);
  const go = (active: Destination) =>
    setPlace((previous) => ({
      scope,
      active,
      split: previous?.scope === scope && previous.split,
    }));
  const [forumDraft, setForumDraft] = useState<{
    scope: string;
    draft: ForumDraft;
  } | null>(null);
  if (forumDraft && forumDraft.scope !== scope) setForumDraft(null);
  const parkDraft = useCallback(
    (draft: ForumDraft | null) =>
      setForumDraft(draft ? { scope, draft } : null),
    [scope],
  );
  const chatHidden = active !== "chat" && !split;
  const previousWorkspace = useRef(active);
  useLayoutEffect(() => {
    if (
      previousWorkspace.current !== "chat" &&
      active === "chat" &&
      document.activeElement === document.body
    ) {
      recoveryFocus.current?.focus({ preventScroll: true });
    }
    previousWorkspace.current = active;
  }, [active]);
  const restoreForum = useRef(false);
  useEffect(() => {
    if (active === "chat" && restoreForum.current) {
      restoreForum.current = false;
      const target = recoveryFocus.current?.querySelector<HTMLElement>(
        "[data-forum-shortcut]",
      );
      const destination =
        target ??
        recoveryFocus.current?.querySelector<HTMLElement>(
          "[data-navigation-trigger]",
        );
      if (destination) restorePageFocus(destination);
    }
  }, [active]);

  const downloadPersistenceError = useAutomaticDownloads(
    (s) => s.persistenceError,
  );
  const [mediaWarningScope, setMediaWarningScope] = useState<string>();
  // Subscribe to notification meaning, not roster heartbeat object identity.
  const notificationContext = useChat((s) =>
    JSON.stringify([
      s.active?.kind === "account"
        ? [
            ...new Set(
              rosterProjection(s.peers)
                .devicesForAccount(s.active.id)
                .map((peer) => peer.user_id),
            ),
          ].sort()
        : [],
      s.active?.kind === "channel" ? s.active.id : null,
    ]),
  );
  const accountId = useChat((s) => s.myAccountId);
  useEffect(() => {
    if (!owner || !ready || !accountId) return;
    void useDrafts.getState().start(owner, generation, accountId);
    const stopRecovery = startRecoveryRefresh(
      () => {
        void useDrafts.getState().refresh();
      },
      { background: false },
    );
    const unsubscribe = subscribeDocumentInvalidation(owner, () => {
      void useDrafts.getState().refresh();
    });
    const flush = () => {
      void useDrafts.getState().flush();
    };
    window.addEventListener("blur", flush);
    document.addEventListener("visibilitychange", flush);
    window.addEventListener("pagehide", flush);
    return () => {
      stopRecovery();
      unsubscribe();
      window.removeEventListener("blur", flush);
      document.removeEventListener("visibilitychange", flush);
      window.removeEventListener("pagehide", flush);
      useDrafts.getState().reset();
    };
  }, [owner, generation, ready, accountId, presenceRun, presenceIdentity]);
  useEffect(() => {
    if (owner) void useContactPolicy.getState().load(owner);
    return () => {
      useContactPolicy.getState().reset();
      usePrivacy.getState().reset();
    };
  }, [owner, generation]);
  useEffect(() => {
    if (owner && ready && accountId) return startLinkedContacts(owner);
  }, [owner, generation, ready, accountId, presenceRun, presenceIdentity]);
  useEffect(() => {
    if (owner && ready && accountId) return startLinkedReadReceipts(owner);
  }, [owner, generation, ready, accountId, presenceRun, presenceIdentity]);
  useEffect(() => {
    if (owner && ready) void usePrivacy.getState().load(owner);
  }, [owner, generation, ready]);
  const privacyReadFailed = usePrivacy(
    (s) => s.owner === owner && s.error === "load",
  );
  useEffect(() => {
    if (!owner || !ready || !privacyReadFailed) return;
    return startRecoveryRefresh(
      () => {
        const policy = usePrivacy.getState();
        if (
          policy.owner === owner &&
          policy.error === "load" &&
          !policy.loading
        )
          void policy.load(owner);
      },
      { background: false },
    );
  }, [owner, ready, generation, privacyReadFailed]);
  const startPresence = usePresence((s) => s.start);
  const loadSettings = useSettings((s) => s.load);
  const error = useChat((s) => s.error);
  const clearError = useChat((s) => s.clearError);
  const fileSendError =
    error?.startsWith("Couldn't send file: ") ||
    error?.startsWith("This attachment ");
  useLayoutEffect(() => {
    useSettings.getState().setOwner(owner ?? null);
    if (owner && ready) void loadSettings();
  }, [loadSettings, owner, generation, ready, presenceRun, presenceIdentity]);

  useEffect(() => {
    if (!ready) return;
    let current = true;
    void chatApi
      .mediaMigrationWarning()
      .then((warning) => {
        if (current) setMediaWarningScope(warning ? scope : undefined);
      })
      .catch(() => {});
    return () => {
      current = false;
    };
  }, [ready, scope]);

  useEffect(() => {
    const [activePeerDevices, activeChannel] = JSON.parse(
      notificationContext,
    ) as [string[], string | null];
    if (chatHidden) return;
    void chatApi
      .setNotificationContext(
        activePeerDevices,
        activeChannel,
        i18n.resolvedLanguage,
      )
      .catch(() => {});
    return () => {
      void chatApi.setNotificationContext([], null).catch(() => {});
    };
  }, [notificationContext, chatHidden, generation, i18n.resolvedLanguage]);

  useEffect(() => {
    if (owner) return startUnreadBadge(owner);
  }, [owner, generation, accountId, presenceRun, presenceIdentity]);

  useEffect(() => {
    if (owner && ready) return startAutomaticDownloads();
  }, [owner, generation, ready, presenceRun, presenceIdentity]);

  // Presence polls on its own slow interval into an isolated store — kept apart from the
  // chat store so a presence tick never re-renders the virtualized message list.
  useEffect(() => {
    if (!owner || !ready) return;
    const stop = startPresence({
      account: accountId,
      contacts: () => useChat.getState().accounts,
    });
    return stop;
  }, [
    startPresence,
    accountId,
    owner,
    generation,
    ready,
    presenceRun,
    presenceIdentity,
  ]);

  useEffect(() => {
    useMessageFavorites.getState().reset();
    return () => useMessageFavorites.getState().reset();
  }, [owner, generation, presenceRun, presenceIdentity]);

  return (
    <PairingFeedbackProvider>
      <DeliveryRecoveryProvider fallbackRef={recoveryFocus}>
        <div className="flex h-full flex-col overflow-hidden">
          {owner && ready && features.remoteControl && (
            <PreparedViewBanner
              owner={owner}
              key={`${owner}:${generation}:${presenceRun}:${presenceIdentity}`}
            />
          )}
          <AccountProtectionNotice
            key={`${owner}:${generation}`}
            onReturnToChat={() =>
              recoveryFocus.current?.focus({ preventScroll: true })
            }
          />
          <div
            ref={recoveryFocus}
            tabIndex={-1}
            data-testid="chat-shell"
            className="relative flex min-h-0 flex-1 overflow-hidden"
          >
            {/* Hidden Activity suspends sidebar effects. Keep tray dialogs available on single-pane pages. */}
            <SidebarUtilities key={scope + ":tray"} host={utilitiesHost} />
            <FollowUpProvider key={scope} owner={ready ? owner : undefined}>
              <DesktopWorkspaces
                owner={owner}
                ready={ready}
                active={active}
                go={go}
                split={split}
                wide={wide}
                focused={focused}
                toggleFocus={() => setFocusScope(focused ? undefined : scope)}
                toggle={() => setPlace({ scope, active, split: !split })}
                forum={
                  <ForumPage
                    embedded
                    parked={forumDraft?.draft ?? null}
                    setParked={parkDraft}
                    onClose={() => {
                      restoreForum.current = true;
                      go("chat");
                    }}
                  />
                }
              >
                <SidebarContactDialogs scope={scope}>
                  <Sidebar
                    utilitiesHost={setUtilitiesHost}
                    rail
                    onForum={() => go("forum")}
                  />
                </SidebarContactDialogs>
                <ConversationView />
              </DesktopWorkspaces>
            </FollowUpProvider>
            {owner && ready && (
              <DirectTransfers
                key={`${owner}:${generation}:${presenceRun}:${presenceIdentity}`}
                owner={owner}
              />
            )}
            <CallDialog />
            <GroupVoiceControls />
            <div className="absolute inset-x-4 top-3 z-40 flex flex-col gap-2">
              {draftError && (
                <div
                  role="alert"
                  className="rounded-md border border-destructive/40 bg-popover px-4 py-3 text-sm text-foreground shadow-elevation"
                >
                  {t(
                    draftError === "load"
                      ? "drafts.loadFailed"
                      : draftError === "conflict"
                        ? "drafts.conflict"
                        : "drafts.saveFailed",
                  )}{" "}
                  <button
                    type="button"
                    className="underline underline-offset-4 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    onClick={() => {
                      if (draftError === "load" && owner)
                        void useDrafts
                          .getState()
                          .start(owner, generation, accountId);
                      else
                        void useDrafts
                          .getState()
                          .flush(
                            draftError === "conflict"
                              ? "keep-local"
                              : undefined,
                          );
                    }}
                  >
                    {t(
                      draftError === "conflict"
                        ? "drafts.keepLocal"
                        : "drafts.retry",
                    )}
                  </button>
                </div>
              )}
              {downloadPersistenceError && (
                <div
                  role="alert"
                  className="rounded-md border border-destructive/40 bg-popover px-4 py-3 text-sm text-foreground shadow-elevation"
                >
                  {t("files.queuePersistenceFailed", {
                    error: downloadPersistenceError,
                  })}
                </div>
              )}
              {ready && mediaWarningScope === scope && (
                <div
                  role="alert"
                  className="rounded-md border border-destructive/40 bg-popover px-4 py-3 text-sm text-foreground shadow-elevation"
                >
                  {t("settings.mediaMigrationWarning")}
                </div>
              )}
            </div>
            <AnimatePresence>
              {error && (
                <motion.div
                  role="alert"
                  initial={{
                    opacity: 0,
                    transform: motionOK ? "translateY(-6px)" : "none",
                  }}
                  animate={{
                    opacity: 1,
                    transform: motionOK ? "translateY(0px)" : "none",
                  }}
                  exit={{
                    opacity: 0,
                    transform: motionOK ? "translateY(-6px)" : "none",
                  }}
                  transition={{ duration: motionOK ? 0.18 : 0.08, ease }}
                  className="absolute right-4 top-20 z-50 flex max-w-[min(26rem,calc(100vw-2rem))] items-start gap-3 rounded-lg border border-destructive/35 bg-popover px-3 py-3 text-[13px] text-foreground shadow-elevation"
                >
                  <CircleAlert
                    className="mt-0.5 h-4 w-4 shrink-0 text-destructive"
                    aria-hidden="true"
                  />
                  <span className="min-w-0 flex-1">
                    <strong className="block font-semibold">
                      {t(
                        fileSendError
                          ? "message.fail.unknown"
                          : "redesign.actionFailed",
                      )}
                    </strong>
                    <span className="mt-0.5 block break-words text-muted-foreground">
                      {fileSendError
                        ? error.replace(/^Couldn't send file: /, "")
                        : error}
                    </span>
                  </span>
                  <button
                    type="button"
                    onClick={clearError}
                    aria-label={t("conversation.dismissError")}
                    className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11"
                  >
                    <X className="h-4 w-4" aria-hidden="true" />
                  </button>
                </motion.div>
              )}
            </AnimatePresence>
          </div>
        </div>
      </DeliveryRecoveryProvider>
    </PairingFeedbackProvider>
  );
}
