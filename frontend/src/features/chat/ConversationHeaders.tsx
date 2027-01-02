import { PersonalStatus } from "./PersonalStatus";
import type { AccountGroupAccessInfo } from "@/lib/types";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAccountProfile } from "@/store/accountProfiles";
import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { Bookmark, Hourglass } from "lucide-react";
import { AvatarEditMenu, IdentityCrest } from "@/components/identity";
import { GroupAvatar } from "@/components/GroupAvatar";
import { chat as chatApi } from "@/lib/api";
import { rosterProjection } from "@/lib/rosterProjection";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import {
  OFFLINE,
  presenceLabel,
  groupPresenceLabel,
  presenceStatus,
  usePresence,
  usePresenceFor,
} from "@/store/presence";
import { PersonalDevices } from "./PersonalDevices";
import { MemberProfileDialog } from "./MemberProfileDialog";

export function PersonalHeader() {
  const { t } = useTranslation();
  return (
    <div className="flex min-w-0 items-center gap-3">
      <span
        className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md bg-signal/10 text-signal"
        aria-hidden="true"
      >
        <Bookmark className="h-5 w-5" />
      </span>
      <div className="min-w-0">
        <div className="truncate font-display text-[1.0625rem] font-semibold leading-6">
          {t("personal.title")}
        </div>
        <div className="text-xs text-muted-foreground">
          {t("personal.description")}
        </div>
      </div>
      <PersonalDevices />
    </div>
  );
}

/** DM header — the large IdentityCrest (glyph + name + presence + verified), with the
 *  safety number reachable via the verify dialog rendered alongside in the header. */
