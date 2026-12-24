import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { chat as chatApi } from "@/lib/api";
import type { ChannelMemberInfo } from "@/lib/types";
import { useSettings } from "@/store/settings";
import { useAuth } from "@/store/auth";
import { captureRuntimeOwner } from "@/store/ownership";
import { ChannelHistorySettings } from "./ChannelHistorySettings";

export interface GroupPreferencesProps {
  showHistory?: boolean;
  channelId: string;
  myId: string;
  channelOwner: string;
  dissolved: boolean;
  sharedReference: boolean;
  referenceOnly: boolean;
  canManage: boolean;
  selfAccepted: boolean;
  ownMember?: ChannelMemberInfo;
}

export function GroupPreferences(props: GroupPreferencesProps) {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  return (
    <MembershipPreferences
      key={JSON.stringify([
        owner,
        generation,
        props.channelId,
        props.myId,
        props.selfAccepted,
      ])}
      {...props}
    />
  );
}
function MembershipPreferences({
  showHistory = true,
  channelId,
  myId,
  channelOwner,
  dissolved,
  sharedReference,
  referenceOnly,
  canManage,
  selfAccepted,
  ownMember,
}: GroupPreferencesProps) {
  const { t } = useTranslation();
  const assistance = useSettings((s) => s.assistance);
  const localOwner = useAuth((state) => state.user?.id);
  const [replicaOverride, setReplicaOverride] = useState<boolean | null>(null);
  const [fileOverride, setFileOverride] = useState<boolean | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<
    false | "replicaError" | "sharingPermissionError"
  >(false);
  const [lifetime] = useState(() => ({ live: true }));
  const replicaRevision = useRef(0);
  const declaration = useRef<HTMLParagraphElement>(null);
  const restoreDeclaration = useRef(false);
  const costRevision = useRef(0);
  const context = useRef({ channelId, myId });
  context.current = { channelId, myId };
  useEffect(() => {
    lifetime.live = true;
    return () => {
      lifetime.live = false;
    };
  }, [lifetime]);
  useEffect(() => {
    replicaRevision.current++;
    setError((value) => (value === "replicaError" ? false : value));
    setReplicaOverride(null);
  }, [
    channelId,
    myId,
    ownMember?.replica_enabled,
    ownMember?.replica_declared,
  ]);
  useEffect(() => {
    costRevision.current++;
    setError((value) => (value === "sharingPermissionError" ? false : value));
    setFileOverride(null);
  }, [
    ownMember?.file_sharing?.network_cost,
    ownMember?.file_sharing?.override_enabled,
  ]);

  const replicaEnabled =
    (replicaOverride ?? ownMember?.replica_enabled) !== false;
  const [expanded, setExpanded] = useState<boolean>();
  const fileSharing = ownMember?.file_sharing;
  useEffect(() => {
    if (fileSharing?.paused) setExpanded(true);
  }, [fileSharing?.paused]);
  const fileOverrideEnabled =
    fileOverride ?? fileSharing?.override_enabled ?? false;
  const localSharing =
    selfAccepted &&
    !ownMember?.pending &&
    !sharedReference &&
    !dissolved &&
    ownMember?.user_id === myId;

  const currentOperation = () => {
    const lease = captureRuntimeOwner();
    return {
      owner: lease.owner,
      current: () =>
        lifetime.live &&
        lease.current() &&
        context.current.channelId === channelId &&
        context.current.myId === myId,
    };
  };

  useEffect(() => {
    if (!busy && restoreDeclaration.current) {
      restoreDeclaration.current = false;
      if (document.activeElement === document.body)
        declaration.current?.focus();
    }
  }, [busy]);
  const setReplica = async (enabled = !replicaEnabled) => {
    if (!localSharing || busy || ownMember?.pending) return;
    const operation = currentOperation();
    if (!operation.owner || !operation.current()) return;
    const observed = replicaRevision.current;
    setBusy(true);
    setError(false);
    try {
      await chatApi.setChannelReplicaEnabled(channelId, enabled);
      if (operation.current() && replicaRevision.current === observed)
        setReplicaOverride(enabled);
    } catch {
      if (operation.current() && replicaRevision.current === observed) {
        setError("replicaError");
        setExpanded(true);
      }
    } finally {
      if (operation.current()) setBusy(false);
    }
  };

  const setFileSharing = async () => {
    if (!localSharing || busy || ownMember?.pending || !fileSharing) return;
    const operation = currentOperation();
    if (!operation.owner || !operation.current()) return;
    const observed = costRevision.current;
    const enabled = !fileOverrideEnabled;
    setBusy(true);
    setError(false);
    try {
      await chatApi.setGroupFileSharingOverride(
        operation.owner,
        fileSharing.network_cost,
        enabled,
      );
      if (operation.current() && costRevision.current === observed)
        setFileOverride(enabled);
    } catch {
      if (operation.current() && costRevision.current === observed) {
        setError("sharingPermissionError");
        setExpanded(true);
      }
    } finally {
      if (operation.current()) setBusy(false);
    }
  };

  return (
    <div className="space-y-4">
      {showHistory && !referenceOnly && (
        <ChannelHistorySettings
          channelId={channelId}
          myId={myId}
          channelOwner={channelOwner}
          dissolved={dissolved}
          canManage={canManage}
          selfAccepted={selfAccepted}
        />
      )}
      {!localSharing && !dissolved && (
        <p className="text-xs text-muted-foreground">
          {t("members.sharingMembership")}
        </p>
      )}
      {localSharing && (
        <details
          onToggle={(event) => setExpanded(event.currentTarget.open)}
          open={
            expanded ??
            (!showHistory ||
              !replicaEnabled ||
              (ownMember.replica_declared === false &&
                replicaOverride !== true) ||
              !!(
                assistance &&
                (!assistance.enabled ||
                  !assistance.messages ||
                  !assistance.files)
              ) ||
              !!fileOverrideEnabled ||
              !!fileSharing?.paused ||
              !!error)
          }
          className="space-y-2 border-t pt-3"
          aria-label={t("members.yourPreferences")}
        >
          <DisclosureSummary className="cursor-pointer py-1 text-sm font-medium">
            {t("members.yourPreferences")}
            {busy && <span role="status"> · {t("common.loading")}</span>}
          </DisclosureSummary>
          <p className="text-xs text-muted-foreground">
            {t("members.replicaHelp")}
          </p>
          {replicaEnabled &&
            assistance &&
            (!assistance.enabled ||
              !assistance.messages ||
              !assistance.files) && (
              <p role="status" className="text-xs text-muted-foreground">
                {!assistance.enabled
                  ? t("settings.assist.off")
                  : [
                      !assistance.messages && t("settings.assist.messages"),
                      !assistance.files && t("settings.assist.files"),
                    ]
                      .filter(Boolean)
                      .join(" · ") +
                    " · " +
                    t("groupVoice.relayOff")}
              </p>
            )}
          {!replicaEnabled && (
            <p className="text-xs text-muted-foreground">
              {t("members.replicaDisabled")}
            </p>
          )}
          <Button
            variant="ghost"
            size="sm"
            disabled={busy || ownMember.pending || !localOwner}
            onClick={() => void setReplica()}
          >
            {t(
              replicaEnabled
                ? "members.disableReplica"
                : "members.enableReplica",
            )}
          </Button>
          {replicaEnabled &&
            ownMember.replica_declared !== undefined &&
            (replicaOverride === true || ownMember.replica_declared ? (
              <p
                ref={declaration}
                tabIndex={-1}
                role="status"
                className="text-xs text-muted-foreground"
              >
                {t("members.sharingDeclared")}
              </p>
            ) : (
              <div className="space-y-1">
                <p className="text-xs text-muted-foreground">
                  {t("members.declareHelp")}
                </p>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={busy || ownMember.pending || !localOwner}
                  onClick={() => {
                    restoreDeclaration.current = true;
                    void setReplica(true);
                  }}
                >
                  {t("members.declareSharing")}
                </Button>
              </div>
            ))}
          {replicaEnabled &&
            assistance?.enabled !== false &&
            assistance?.files !== false &&
            !assistance?.metered_files &&
            fileSharing &&
            fileSharing.network_cost !== "unrestricted" && (
              <div className="space-y-1 border-t border-border pt-3 text-xs text-muted-foreground">
                <p role="status">
                  {t(
                    fileOverrideEnabled
                      ? "members.fileSharingAllowed"
                      : fileSharing.network_cost === "unknown"
                        ? "members.fileSharingUnknown"
                        : "members.fileSharingMetered",
                  )}
                </p>
                <p>{t("members.fileSharingHelp")}</p>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={busy || ownMember.pending || !localOwner}
                  onClick={() => void setFileSharing()}
                >
                  {t(
                    fileOverrideEnabled
                      ? "members.fileSharingProtect"
                      : "members.fileSharingAllow",
                  )}
                </Button>
              </div>
            )}
          {error && (
            <p role="alert" className="text-sm text-destructive">
              {t(`members.${error}`)}
            </p>
          )}
        </details>
      )}
    </div>
  );
}
