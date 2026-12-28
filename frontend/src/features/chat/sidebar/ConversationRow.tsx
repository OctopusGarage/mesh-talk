import { useContactPreview } from "./useContactPreview";
import { useConcealed } from "@/store/messageConcealment";
import { GroupVoiceInviteIndicator } from "../GroupVoiceControls";
import { useSettings } from "@/store/settings";
import { captureRuntimeOwner } from "@/store/ownership";
import { useState } from "react";
import {
  BellOff,
  Bookmark,
  MoreHorizontal,
  Pencil,
  Pin,
  PinOff,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Badge } from "@/components/ui/badge";
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuTrigger,
} from "@/components/ui/context-menu";
import { IdentityGlyph, PresenceDot } from "@/components/identity";
import { GroupAvatar } from "@/components/GroupAvatar";
import { cn } from "@/lib/utils";
import { formatTime } from "@/lib/format";
import { convKey, useChat, type Conversation } from "@/store/chat";
import {
  presenceLabel,
  groupPresenceLabel,
  presenceStatus,
  usePresence,
  OFFLINE,
} from "@/store/presence";
import { ContactContextMenu } from "../HiddenContactsDialog";
import { MemberProfileDialog } from "../MemberProfileDialog";
import { useDrafts } from "@/store/drafts";
import { useAuth } from "@/store/auth";
import { usePacks } from "@/store/packs";
import { messageSummary } from "@/lib/messagePresentation";
import { useNewGroupAnnouncement } from "../useGroupAnnouncement";

