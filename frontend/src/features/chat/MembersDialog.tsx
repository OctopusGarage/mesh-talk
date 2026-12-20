import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { DeleteChatDialog } from "./DeleteChatDialog";
import { GroupControlStatus, PendingGroupControls } from "./GroupControlStatus";
import { useGroupControlOperation } from "./useGroupControlOperation";
import {
  channelCapabilities,
  canManageChannel,
  canParticipateChannel,
} from "./channelPermissions";
import { ChannelMetadataSettings } from "./ChannelMetadataSettings";
import {
  channelMemberAccounts,
  channelInviteAccounts,
} from "./channelMemberProjection";
import { displayIdentity } from "@/lib/displayIdentity";
import { useEffect, useMemo, useRef, useState } from "react";
import { motion } from "framer-motion";
import {
  Crown,
  LogOut,
  MessageCircle,
  Settings,
  Users,
  UserPlus,
  X,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
  DialogDescription,
  DialogTrigger,
} from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { IdentityCrest } from "@/components/identity";
import {
  fadeSlideUp,
  listStagger,
  MAX_STAGGER_ITEMS,
  useMotionOK,
} from "@/lib/motion";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { chat as chatApi } from "@/lib/api";
import type { ChannelActivityInfo, ChannelMemberInfo } from "@/lib/types";
import {
  OFFLINE,
  presenceLabel,
  presenceStatus,
  usePresence,
} from "@/store/presence";
import { useContactPolicy } from "@/store/contactPolicy";
import { peerAccountKey, rosterProjection } from "@/lib/rosterProjection";
import { visiblePeers } from "@/lib/contactVisibility";
import { VirtualRosterList, VIRTUALIZE_AT } from "./VirtualRosterList";
import { GroupPreferences } from "./GroupPreferences";
import { MemberProfileDialog } from "./MemberProfileDialog";
import type { MemberProfileTarget } from "./memberProfileDetails";