export function DmHeader({ id, name }: { id: string; name: string }) {
  const { t } = useTranslation();
  const [profileOpen, setProfileOpen] = useState(false);
  const owner = useAuth((s) => s.user?.id);
  const sessionGeneration = useAuth((s) => s.generation);
  const runtimeScope = useChat((s) => `${s.runEpoch}:${s.identityEpoch}`);
  const fingerprint = useChat(
    (s) => rosterProjection(s.peers).contactForAccount(id)?.user_id ?? "",
  );
  // Weak connections and offline reconnects share a dot. Only online devices
  // can request repair. Renewing evidence alone changes neither.
  const online = usePresence((s) => s.map[id]?.online ?? false);
  const status = usePresence((s) => presenceStatus(s.map[id] ?? OFFLINE));
  const statusLabel = usePresence((s) =>
    presenceLabel(s.map[id] ?? OFFLINE, t),
  );
  useEffect(() => {
    if (!owner || !fingerprint || !online) return;
    void chatApi.requestDmRepair(owner, id, fingerprint).catch(() => {
      // History remains available when the runtime changes during navigation.
    });
  }, [owner, sessionGeneration, runtimeScope, id, fingerprint, online]);

  const [trustResult, setTrustResult] = useState<{
    owner: string;
    sessionGeneration: number;
    runtimeScope: string;
    id: string;
    fingerprint: string;
    verified: boolean;
  } | null>(null);
  const verified =
    trustResult !== null &&
    trustResult.owner === owner &&
    trustResult.sessionGeneration === sessionGeneration &&
    trustResult.runtimeScope === runtimeScope &&
    trustResult.id === id &&
    trustResult.fingerprint === fingerprint &&
    trustResult.verified;
  useEffect(() => {
    if (!fingerprint || !owner) return;
    const lease = captureRuntimeOwner();
    let live = true;
    void chatApi
      .getTrust(owner, id, fingerprint)
      .then(
        (tr) =>
          live &&
          lease.current() &&
          setTrustResult({
            owner,
            sessionGeneration,
            runtimeScope,
            id,
            fingerprint,
            verified: tr.verified && !tr.fingerprint_changed,
          }),
      )
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [owner, sessionGeneration, runtimeScope, id, fingerprint]);
  useEffect(() => setProfileOpen(false), [owner, sessionGeneration, id]);

  return (
    <div className="flex min-w-0 flex-col gap-0.5">
      <button
        type="button"
        onClick={() => setProfileOpen(true)}
        data-testid="conversation-member-profile"
        aria-description={statusLabel}
        title={statusLabel}
        className="min-w-0 rounded-md text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        <span className="sr-only">{t("memberProfile.view")}</span>
        <IdentityCrest
          id={id}
          name={name}
          verified={verified}
          hideId
          status={status}
          statusLabel={statusLabel}
          variant="header"
        />
      </button>
      <MemberProfileDialog
        target={profileOpen ? { name, accountId: id } : null}
        onOpenChange={setProfileOpen}
      />
    </div>
  );
}

function TemporaryPeerSubtitle({
  account,
  name,
  status,
}: {
  account: string;
  name: string;
  status: string;
}) {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const label = name + " · " + status;
  return (
    <>
      <button
        type="button"
        data-testid="conversation-member-profile"
        title={label}
        className="block max-w-full truncate rounded-sm text-left text-xs text-muted-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring"
        onClick={() => setOpen(true)}
      >
        <span className="sr-only">{t("memberProfile.view")} </span>
        {label}
      </button>
      <MemberProfileDialog
        target={open ? { name, accountId: account } : null}
        onOpenChange={setOpen}
      />
    </>
  );
}

/** Keep the channel identity when a temporary pair gains direct controls. */
export function ChannelHeader({
  id,
  name,
  archived,
  dissolved,
  left,
  pendingInvite,
  sharedReference = false,
  previousAccount = false,
  memberCount,
  accountAccess,
  temporary = false,
  temporaryPeer,
}: {
  id: string;
  name: string;
  memberCount: number;
  temporary?: boolean;
  temporaryPeer?: { account: string; name: string };
  sharedReference?: boolean;
  accountAccess?: AccountGroupAccessInfo | null;
  previousAccount?: boolean;
  archived: boolean;
  dissolved: boolean;
  left: boolean;
  pendingInvite: boolean;
}) {
  const { t } = useTranslation();
  const presence = usePresenceFor(temporaryPeer?.account ?? id);
  const roleKnown = accountAccess !== undefined;
  const referenceOnly =
    sharedReference && (!accountAccess || accountAccess.role === "unknown");
  const accountMember =
    accountAccess?.role === "owner" || accountAccess?.role === "member";
  const execution = accountAccess?.execution.kind;
  const readiness =
    !previousAccount && accountMember && execution === "waiting_for_device"
      ? t("conversation.groupWaitingForDevice", {
          defaultValue: "Waiting for a linked device",
        })
      : !previousAccount && accountMember && execution === "requires_upgrade"
        ? t("conversation.groupRequiresUpgrade", {
            defaultValue: "Update a linked device to send",
          })
        : !previousAccount && accountMember && execution === "reconciling"
          ? t("conversation.groupReconciling", {
              defaultValue: "Updating group access…",
            })
          : null;
  return (
    <div className="flex min-w-0 items-center gap-3">
      <div className="relative">
        <AvatarEditMenu
          id={id}
          ariaLabel={t("groupMetadata.privatePhoto")}
          category="group"
        >
          <GroupAvatar channelId={id} size={36} title={name} />
        </AvatarEditMenu>
      </div>
      <div className="min-w-0">
        <div
          className="truncate font-display text-[1.0625rem] font-semibold leading-6"
          title={name}
        >
          {temporary && (
            <Hourglass
              aria-label={t("temporary.title")}
              className="mr-1 inline size-3.5 align-text-bottom text-signal"
            />
          )}
          {name}
        </div>
        {temporaryPeer && !readiness ? (
          <TemporaryPeerSubtitle
            key={JSON.stringify([id, temporaryPeer.account])}
            status={presenceLabel(presence, t)}
            {...temporaryPeer}
          />
        ) : (
          <div
            className="text-xs text-muted-foreground"
            data-testid={readiness ? "group-execution-readiness" : undefined}
            role={readiness ? "status" : undefined}
            title={
              referenceOnly || previousAccount
                ? undefined
                : t("presence.knownOnlineHint")
            }
          >
            {previousAccount
              ? t("conversation.previousAccountChannel")
              : referenceOnly
                ? `${t("conversation.sharedReference")} · ${t("conversation.members", { count: memberCount })}`
                : (roleKnown ? accountAccess?.role === "dissolved" : dissolved)
                  ? t("conversation.dissolvedChannel")
                  : !roleKnown && archived
                    ? t("conversation.archivedChannel")
                    : (roleKnown ? accountAccess?.role === "left" : left)
                      ? t("conversation.leftChannel")
                      : (
                            roleKnown
                              ? accountAccess?.role === "invited"
                              : pendingInvite
                          )
                        ? t("conversation.pendingInvite")
                        : (readiness ?? groupPresenceLabel(presence, t))}
          </div>
        )}
      </div>
    </div>
  );
}

/** The public About text occupies available header space without crowding actions. */
export function ConversationBio({ accountId }: { accountId: string }) {
  const profile = useAccountProfile(accountId);
  const bio = profile?.bio?.trim();
  return (
    <div className="@container/status flex min-w-0 flex-1 items-center gap-2 overflow-hidden has-[button]:min-w-7">
      <PersonalStatus key={accountId} accountId={accountId} mode="header" />
      {bio && (
        <p
          data-testid="conversation-bio"
          className="truncate text-xs text-muted-foreground"
          title={bio}
        >
          {bio}
        </p>
      )}
    </div>
  );
}