export function ConversationRow({
  conv,
  subtitle,
  prioritizeSubtitle,
  temporary,
  channel,
  personal = false,
  neverChatted,
  pinned,
  personalAction,
  onTogglePin,
  onRename,
  onHide,
  onDelete,
  navIndex,
  listPosition,
  listSize,
}: {
  conv: Conversation;
  subtitle: string;
  prioritizeSubtitle?: boolean;
  temporary?: boolean;
  channel?: boolean;
  personal?: boolean;
  neverChatted?: boolean;
  pinned: boolean;
  personalAction?: React.ReactNode;
  onTogglePin: () => void;
  onRename: () => void;
  onHide?: () => void;
  onDelete?: () => void;
  navIndex?: number;
  listPosition: number;
  listSize: number;
}) {
  const { t } = useTranslation();
  const muted = useSettings(
    (s) => conv.kind === "channel" && s.mutedGroups.includes(conv.id),
  );
  const newAnnouncement = useNewGroupAnnouncement(channel ? conv.id : "");
  const packs = usePacks((s) => s.packs);
  const [actionsOpen, setActionsOpen] = useState(false);
  const [profileOpen, setProfileOpen] = useState(false);
  const active = useChat((s) => s.active);
  const unread = useChat((s) => s.unread[convKey(conv)] ?? 0);
  const mentionCount = useChat(
    (s) =>
      Object.values(s.ledger[convKey(conv)] ?? {}).filter(
        (entry) => !entry.seen && !entry.suppressed && entry.mentioned,
      ).length,
  );
  const mentioned = conv.kind === "channel" && mentionCount > 0;
  const history = useChat((s) => s.messages[convKey(conv)]);
  const open = useChat((s) => s.open);
  const isActive = active != null && convKey(active) === convKey(conv);
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const draft = useDrafts((s) =>
    s.owner === owner &&
    s.generation === generation &&
    !isActive &&
    !prioritizeSubtitle
      ? (s.texts[convKey(conv)] ?? "")
      : "",
  );
  const draftProtection = useDrafts((s) =>
    s.owner === owner && s.generation === generation
      ? s.protections[convKey(conv)]
      : undefined,
  );
  const showDraft =
    !isActive && !prioritizeSubtitle && (!!draft.trim() || !!draftProtection);
  const draftPreview = draftProtection
    ? t("protectedMessage.label")
    : draft.replace(/\s+/g, " ").trim();
  // Subscribe to the rendered dot and text. Device evidence and expiry
  // countdowns change more often than these presentation values.
  const contact = !channel && !personal;
  const status = usePresence((s) =>
    presenceStatus(contact ? (s.map[conv.id] ?? OFFLINE) : OFFLINE),
  );
  const statusLabel = usePresence((s) =>
    contact ? presenceLabel(s.map[conv.id] ?? OFFLINE, t) : "",
  );
  const { rowRef, preview } = useContactPreview(
    !channel &&
      !personal &&
      !neverChatted &&
      !history &&
      !isActive &&
      !showDraft
      ? conv.id
      : undefined,
    owner,
    generation,
  );
  const latest = history ? history[history.length - 1] : preview;
  const { hidden } = useConcealed(convKey(conv), latest?.id);
  const lastTime = latest ? formatTime(latest.wallClock) : null;
  const message =
    !prioritizeSubtitle && latest
      ? hidden
        ? t("protectedMessage.localLabel")
        : messageSummary(latest, t, packs)
      : "";
  const groupLabel = usePresence((s) =>
    channel && !personal && !prioritizeSubtitle && !message
      ? groupPresenceLabel(s.map[conv.id] ?? OFFLINE, t)
      : "",
  );
  const summary = prioritizeSubtitle
    ? subtitle
    : message || (personal ? subtitle : groupLabel);

  const actions = (
    <>
      <ContextMenuItem
        onSelect={() => {
          setActionsOpen(false);
          onRename();
        }}
        data-testid={`conversation-rename-${conv.id}`}
        aria-label={`${t("sidebar.rename")} ${conv.name}`}
        className="flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-sm hover:bg-accent"
      >
        <Pencil className="h-3.5 w-3.5" />
        {t("sidebar.rename")}
      </ContextMenuItem>
      <ContextMenuItem
        onSelect={() => {
          setActionsOpen(false);
          onTogglePin();
        }}
        data-testid={`conversation-pin-${conv.id}`}
        aria-label={`${t(pinned ? "sidebar.unpin" : "sidebar.pin")} ${conv.name}`}
        className="flex w-full items-center gap-2 rounded-md px-2 py-2 text-left text-sm hover:bg-accent"
      >
        {pinned ? (
          <PinOff className="h-3.5 w-3.5" />
        ) : (
          <Pin className="h-3.5 w-3.5" />
        )}
        {t(pinned ? "sidebar.unpin" : "sidebar.pin")}
      </ContextMenuItem>
      {channel && (
        <ContextMenuItem
          onSelect={() => {
            const lease = captureRuntimeOwner();
            void useSettings
              .getState()
              .setGroupMuted(conv.id, !muted)
              .catch(() => {
                if (lease.current())
                  useChat.setState({
                    error: `${conv.name} — ${t("sidebar.muteFailed")}`,
                  });
              });
          }}
        >
          {muted
            ? t("sidebar.unmuteGroup", "Unmute group notifications")
            : t("sidebar.muteGroup", "Mute group notifications")}
        </ContextMenuItem>
      )}
      {channel && onHide && (
        <ContextMenuItem
          onSelect={() => {
            setActionsOpen(false);
            onHide();
          }}
          className="flex w-full items-center rounded-md px-2 py-2 text-left text-sm hover:bg-accent"
        >
          {t("sidebar.hideChannel")}
        </ContextMenuItem>
      )}
      {onDelete && (
        <ContextMenuItem
          onSelect={() => {
            setActionsOpen(false);
            onDelete();
          }}
          data-testid={`conversation-delete-${conv.id}`}
          className="flex w-full items-center rounded-md px-2 py-2 text-left text-sm text-destructive hover:bg-accent"
        >
          {t("conversationDeletion.delete")}
        </ContextMenuItem>
      )}
    </>
  );

  const row = (
    <div
      ref={rowRef}
      data-layout-key={convKey(conv)}
      role="group"
      aria-label={`${listPosition} / ${listSize}`}
      className={cn(
        "conversation-row group relative flex w-full items-center gap-2.5 rounded-md px-2.5 py-2 text-left",
        !channel && !personal && "isolate",
        !personal &&
          (unread > 0 || muted) &&
          "pr-10 [@media(hover:none)]:pr-12",
        isActive && "forced-colors:border-l-4 forced-colors:border-[Highlight]",
        isActive || actionsOpen ? "bg-signal/10" : "hover:bg-accent/45",
      )}
    >
      {!channel && !personal && (
        <button
          type="button"
          onClick={() => setProfileOpen(true)}
          data-testid={`contact-profile-${conv.id}`}
          title={statusLabel}
          aria-description={statusLabel}
          aria-label={t("memberProfile.viewNamed", { name: conv.name })}
          className="relative shrink-0 rounded-full outline-none focus-visible:ring-2 focus-visible:ring-ring"
        >
          <IdentityGlyph
            seed={conv.id}
            size={36}
            title={conv.name}
            className="pointer-events-none"
          />
          <PresenceDot
            status={status}
            size="md"
            label={statusLabel}
            className="pointer-events-none absolute -bottom-0.5 -right-0.5"
          />
        </button>
      )}
      <button
        onClick={() => open(conv)}
        data-conv-option
        data-nav-position={listPosition}
        data-virtual-index={navIndex}
        data-testid={`conversation-row-${conv.id}`}
        aria-current={isActive ? "true" : undefined}
        className={cn(
          "flex min-w-0 flex-1 items-center gap-2.5 rounded-md text-left focus-visible:outline-none",
          // Extend the DM target to the row edges, beneath the avatar and menu.
          !channel && !personal && "after:absolute after:inset-0 after:-z-10",
        )}
      >
        {personal && (
          <span
            className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md bg-signal/10 text-signal"
            aria-hidden="true"
          >
            <Bookmark className="h-5 w-5" />
          </span>
        )}
        {channel && (
          <div className="relative shrink-0">
            <GroupAvatar channelId={conv.id} size={36} title={conv.name} />
          </div>
        )}
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-baseline gap-2">
            <span
              title={conv.name}
              className={cn(
                "min-w-0 flex-1 truncate text-sm leading-5",
                unread || isActive ? "font-semibold" : "font-medium",
              )}
            >
              {temporary && (
                <span
                  aria-label={t("temporary.title")}
                  title={t("temporary.title")}
                >
                  ⏳{" "}
                </span>
              )}
              {conv.name}
            </span>
            {channel && <GroupVoiceInviteIndicator group={conv.id} />}
            {lastTime && (
              <span className="sidebar-row-time shrink-0 text-xs tabular-nums text-muted-foreground group-hover:opacity-0 group-focus-within:opacity-0">
                {lastTime}
              </span>
            )}
          </div>
          {(showDraft || summary || mentioned || newAnnouncement) && (
            <div
              className="flex min-w-0 items-baseline gap-1 text-xs leading-4 text-muted-foreground"
              title={[
                mentioned ? t("sidebar.mentionedYou") : null,
                newAnnouncement ? t("groupMetadata.newAnnouncement") : null,
                showDraft ? `${t("drafts.label")} ${draftPreview}` : summary,
              ]
                .filter(Boolean)
                .join(" ")}
            >
              {mentioned && (
                <span className="truncate font-medium text-destructive">
                  {t("sidebar.mentionedYou")}
                </span>
              )}
              {newAnnouncement && (
                <span className="truncate font-medium text-signal">
                  {t("groupMetadata.newAnnouncement")}
                </span>
              )}
              <span className="min-w-0 flex-1 truncate">
                {showDraft ? (
                  <>
                    <span className="text-destructive">
                      {t("drafts.label")}
                    </span>{" "}
                    {draftPreview}
                  </>
                ) : (
                  summary
                )}
              </span>
            </div>
          )}
        </div>
      </button>
      {muted && (
        <BellOff
          className="h-3.5 w-3.5 shrink-0 text-muted-foreground"
          aria-label={t("sidebar.mutedIndicator")}
        />
      )}
      {unread > 0 && muted && !mentioned && (
        <span
          aria-label={t("sidebar.mutedUnread", { count: unread })}
          className="h-2 w-2 rounded-full bg-muted-foreground"
        />
      )}
      {unread > 0 && (!muted || mentioned) && (
        <Badge className="bg-signal font-mono text-[11px] text-primary-foreground">
          {muted ? Math.min(unread, mentionCount) : unread}
        </Badge>
      )}
      {personal && personalAction}
      {!personal && (
        <button
          type="button"
          data-testid={`conversation-actions-${conv.id}`}
          title={t("sidebar.moreActions")}
          aria-label={`${t("sidebar.moreActions")} ${conv.name}`}
          aria-haspopup="menu"
          aria-expanded={actionsOpen}
          onClick={(event) => {
            const rect = event.currentTarget.getBoundingClientRect();
            // Use the row's existing context-menu trigger so both entry points
            // share actions, disabled states and destructive confirmations.
            event.currentTarget.dispatchEvent(
              new MouseEvent("contextmenu", {
                bubbles: true,
                cancelable: true,
                button: 2,
                clientX: rect.left,
                clientY: rect.bottom,
              }),
            );
          }}
          className={cn(
            "absolute right-1 top-1/2 flex h-8 w-8 -translate-y-1/2 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring [@media(hover:none)]:h-11 [@media(hover:none)]:w-11 [@media(hover:none)]:opacity-100",
            actionsOpen
              ? "bg-accent opacity-100"
              : "opacity-0 group-hover:opacity-100 group-focus-within:opacity-100",
          )}
        >
          <MoreHorizontal className="h-4 w-4" />
        </button>
      )}
    </div>
  );
  if (personal) return row;
  if (channel)
    return (
      <ContextMenu onOpenChange={setActionsOpen}>
        <ContextMenuTrigger asChild>{row}</ContextMenuTrigger>
        <ContextMenuContent>{actions}</ContextMenuContent>
      </ContextMenu>
    );
  return (
    <>
      <ContactContextMenu
        account={conv.id}
        name={conv.name}
        actions={actions}
        onOpenChange={setActionsOpen}
      >
        {row}
      </ContactContextMenu>
      <MemberProfileDialog
        target={profileOpen ? { name: conv.name, accountId: conv.id } : null}
        onOpenChange={setProfileOpen}
      />
    </>
  );
}
