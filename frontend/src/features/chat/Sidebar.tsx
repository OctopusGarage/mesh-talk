import { DriveDialog } from "./drive/DriveDialog";
import { useAppDisplayName } from "@/lib/appIconTheme";
import { DeleteChatDialog } from "./DeleteChatDialog";
import { GroupControlStatus } from "./GroupControlStatus";
import { useGroupControlOperation } from "./useGroupControlOperation";
import { canManageChannel } from "./channelPermissions";
import { NearbyDialog } from "./nearby/NearbyDialog";
import { FavoritesDialog } from "./favorites/FavoritesDialog";
import {
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { ChevronDown, Network, Radar, Wifi, WifiOff, X } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { IdentityGlyph, PresenceDot } from "@/components/identity";
import { Logo } from "@/components/Logo";
import { cn } from "@/lib/utils";
import { usePacks } from "@/store/packs";
import { CreateChannelDialog } from "./CreateChannelDialog";
import { SearchDialog } from "./SearchDialog";
import { FilesTray } from "./FilesTray";
import { UnreadMessages } from "./UnreadMessages";
import { OfflineConnectDialog } from "./OfflineConnectDialog";
import { useContactPolicy } from "@/store/contactPolicy";
import { ProfileDialog } from "./ProfileDialog";
import { useAuth } from "@/store/auth";
import { chat, diag } from "@/lib/api";
import { convKey, useChat } from "@/store/chat";
import { usePrivacy } from "@/store/privacy";
import { hasReconnectingPresence, usePresence } from "@/store/presence";
import {
  conversationList,
  groupContacts,
  type ConversationListRow,
  sidebarPeopleCounts,
} from "./sidebar/conversationList";
import { ConversationSection } from "./sidebar/ConversationSection";
import { PANE_OVERSCROLL } from "../../lib/desktopScroll";
import { SidebarUtilities } from "./sidebar/SidebarUtilities";
import {
  MIN_WIDTH,
  MAX_WIDTH,
  useSidebarWidth,
} from "./sidebar/useSidebarWidth";
import { useConversationNavigation } from "./sidebar/useConversationNavigation";
import { useSerialPoll } from "./useSerialPoll";
import { CONNECTION_LABEL, connectionState } from "./connectionState";
import { PresenceAvailability } from "./PresenceAvailability";

function SectionLabel({
  children,
  action,
}: {
  children: React.ReactNode;
  action?: React.ReactNode;
}) {
  return (
    <div className="flex flex-wrap items-center justify-between gap-x-1 px-2.5 pb-1.5 pt-4 text-[11px] font-semibold uppercase tracking-[0.11em] text-muted-foreground">
      <span>{children}</span>
      {action}
    </div>
  );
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
  const unread = useChat((s) => s.unread);
  const count = useMemo(
    () =>
      expanded
        ? 0
        : rows.reduce((sum, row) => sum + (unread[convKey(row.conv)] ?? 0), 0),
    [expanded, rows, unread],
  );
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
      {count > 0 && (
        <span
          aria-label={t("conversation.unreadSummary", { count })}
          className="rounded-full bg-primary px-1.5 text-[11px] text-primary-foreground"
        >
          {count > 999 ? "999+" : count}
        </span>
      )}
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

export function Sidebar() {
  const { t } = useTranslation();
  const [deletingChat, setDeletingChat] = useState<{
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
  // The active theme's crest (a brand theme) replaces the app mark in the footer, so the
  // chosen club/national/Messi identity is always present without shouting.
  const togglePinned = useChat((s) => s.togglePinned);
  const setChannelHidden = useChat((s) => s.setChannelHidden);
  const setAlias = useChat((s) => s.setAlias);
  const renameChannel = useChat((s) => s.renameChannel);
  const myId = useChat((s) => s.myId);
  const myAccountId = useChat((s) => s.myAccountId);
  const ready = useChat((s) => s.ready);
  // Known online people — distinct OTHER accounts that are presence-ONLINE (the same
  // signal the conversation-row dots use, so the count always matches the visible green dots).
  // Excludes post-office relays (infrastructure, not people) and our own other devices, and
  // ignores roster entries that are merely lingering (seen, but past the online window) so the
  // number doesn't drift from what's actually online.
  const presenceMap = usePresence((s) => s.map);
  const { networkPeople, onlinePeople } = useMemo(
    () =>
      sidebarPeopleCounts(
        peers,
        presenceMap,
        myAccountId,
        hiddenContacts,
        policyLoaded,
      ),
    [peers, presenceMap, myAccountId, hiddenContacts, policyLoaded],
  );
  const bootFailed = useChat((s) => s.bootFailed);
  const username = useAuth((s) => s.user?.username ?? "");
  // The peer-facing display name (nickname) shown in the identity header; falls back to
  // the login username. `username` is kept as the stable last-resort id/avatar seed.
  const displayName = useAuth(
    (s) => s.user?.display_name || s.user?.username || "",
  );
  const { width, onPointerDown, reset, onKeyDown } = useSidebarWidth();

  // Inline rename dialog state (a contact id + a draft alias). Kept local/primitive.
  const [renameId, setRenameId] = useState<string | null>(null);
  const [renameDraft, setRenameDraft] = useState("");
  const renameOperation = useGroupControlOperation(renameId);
  // The own-profile dialog (avatar + display name editing), opened from the identity header.
  const [profileOpen, setProfileOpen] = useState(false);
  // The Wi-Fi network (SSID) we're on — Mesh-Talk is LAN-scoped, so show which network the
  // peers around us share. Polled (it can change when you switch networks); null when wired
  // or the OS withholds it.
  const [ssid, setSsid] = useState<string | null>(null);
  // Whether this device has no usable (non-loopback) network interface at all — the strongest
  // "you're stranded" signal, which sharpens the offline-connect prompt's wording.
  const [noNetwork, setNoNetwork] = useState(false);
  const reconnecting = hasReconnectingPresence(presenceMap, myAccountId);
  const connection = connectionState({
    bootFailed,
    ready,
    noNetwork,
    onlinePeople,
    reconnecting,
  });
  // Optional diagnostics start after the runtime is ready, so OS inventory
  // and SSID subprocesses do not compete with opening the profile.
  useSerialPoll(
    ready,
    60_000,
    () => chat.networkName(),
    setSsid,
    () => {},
    "connectivity",
  );
  useSerialPoll(
    ready,
    60_000,
    () => diag.networkInfo(),
    (info) => setNoNetwork(info.interfaces.length === 0),
    () => {},
    "connectivity",
  );

  // "Offline direct connect" prompt — surfaces only when stranded: the node is up but, after a
  // grace period (discovery's startup burst gets a fair chance), still nobody is online around
  // us. Dismissible per session; also always reachable from the diagnostics Troubleshoot tab.
  const [offlineOpen, setOfflineOpen] = useState(false);
  const [strandedDismissed, setStrandedDismissed] = useState(false);
  const [graceElapsed, setGraceElapsed] = useState(false);
  useEffect(() => {
    if (!ready) return;
    const id = setTimeout(() => setGraceElapsed(true), 20_000);
    return () => clearTimeout(id);
  }, [ready]);
  const stranded =
    ready &&
    graceElapsed &&
    networkPeople === 0 &&
    !reconnecting &&
    !strandedDismissed;

  // A channel I own: renaming it changes the shared (synced) name for everyone. A contact —
  // or a channel I don't own (the core would reject the change) — gets a personal alias
  // instead. Single source of truth for that distinction, used by the rename flow + dialog.
  const ownedChannel = (id: string) =>
    channels.find((c) => c.channel_id === id && canManageChannel(c, myId));

  const startRename = (id: string, current: string) => {
    setRenameId(id);
    // For a channel I own we edit the real (synced) name; otherwise the personal alias.
    setRenameDraft(
      ownedChannel(id) ? current : (favorites[id]?.custom_alias ?? current),
    );
  };
  const commitRename = () => {
    if (renameId) {
      const owned = ownedChannel(renameId);
      if (owned) {
        const next = renameDraft.trim();
        if (next && next !== owned.name) {
          void renameOperation.run(
            () => renameChannel(renameId, next),
            () => setRenameId(null),
          );
          return;
        }
      } else {
        void setAlias(renameId, renameDraft);
      }
    }
    setRenameId(null);
  };
  // The dialog's title + placeholder switch to channel wording when renaming a channel I own.
  const renamingOwnedChannel =
    renameId !== null && ownedChannel(renameId) !== undefined;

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
  const [expandedScope, setExpandedScope] = useState<string | null>(null);
  const offlineId = useId();
  const showOffline = expandedScope === sessionScope;
  const { visible: accountRows, folded } = useMemo(
    () => groupContacts(sourceAccountRows, presenceMap),
    [sourceAccountRows, presenceMap],
  );
  const pinnedCount = pinnedRows.length;
  const offlineCount = showOffline ? folded.length : 0;
  const listSize = showOffline ? totalRows : totalRows - folded.length;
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
    accountRows.length,
    listSize,
    offlineCount,
  );
  const sectionProps = {
    listSize,
    scrollParent: navScrollParent,
    onRangeChanged: focusVirtualRow,
    onTogglePin: togglePinned,
    onRename: startRename,
    onHide: setChannelHidden,
    onDelete: (id: string, name: string) => setDeletingChat({ id, name }),
  };

  return (
    <aside
      data-testid="sidebar"
      style={{ width }}
      className="sidebar-container relative flex shrink-0 flex-col border-r bg-[hsl(var(--shell-rail))]"
    >
      {/* Conversation title and search live above the list. The drag region and
          titlebar inset leave room for native window controls. */}
      <div
        className="sidebar-heading border-b px-3.5 pb-3 pt-4"
        data-testid="self-identity"
        data-tauri-drag-region
        data-titlebar-inset="left"
      >
        <div className="mb-3 flex items-center gap-2.5 font-display text-[16px] font-semibold tracking-tight">
          <Logo size={27} />
          <SidebarBrandText />
        </div>
        <SearchDialog />
        <div
          className={
            owner ? "grid grid-cols-[auto_auto_minmax(0,1fr)]" : undefined
          }
        >
          <FavoritesDialog key={sessionScope} />
          <NearbyDialog
            key={`nearby:${sessionScope}`}
            ready={ready && !!owner}
          />
          {owner && (
            <DriveDialog
              key={`drive-${sessionScope}`}
              owner={owner}
              accounts={accounts}
              channels={channels}
            />
          )}
        </div>
        <ProfileDialog open={profileOpen} onOpenChange={setProfileOpen} />
      </div>

      <nav
        data-testid="conversation-nav"
        ref={attachNav}
        aria-label={t("conversation.list")}
        onKeyDown={onNavKeyDown}
        onPointerDownCapture={cancelPendingFocus}
        className={`flex-1 overflow-y-auto ${PANE_OVERSCROLL} px-2 pb-3`}
      >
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

        <SectionLabel>{t("sidebar.directMessages")}</SectionLabel>
        {!policyLoaded && (
          <div
            className="px-2.5 py-2 text-xs text-muted-foreground"
            role={policyError ? "alert" : "status"}
          >
            {t(policyError ? "contactVisibility.loadError" : "common.loading")}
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
          firstPosition={pinnedCount + 1}
          listRef={virtualAccountsRef}
        />

        {folded.length > 0 && (
          <div className="mt-1">
            <OfflineContactsToggle
              rows={folded}
              controls={offlineId}
              expanded={showOffline}
              onToggle={() =>
                setExpandedScope(showOffline ? null : sessionScope)
              }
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

        <SectionLabel action={<CreateChannelDialog />}>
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
          firstPosition={pinnedCount + accountRows.length + offlineCount + 1}
          listRef={virtualChannelsRef}
        />
        {previousAccountRows.length > 0 && (
          <details
            data-testid="previous-account-groups"
            className="px-2.5 pt-3 text-xs text-muted-foreground"
          >
            <summary className="cursor-pointer rounded-md py-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              {t("sidebar.previousAccountGroups", {
                count: previousAccountRows.length,
              })}
            </summary>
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
            <summary className="cursor-pointer rounded-md py-2 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring">
              {t("sidebar.hiddenChannels", { count: hiddenChannels.length })}
            </summary>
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
                    onClick={() => void setChannelHidden(row.id, false)}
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
        className="sidebar-tools grid min-w-0 grid-cols-2 gap-1 border-t px-2 py-1.5"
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
      <OfflineConnectDialog
        open={offlineOpen}
        onOpenChange={setOfflineOpen}
        noNetwork={noNetwork}
      />

      <div className="border-t px-2.5 py-2 text-[11px] text-muted-foreground">
        <button
          type="button"
          data-testid="open-profile"
          onClick={() => setProfileOpen(true)}
          title={t("profile.open")}
          className="mb-1 flex min-h-10 w-full items-center gap-2.5 rounded-md px-1 text-left hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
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
            <span className="block truncate text-xs text-muted-foreground">
              {t("redesign.localIdentity")}
            </span>
          </span>
        </button>
        <div className="flex items-center gap-2 font-medium text-foreground">
          {connection === "starting" || connection === "searching" ? (
            <Radar
              aria-hidden="true"
              className="h-3.5 w-3.5 shrink-0 text-signal"
            />
          ) : (
            <PresenceDot
              status={
                connection === "ready"
                  ? "online"
                  : connection === "reconnecting"
                    ? "reconnecting"
                    : "offline"
              }
              size="sm"
            />
          )}
          <span
            data-testid="connection-status"
            className={cn(
              "min-w-0 flex-1 truncate",
              connection === "failed" && "text-destructive",
              connection === "no-network" && "text-attention",
            )}
            title={t(CONNECTION_LABEL[connection])}
          >
            {t(CONNECTION_LABEL[connection])}
          </span>
          <SidebarUtilities />
        </div>
        <div className="mt-1 flex items-center gap-1.5 pl-4.5">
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
          {/* Client-relative headcount — restored from the old footer text; a breathing signal dot +
            the number of people currently observed by this client. Always visible (the SSID can
            grow long and truncate), with the full phrase in the tooltip. */}
          <span
            data-testid="lan-online-count"
            className="flex shrink-0 items-center gap-1 tabular-nums"
            title={t("sidebar.peopleOnLan", { count: onlinePeople })}
            aria-label={t("sidebar.peopleOnLan", { count: onlinePeople })}
          >
            <PresenceDot
              status={onlinePeople > 0 ? "online" : "offline"}
              size="sm"
            />
            {t("sidebar.onlineShort", { count: onlinePeople })}
          </span>
          {/* App's own brand mark — always present (kept distinct from the theme crest above). */}
          <Logo size={16} className="ml-1.5 shrink-0 opacity-60" />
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
        onOpenChange={(o) => !o && setRenameId(null)}
      >
        <DialogContent className="max-w-sm">
          <DialogHeader>
            <DialogTitle>
              {renamingOwnedChannel
                ? t("sidebar.renameChannelTitle")
                : t("sidebar.renameTitle")}
            </DialogTitle>
          </DialogHeader>
          <Input
            autoFocus
            disabled={renameOperation.busy}
            value={renameDraft}
            onChange={(e) => setRenameDraft(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && commitRename()}
            placeholder={
              renamingOwnedChannel
                ? t("sidebar.channelNamePlaceholder")
                : t("sidebar.aliasPlaceholder")
            }
          />
          <GroupControlStatus
            outcome={renameOperation.outcome}
            cancelRequested={renameOperation.cancelRequested}
          />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setRenameId(null)}>
              {t("common.cancel")}
            </Button>
            <Button disabled={renameOperation.busy} onClick={commitRename}>
              {t("common.save")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
      {deletingChat && (
        <DeleteChatDialog
          key={`${owner}:${generation}:${deletingChat.id}`}
          channelId={deletingChat.id}
          name={deletingChat.name}
          onClose={() => setDeletingChat(null)}
        />
      )}
    </aside>
  );
}

function SidebarBrandText() {
  const text = useAppDisplayName();
  return (
    <span className="min-w-0 truncate" title={text} dir="auto">
      {text}
    </span>
  );
}
