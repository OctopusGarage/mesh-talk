import { AppSelect } from "@/components/ui/app-select";
import { PreparedViewSettings } from "./PreparedViewSettings";
import { MediaDeviceCheck } from "./MediaDeviceCheck";
import { useState, useEffect, useLayoutEffect, useRef } from "react";
import {
  useNotificationPermission,
  watchNotificationPermission,
} from "@/lib/notify";
import { NotificationPermissionHelp } from "../NotificationPermissionHelp";
import { Bell, BellRing, Headphones, Phone, Play, Square } from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import {
  createMessageAlert,
  importMessageTone,
  MESSAGE_TONES,
  isMessageTone,
  asRingtoneId,
  previewRingtone,
  RINGTONE_IDS,
  type RingtoneId,
} from "@/lib/ringtones";
import { SettingsRow, SettingsSection, SELECT_CLASS } from "./primitives";
import type { SettingsController } from "./useSettingsController";
export function NotificationSettings({
  controller: c,
}: {
  controller: SettingsController;
}) {
  const { t } = useTranslation();
  const s = c.settings;
  const view = useRef({ active: false });
  useLayoutEffect(() => {
    const lifetime = { active: true };
    view.current = lifetime;
    setToneError(false);
    setImporting(false);
    return () => {
      lifetime.active = false;
    };
  }, [c.identity]);
  const [toneError, setToneError] = useState(false);
  const [importing, setImporting] = useState(false);
  const [preview] = useState(createMessageAlert);
  useLayoutEffect(
    () => () => preview.stop(),
    [
      preview,
      c.identity,
      s?.notifications,
      s?.message_sound,
      s?.message_tone,
      s?.sound_profile,
    ],
  );
  const previewGeneration = useRef(0);
  const ringtoneView = useRef<{ stop?: () => void } | null>(null);
  useLayoutEffect(() => {
    if (!s?.calls_enabled) return;
    const lifetime: { stop?: () => void } = {};
    ringtoneView.current = lifetime;
    return () => {
      ringtoneView.current = null;
      lifetime.stop?.();
    };
  }, [c.identity, s?.calls_enabled]);
  const playPreview = (id: RingtoneId, lifetime = ringtoneView.current) => {
    if (!lifetime || lifetime !== ringtoneView.current) return;
    preview.stop();
    lifetime.stop?.();
    lifetime.stop = previewRingtone(id);
  };
  const playMessagePreview = (tone: string, quiet = profile === "quiet") => {
    previewGeneration.current++;
    preview.stop();
    preview.play(tone, quiet);
  };
  const requesting = useNotificationPermission((state) => state.requesting);
  useEffect(() => {
    if (s?.notifications) return watchNotificationPermission();
  }, [s?.notifications]);
  if (!s) return null;
  const tone = s.message_tone ?? "";
  const builtIn = isMessageTone(tone);
  const profile = s.sound_profile ?? "classic";
  const defaults = { original: "relay", quiet: "felt", classic: "" } as const;
  return (
    <>
      <SettingsRow
        id="setting-notifications"
        controlAlignment="start"
        icon={<Bell className="h-4 w-4" />}
        title={t("settings.notifications")}
        desc={
          <div className="space-y-3">
            <p>{t("settings.notificationsDesc")}</p>
            {s.notifications && <NotificationPermissionHelp />}
          </div>
        }
        control={
          <Switch
            id="setting-notifications"
            checked={s.notifications}
            disabled={c.saving || requesting}
            onCheckedChange={async (on) => {
              const lifetime = view.current;
              const current = () => lifetime.active;
              if (await c.update({ notifications: on }, "notifications")) {
                if (on && current())
                  void useNotificationPermission.getState().enable(current);
              }
            }}
          />
        }
      />
      <SettingsRow
        id="setting-message-sound"
        icon={<BellRing className="h-4 w-4" />}
        title={t("settings.messageSound")}
        desc={
          <div className="space-y-2">
            <p>{t("settings.messageSoundDesc")}</p>
            {s.notifications && s.message_sound !== false && (
              <div className="flex flex-wrap gap-2 items-center">
                <label className="flex w-full flex-wrap items-center gap-2">
                  {t("settings.soundProfile")}
                  <AppSelect
                    id="setting-sound-profile"
                    className={SELECT_CLASS}
                    disabled={importing || c.saving}
                    value={profile}
                    onChange={(event) => {
                      const id = event.target.value;
                      if (
                        id !== "original" &&
                        id !== "quiet" &&
                        id !== "classic"
                      )
                        return;
                      void c
                        .update(
                          {
                            sound_profile: id,
                            ...(builtIn ? { message_tone: defaults[id] } : {}),
                          },
                          "notifications",
                        )
                        .then((saved) => {
                          if (saved)
                            playMessagePreview(
                              builtIn ? defaults[id] : tone,
                              id === "quiet",
                            );
                        });
                    }}
                  >
                    {(["original", "quiet", "classic"] as const).map((id) => (
                      <option key={id} value={id}>
                        {t(`settings.soundProfiles.${id}`)}
                      </option>
                    ))}
                  </AppSelect>
                </label>
                <p className="w-full">
                  {t(`settings.soundDescriptions.${profile}`)}
                </p>
                <AppSelect
                  id="setting-message-tone"
                  aria-label={t("settings.messageSound")}
                  className={SELECT_CLASS}
                  disabled={importing || c.saving}
                  value={builtIn ? tone : "custom"}
                  onChange={(event) => {
                    const id = event.target.value;
                    if (!isMessageTone(id)) return;
                    setToneError(false);
                    playMessagePreview(id);
                    void c.update({ message_tone: id }, "notifications");
                  }}
                >
                  {MESSAGE_TONES.map((id) => (
                    <option key={id} value={id}>
                      {t(`settings.messageTones.${id || "chime"}`)}
                    </option>
                  ))}
                  {!builtIn && (
                    <option value="custom">
                      {t("settings.messageTones.custom")}
                    </option>
                  )}
                </AppSelect>
                <label className="cursor-pointer underline has-[:focus-visible]:ring-2">
                  {t("settings.chooseTone")}
                  <input
                    className="sr-only"
                    type="file"
                    accept=".mp3,.wav,audio/mpeg,audio/wav"
                    disabled={c.saving || importing}
                    onChange={async (e) => {
                      const file = e.target.files?.[0];
                      e.target.value = "";
                      if (!file) return;
                      const lifetime = view.current;
                      setImporting(true);
                      setToneError(false);
                      try {
                        const tone = await importMessageTone(file);
                        if (lifetime.active) {
                          const saved = await c.update(
                            { message_tone: tone },
                            "notifications",
                          );
                          if (saved && lifetime.active)
                            playMessagePreview(tone);
                        }
                      } catch {
                        if (lifetime.active) setToneError(true);
                      } finally {
                        if (lifetime.active) setImporting(false);
                      }
                    }}
                  />
                </label>
                <Button
                  size="sm"
                  variant="outline"
                  disabled={importing || c.saving}
                  onClick={() => {
                    playMessagePreview(tone);
                  }}
                >
                  {t("settings.ringtonePreview")}
                </Button>
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() => preview.stop()}
                >
                  {t("settings.stopPreview")}
                </Button>
                {!builtIn && (
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={importing || c.saving}
                    onClick={() =>
                      void c.update(
                        { message_tone: defaults[profile] },
                        "notifications",
                      )
                    }
                  >
                    {t("settings.resetTone")}
                  </Button>
                )}
                {toneError && (
                  <span role="alert" className="text-destructive">
                    {t("settings.invalidTone")}
                  </span>
                )}
              </div>
            )}
          </div>
        }
        control={
          <Switch
            id="setting-message-sound"
            checked={s.message_sound !== false}
            disabled={c.saving || importing || !s.notifications}
            onCheckedChange={(on) =>
              void c.update({ message_sound: on }, "notifications")
            }
          />
        }
      />
      {s.notifications &&
        s.message_sound !== false &&
        profile === "original" &&
        (["send_sound", "save_sound"] as const).map((key) => (
          <SettingsRow
            key={key}
            id={key}
            icon={<Bell className="h-4 w-4" />}
            title={t(`settings.${key}`)}
            desc={null}
            control={
              <Switch
                id={key}
                checked={!!s[key]}
                disabled={c.saving || importing}
                onCheckedChange={(on) =>
                  void c.update({ [key]: on }, "notifications")
                }
              />
            }
          />
        ))}
      <SettingsRow
        id="setting-notification-preview"
        icon={<Bell className="h-4 w-4" />}
        title={t("settings.notificationPreview")}
        desc={t("settings.notificationPreviewDesc")}
        reason={
          !s.notifications ? t("settings.previewDisabledReason") : undefined
        }
        control={
          <Switch
            id="setting-notification-preview"
            checked={s.notification_preview}
            disabled={c.saving || !s.notifications}
            onCheckedChange={(on) =>
              void c.update(
                { privacy_level: "custom", notification_preview: on },
                "notifications",
              )
            }
          />
        }
      />
      <div className="pt-6">
        <SettingsSection title={t("settings.sectionCalls")}>
          <SettingsRow
            id="setting-calls"
            icon={<Phone className="h-4 w-4" />}
            title={t("settings.calls")}
            desc={t("settings.callsDesc")}
            control={
              <Switch
                id="setting-calls"
                checked={s.calls_enabled}
                disabled={c.saving}
                onCheckedChange={(on) =>
                  void c.update({ calls_enabled: on }, "notifications")
                }
              />
            }
          />
          <SettingsRow
            id="setting-group-voice-opus"
            icon={<Headphones className="h-4 w-4" />}
            title={t("settings.groupVoiceOpus")}
            desc={t("settings.groupVoiceOpusDesc")}
            control={
              <Switch
                id="setting-group-voice-opus"
                checked={s.group_voice_opus ?? true}
                disabled={c.saving}
                onCheckedChange={(on) =>
                  void c.update({ group_voice_opus: on }, "notifications")
                }
              />
            }
          />
          {s.optional_features?.remoteControl && s.calls_enabled && c.owner && (
            <PreparedViewSettings
              key={`remote-view:${c.identity}`}
              owner={c.owner}
              controller={c}
            />
          )}
          {s.calls_enabled && (
            <SettingsRow
              id="setting-ringtone"
              icon={<BellRing className="h-4 w-4" />}
              title={t("settings.ringtone")}
              desc={t("settings.ringtoneDesc")}
              control={
                <div className="flex min-w-0 items-center gap-1.5">
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={t("settings.ringtonePreview")}
                    onClick={() => {
                      previewGeneration.current++;
                      playPreview(asRingtoneId(s.ringtone));
                    }}
                  >
                    <Play className="h-3.5 w-3.5" />
                  </Button>
                  <Button
                    variant="ghost"
                    size="icon"
                    aria-label={t("settings.stopPreview")}
                    title={t("settings.stopPreview")}
                    onClick={() => {
                      previewGeneration.current++;
                      const current = ringtoneView.current;
                      current?.stop?.();
                      if (current) current.stop = undefined;
                    }}
                  >
                    <Square className="h-3.5 w-3.5" />
                  </Button>
                  <AppSelect
                    id="setting-ringtone"
                    data-testid="settings-ringtone-select"
                    aria-label={t("settings.ringtone")}
                    value={asRingtoneId(s.ringtone)}
                    disabled={c.saving}
                    onChange={async (event) => {
                      const id = asRingtoneId(event.target.value);
                      const lifetime = ringtoneView.current;
                      const ticket = ++previewGeneration.current;
                      if (
                        (await c.update({ ringtone: id }, "notifications")) &&
                        ticket === previewGeneration.current
                      )
                        playPreview(id, lifetime);
                    }}
                    className={SELECT_CLASS}
                  >
                    {RINGTONE_IDS.map((id) => (
                      <option key={id} value={id}>
                        {t(`call.ringtone.${id}`)}
                      </option>
                    ))}
                  </AppSelect>
                </div>
              }
            />
          )}
          {s.calls_enabled && (
            <MediaDeviceCheck key={c.identity ?? "loading"} />
          )}
        </SettingsSection>
      </div>
    </>
  );
}