export function MembersDialog({
  dissolved = false,
  renderActions,
  moreTrigger,
}: {
  moreTrigger?: React.RefObject<HTMLButtonElement | null>;
  dissolved?: boolean;
  renderActions?: (settings: React.ReactElement) => React.ReactNode;
}) {
  const { t } = useTranslation();
  const motionOK = useMotionOK();
  const storedMembers = useChat((s) => s.members);
  const storedOwner = useChat((s) => s.channelOwner);
  const active = useChat((s) => s.active);
  const channelId = active?.kind === "channel" ? active.id : null;
  const [liveMembers, setLiveMembers] = useState<{
    channelId: string;
    baseline: { members: ChannelMemberInfo[]; owner: string };
    members: ChannelMemberInfo[];
    owner: string;
    can_manage?: boolean;
    account_access?: import("@/lib/types").AccountGroupAccessInfo | null;
    owner_account_id?: string | null;
  } | null>(null);
  const storedSnapshotRef = useRef({
    members: storedMembers,
    owner: storedOwner,
  });
  useEffect(() => {
    storedSnapshotRef.current = { members: storedMembers, owner: storedOwner };
  }, [storedMembers, storedOwner]);
  const liveSnapshot =
    active?.kind === "channel" &&
    liveMembers?.channelId === active.id &&
    liveMembers.baseline.members === storedMembers &&
    liveMembers.baseline.owner === storedOwner
      ? liveMembers
      : null;
  const members = liveSnapshot?.members ?? storedMembers;
  const channelOwner = liveSnapshot?.owner ?? storedOwner;
  const channel = useChat((s) =>
    s.channels?.find((item) => item.channel_id === channelId),
  );
  const capabilities = channelCapabilities(channel);
  const sharedReference = channel?.shared_reference === true;
  const accountAccess =
    liveSnapshot?.account_access !== undefined
      ? liveSnapshot.account_access
      : channel?.account_access;
  const referenceOnly =
    sharedReference && (!accountAccess || accountAccess.role === "unknown");
  const authority = {
    ...channel,
    owner: channelOwner,
    account_access: accountAccess,
    can_manage: liveSnapshot?.can_manage ?? channel?.can_manage,
    owner_account_id:
      (liveSnapshot?.owner_account_id !== undefined
        ? liveSnapshot.owner_account_id
        : channel?.owner_account_id) ??
      (accountAccess?.role === "owner" ? accountAccess.account_id : null),
  };
  const peers = useChat((s) => s.peers);
  const accounts = useChat((s) => s.accounts);
  const roster = rosterProjection(peers);
  const hiddenContacts = useContactPolicy((s) => s.contacts);
  const policyLoaded = useContactPolicy((s) => s.loaded);
  const favorites = useChat((s) => s.favorites);
  const myId = useChat((s) => s.myId);
  const myAccountId = useChat((s) => s.myAccountId);
  const myName = useAuth((s) => s.user?.display_name || s.user?.username || "");
  const localOwner = useAuth((s) => s.user?.id);
  const authGeneration = useAuth((s) => s.generation);
  const runtimeScope = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  const renameChannel = useChat((s) => s.renameChannel);
  const addMember = useChat((s) => s.addMember);
  const removeMember = useChat((s) => s.removeMember);
  const removeMemberAccount = useChat((s) => s.removeMemberAccount);
  const dissolveChannel = useChat((s) => s.dissolveChannel);
  const transferChannelOwner = useChat((s) => s.transferChannelOwner);
  const leaveChannel = useChat((s) => s.leaveChannel);
  const openConversation = useChat((s) => s.open);
  // Whole presence map (the dialog reads many ids at once; one subscription).
  const presenceMap = usePresence((s) => s.map);
  const [open, setOpen] = useState(false);
  const [refreshingRoster, setRefreshingRoster] = useState(false);
  const departureRef = useRef<HTMLButtonElement>(null);
  const [rosterFailed, failRoster] = useState(false);
  const [activityFailed, failActivity] = useState(false);
  const [rosterRetry, retryRoster] = useState(0);
  const [activityRetry, retryActivity] = useState(0);
  const cancelRef = useRef<HTMLButtonElement>(null);
  const actionSource = useRef<HTMLButtonElement | null>(null);
  const [deleteChatTarget, setDeleteChatTarget] = useState<{
    id: string;
    name: string;
  } | null>(null);
  const [profileTarget, setProfileTarget] =
    useState<MemberProfileTarget | null>(null);
  const [confirming, setConfirming] = useState<string | null>(null);
  const operation = useGroupControlOperation(channelId);
  const busy = operation.busy;
  const [pendingRemoval, setPendingRemoval] = useState<{
    channelId: string;
    id: string;
    name: string;
    account: boolean;
  } | null>(null);
  const removing = busy;
  const [pendingTransfer, setPendingTransfer] = useState<{
    channelId: string;
    id: string;
    name: string;
  } | null>(null);
  const transferring = busy;
  const [confirmLeave, setConfirmLeave] = useState<string | null>(null);
  const leaving = busy;
  const savedLeaveHistory =
    operation.outcome && "status" in operation.outcome
      ? operation.outcome.status.delete_history
      : undefined;
  const [deleteLeaveHistory, setDeleteLeaveHistory] = useState(false);
  useEffect(() => setDeleteLeaveHistory(false), [channelId]);
  const [activitySnapshot, setActivitySnapshot] = useState<{
    channelId: string;
    entries: ChannelActivityInfo[];
  } | null>(null);
  const activity =
    activitySnapshot?.channelId === channelId ? activitySnapshot.entries : [];
  // Pick the frame once per opening. A roster refresh must not move the window.
  const fromMore = useRef(false);
  const [titleDraft, setTitleDraft] = useState<{
    id: string;
    original: string;
    text: string;
  } | null>(null);
  const [smallRoster, setSmallRoster] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const settingsTitle = t(
    capabilities.groupSettings ? "members.groupSettings" : "temporary.settings",
  );
  const settingsTrigger = (
    <Button
      variant="ghost"
      size="sm"
      data-testid="group-settings-trigger"
      onClick={() => {
        fromMore.current = true;
        if (!open || !settingsOpen) setRefreshingRoster(true);
        setSettingsOpen(true);
        setOpen(true);
        setProfileTarget(null);
        setPendingRemoval(null);
        setPendingTransfer(null);
        setConfirmLeave(null);
      }}
    >
      <Settings className="size-4" />
      {settingsTitle}
    </Button>
  );
  const ownMember = members.find((member) => member.user_id === myId);
  useEffect(() => {
    setSettingsOpen(false);
    setLiveMembers(null);
    setTitleDraft(null);
    setProfileTarget(null);
    setPendingRemoval(null);
    setPendingTransfer(null);
    setConfirming(null);
    setConfirmLeave(null);
    setActivitySnapshot(null);
  }, [active?.id, sharedReference]);
  useEffect(() => {
    if (!open || active?.kind !== "channel") return;
    let live = true;
    const baseline = storedSnapshotRef.current;
    void chatApi.channelMembers(active.id).then(
      (info) => {
        if (live) {
          setRefreshingRoster(false);
          failRoster(false);
          setLiveMembers({
            channelId: active.id,
            baseline,
            members: info.members,
            owner: info.owner,
            can_manage: info.can_manage,
            account_access: info.account_access,
            owner_account_id: info.owner_account_id,
          });
        }
      },
      () => {
        if (live) {
          setRefreshingRoster(false);
          failRoster(true);
          setPendingRemoval(null);
          setPendingTransfer(null);
          setConfirmLeave(null);
          setConfirming(null);
        }
      },
    );
    return () => {
      live = false;
    };
  }, [
    open,
    active?.id,
    active?.kind,
    sharedReference,
    settingsOpen,
    rosterRetry,
  ]);
  useEffect(() => {
    if (!open || !settingsOpen || active?.kind !== "channel") return;
    let live = true;
    const requestedChannel = active.id;
    void chatApi.channelActivity(requestedChannel).then(
      (items) => {
        if (live) {
          failActivity(false);
          setActivitySnapshot({ channelId: requestedChannel, entries: items });
        }
      },
      () => {
        if (live) {
          failActivity(true);
          setActivitySnapshot({ channelId: requestedChannel, entries: [] });
        }
      },
    );
    return () => {
      live = false;
    };
  }, [
    open,
    settingsOpen,
    active?.id,
    active?.kind,
    members,
    channelOwner,
    activityRetry,
  ]);

  const confirmRemoval = async () => {
    if (!pendingRemoval || !removeReady || removing) return;
    await operation.run(
      () =>
        (pendingRemoval.account ? removeMemberAccount : removeMember)(
          pendingRemoval.id,
        ),
      () => setPendingRemoval(null),
    );
  };
  const confirmTransfer = async () => {
    if (!pendingTransfer || !transferReady || transferring) return;
    await operation.run(
      () => transferChannelOwner(pendingTransfer.id),
      () => setPendingTransfer(null),
    );
  };
  const finishLeave = async () => {
    if (rosterFailed || confirmLeave !== channelId || leaving) return;
    await operation.run(
      () => leaveChannel(deleteLeaveHistory),
      () => {
        setConfirmLeave(null);
        setOpen(false);
      },
    );
  };

  const statusFor = (accountId: string | null | undefined) =>
    presenceStatus((accountId ? presenceMap[accountId] : undefined) ?? OFFLINE);

  const memberAccounts = useMemo(
    () =>
      channelMemberAccounts(members, roster, {
        deviceId: myId,
        accountId: myAccountId,
        ownerId: channelOwner,
      }),
    [members, roster, myId, myAccountId, channelOwner],
  );
  const animateMembers = motionOK && memberAccounts.length <= MAX_STAGGER_ITEMS;
  // The native channel authority includes certified devices of the owner account.
  // Roster bindings and display names never grant management rights.
  const isOwner =
    !refreshingRoster &&
    !rosterFailed &&
    !referenceOnly &&
    !dissolved &&
    canManageChannel(authority, myId);
  const ownsGroup = (group: (typeof memberAccounts)[number]) =>
    authority.owner_account_id
      ? group.accountId === authority.owner_account_id
      : group.devices.some((device) => device.user_id === channelOwner);
  const eligible = (id: string, account: boolean, transfer: boolean) =>
    isOwner &&
    (transfer ? capabilities.transferOwnership : capabilities.manageMembers) &&
    memberAccounts.some(
      (group) =>
        (account
          ? group.accountId === id
          : !group.accountId && group.representative.user_id === id) &&
        !ownsGroup(group) &&
        !group.devices.some((m) => m.user_id === myId) &&
        (!transfer || group.devices.some((m) => !m.pending)),
    );
  const confirmationName = (
    target: { id: string; name: string },
    account: boolean,
  ) => {
    const group = memberAccounts.find((item) =>
      account
        ? item.accountId === target.id
        : item.representative.user_id === target.id,
    );
    if (!group) return target.name;
    return displayIdentity({
      accountId: group.accountId,
      deviceId: group.representative.user_id,
      fallbackName: group.representative.name,
      accounts,
      peers,
      favorites,
    }).name;
  };
  const removeReady =
    pendingRemoval &&
    pendingRemoval.channelId === channelId &&
    eligible(pendingRemoval.id, pendingRemoval.account, false);
  const transferReady =
    pendingTransfer &&
    pendingTransfer.channelId === channelId &&
    eligible(pendingTransfer.id, true, true);
  useEffect(() => {
    if (pendingTransfer && !transferReady) setPendingTransfer(null);
    if (pendingRemoval && !removeReady) setPendingRemoval(null);
  }, [pendingRemoval, pendingTransfer, removeReady, transferReady]);
  useEffect(() => {
    if (pendingRemoval || pendingTransfer || confirmLeave)
      cancelRef.current?.focus();
    else if (actionSource.current) {
      if (confirming) return;
      (actionSource.current.isConnected
        ? actionSource.current
        : departureRef.current
      )?.focus();
      actionSource.current = null;
    }
  }, [pendingRemoval, pendingTransfer, confirmLeave, confirming]);
  const addable = useMemo(() => {
    if (!policyLoaded || !isOwner || settingsOpen) return [];
    const memberIds = new Set(members.map((member) => member.user_id));
    const memberAccountIds = new Set(
      memberAccounts.map((group) => group.accountId),
    );
    return channelInviteAccounts(
      visiblePeers(peers, hiddenContacts).filter(
        (peer) =>
          peer.account_id &&
          !memberIds.has(peer.user_id) &&
          !memberAccountIds.has(peer.account_id),
      ),
    );
  }, [
    policyLoaded,
    isOwner,
    settingsOpen,
    members,
    memberAccounts,
    peers,
    hiddenContacts,
  ]);

  if (confirming && confirming === channelId && isOwner) {
    return (
      <Dialog
        open={open}
        onOpenChange={(next) => {
          setOpen(next);
          if (!next) setConfirming(null);
        }}
      >
        <DialogContent
          className="max-w-sm"
          data-testid="dissolve-channel-dialog"
        >
          <DialogHeader>
            <DialogTitle>
              {t(channel?.temporary ? "temporary.end" : "members.dissolve")}
            </DialogTitle>
            <DialogDescription>
              {t(
                channel?.temporary
                  ? "temporary.confirm"
                  : "members.dissolveConfirm",
              )}
            </DialogDescription>
          </DialogHeader>
          <GroupControlStatus
            outcome={operation.outcome}
            cancelRequested={operation.cancelRequested}
          />
          <div className="flex justify-end gap-2">
            <Button variant="ghost" onClick={() => setConfirming(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructive"
              disabled={busy}
              data-testid="dissolve-channel-confirm"
              onClick={() => {
                if (active?.kind !== "channel" || active.id !== confirming)
                  return;
                void operation.run(
                  () => dissolveChannel(active.id),
                  () => {
                    setOpen(false);
                    setConfirming(null);
                  },
                );
              }}
            >
              {t(channel?.temporary ? "temporary.end" : "members.dissolve")}
            </Button>
          </div>
        </DialogContent>
      </Dialog>
    );
  }

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        setRefreshingRoster(next);
        setOpen(next);
        if (!next) {
          setProfileTarget(null);
          setPendingRemoval(null);
          setPendingTransfer(null);
          setConfirmLeave(null);
          setSettingsOpen(false);
        }
      }}
    >
      <DialogTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          aria-label={t("members.trigger")}
          title={t("members.trigger")}
          onClick={() => {
            fromMore.current = false;
            setSmallRoster(
              (channel?.member_count ?? memberAccounts.length) <= 3,
            );
            setSettingsOpen(false);
          }}
          data-testid="members-trigger"
        >
          <Users className="h-4 w-4" />
        </Button>
      </DialogTrigger>
      <DialogContent
        frame="panel"
        onCloseAutoFocus={(event) => {
          if (
            fromMore.current &&
            moreTrigger?.current?.isConnected &&
            !confirming
          ) {
            event.preventDefault();
            moreTrigger.current.focus();
          }
        }}
        className={
          !settingsOpen && smallRoster ? "h-[min(22rem,85dvh)]" : undefined
        }
      >
        <DialogHeader>
          <DialogTitle className="flex min-w-0 flex-wrap items-baseline gap-2">
            {settingsOpen ? settingsTitle : t("members.title")}
            {!settingsOpen && (
              <span className="font-display text-base font-normal tabular-nums text-muted-foreground">
                {channelId && presenceMap[channelId]?.member_count != null
                  ? t("presence.groupSummary", {
                      total: presenceMap[channelId].member_count,
                      online: presenceMap[channelId].online_count ?? 0,
                    })
                  : sharedReference
                    ? t("conversation.members", {
                        count: channel?.member_count ?? 0,
                      })
                    : t("presence.groupUpdating")}
              </span>
            )}
          </DialogTitle>
          <DialogDescription
            className={
              settingsOpen || referenceOnly
                ? "break-words [overflow-wrap:anywhere]"
                : "sr-only"
            }
          >
            {settingsOpen
              ? active?.name
              : t(
                  referenceOnly
                    ? "conversation.sharedReference"
                    : "members.description",
                )}
          </DialogDescription>
          {!settingsOpen &&
            sharedReference &&
            channel?.reference_members_complete === false && (
              <p className="text-xs text-muted-foreground">
                {t("members.referencePartial")}
              </p>
            )}
        </DialogHeader>

        {refreshingRoster ? (
          <p role="status" className="text-xs text-muted-foreground">
            {t("common.loading")}
          </p>
        ) : (
          rosterFailed && (
            <div
              role="alert"
              className="flex items-center justify-between gap-2 text-sm"
            >
              {t("members.rosterFailed")}
              <Button
                size="sm"
                variant="outline"
                onClick={() => retryRoster((n) => n + 1)}
              >
                {t("common.retry")}
              </Button>
            </div>
          )
        )}
        {open &&
          settingsOpen &&
          isOwner &&
          channel?.temporary &&
          !sharedReference && (
            <form
              key={`${channel.channel_id}:${channel.name}`}
              className="flex items-center gap-2"
              onSubmit={(event) => {
                event.preventDefault();
                const title = String(
                  new FormData(event.currentTarget).get("title") ?? "",
                ).trim();
                if (!busy && title && title !== channel.name)
                  void operation.run(() =>
                    renameChannel(channel.channel_id, title),
                  );
              }}
            >
              <Input
                name="title"
                required
                pattern=".*\S.*"
                defaultValue={
                  titleDraft?.id === channel.channel_id &&
                  titleDraft.original === channel.name
                    ? titleDraft.text
                    : channel.name
                }
                onChange={(event) =>
                  setTitleDraft({
                    id: channel.channel_id,
                    original: channel.name,
                    text: event.currentTarget.value,
                  })
                }
                aria-label={t("sidebar.renameChannelTitle")}
                disabled={busy}
              />
              <Button type="submit" variant="outline" disabled={busy}>
                {t("common.save")}
              </Button>
            </form>
          )}
        <GroupControlStatus
          outcome={operation.outcome}
          cancelRequested={operation.cancelRequested}
        />
        {channelId && (
          <PendingGroupControls group={channelId} excludeId={operation.id} />
        )}
        {settingsOpen ? (
          <>
            {capabilities.groupSettings &&
              !sharedReference &&
              open &&
              channelId && (
                <ChannelMetadataSettings
                  key={`${channelId}:${localOwner}:${authGeneration}:${runtimeScope}:${myId}:metadata`}
                  channelId={channelId}
                  canManage={
                    isOwner &&
                    !channel?.archived &&
                    !channel?.left &&
                    !channel?.pending_invite
                  }
                />
              )}
            {channelId && (
              <GroupPreferences
                showHistory={!channel?.temporary}
                key={`${channelId}:${localOwner}:${authGeneration}:${runtimeScope}:${myId}`}
                channelId={channelId}
                myId={myId}
                channelOwner={channelOwner}
                dissolved={dissolved}
                sharedReference={sharedReference}
                referenceOnly={referenceOnly}
                canManage={isOwner}
                ownMember={ownMember}
                selfAccepted={
                  accountAccess !== undefined
                    ? accountAccess?.role === "owner" ||
                      accountAccess?.role === "member"
                    : members.some(
                        (member) => member.user_id === myId && !member.pending,
                      )
                }
              />
            )}
          </>
        ) : (
          <>
            {isOwner &&
              channel?.temporary &&
              capabilities.manageMembers &&
              memberAccounts.length === 1 &&
              memberAccounts[0].accountId === myAccountId && (
                <p className="text-sm text-muted-foreground">
                  {t("temporary.alone")}
                </p>
              )}
            <motion.div
              initial={animateMembers ? "hidden" : false}
              animate="visible"
              variants={listStagger}
            >
              <VirtualRosterList
                items={memberAccounts}
                searchText={(group) => {
                  const m = group.representative;
                  const identity = displayIdentity({
                    accountId: group.accountId,
                    deviceId: m.user_id,
                    fallbackName: m.name,
                    accounts,
                    peers,
                    favorites,
                  });
                  return [
                    identity.name,
                    identity.canonicalName,
                    group.accountId,
                    m.user_id === myId ? myName : "",
                  ].join(" ");
                }}
                maxHeight={224}
                rowHeight={58}
                focusSelector="[data-member-row]"
                className="space-y-0.5 overflow-y-auto"
                itemKey={(group) => group.key}
                renderItem={(group, index) => {
                  const m = group.representative;
                  // Self presence uses the same expiring runtime snapshot as other accounts.
                  const accountId = group.accountId;
                  const isSelf = accountId
                    ? accountId === myAccountId
                    : m.user_id === myId;
                  const identity = displayIdentity({
                    accountId,
                    deviceId: m.user_id,
                    fallbackName: m.name,
                    accounts,
                    peers,
                    favorites,
                  });
                  const name =
                    identity.alias ||
                    (isSelf &&
                    !accounts.some(
                      (account) =>
                        account.account_id === accountId &&
                        account.names.length,
                    )
                      ? myName || identity.name
                      : identity.name);
                  const memberPresence =
                    presenceMap[
                      isSelf
                        ? myAccountId || ""
                        : accountId || `device:${m.user_id}`
                    ] ?? OFFLINE;
                  const status = presenceStatus(memberPresence);
                  // Key the crest by ACCOUNT id, not the device user_id: custom/propagated avatars
                  // are stored per account (useAvatar reads account ids), so a device-keyed crest
                  // would never resolve a member's photo. Fall back to the device id if the account
                  // isn't known from the roster yet. (Also makes the glyph match the member's
                  // account-keyed DM glyph.)
                  const crestId = isSelf
                    ? myAccountId || m.user_id
                    : (accountId ?? m.user_id);
                  const memberIsOwner = ownsGroup(group);
                  // A DM needs a known account. The identity itself remains inspectable even
                  // for an offline member with only a device ID.
                  const dmAccount = isSelf ? null : accountId;
                  const openDm = () => {
                    if (!dmAccount) return;
                    openConversation({
                      kind: "account",
                      id: dmAccount,
                      name,
                    });
                    setOpen(false);
                  };
                  return (
                    <motion.div
                      key={group.key}
                      variants={fadeSlideUp}
                      data-member-row={index}
                      role="group"
                      aria-label={name}
                      tabIndex={
                        memberAccounts.length > VIRTUALIZE_AT ? 0 : undefined
                      }
                      className="group rounded-lg px-2 py-1.5 hover:bg-accent/50 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
                    >
                      <div className="flex items-center gap-3">
                        <button
                          type="button"
                          onClick={() =>
                            setProfileTarget({
                              name,
                              canonicalName: identity.canonicalName,
                              accountId:
                                accountId ?? (isSelf ? myAccountId : null),
                              deviceId: m.user_id,
                              isSelf,
                            })
                          }
                          data-testid={`member-profile-${m.user_id}`}
                          title={t("memberProfile.view")}
                          className="min-w-0 flex-1 rounded-lg text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
                        >
                          <span className="sr-only">
                            {t("memberProfile.view")}
                          </span>
                          <IdentityCrest
                            id={crestId}
                            name={name}
                            status={status}
                            variant="compact"
                            hideId
                          />
                          <span
                            className="block pl-12 text-xs text-muted-foreground"
                            title={t("presence.offlineHint")}
                          >
                            {presenceLabel(memberPresence, t)}
                          </span>
                        </button>
                        {dmAccount && (
                          <Button
                            type="button"
                            variant="ghost"
                            size="icon"
                            onClick={openDm}
                            data-testid={`member-dm-${m.user_id}`}
                            title={t("members.openDm")}
                            aria-label={t("members.openDm")}
                            className="h-11 w-11 shrink-0 max-[400px]:hidden"
                          >
                            <MessageCircle className="h-4 w-4" />
                          </Button>
                        )}
                        {memberIsOwner && (
                          <span
                            className="shrink-0 rounded-md bg-signal/15 px-2 py-1 text-[11px] font-medium text-signal"
                            data-testid="member-owner-badge"
                          >
                            {t("members.owner")}
                          </span>
                        )}
                        {group.devices.every((member) => member.pending) && (
                          <span className="text-xs text-muted-foreground">
                            {t("members.pendingAcceptance")}
                          </span>
                        )}
                        {isOwner &&
                          capabilities.manageMembers &&
                          !memberIsOwner &&
                          !group.accountId && (
                            <Button
                              variant="ghost"
                              size="icon"
                              title={t("common.remove")}
                              aria-label={`${t("common.remove")} ${name}`}
                              disabled={busy}
                              onClick={(event) => {
                                if (!channelId) return;
                                actionSource.current = event.currentTarget;
                                setPendingTransfer(null);
                                setPendingRemoval({
                                  channelId,
                                  id: m.user_id,
                                  name,
                                  account: false,
                                });
                              }}
                            >
                              <X className="h-4 w-4" />
                            </Button>
                          )}
                        {isOwner &&
                          capabilities.transferOwnership &&
                          !memberIsOwner &&
                          group.accountId &&
                          group.devices.some((device) => !device.pending) && (
                            <Button
                              variant="ghost"
                              size="icon"
                              className="h-11 w-11 shrink-0 text-muted-foreground"
                              title={t("members.transferOwner")}
                              aria-label={`${t("members.transferOwner")} ${name}`}
                              data-testid={`member-transfer-account-${group.accountId}`}
                              disabled={busy}
                              onClick={(event) => {
                                if (!channelId) return;
                                actionSource.current = event.currentTarget;
                                setPendingRemoval(null);
                                setPendingTransfer({
                                  channelId,
                                  id: group.accountId!,
                                  name,
                                });
                              }}
                            >
                              <Crown className="h-4 w-4" />
                            </Button>
                          )}
                        {isOwner &&
                          capabilities.manageMembers &&
                          !memberIsOwner &&
                          group.accountId && (
                            <Button
                              variant="ghost"
                              size="icon"
                              className="h-11 w-11 shrink-0 text-muted-foreground hover:text-destructive"
                              title={t("common.remove")}
                              aria-label={`${t("common.remove")} ${name}`}
                              data-testid={`member-remove-account-${group.accountId}`}
                              disabled={removing || transferring}
                              onClick={(event) => {
                                if (!channelId) return;
                                actionSource.current = event.currentTarget;
                                setPendingTransfer(null);
                                setPendingRemoval({
                                  channelId,
                                  id: group.accountId!,
                                  name,
                                  account: true,
                                });
                              }}
                            >
                              <X className="h-4 w-4" />
                            </Button>
                          )}
                      </div>
                    </motion.div>
                  );
                }}
              />
            </motion.div>

            {removeReady && pendingRemoval && (
              <div className="space-y-3 rounded-lg border border-destructive/30 p-3">
                <p className="break-words text-sm" role="status">
                  {t("members.confirmRemove", {
                    name: confirmationName(
                      pendingRemoval,
                      pendingRemoval.account,
                    ),
                  })}
                </p>
                <div className="flex justify-end gap-2">
                  <Button
                    variant="ghost"
                    disabled={removing}
                    ref={cancelRef}
                    onClick={() => setPendingRemoval(null)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    variant="destructive"
                    disabled={removing}
                    onClick={() => void confirmRemoval()}
                  >
                    {t("members.removeMember")}
                  </Button>
                </div>
              </div>
            )}
            {transferReady && pendingTransfer && (
              <div className="space-y-3 rounded-lg border p-3">
                <p className="break-words text-sm" role="status">
                  {t("members.confirmTransfer", {
                    name: confirmationName(pendingTransfer, true),
                  })}
                </p>
                <div className="flex justify-end gap-2">
                  <Button
                    variant="ghost"
                    disabled={transferring}
                    ref={cancelRef}
                    onClick={() => setPendingTransfer(null)}
                  >
                    {t("common.cancel")}
                  </Button>
                  <Button
                    disabled={transferring}
                    onClick={() => void confirmTransfer()}
                  >
                    {t("members.transferOwner")}
                  </Button>
                </div>
              </div>
            )}

            {isOwner && capabilities.manageMembers && (
              <details className="space-y-1.5">
                <DisclosureSummary className="cursor-pointer py-2 text-sm font-medium">
                  {t("members.addPeer")}
                </DisclosureSummary>
                {!addable.length && (
                  <p role="status" className="text-xs text-muted-foreground">
                    {t(policyLoaded ? "members.noInvites" : "common.loading")}
                  </p>
                )}
                <VirtualRosterList
                  items={addable}
                  searchLabel={t("members.addPeer")}
                  searchText={(p) => {
                    const identity = displayIdentity({
                      accountId: p.account_id,
                      deviceId: p.user_id,
                      fallbackName: p.name,
                      accounts,
                      peers,
                      favorites,
                    });
                    return [
                      identity.name,
                      identity.canonicalName,
                      identity.accountId,
                    ].join(" ");
                  }}
                  maxHeight={160}
                  className="space-y-0.5 overflow-y-auto rounded-lg border p-1"
                  itemKey={(p) => p.user_id}
                  renderItem={(p) => (
                    <button
                      key={p.user_id}
                      disabled={busy}
                      onClick={() =>
                        void operation.run(() => addMember(p.user_id))
                      }
                      data-testid={`member-invite-${p.user_id}`}
                      className="flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left hover:bg-accent/50"
                    >
                      <div className="min-w-0 flex-1">
                        <IdentityCrest
                          id={peerAccountKey(p)}
                          name={
                            displayIdentity({
                              accountId: p.account_id,
                              deviceId: p.user_id,
                              fallbackName: p.name,
                              accounts,
                              peers,
                              favorites,
                            }).name
                          }
                          status={statusFor(p.account_id)}
                          variant="compact"
                        />
                      </div>
                      <UserPlus className="h-4 w-4 shrink-0 text-signal" />
                    </button>
                  )}
                />
              </details>
            )}
          </>
        )}
        {settingsOpen && activityFailed && (
          <div
            role="alert"
            className="flex items-center justify-between gap-2 text-sm"
          >
            {t("members.activityFailed")}
            <Button
              size="sm"
              variant="outline"
              onClick={() => retryActivity((n) => n + 1)}
            >
              {t("common.retry")}
            </Button>
          </div>
        )}
        {settingsOpen && activity.length > 0 && (
          <details className="space-y-2 border-t pt-3">
            <DisclosureSummary className="cursor-pointer py-1 text-sm font-medium">
              {t("members.activity")}
            </DisclosureSummary>
            <ol className="max-h-36 space-y-1.5 overflow-y-auto text-xs text-muted-foreground">
              {activity
                .slice(-20)
                .reverse()
                .map((entry, index) => {
                  const date = new Date(entry.wall_clock);
                  const dateValid = Number.isFinite(date.getTime());
                  const nameFor = (id: string) => {
                    const member = members.find(
                      (entry) => entry.user_id === id,
                    );
                    return displayIdentity({
                      accountId: roster.accountForMember(
                        member ?? { user_id: id },
                      ),
                      deviceId: id,
                      fallbackName: member?.name,
                      accounts,
                      peers,
                      favorites,
                    }).name;
                  };
                  return (
                    <li
                      key={`${entry.wall_clock}-${index}`}
                      className="flex justify-between gap-3"
                    >
                      <span className="min-w-0 break-words">
                        {t(`members.activity_${entry.kind}`, {
                          actor: nameFor(entry.actor),
                          target: entry.target ? nameFor(entry.target) : "",
                        })}
                      </span>
                      <time
                        className="shrink-0 tabular-nums"
                        dateTime={dateValid ? date.toISOString() : undefined}
                      >
                        {dateValid ? date.toLocaleDateString() : ""}
                      </time>
                    </li>
                  );
                })}
            </ol>
          </details>
        )}
        {settingsOpen && !refreshingRoster && !rosterFailed && (
          <div className="space-y-2 border-t pt-4">
            <div>
              {referenceOnly ? (
                <p className="text-xs text-muted-foreground">
                  {t(
                    channel?.legacy_membership
                      ? "conversation.legacySharedReferenceHint"
                      : "conversation.sharedReferenceHint",
                  )}
                </p>
              ) : dissolved ||
                accountAccess?.role === "left" ||
                (!accountAccess && channel?.left) ? (
                <div className="space-y-2">
                  <p className="text-xs text-muted-foreground">
                    {t(
                      dissolved
                        ? "conversation.dissolvedChannelHint"
                        : "conversation.leftChannelHint",
                    )}
                  </p>
                  <Button
                    variant="ghost"
                    className="text-destructive hover:text-destructive"
                    onClick={() => {
                      if (active?.kind === "channel")
                        setDeleteChatTarget({
                          id: active.id,
                          name: active.name,
                        });
                    }}
                  >
                    {t("conversationDeletion.delete")}
                  </Button>
                </div>
              ) : isOwner ? (
                <p className="text-xs text-muted-foreground">
                  {channel?.temporary
                    ? t("temporary.notice")
                    : t("members.transferBeforeLeave")}
                </p>
              ) : accountAccess !== undefined &&
                !canParticipateChannel(authority) ? null : channelId !== null &&
                confirmLeave === channelId ? (
                <div className="space-y-3">
                  <p className="text-sm" role="status">
                    {t(
                      leaving
                        ? "members.savedLeaveOptions"
                        : "members.confirmLeave",
                    )}
                  </p>
                  {(!leaving || typeof savedLeaveHistory === "boolean") && (
                    <label className="flex items-start gap-3 text-sm">
                      <input
                        type="checkbox"
                        checked={
                          leaving
                            ? savedLeaveHistory === true
                            : deleteLeaveHistory
                        }
                        disabled={leaving}
                        onChange={(event) =>
                          setDeleteLeaveHistory(event.target.checked)
                        }
                        className="mt-1 accent-primary"
                      />
                      <span>{t("members.deleteLeaveHistory")}</span>
                    </label>
                  )}
                  <div className="flex justify-end gap-2">
                    <Button
                      variant="ghost"
                      ref={cancelRef}
                      onClick={() => setConfirmLeave(null)}
                    >
                      {t(leaving ? "common.close" : "common.cancel")}
                    </Button>
                    <Button
                      variant="destructive"
                      disabled={leaving}
                      onClick={() => void finishLeave()}
                    >
                      {t("members.leave")}
                    </Button>
                  </div>
                </div>
              ) : (
                <Button
                  variant="ghost"
                  className="text-destructive hover:text-destructive"
                  ref={departureRef}
                  onClick={(event) => {
                    actionSource.current = event.currentTarget;
                    setDeleteLeaveHistory(false);
                    setConfirmLeave(channelId);
                  }}
                >
                  <LogOut className="h-4 w-4" />
                  {t("members.leave")}
                </Button>
              )}
            </div>
            {isOwner && active?.kind === "channel" && (
              <Button
                variant="ghost"
                className="h-auto w-full justify-start whitespace-normal text-destructive hover:text-destructive"
                data-testid="dissolve-channel-trigger"
                ref={departureRef}
                onClick={(event) => {
                  actionSource.current = event.currentTarget;
                  setConfirming(channelId);
                }}
              >
                {t(channel?.temporary ? "temporary.end" : "members.dissolve")}
              </Button>
            )}
          </div>
        )}
        {deleteChatTarget && (
          <DeleteChatDialog
            key={deleteChatTarget.id}
            channelId={deleteChatTarget.id}
            name={deleteChatTarget.name}
            onClose={() => setDeleteChatTarget(null)}
          />
        )}
        <MemberProfileDialog
          target={profileTarget}
          onOpenChange={(next) => {
            if (!next) setProfileTarget(null);
          }}
          onMessage={(accountId, name) => {
            openConversation({ kind: "account", id: accountId, name });
            setOpen(false);
            setProfileTarget(null);
          }}
        />
      </DialogContent>
      {renderActions ? renderActions(settingsTrigger) : settingsTrigger}
    </Dialog>
  );
}
