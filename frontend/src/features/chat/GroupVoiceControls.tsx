import { PermissionLink } from "./DevicePermissions";
import {
  Users,
  Ellipsis,
  Network,
  Headphones,
  Mic,
  MicOff,
  Phone,
  PhoneIncoming,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  ContextMenu,
  ContextMenuTrigger,
  ContextMenuContent,
  ContextMenuItem,
} from "@/components/ui/context-menu";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import {
  joinGroupVoice,
  muteGroupVoice,
  startGroupVoice,
  stopGroupVoice,
  shareGroupVoice,
  useGroupVoice,
} from "@/store/groupVoice";
import type { VoiceTarget } from "@/store/groupVoice/selection";
import { useCalls } from "@/store/calls";
import { useSettings } from "@/store/settings";

function useLiveInvite(group: string) {
  const invite = useGroupVoice((state) => state.invites[group]);
  const [, refreshExpiry] = useState(0);
  useEffect(() => {
    if (!invite || invite.expires <= Date.now()) return;
    const timer = setTimeout(
      () => refreshExpiry((v) => v + 1),
      invite.expires - Date.now(),
    );
    return () => clearTimeout(timer);
  }, [invite]);
  return invite && invite.expires > Date.now() ? invite : null;
}

export function GroupVoiceInviteIndicator({ group }: { group: string }) {
  const { t } = useTranslation();
  const invite = useLiveInvite(group);
  return invite ? (
    <span title={t("groupVoice.join")} className="shrink-0 text-signal">
      <Headphones aria-hidden="true" className="size-4" />
      <span className="sr-only">{t("groupVoice.join")}</span>
    </span>
  ) : null;
}

export function GroupVoiceEntry({
  group,
  self,
  owner,
  memberDevices,
}: {
  group: string;
  self: string;
  owner: string;
  memberDevices: () => VoiceTarget[];
}) {
  const { t } = useTranslation();
  const enabled = useSettings((state) => state.callsEnabled);
  const invite = useLiveInvite(group);
  const active = useGroupVoice((state) => state.active);
  const expired = useGroupVoice((state) => state.invites[group]);
  const directCall = useCalls((state) => state.phase !== "idle");
  if (active?.group === group) return null;
  if (!enabled || active || directCall)
    return (
      <span
        role="status"
        className="max-w-40 break-words text-xs text-muted-foreground"
      >
        {t(enabled ? "groupVoice.inAnotherCall" : "groupVoice.callsOff")}
      </span>
    );
  if (invite) {
    return (
      <Button
        type="button"
        size="sm"
        onClick={() =>
          void joinGroupVoice(invite, self, owner, memberDevices())
        }
      >
        <PhoneIncoming aria-hidden="true" className="size-4" />
        {t("groupVoice.join")}
      </Button>
    );
  }
  return (
    <ContextMenu>
      {!!expired && (
        <span role="status" className="text-xs">
          {t("groupVoice.expired")}
        </span>
      )}
      <ContextMenuTrigger asChild data-context-menu>
        <Button
          type="button"
          variant="ghost"
          size="icon"
          aria-label={t("groupVoice.start")}
          title={t("groupVoice.startHint")}
          aria-keyshortcuts="Shift+F10"
          aria-description={t("groupVoice.startHint")}
          onClick={() =>
            void startGroupVoice(group, self, owner, memberDevices())
          }
        >
          <Phone aria-hidden="true" className="size-4" />
        </Button>
      </ContextMenuTrigger>
      <ContextMenuContent className="max-w-[calc(100vw-1rem)]">
        <ContextMenuItem
          onSelect={() =>
            void startGroupVoice(
              group,
              self,
              owner,
              memberDevices(),
              "distributed",
            )
          }
        >
          <Users
            aria-hidden="true"
            className="size-4 shrink-0 text-muted-foreground"
          />
          {t("groupVoice.distributed")}
        </ContextMenuItem>
        <ContextMenuItem
          onSelect={() =>
            void startGroupVoice(group, self, owner, memberDevices(), "mesh")
          }
        >
          <Phone
            aria-hidden="true"
            className="size-4 shrink-0 text-muted-foreground"
          />
          {t("groupVoice.compatible")}
        </ContextMenuItem>
      </ContextMenuContent>
    </ContextMenu>
  );
}

function RemoteAudio({
  stream,
  device,
}: {
  stream: MediaStream;
  device: string;
}) {
  const { t } = useTranslation();
  const element = useRef<HTMLAudioElement>(null);
  const [blocked, setBlocked] = useState(false);
  useEffect(() => {
    const player = element.current;
    if (!player) return;
    let live = true;
    player.srcObject = stream;
    void player.play().then(
      () => {
        if (live) setBlocked(false);
      },
      () => {
        if (live) setBlocked(true);
      },
    );
    return () => {
      live = false;
      player.pause();
      player.srcObject = null;
    };
  }, [stream]);
  return (
    <>
      <audio ref={element} autoPlay />
      {blocked && (
        <Button
          onClick={() => {
            void element.current?.play().then(
              () => setBlocked(false),
              () => setBlocked(true),
            );
          }}
        >
          {t("groupVoice.play")} · <bdi>{device.slice(-6)}</bdi>
        </Button>
      )}
    </>
  );
}

