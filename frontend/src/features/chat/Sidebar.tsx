import { useShallow } from "zustand/react/shallow";
import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { ConversationListVisible } from "./useConversationPane";
import { useFollowUps } from "./useFollowUps";
import { deferredView } from "./deferredView";
import { NotesDialog } from "./notes/NotesDialog";
import { PersonalStatus } from "./PersonalStatus";
import { DriveDialog } from "./drive/DriveDialog";
import { DeleteChatDialog } from "./DeleteChatDialog";
import { GroupControlStatus } from "./GroupControlStatus";
import { useGroupControlOperation } from "./useGroupControlOperation";
import { canManageChannel } from "./channelPermissions";
import { MomentsDialog } from "./nearby/MomentsDialog";
import { ForumShortcut } from "./nearby/NearbyDialog";
import { FavoritesDialog } from "./favorites/FavoritesDialog";
import {
  Activity,
  useContext,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  Bookmark,
  Flag,
  ChevronsUp,
  ChevronsDown,
  ChevronDown,
  Network,
  Wifi,
  WifiOff,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { ControlHint } from "@/components/ui/control-hint";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { IdentityGlyph, PresenceDot } from "@/components/identity";
import { AppBrand } from "@/components/Logo";
import { cn } from "@/lib/utils";
import { usePacks } from "@/store/packs";
import { CreateChannelDialog, TemporaryLauncher } from "./CreateChannelDialog";
import { SearchDialog } from "./SearchDialog";
import { FilesTray } from "./FilesTray";
import { UnreadMessages } from "./UnreadMessages";
import { OfflineConnectDialog } from "./OfflineConnectDialog";
import { useContactPolicy } from "@/store/contactPolicy";
import { ProfileDialog } from "./ProfileDialog";
import { useAuth } from "@/store/auth";
import { convKey, useChat } from "@/store/chat";
import { useSettings } from "@/store/settings";
import { usePrivacy } from "@/store/privacy";
import { hasReconnectingPresence, usePresence } from "@/store/presence";
import {
  conversationList,
  selectContactGroups,
  type ConversationListRow,
  sidebarPeopleCounts,
} from "./sidebar/conversationList";
import { ConversationSection } from "./sidebar/ConversationSection";
import { ConversationLayout } from "./sidebar/ConversationLayout";
import { useMotionOK } from "@/lib/motion";
import { PANE_OVERSCROLL } from "../../lib/desktopScroll";
import { SidebarUtilities } from "./sidebar/SidebarUtilities";
import {
  MIN_WIDTH,
  MAX_WIDTH,
  useSidebarWidth,
} from "./sidebar/useSidebarWidth";
import { useConversationNavigation } from "./sidebar/useConversationNavigation";
import { useSidebarNetwork } from "./sidebar/useSidebarNetwork";
import { CONNECTION_LABEL, connectionState } from "./connectionState";
import { PresenceAvailability } from "./PresenceAvailability";
import { CompatibilityNotice } from "./CompatibilityNotice";

const FollowUpList = deferredView(
  async () => (await import("./FollowUpList")).FollowUpList,
  undefined,
  "page",
);

function SectionLabel({
  children,
  layoutKey,
}: {
  children: React.ReactNode;
  layoutKey?: string;
}) {
  return (
    <div
      data-layout-key={layoutKey}
      className="flex flex-wrap items-center justify-between gap-x-1 px-2.5 pb-1 pt-2.5 text-xs font-semibold uppercase tracking-[0.08em] text-muted-foreground"
    >
      <span>{children}</span>
    </div>
  );
}

function FoldedUnread({ rows }: { rows: readonly ConversationListRow[] }) {
  const { t } = useTranslation();
  const unread = useChat((s) => s.unread);
  const count = useMemo(
    () => rows.reduce((sum, row) => sum + (unread[convKey(row.conv)] ?? 0), 0),
    [rows, unread],
  );
  return count > 0 ? (
    <span
      aria-label={t("conversation.unreadSummary", { count })}
      className="motion-badge rounded-full bg-primary px-1.5 text-[11px] text-primary-foreground"
    >
      {count > 999 ? "999+" : count}
    </span>
  ) : null;
}

function OfflineContactsToggle({
  rows,
  controls,
  expanded,
  onToggle,
}: {
  rows: readonly ConversationListRow[];
  controls: string;
  expanded: boolean;
  onToggle: () => void;
}) {
  const { t } = useTranslation();
  const button = useRef<HTMLButtonElement>(null);
  const clicked = useRef(false);
  useLayoutEffect(() => {
    if (!clicked.current) return;
    clicked.current = false;
    // Keep the disclosure and the first revealed rows together at the viewport edge.
    button.current?.scrollIntoView?.({ block: "nearest" });
  }, [expanded]);
  return (
    <button
      ref={button}
      type="button"
      data-testid="offline-contacts-toggle"
      data-layout-key="offline"
      aria-expanded={expanded}
      aria-controls={controls}
      onClick={() => {
        clicked.current = true;
        onToggle();
      }}
      className={cn(
        "flex min-h-9 w-full items-center justify-center gap-1.5 rounded-md px-2.5 py-1 text-xs font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring motion-reduce:transition-none [@media(hover:none)]:min-h-11",
        expanded &&
          "sticky top-0 z-10 scroll-mb-28 bg-[hsl(var(--shell-rail))] text-foreground",
      )}
    >
      <span aria-hidden="true" className="h-px flex-1 bg-current opacity-20" />
      <span className="min-w-0 text-balance tabular-nums">
        {t("sidebar.offlineContacts", { count: rows.length })}
      </span>
      {!expanded && <FoldedUnread rows={rows} />}
      <ChevronDown
        aria-hidden="true"
        className={cn(
          "size-3.5 shrink-0 motion-safe:transition-transform motion-safe:duration-150",
          expanded && "rotate-180",
        )}
      />
      <span aria-hidden="true" className="h-px flex-1 bg-current opacity-20" />
    </button>
  );
}

function PersonalShortcut({ row }: { row: ConversationListRow }) {
  const { t } = useTranslation();
  const count = useChat((s) => s.unread[convKey(row.conv)] ?? 0);
  const open = useChat((s) => s.open);
  const active = useChat(
    (s) => !!s.active && convKey(s.active) === convKey(row.conv),
  );
  return (
    <ControlHint content={row.conv.name}>
      <button
        type="button"
        data-testid="personal-shortcut"
        aria-description={
          count ? t("conversation.unreadSummary", { count }) : undefined
        }
        aria-label={row.conv.name}
        aria-current={active || undefined}
        onClick={() => open(row.conv)}
        className="flex h-8 min-w-8 shrink-0 items-center justify-center gap-1 rounded-md px-1 text-signal hover:bg-accent aria-current:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
      >
        <Bookmark className="size-4" aria-hidden="true" />
        <FoldedUnread rows={[row]} />
      </button>
    </ControlHint>
  );
}

export function Sidebar({
  onForum,
  utilitiesHost,
  rail,
}: {
  onForum?: () => void;
  rail?: boolean;
  utilitiesHost?: (node: HTMLDivElement | null) => void;
}) {
  const { t } = useTranslation();
  const [deletingChat, setDeletingChat] = useState<{
    scope: string;
    id: string;
    name: string;
  } | null>(null);
  const rawAccounts = useChat((s) => s.accounts);
  const hiddenContacts = useContactPolicy((s) => s.contacts);
  const policyLoaded = useContactPolicy((s) => s.loaded);
  const policyError = useContactPolicy((s) => s.error);
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const runtime = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  const sessionScope = `${owner}:${generation}:${runtime}`;
  const invisible = usePrivacy((s) =>
    s.owner === owner && s.loaded ? s.snapshot?.invisible : undefined,
  );
  const accounts = useMemo(
    () =>
      policyLoaded
        ? rawAccounts.filter((a) => !hiddenContacts[a.account_id])
        : [],
    [rawAccounts, hiddenContacts, policyLoaded],
  );
  const channels = useChat((s) => s.channels);
  const peers = useChat((s) => s.peers);
  const favorites = useChat((s) => s.favorites);
  const activeThemePack = usePacks((s) => s.selectedTheme);
  const themeCrest =
    activeThemePack?.kind === "theme" ? activeThemePack.crest : undefined;
  const togglePinned = useChat((s) => s.togglePinned);
  const setChannelHidden = useChat((s) => s.setChannelHidden);
  const setAlias = useChat((s) => s.setAlias);
  const renameChannel = useChat((s) => s.renameChannel);
  const myId = useChat((s) => s.myId);
  const myAccountId = useChat((s) => s.myAccountId);
  const dialogScope = JSON.stringify([owner, generation, runtime, myAccountId]);
  if (deletingChat && deletingChat.scope !== dialogScope) setDeletingChat(null);
  const ready = useChat((s) => s.ready);
  // Known online people — distinct OTHER accounts that are presence-ONLINE (the same
  // signal the conversation-row dots use, so the count always matches the visible green dots).
  // Excludes post-office relays (infrastructure, not people) and our own other devices, and
  // ignores roster entries that are merely lingering (seen, but past the online window) so the
  // number doesn't drift from what's actually online.
  const { networkPeople, onlinePeople, reconnecting, layoutReconnecting } =
    usePresence(
      useShallow((s) => {
        const reconnecting = hasReconnectingPresence(s.map, myAccountId);
        return {
          ...sidebarPeopleCounts(
            peers,
            s.map,
            myAccountId,
            hiddenContacts,
            policyLoaded,
            s.contactLayout,
          ),
          reconnecting,
          layoutReconnecting:
            s.contactLayout && s.contactLayout !== s.map
              ? hasReconnectingPresence(s.contactLayout, myAccountId)
              : reconnecting,
        };
      }),
    );
  const bootFailed = useChat((s) => s.bootFailed);
  const compatibilityNotice = useChat((s) => s.compatibilityNotice);
  const clearCompatibilityNotice = useChat((s) => s.setCompatibilityNotice);
  const refreshRoster = useChat((s) => s.refreshRoster);
  const username = useAuth((s) => s.user?.username ?? "");
  // The peer-facing display name (nickname) shown in the identity header; falls back to
  // the login username. `username` is kept as the stable last-resort id/avatar seed.
  const displayName = useAuth(
    (s) => s.user?.display_name || s.user?.username || "",
  );
  const { width, onPointerDown, reset, onKeyDown } = useSidebarWidth();

  // Inline rename dialog state (a contact id + a draft alias). Kept local/primitive.
  const [renameId, setRenameId] = useState<string | null>(null);
  const [renamingOwnedChannel, setRenamingOwnedChannel] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [aliasSaving, setAliasSaving] = useState(false);
  const [aliasFailed, setAliasFailed] = useState(false);
  const renameVisit = useRef(Symbol());
  const renameOperation = useGroupControlOperation(renameId);
  const submittingRename = renameOperation.busy && !renameOperation.outcome;
  // The own-profile dialog (avatar + display name editing), opened from the identity header.
  const [profileOpen, setProfileOpen] = useState(false);
  const { ssid, noNetwork } = useSidebarNetwork(ready);
  const onlineHint = t("sidebar.peopleOnLan", { count: onlinePeople });
  const connection = connectionState({
    bootFailed,
    ready,
    noNetwork,
    onlinePeople,
    reconnecting,
  });

  const connectionHint =
    connection === "ready"
      ? undefined
      : connection === "reconnecting"
        ? t("sidebar.connection.reconnectingHint")
        : t(CONNECTION_LABEL[connection]);

  // "Offline direct connect" prompt — surfaces only when stranded: the node is up but, after a
  // grace period (discovery's startup burst gets a fair chance), still nobody is online around
  // us. Dismissible per session; also always reachable from the diagnostics Troubleshoot tab.
  const [offlineOpen, setOfflineOpen] = useState(false);
  const [strandedDismissed, setStrandedDismissed] = useState(false);
  const [graceElapsed, setGraceElapsed] = useState(false);
  useEffect(() => {
    if (!ready) {
      setGraceElapsed(false);
      return;
    }
    const id = setTimeout(() => setGraceElapsed(true), 20_000);
    return () => clearTimeout(id);
  }, [ready]);
  const stranded =
    ready &&
    graceElapsed &&
    networkPeople === 0 &&
    !layoutReconnecting &&
    !strandedDismissed;

  // A channel I own: renaming it changes the shared (synced) name for everyone. A contact —
  // or a channel I don't own (the core would reject the change) — gets a personal alias
  // instead. Single source of truth for that distinction, used by the rename flow + dialog.
  const ownedChannel = (id: string) =>
    channels.find((c) => c.channel_id === id && canManageChannel(c, myId));

  const returnId = useRef("");
  const restoreConversation = (event: Event) => {
    const sidebar = document.querySelector('[data-testid="sidebar"]');
    const row = Array.from(
      sidebar?.querySelectorAll<HTMLElement>("[data-conv-option]") ?? [],
    ).find(
      (el) => el.dataset.testid === "conversation-row-" + returnId.current,
    );
    const target =
      row ??
      sidebar?.querySelector<HTMLElement>(
        '[data-conv-option][aria-current="true"]',
      ) ??
      sidebar?.querySelector<HTMLElement>("[data-conv-option]") ??
      sidebar?.querySelector<HTMLElement>(
        '[data-testid="direct-messages-toggle"]',
      );
    if (target?.getClientRects().length) {
      event.preventDefault();
      target.focus({ preventScroll: true });
    }
  };
  const startRename = (id: string, current: string) => {
    returnId.current = id;
    setAliasFailed(false);
    renameVisit.current = Symbol();
    setRenamingOwnedChannel(!!ownedChannel(id));
    setRenameId(id);
    // For a channel I own we edit the real (synced) name; otherwise the personal alias.
    setRenameDraft(
      ownedChannel(id) ? current : (favorites[id]?.custom_alias ?? current),
    );
  };
  const scopeChanged =
    !!renameId && renamingOwnedChannel !== !!ownedChannel(renameId);
  const commitRename = () => {
    if (scopeChanged) return;
    if (renameId) {
      const owned = ownedChannel(renameId);
      if (owned) {
        const next = renameDraft.trim();
        if (!next) return;
        if (next !== owned.name) {
          const started = renameVisit.current;
          void renameOperation.run(
            () => renameChannel(renameId, next),
            () => {
              if (started === renameVisit.current) setRenameId(null);
            },
          );
          return;
        }
      } else {
        if (aliasSaving) return;
        setAliasSaving(true);
        setAliasFailed(false);
        void setAlias(renameId, renameDraft)
          .then((ok) => {
            if (ok) setRenameId(null);
            else setAliasFailed(true);
          })
          .catch(() => setAliasFailed(true))
          .finally(() => setAliasSaving(false));
        return;
      }
    }
    setRenameId(null);
  };
  const {
    pinnedRows,
    accountRows: sourceAccountRows,
    channelRows,
    hiddenChannels,
    previousAccountRows,
    listSize: totalRows,
  } = useMemo(
    () =>
      conversationList(accounts, channels, favorites, t, myAccountId, ready),
    [accounts, channels, favorites, t, ready, myAccountId],
  );
  const listVisible = useContext(ConversationListVisible);
  const followUps = useFollowUps();
  const [followUpScope, showFollowUps] = useState<string>();
  const followUpButton = useRef<HTMLButtonElement>(null);
  const reviewing = !!followUps && followUpScope === sessionScope;
  // A failed read still needs a way to retry. Only a confirmed empty list
  // ends the visit so Undo can restore the flag without reopening the list.
  if (reviewing && followUps.items?.length === 0) showFollowUps(undefined);
  const showFollowUpFlag =
    reviewing || followUps?.failed || !!followUps?.items?.length;
  const sources = useMemo(
    () =>
      new Map(
        (reviewing
          ? [
              ...pinnedRows,
              ...sourceAccountRows,
              ...channelRows,
              ...previousAccountRows,
            ]
          : []
        ).map((row) => [convKey(row.conv), row.conv]),
      ),
    [
      reviewing,
      pinnedRows,
      sourceAccountRows,
      channelRows,
      previousAccountRows,
    ],
  );
  const backToChats = () => {
    showFollowUps(undefined);
    followUpButton.current?.focus({ preventScroll: true });
  };
  const personal = sourceAccountRows[0]?.personal
    ? sourceAccountRows[0]
    : undefined;
  const features = useSettings((s) => s.local.features);
  const compact = useSettings((s) => s.owner === owner && s.personalCollapsed);
  const [personalSave, setPersonalSave] = useState<{
    scope: string;
    failed: boolean;
  } | null>(null);
  const restoringChannel = useRef<{ id: string; scope: string } | null>(null);
  useLayoutEffect(() => {
    const pending = restoringChannel.current;
    if (!pending || hiddenChannels.some((row) => row.id === pending.id)) return;
    restoringChannel.current = null;
    if (
      pending.scope !== dialogScope ||
      document.activeElement !== document.body
    )
      return;
    const sidebar = document.querySelector('[data-testid="sidebar"]');
    const row = Array.from(
      sidebar?.querySelectorAll<HTMLElement>("[data-conv-option]") ?? [],
    ).find((item) => item.dataset.testid === "conversation-row-" + pending.id);
    (
      row ??
      sidebar?.querySelector<HTMLElement>(
        '[data-testid="direct-messages-toggle"]',
      )
    )?.focus({ preventScroll: true });
  }, [hiddenChannels, dialogScope]);
  const save = personalSave?.scope === sessionScope ? personalSave : null;
  const toggleRef = useRef<HTMLButtonElement>(null);
  const restoreToggleFocus = useRef<string | null>(null);
  useLayoutEffect(() => {
    if (
      restoreToggleFocus.current === sessionScope &&
      document.activeElement === document.body
    )
      toggleRef.current?.focus({ preventScroll: true });
    restoreToggleFocus.current = null;
  }, [compact, sessionScope]);
  const [expandedScope, setExpandedScope] = useState<string | null>(null);
  const offlineId = useId();
  const directId = useId();
  const [collapsedScope, setCollapsedScope] = useState<string | null>(null);
  const directOpen = collapsedScope !== sessionScope;
  const showOffline = expandedScope === sessionScope;
  const selectGroups = useMemo(
    () =>
      selectContactGroups(
        compact && personal ? sourceAccountRows.slice(1) : sourceAccountRows,
      ),
    [compact, personal, sourceAccountRows],
  );
  const { visible: accountRows, folded } = usePresence(selectGroups);
  const motion = useMotionOK();
  const pinnedCount = pinnedRows.length;
  const offlineCount = directOpen && showOffline ? folded.length : 0;
  const directCount = directOpen ? accountRows.length : 0;
  const listSize =
    totalRows - sourceAccountRows.length + directCount + offlineCount;
  const {
    attachNav,
    navScrollParent,
    onNavKeyDown,
    virtualPinnedRef,
    virtualAccountsRef,
    virtualOfflineRef,
    virtualChannelsRef,
    focusVirtualRow,
    cancelPendingFocus,
  } = useConversationNavigation(
    pinnedCount,
    directCount,
    listSize,
    offlineCount,
  );
  const toggleLabel = t(
    compact ? "sidebar.expandPersonal" : "sidebar.collapsePersonal",
  );
  const personalToggle = personal && (
    <ControlHint content={toggleLabel}>
      <button
        type="button"
        ref={toggleRef}
        data-testid="personal-toggle"
        aria-label={toggleLabel}
        aria-expanded={!compact}
        aria-disabled={save?.failed === false}
        className="flex size-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring aria-disabled:opacity-50"
        onClick={async (event) => {
          if (save && !save.failed) return;
          cancelPendingFocus();
          const request = { scope: sessionScope, failed: false };
          setPersonalSave(request);
          // Restoring pointer focus would open a hint at the new location.
          restoreToggleFocus.current =
            event.detail === 0 && document.activeElement === toggleRef.current
              ? sessionScope
              : null;
          try {
            await useSettings.getState().savePersonalCollapsed(!compact);
            setPersonalSave((previous) =>
              previous === request ? null : previous,
            );
          } catch {
            if (restoreToggleFocus.current === sessionScope)
              restoreToggleFocus.current = null;
            setPersonalSave((previous) =>
              previous === request ? { ...request, failed: true } : previous,
            );
          }
        }}
      >
        {compact ? (
          <ChevronsDown className="size-4" aria-hidden="true" />
        ) : (
          <ChevronsUp className="size-4" aria-hidden="true" />
        )}
      </button>
    </ControlHint>
  );
  const sectionProps = {
    listSize,
    scrollParent: navScrollParent,
    onRangeChanged: focusVirtualRow,
    onTogglePin: togglePinned,
    onRename: startRename,
    onHide: setChannelHidden,
    onDelete: (id: string, name: string) => {
      returnId.current = id;
      setDeletingChat({ id, name, scope: dialogScope });
    },
  };

  return (
    <aside
      data-testid="sidebar"
      tabIndex={-1}
      style={{ width }}
      className="sidebar-container relative flex shrink-0 flex-col border-r bg-[hsl(var(--shell-rail))]"
    >
      {/* Conversation title and search live above the list. The drag region and
          titlebar inset leave room for native window controls. */}
      <div
        className="sidebar-heading overflow-y-auto overscroll-contain border-b px-2.5 pb-1 pt-4"
        data-testid="self-identity"
        data-tauri-drag-region
        data-titlebar-inset="left"
      >
        <div className="sidebar-brand-row mb-1 flex items-center gap-2 font-display text-[16px] font-semibold tracking-tight">
          <AppBrand />
          <div className="sidebar-brand-actions ms-auto flex shrink-0">
            {owner && (
              <NotesDialog
                key={JSON.stringify([sessionScope, myAccountId, myId])}
                owner={owner}
                accounts={accounts}
              />
            )}
            <TemporaryLauncher />
            <CreateChannelDialog />
          </div>
        </div>
        <div className="flex items-center gap-1">
          <SearchDialog />
          {showFollowUpFlag && (
            <button
              type="button"
              aria-pressed={reviewing}
              ref={followUpButton}
              data-testid="follow-ups-toggle"
              title={t("followUps.title")}
              aria-label={t("followUps.title")}
              className={cn(
                "flex size-8 shrink-0 items-center justify-center rounded-md focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
                reviewing
                  ? "bg-signal/10 font-medium text-signal"
                  : "text-muted-foreground hover:bg-accent hover:text-foreground",
              )}
              onClick={() =>
                showFollowUps(reviewing ? undefined : sessionScope)
              }
            >
              <Flag className={cn("size-4", reviewing && "fill-current")} />
            </button>
          )}
        </div>
        {!rail && (
          <div
            data-testid="sidebar-shortcuts"
            className="mt-1 grid grid-flow-col auto-cols-fr gap-0.5"
          >
            <FavoritesDialog key={sessionScope} />
            {owner && features.drive && (
              <DriveDialog
                key={`drive-${sessionScope}`}
                owner={owner}
                accounts={accounts}
                channels={channels}
              />
            )}
            {features.moments && (
              <MomentsDialog
                key={`moments:${sessionScope}`}
                ready={ready && !!owner}
              />
            )}
            {features.forum && onForum && (
              <ForumShortcut
                onOpen={onForum}
                key={`nearby:${sessionScope}`}
                ready={ready && !!owner}
              />
            )}
          </div>
        )}
        <ProfileDialog open={profileOpen} onOpenChange={setProfileOpen} />
      </div>

      {reviewing && owner && (
        <Activity mode={listVisible ? "visible" : "hidden"}>
          <FollowUpList
            key={sessionScope}
            owner={owner}
            conversations={sources}
            back={backToChats}
            cancelLoad={backToChats}
          />
        </Activity>
      )}
      <nav
        hidden={reviewing}
        data-testid="conversation-nav"
        ref={attachNav}
        aria-label={t("conversation.list")}
        onKeyDown={onNavKeyDown}
        onFocusCapture={cancelPendingFocus}
        onPointerDownCapture={cancelPendingFocus}
        className={`min-h-[min(7rem,18dvh)] flex-1 overflow-y-auto ${PANE_OVERSCROLL} px-2 pb-3`}
      >
        <ConversationLayout
          key={sessionScope}
          nav={navScrollParent}
          visible={accountRows}
          folded={folded}
          expanded={showOffline}
          open={directOpen}
          motion={motion}
        />
        {pinnedRows.length > 0 && (
          <>
            <SectionLabel>{t("sidebar.pinned")}</SectionLabel>
            <ConversationSection
              {...sectionProps}
              rows={pinnedRows}
              firstPosition={1}
              listRef={virtualPinnedRef}
            />
          </>
        )}

        <div className="mt-1 flex items-center">
          <button
            type="button"
            data-testid="direct-messages-toggle"
            aria-expanded={directOpen}
            aria-controls={directId}
            onClick={() => {
              cancelPendingFocus();
              setCollapsedScope(directOpen ? sessionScope : null);
            }}
            className="flex min-h-8 min-w-0 flex-1 items-center gap-1 rounded-md ps-2.5 pe-0.5 text-xs font-semibold uppercase tracking-[0.08em] text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          >
            <span
              title={t("sidebar.directMessages")}
              className={cn(
                "min-w-0 text-start",
                compact
                  ? "truncate normal-case tracking-normal"
                  : "[overflow-wrap:anywhere]",
              )}
            >
              {t("sidebar.directMessages")}
            </span>
            {!directOpen && <FoldedUnread rows={sourceAccountRows} />}
            <ChevronDown
              aria-hidden="true"
              className={cn("size-3.5 shrink-0", !directOpen && "-rotate-90")}
            />
          </button>
          {directOpen && compact && personal && (
            <div className="ms-1 flex shrink-0 items-center rounded-lg bg-muted/60">
              <PersonalShortcut row={personal} />
              {personalToggle}
            </div>
          )}
        </div>
        {save?.failed && (
          <p role="alert" className="px-2.5 py-1 text-xs text-destructive">
            {t("sidebar.personalSaveFailed")}
          </p>
        )}
        <div id={directId} hidden={!directOpen}>
          {directOpen && (
            <>
              {!policyLoaded && (
                <div
                  className="px-2.5 py-2 text-xs text-muted-foreground"
                  role={policyError ? "alert" : "status"}
                >
                  {t(
                    policyError
                      ? "contactVisibility.loadError"
                      : "common.loading",
                  )}
                  {!policyError && (
                    <div aria-hidden="true" className="contact-skeleton" />
                  )}
                  {policyError && (
                    <button
                      type="button"
                      className="ml-2 underline"
                      onClick={() => {
                        if (owner) void useContactPolicy.getState().load(owner);
                      }}
                    >
                      {t("contactVisibility.retry")}
                    </button>
                  )}
                </div>
              )}
              {policyLoaded && accounts.length === 0 && (
                <p className="px-2.5 py-2 text-xs text-muted-foreground">
                  {t(
                    rawAccounts.length > 0
                      ? "contactVisibility.allHidden"
                      : "sidebar.noContacts",
                  )}
                </p>
              )}
              <ConversationSection
                {...sectionProps}
                rows={accountRows}
                personalAction={personalToggle}
                firstPosition={pinnedCount + 1}
                listRef={virtualAccountsRef}
              />

              {folded.length > 0 && (
                <div className="mt-1">
                  <OfflineContactsToggle
                    rows={folded}
                    controls={offlineId}
                    expanded={showOffline}
                    onToggle={() => {
                      cancelPendingFocus();
                      setExpandedScope(showOffline ? null : sessionScope);
                    }}
                  />
                  <div
                    id={offlineId}
                    hidden={!showOffline}
                    className="[&_[data-conv-option]]:scroll-mt-11"
                  >
                    {showOffline && (
                      <ConversationSection
                        {...sectionProps}
                        rows={folded}
                        firstPosition={pinnedCount + accountRows.length + 1}
                        listRef={virtualOfflineRef}
                      />
                    )}
                  </div>
                </div>
              )}
            </>
          )}
        </div>
        <SectionLabel layoutKey="channels">
          {t("sidebar.channels")}
        </SectionLabel>
        {channels.every((channel) => !!channel.previous_account) && (
          <p className="px-2.5 py-2 text-xs text-muted-foreground">
            {t("sidebar.noChannels")}
          </p>
        )}
        <ConversationSection
          {...sectionProps}
          rows={channelRows}
          firstPosition={pinnedCount + directCount + offlineCount + 1}
          listRef={virtualChannelsRef}
        />
        {previousAccountRows.length > 0 && (
          <details
            data-testid="previous-account-groups"
            className="px-2.5 pt-3 text-xs text-muted-foreground"
          >
            <DisclosureSummary className="cursor-pointer rounded-md py-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              {t("sidebar.previousAccountGroups", {
                count: previousAccountRows.length,
              })}
            </DisclosureSummary>
            <div className="space-y-1 pb-2">
              {previousAccountRows.map((row) => (
                <button
                  key={row.id}
                  type="button"
                  className="block w-full min-w-0 rounded-md px-2 py-2 text-start hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:min-h-11"
                  title={row.conv.name}
                  onClick={() => void useChat.getState().open(row.conv)}
                >
                  <span className="block truncate">{row.conv.name}</span>
                </button>
              ))}
            </div>
          </details>
        )}
        {hiddenChannels.length > 0 && (
          <details className="px-2.5 pt-3 text-xs text-muted-foreground">
            <DisclosureSummary className="cursor-pointer rounded-md py-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              {t("sidebar.hiddenChannels", { count: hiddenChannels.length })}
            </DisclosureSummary>
            <div className="space-y-1 pb-2">
              {hiddenChannels.map((row) => (
                <div
                  key={row.id}
                  className="flex items-center justify-between gap-2 rounded-md px-2 py-1.5"
                >
                  <span className="min-w-0 truncate" title={row.conv.name}>
                    {row.conv.name}
                  </span>
                  <button
                    type="button"
                    className="shrink-0 rounded-md px-2 py-1 text-signal hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    aria-label={
                      t("sidebar.restoreChannel") + " · " + row.conv.name
                    }
                    onClick={(event) => {
                      const button = event.currentTarget;
                      const request = { id: row.id, scope: dialogScope };
                      if (document.activeElement === button)
                        restoringChannel.current = request;
                      void setChannelHidden(row.id, false).finally(() => {
                        if (
                          restoringChannel.current === request &&
                          useChat.getState().favorites[row.id]?.hidden
                        )
                          restoringChannel.current = null;
                      });
                    }}
                  >
                    {t("sidebar.restoreChannel")}
                  </button>
                </div>
              ))}
            </div>
          </details>
        )}
      </nav>

      <div
        className="sidebar-tools grid min-w-0 grid-cols-2 gap-1 border-t px-2 py-0.5"
        aria-label={t("redesign.tools")}
      >
        <UnreadMessages compact key={sessionScope} />
        <FilesTray navigation compact />
      </div>

      {/* Stranded prompt: nobody's online and the grace window has passed — offer the
          offline direct-connect guide. Quiet, dismissible, and only here when it's earned. */}
      {stranded && (
        <div
          data-testid="stranded-prompt"
          className={cn(
            "flex items-center gap-2 border-t px-2.5 py-1.5 text-xs",
            noNetwork
              ? "border-attention/25 bg-attention/[0.07]"
              : "border-signal/20 bg-signal/[0.06]",
          )}
        >
          <WifiOff
            className={cn(
              "h-3.5 w-3.5 shrink-0",
              noNetwork ? "text-attention" : "text-signal",
            )}
          />
          <button
            type="button"
            data-testid="stranded-open"
            onClick={() => setOfflineOpen(true)}
            className="flex-1 truncate text-left font-medium text-foreground/90 hover:text-foreground hover:underline"
          >
            {noNetwork
              ? t("sidebar.strandedNoNetwork")
              : t("sidebar.strandedAlone")}
          </button>
          <button
            type="button"
            data-testid="stranded-dismiss"
            onClick={() => setStrandedDismissed(true)}
            title={t("common.dismiss")}
            aria-label={t("common.dismiss")}
            className="flex h-8 w-8 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-muted hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11"
          >
            <X className="h-3.5 w-3.5" />
          </button>
        </div>
      )}

      {compatibilityNotice && (
        <CompatibilityNotice
          testId="compatibility-summary"
          message={t(`compatibility.status.${compatibilityNotice.reason}`)}
          refreshLabel={t("createChannel.refreshContacts")}
          chooseLabel={
            compatibilityNotice.reason === "outdated"
              ? t("createChannel.checkForUpdate")
              : undefined
          }
          onRefresh={() => void refreshRoster()}
          onChoose={() =>
            window.dispatchEvent(new Event("mesh-talk:open-about"))
          }
          onDismiss={() => clearCompatibilityNotice(null)}
          dismissLabel={t("common.dismiss")}
          className="rounded-none border-x-0 border-b-0 border-t border-amber-300/50 bg-amber-50 px-2.5 py-1.5 text-xs text-amber-950 dark:border-amber-700/50 dark:bg-amber-950/20 dark:text-amber-100"
        />
      )}
      <OfflineConnectDialog
        open={offlineOpen}
        onOpenChange={setOfflineOpen}
        noNetwork={noNetwork}
      />

      <div className="border-t px-2.5 py-1.5 text-[11px] text-muted-foreground">
        <div className="flex items-center gap-1">
          <ControlHint content={connectionHint ?? t("profile.open")}>
            <button
              type="button"
              data-testid="open-profile"
              onClick={() => setProfileOpen(true)}
              aria-description={connectionHint}
              className="flex min-h-10 min-w-0 flex-1 items-center gap-2.5 rounded-md px-1 text-left hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <span className="sr-only">{t("profile.open")}</span>
              <span className="relative shrink-0">
                <IdentityGlyph
                  seed={myAccountId || myId || username}
                  size={34}
                  title={displayName}
                />
                {(!ready || invisible !== undefined) && (
                  <PresenceDot
                    status={ready && !invisible ? "online" : "offline"}
                    size="md"
                    className="pointer-events-none absolute -bottom-0.5 -right-0.5"
                  />
                )}
              </span>
              <span className="min-w-0 flex-1">
                <span
                  data-testid="sidebar-own-name"
                  className="block truncate text-sm font-semibold text-foreground"
                >
                  {displayName}
                </span>
                {connection !== "ready" && (
                  <span className="flex items-center gap-1.5">
                    {connection === "searching" ? (
                      <span
                        aria-hidden="true"
                        className="discovery-radar size-4 shrink-0 text-signal"
                      />
                    ) : connection === "starting" ||
                      connection === "reconnecting" ? (
                      <span
                        aria-hidden="true"
                        className={cn(
                          "connection-pulse",
                          connection === "reconnecting"
                            ? "text-attention"
                            : "text-signal",
                        )}
                      />
                    ) : connection === "no-network" ||
                      connection === "failed" ? (
                      <WifiOff
                        aria-hidden="true"
                        className="size-3.5 shrink-0"
                      />
                    ) : null}
                    <span
                      data-testid="connection-status"
                      className={cn(
                        "min-w-0 flex-1 truncate",
                        connection === "failed" && "text-destructive",
                        connection === "no-network" && "text-attention",
                      )}
                    >
                      {t(`sidebar.connection.${connection}`)}
                    </span>
                  </span>
                )}
              </span>
            </button>
          </ControlHint>
          {ready && myAccountId && (
            <PersonalStatus
              key={sessionScope}
              accountId={myAccountId}
              own
              mode="shortcut"
            />
          )}
          {utilitiesHost ? (
            <div className="contents" ref={utilitiesHost} />
          ) : (
            <SidebarUtilities />
          )}
        </div>
        <div className="mt-0.5 flex items-center gap-1.5 px-1">
          {ssid ? (
            <Wifi className="h-3.5 w-3.5 shrink-0" />
          ) : (
            <Network className="h-3.5 w-3.5 shrink-0" />
          )}
          <span
            className="min-w-0 flex-1 truncate"
            title={ssid ?? t("sidebar.localNetwork")}
          >
            {ssid ?? t("sidebar.localNetwork")}
          </span>
          {themeCrest && (
            <img
              src={themeCrest}
              alt=""
              data-testid="theme-crest"
              title={t("settings.theme")}
              className="h-4 w-4 shrink-0 object-contain"
            />
          )}
          <ControlHint content={onlineHint}>
            <span
              data-testid="lan-online-count"
              role="group"
              tabIndex={0}
              aria-label={onlineHint}
              className="flex shrink-0 cursor-help items-center gap-1.5 rounded px-1 tabular-nums hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
            >
              <PresenceDot
                status={onlinePeople > 0 ? "online" : "offline"}
                size="sm"
              />
              <span aria-hidden="true" className="[@media(hover:none)]:hidden">
                {onlinePeople}
              </span>
              <span
                aria-hidden="true"
                className="hidden [@media(hover:none)]:inline"
              >
                {t("sidebar.onlineShort", { count: onlinePeople })}
              </span>
            </span>
          </ControlHint>
        </div>
        <PresenceAvailability />
      </div>

      {/* Right-edge resize handle: drag to resize (persisted), double-click to reset. The
          hit area is a few px wide; a hairline highlights in the signal accent on hover. */}
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label={t("sidebar.resize")}
        aria-valuemin={MIN_WIDTH}
        aria-valuemax={MAX_WIDTH}
        aria-valuenow={width}
        aria-valuetext={`${width} px`}
        tabIndex={0}
        data-testid="sidebar-resize-handle"
        onPointerDown={onPointerDown}
        onDoubleClick={reset}
        onKeyDown={onKeyDown}
        className="group absolute inset-y-0 right-0 z-20 w-1.5 translate-x-1/2 touch-none cursor-col-resize outline-none"
      >
        <span
          aria-hidden
          className="absolute inset-y-0 left-1/2 w-px -translate-x-1/2 bg-transparent transition-[background-color,width] group-hover:bg-signal group-focus-visible:w-[3px] group-focus-visible:bg-signal"
        />
      </div>

      <Dialog
        open={renameId !== null}
        onOpenChange={(o) =>
          !o && !aliasSaving && !submittingRename && setRenameId(null)
        }
      >
        <DialogContent
          onCloseAutoFocus={restoreConversation}
          className="max-w-sm"
        >
          <DialogHeader>
            <DialogTitle>
              {renamingOwnedChannel
                ? t("sidebar.renameChannelTitle")
                : renameId && channels.some((c) => c.channel_id === renameId)
                  ? t("workspace.channelAlias")
                  : t("sidebar.renameTitle")}
            </DialogTitle>
          </DialogHeader>
          <Input
            autoFocus
            disabled={aliasSaving || renameOperation.busy}
            aria-label={t(
              renamingOwnedChannel
                ? "sidebar.renameChannelTitle"
                : "sidebar.aliasPlaceholder",
            )}
            value={renameDraft}
            onChange={(e) => setRenameDraft(e.target.value)}
            onKeyDown={(e) => {
              if (
                e.key === "Enter" &&
                !e.nativeEvent.isComposing &&
                e.nativeEvent.keyCode !== 229 &&
                !e.repeat
              )
                commitRename();
            }}
            placeholder={
              renamingOwnedChannel
                ? t("sidebar.channelNamePlaceholder")
                : t("sidebar.aliasPlaceholder")
            }
          />
          {scopeChanged && (
            <p role="alert">{t("workspace.renameScopeChanged")}</p>
          )}
          {aliasFailed && <p role="alert">{t("workspace.renameFailed")}</p>}
          <GroupControlStatus
            outcome={renameOperation.outcome}
            cancelRequested={renameOperation.cancelRequested}
          />
          <div className="flex justify-end gap-2">
            <Button
              variant="ghost"
              disabled={aliasSaving || submittingRename}
              onClick={() => setRenameId(null)}
            >
              {t(renameOperation.busy ? "common.close" : "common.cancel")}
            </Button>
            <Button
              disabled={
                scopeChanged ||
                aliasSaving ||
                renameOperation.busy ||
                (!!renameId && !!ownedChannel(renameId) && !renameDraft.trim())
              }
              onClick={commitRename}
            >
              {t("common.save")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
      {deletingChat?.scope === dialogScope && (
        <DeleteChatDialog
          key={`${owner}:${generation}:${deletingChat.id}`}
          onCloseAutoFocus={restoreConversation}
          channelId={deletingChat.id}
          name={deletingChat.name}
          onClose={() => setDeletingChat(null)}
        />
      )}
    </aside>
  );
}
