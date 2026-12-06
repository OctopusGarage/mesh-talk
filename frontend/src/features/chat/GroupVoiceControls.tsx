import {
  ChevronDown,
  Headphones,
  Mic,
  MicOff,
  Phone,
  PhoneIncoming,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import {
  Popover,
  PopoverTrigger,
  PopoverContent,
} from "@/components/ui/popover";
import { Button } from "@/components/ui/button";
import {
  joinGroupVoice,
  muteGroupVoice,
  startGroupVoice,
  stopGroupVoice,
  shareGroupVoice,
  useGroupVoice,
} from "@/store/groupVoice";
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
  memberDevices: () => string[];
}) {
  const { t } = useTranslation();
  const enabled = useSettings((state) => state.callsEnabled);
  const invite = useLiveInvite(group);
  const active = useGroupVoice((state) => state.active);
  const directCall = useCalls((state) => state.phase !== "idle");
  if (!enabled || active || directCall) return null;
  const canJoin = !!invite;
  const label = t(canJoin ? "groupVoice.join" : "groupVoice.start");
  const Icon = canJoin ? PhoneIncoming : Phone;
  return (
    <>
      <Button
        type="button"
        variant={canJoin ? "default" : "ghost"}
        size={canJoin ? "sm" : "icon"}
        aria-label={label}
        title={label}
        onClick={() => {
          if (canJoin)
            void joinGroupVoice(invite, self, owner, memberDevices());
          else void startGroupVoice(group, self, owner, memberDevices());
        }}
      >
        <Icon aria-hidden="true" className="h-4 w-4" />
        {canJoin && label}
      </Button>
      {!canJoin && (
        <Popover>
          <PopoverTrigger asChild>
            <Button
              type="button"
              size="icon"
              variant="ghost"
              aria-label={t("groupVoice.options")}
              title={t("groupVoice.options")}
            >
              <ChevronDown aria-hidden="true" className="h-3 w-3" />
            </Button>
          </PopoverTrigger>
          <PopoverContent align="end" className="grid">
            <Button
              variant="ghost"
              onClick={() =>
                void startGroupVoice(
                  group,
                  self,
                  owner,
                  memberDevices(),
                  "distributed",
                )
              }
            >
              {t("groupVoice.distributed")}
            </Button>
            <Button
              variant="ghost"
              onClick={() =>
                void startGroupVoice(
                  group,
                  self,
                  owner,
                  memberDevices(),
                  "mesh",
                )
              }
            >
              {t("groupVoice.compatible")}
            </Button>
          </PopoverContent>
        </Popover>
      )}
    </>
  );
}

function RemoteAudio({ stream }: { stream: MediaStream }) {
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
          {t("groupVoice.play")}
        </Button>
      )}
    </>
  );
}

export function GroupVoiceControls() {
  const { t } = useTranslation();
  const { active, audio, connected, muted, error, extended, sharing } =
    useGroupVoice();
  if (!active && !error) return null;
  const muteAction = t(muted ? "groupVoice.unmute" : "groupVoice.mute");
  const MicIcon = muted ? MicOff : Mic;
  return (
    <section
      aria-label={t("groupVoice.title")}
      className="absolute bottom-4 right-4 z-40 w-72 max-w-[calc(100%-2rem)] space-y-3 rounded-xl border bg-popover p-4 text-popover-foreground shadow-elevation"
    >
      {active && (
        <div className="flex flex-wrap items-center gap-2">
          <span role="status" className="w-full text-sm font-semibold">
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
          {extended && (
            <Button
              variant="secondary"
              aria-pressed={sharing}
              onClick={() => shareGroupVoice(!sharing)}
            >
              {t("groupVoice.shareMedia")}
            </Button>
          )}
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
      )}
      {error && (
        <div className="flex flex-wrap items-center gap-2">
          <span role="alert" className="min-w-0 break-words">
            {t(error)}
          </span>
          <Button onClick={() => useGroupVoice.setState({ error: null })}>
            {t("groupVoice.dismiss")}
          </Button>
        </div>
      )}
      {Object.entries(audio).map(([device, stream]) => (
        <RemoteAudio key={device} stream={stream} />
      ))}
    </section>
  );
}