export function GroupVoiceControls() {
  const assistance = useSettings((s) => s.assistance?.enabled !== false);
  const { t } = useTranslation();
  const {
    active,
    audio,
    connected,
    muted,
    error,
    extended,
    sharing,
    forwardingAudio,
    relayEligible,
  } = useGroupVoice();
  if (!active && !error) return null;
  const muteAction = t(muted ? "groupVoice.unmute" : "groupVoice.mute");
  const MicIcon = muted ? MicOff : Mic;
  return (
    <section
      aria-label={t("groupVoice.title")}
      className="absolute bottom-4 right-4 z-40 max-h-[calc(100%-2rem)] overflow-y-auto w-72 max-w-[calc(100%-2rem)] space-y-3 rounded-xl border bg-popover p-4 text-popover-foreground shadow-elevation"
    >
      {active && (
        <div className="flex flex-wrap items-center gap-2">
          <span role="status" className="min-w-0 flex-1 text-sm font-semibold">
            {active.joining
              ? t(active.host ? "groupVoice.starting" : "groupVoice.joining")
              : connected
                ? t("call.inCall")
                : t(
                    active.host && !Object.keys(audio).length
                      ? "groupVoice.waiting"
                      : "call.connecting",
                  )}
          </span>
          {extended && (
            <details className="group/relay contents" key={active.group}>
              <summary
                aria-label={t(
                  forwardingAudio
                    ? "groupVoice.relayActive"
                    : "groupVoice.shareMedia",
                )}
                title={t(
                  forwardingAudio
                    ? "groupVoice.relayActive"
                    : "groupVoice.shareMedia",
                )}
                className="flex size-8 cursor-pointer list-none items-center justify-center rounded-md hover:bg-muted focus-visible:ring-2 focus-visible:ring-ring [&::-webkit-details-marker]:hidden"
              >
                {forwardingAudio ? (
                  <Network aria-hidden="true" className="size-4 text-signal" />
                ) : (
                  <Ellipsis aria-hidden="true" className="size-4" />
                )}
              </summary>
              <div className="w-full space-y-1 border-y py-2 text-[13px]">
                <label className="flex cursor-pointer items-center justify-between gap-2 font-medium">
                  {t(
                    assistance
                      ? "groupVoice.relayMeeting"
                      : "settings.assist.off",
                  )}
                  <Switch
                    aria-label={t("groupVoice.relayMeeting")}
                    disabled={!assistance}
                    checked={sharing && assistance}
                    onCheckedChange={shareGroupVoice}
                  />
                </label>
                <p className="text-xs text-muted-foreground" aria-live="polite">
                  {t(
                    forwardingAudio
                      ? "groupVoice.relayActive"
                      : !sharing
                        ? "groupVoice.relayHint"
                        : relayEligible
                          ? "groupVoice.relayReady"
                          : "groupVoice.relayPaused",
                  )}
                </p>
              </div>
            </details>
          )}
          {active.host && extended && !active.joining && !connected && (
            <p className="w-full text-xs text-muted-foreground">
              {t("groupVoice.retryCompatible")}
            </p>
          )}
          <div className="flex w-full flex-wrap items-center gap-2">
            <Button
              variant="secondary"
              size="icon"
              aria-pressed={muted}
              onClick={muteGroupVoice}
              aria-label={muteAction}
              title={muteAction}
            >
              <MicIcon aria-hidden="true" />
            </Button>
            <Button variant="secondary" onClick={() => stopGroupVoice(true)}>
              {t("groupVoice.leave")}
            </Button>
            {active.host && (
              <Button
                variant="destructive"
                onClick={() => stopGroupVoice(true, true)}
              >
                {t("groupVoice.end")}
              </Button>
            )}
          </div>
        </div>
      )}
      {error && (
        <div className="flex flex-wrap items-center gap-2">
          <span role="alert" className="min-w-0 break-words">
            {t(error)}
          </span>
          {error === "voiceCapture.permission" && (
            <PermissionLink target="microphone" />
          )}
          <Button onClick={() => useGroupVoice.setState({ error: null })}>
            {t("groupVoice.dismiss")}
          </Button>
        </div>
      )}
      {Object.entries(audio).map(([device, stream]) => (
        <RemoteAudio key={device} device={device} stream={stream} />
      ))}
    </section>
  );
}
