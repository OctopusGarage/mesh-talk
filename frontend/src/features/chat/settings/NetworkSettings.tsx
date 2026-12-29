import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useState } from "react";
import { chat } from "@/lib/api/chat";
import { humanSize } from "@/lib/format";
import { listen } from "@tauri-apps/api/event";
import {
  LockKeyhole,
  ShieldCheck,
  Network,
  MessagesSquare,
  Files,
  Headphones,
} from "lucide-react";
import { useTranslation } from "react-i18next";
import { Switch } from "@/components/ui/switch";
import { Input } from "@/components/ui/input";
import { Button } from "@/components/ui/button";
import { PeerMailboxSettings } from "./PeerMailboxSettings";
import { useChat } from "@/store/chat";
import { usePrivacy } from "@/store/privacy";
import {
  postOfficeAvailability,
  selectablePostOffices,
  savedIndirectPostOffice,
} from "@/lib/postOfficeOptions";
import { PrivacySettings } from "../PrivacySettings";
import { OfflineConnectDialog } from "../OfflineConnectDialog";
import {
  SettingsRow,
  SettingsSection,
  SELECT_CLASS,
  InactiveHelp,
} from "./primitives";
import { networkControlState } from "./model";
import type { SettingsController } from "./useSettingsController";

type Props = { controller: SettingsController };
export function DiscoverySettings(props: Props) {
  return <NetworkSettings {...props} section="discovery" />;
}
export function DeliverySettings(props: Props) {
  return <NetworkSettings {...props} section="delivery" />;
}

const defaults: import("@/lib/types").NetworkAssistance = {
  enabled: true,
  messages: true,
  files: true,
  metered_files: false,
  sharers_only: false,
  receive_messages: true,
  receive_files: true,
  receive_calls: true,
};
const dailyPresets = [0, 500, 1024, 5120];
function DailyLimit({ controller: c }: Props) {
  const { t } = useTranslation();
  const policy = c.settings?.assistance ?? defaults;
  const limit = policy.daily_limit_mib ?? 0;
  const [draft, edit] = useState<string>();
  const value = Number(draft);
  const valid = Number.isInteger(value) && value >= 1 && value <= 1048576;
  const save = (daily_limit_mib: number) => {
    edit(undefined);
    if (daily_limit_mib !== limit)
      void c.update(
        { assistance: { ...policy, daily_limit_mib } },
        "assistance",
      );
  };
  const id = "setting-assistance-daily";
  return (
    <>
      <SettingsRow
        id={id}
        icon={<Network className="size-4" />}
        title={t("settings.assist.daily")}
        desc={t("settings.assist.dailyHelp")}
        control={
          <AppSelect
            id={id}
            className={SELECT_CLASS}
            disabled={c.saving}
            value={draft !== undefined ? "custom" : String(limit)}
            onChange={(e) => {
              const next = e.currentTarget.value;
              if (next === "custom") edit(String(limit || 500));
              else save(Number(next));
            }}
          >
            <option value="0">{t("settings.assist.unlimited")}</option>
            <option value="500">500 MiB</option>
            <option value="1024">1 GiB</option>
            <option value="5120">5 GiB</option>
            {!dailyPresets.includes(limit) && (
              <option value={limit}>{limit} MiB</option>
            )}
            <option value="custom">{t("deviceSettings.custom")}</option>
          </AppSelect>
        }
      />
      {draft !== undefined && (
        <div className="flex flex-wrap items-center justify-end gap-2 text-sm">
          <Input
            type="number"
            aria-label={t("settings.assist.daily") + " (MiB)"}
            className="w-28"
            min={1}
            max={1048576}
            value={draft}
            disabled={c.saving}
            aria-invalid={!valid}
            onChange={(e) => edit(e.target.value)}
          />{" "}
          MiB
          <Button
            type="button"
            size="sm"
            disabled={!valid || c.saving}
            onClick={() => save(value)}
          >
            {t("common.save")}
          </Button>
          <Button
            type="button"
            variant="ghost"
            size="sm"
            disabled={c.saving}
            onClick={() => edit(undefined)}
          >
            {t("common.cancel")}
          </Button>
          {!valid && <span role="alert">1 – 1,048,576 MiB</span>}
        </div>
      )}
    </>
  );
}

function Preferences({
  controller: c,
  receive = false,
}: Props & { receive?: boolean }) {
  const { t } = useTranslation();
  const s = c.settings;
  if (!s) return null;
  const policy = s.assistance ?? defaults;
  const category = receive ? "delivery" : "assistance";
  const rows = receive
    ? (["receive_messages", "receive_files", "receive_calls"] as const)
    : (["enabled", "messages", "files"] as const);
  return (
    <SettingsSection title={receive ? t("settings.assist.sources") : undefined}>
      {rows.map((key) => {
        const Icon =
          key === "enabled"
            ? Network
            : key.endsWith("messages")
              ? MessagesSquare
              : key.endsWith("files")
                ? Files
                : Headphones;
        const id = "setting-assistance-" + key;
        const disabled = !receive && key !== "enabled" && !policy.enabled;
        return (
          <SettingsRow
            key={key}
            id={id}
            icon={<Icon className="size-4" />}
            title={t("settings.assist." + key)}
            desc={
              key === "enabled"
                ? t("settings.assist.summary")
                : key === "files"
                  ? t("settings.assist.cost")
                  : null
            }
            control={
              key === "files" ? (
                <AppSelect
                  id={id}
                  className={SELECT_CLASS}
                  disabled={disabled || c.saving}
                  value={
                    !policy.files
                      ? "off"
                      : policy.metered_files
                        ? "always"
                        : "auto"
                  }
                  onChange={(event) => {
                    const value = event.currentTarget.value;
                    if (
                      value === "off" ||
                      value === "auto" ||
                      value === "always"
                    )
                      void c.update(
                        {
                          assistance: {
                            ...policy,
                            files: value !== "off",
                            metered_files: value === "always",
                          },
                        },
                        category,
                      );
                  }}
                >
                  <option value="off">{t("groupVoice.relayOff")}</option>
                  <option value="auto">{t("groupVoice.relayAuto")}</option>
                  <option value="always">{t("groupVoice.relayAlways")}</option>
                </AppSelect>
              ) : (
                <Switch
                  id={id}
                  checked={policy[key]}
                  disabled={disabled || c.saving}
                  onCheckedChange={(on) =>
                    void c.update(
                      { assistance: { ...policy, [key]: on } },
                      category,
                    )
                  }
                />
              )
            }
          />
        );
      })}
      {receive ? (
        <p className="text-xs text-muted-foreground">
          {t("settings.assist.sourceHint")}
        </p>
      ) : (
        <>
          <DailyLimit
            key={JSON.stringify([c.identity, c.owner])}
            controller={c}
          />
          <SettingsRow
            id="setting-assistance-sharers-only"
            icon={<LockKeyhole className="size-4" />}
            title={t("settings.assist.sharersOnly")}
            desc={t("settings.assist.sharersOnlyHelp")}
            reason={
              policy.enabled &&
              !policy.files &&
              t("settings.sharersRequireFiles")
            }
            control={
              <Switch
                id="setting-assistance-sharers-only"
                checked={policy.sharers_only ?? false}
                disabled={c.saving || !policy.enabled || !policy.files}
                onCheckedChange={(sharers_only) =>
                  void c.update(
                    { assistance: { ...policy, sharers_only } },
                    "assistance",
                  )
                }
              />
            }
          />
          <SettingsRow
            id="setting-voice-relay"
            icon={<Network className="h-4 w-4" />}
            title={t("settings.assist.calls")}
            reason={!s.calls_enabled ? t("settings.callsRequired") : undefined}
            desc={t("groupVoice.relayDescription")}
            control={
              <AppSelect
                id="setting-voice-relay"
                aria-label={t("settings.assist.calls")}
                value={s.voice_relay ?? "off"}
                disabled={c.saving || !policy.enabled || !s.calls_enabled}
                className={SELECT_CLASS}
                onChange={(event) => {
                  const voice_relay = event.currentTarget.value;
                  if (
                    voice_relay === "off" ||
                    voice_relay === "auto" ||
                    voice_relay === "always"
                  )
                    void c.update({ voice_relay }, "assistance");
                }}
              >
                <option value="off">{t("groupVoice.relayOff")}</option>
                <option value="auto">{t("groupVoice.relayAuto")}</option>
                <option value="always">{t("groupVoice.relayAlways")}</option>
              </AppSelect>
            }
          />
          {!policy.enabled && (
            <p role="status" className="text-xs text-muted-foreground">
              {t("settings.assist.off")}
            </p>
          )}
        </>
      )}
    </SettingsSection>
  );
}
function NetworkActivity({
  controller,
  owner,
  automatic = false,
  mailbox = false,
}: {
  controller?: SettingsController;
  owner: string;
  automatic?: boolean;
  mailbox?: boolean;
}) {
  const { t } = useTranslation();
  const [status, setStatus] =
    useState<Awaited<ReturnType<typeof chat.groupFileSharingStatus>>>();
  const [request, refresh] = useState(0);
  useEffect(() => {
    if (mailbox) return;
    let active = true;
    const subscription = listen("assistance-pause-changed", () => {
      if (active) refresh((n) => n + 1);
    }).catch(() => undefined);
    return () => {
      active = false;
      void subscription.then((stop) => stop?.());
    };
  }, [mailbox]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => {
    let live = true;
    const read = () => {
      void chat.groupFileSharingStatus(owner).then(
        (result) => {
          if (live) {
            setStatus(result);
            setError(false);
            setBusy(false);
          }
        },
        () => {
          if (live) {
            setError(true);
            setBusy(false);
          }
        },
      );
    };
    read();
    return () => {
      live = false;
    };
  }, [owner, request]);
  if (error)
    return (
      <div role="alert" className="text-sm text-muted-foreground">
        {t("members.replicaError")}{" "}
        <Button
          size="sm"
          variant="ghost"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            refresh((n) => n + 1);
          }}
        >
          {t("common.retry")}
        </Button>
      </div>
    );
  if (!status) return null;
  const activity = status.activity;
  const time = (seconds: number) =>
    seconds
      ? new Date(seconds * 1000).toLocaleString()
      : t("settings.assist.none");
  const paused = activity && activity.pause_until * 1000 > Date.now();
  const rows = activity
    ? mailbox
      ? [
          [t("settings.assist.grant"), time(activity.grant)],
          [t("settings.assist.held"), time(activity.held)],
        ]
      : [
          [t("settings.assist.messages"), humanSize(activity.history)],
          [t("settings.assist.files"), humanSize(activity.files)],
          [t("settings.assist.calls"), humanSize(activity.calls)],
          [t("settings.mailbox.title"), humanSize(activity.mailbox)],
        ]
    : [];
  const summary = activity && (
    <section className="space-y-2 rounded-lg bg-muted/50 px-4 py-3 text-[13px]">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <strong>
          {mailbox
            ? t("settings.assist.confirmations")
            : t("settings.assist.uploaded", {
                size: humanSize(
                  activity.history +
                    activity.files +
                    activity.calls +
                    activity.mailbox,
                ),
              })}
        </strong>
        <Button
          variant="ghost"
          size="sm"
          disabled={busy}
          onClick={() => {
            setBusy(true);
            refresh((n) => n + 1);
          }}
        >
          {t("settings.assist.refresh")}
        </Button>
      </div>
      {controller && activity.daily_limit > 0 && (
        <div className="space-y-1 border-t pt-2">
          <div className="flex flex-wrap justify-between gap-1 tabular-nums">
            <span>
              {t("settings.assist.usedToday", {
                size: humanSize(activity.daily_used),
              })}
            </span>
            <span>
              {t("settings.assist.remaining", {
                size: humanSize(
                  Math.max(0, activity.daily_limit - activity.daily_used),
                ),
              })}
            </span>
          </div>
          <progress
            aria-label={t("settings.assist.daily")}
            className="h-1.5 w-full accent-primary"
            value={Math.min(activity.daily_used, activity.daily_limit)}
            max={activity.daily_limit}
          />
          {activity.daily_used >= activity.daily_limit && (
            <p role="status">
              {t("settings.assist.exhausted", {
                time: time(activity.daily_reset),
              })}
            </p>
          )}
          {controller.settings?.assistance?.daily_extra_until ===
          activity.daily_reset ? (
            <p>{t("settings.assist.added")}</p>
          ) : (
            <Button
              size="sm"
              variant="outline"
              disabled={
                controller.saving ||
                !controller.settings?.assistance?.daily_limit_mib
              }
              onClick={() => {
                const policy = controller.settings?.assistance;
                if (
                  policy?.daily_limit_mib &&
                  activity.daily_reset * 1000 > Date.now()
                )
                  void controller.update(
                    {
                      assistance: {
                        ...policy,
                        daily_extra_until: activity.daily_reset,
                      },
                    },
                    "assistance",
                  );
              }}
            >
              {t("settings.assist.extra")}
            </Button>
          )}
        </div>
      )}
      {!mailbox && paused && (
        <p role="status">
          {t("settings.assist.until", { time: time(activity.pause_until) })}
        </p>
      )}
      <dl className="space-y-1">
        {rows.map(([name, value]) => (
          <div key={name} className="flex flex-wrap justify-between gap-x-3">
            <dt>{name}</dt>
            <dd className="tabular-nums">{value}</dd>
          </div>
        ))}
      </dl>
      <p className="text-xs text-muted-foreground">
        {t(
          mailbox
            ? "settings.assist.deliveryHint"
            : "settings.assist.trafficHint",
        )}
      </p>
    </section>
  );
  if (mailbox || !automatic || paused || status.network_cost === "unrestricted")
    return summary ?? null;
  const change = async () => {
    setBusy(true);
    try {
      await chat.setGroupFileSharingOverride(
        owner,
        status.network_cost,
        !status.override_enabled,
      );
      refresh((n) => n + 1);
    } catch {
      setError(true);
      setBusy(false);
    }
  };
  return (
    <>
      {summary}
      <div className="space-y-2 rounded-lg bg-muted/50 px-4 py-3 text-[13px]">
        <p role="status">
          {t(
            status.override_enabled
              ? "members.fileSharingAllowed"
              : status.network_cost === "unknown"
                ? "members.fileSharingUnknown"
                : "members.fileSharingMetered",
          )}
        </p>
        <p className="text-xs text-muted-foreground">
          {t("members.fileSharingHelp")}
        </p>

        <Button
          variant="outline"
          size="sm"
          disabled={busy}
          onClick={() => void change()}
        >
          {t(
            status.override_enabled
              ? "members.fileSharingProtect"
              : "members.fileSharingAllow",
          )}
        </Button>
      </div>
    </>
  );
}
export function AssistanceSettings(props: Props) {
  const { owner, settings, identity } = props.controller;
  const policy = settings?.assistance ?? defaults;
  return (
    <>
      <Preferences {...props} />
      <PeerMailboxSettings {...props} host />
      {owner && settings && (
        <NetworkActivity
          controller={props.controller}
          key={identity + owner}
          owner={owner}
          automatic={policy.enabled && policy.files && !policy.metered_files}
        />
      )}
    </>
  );
}

export function NetworkSettings({
  section,
  controller: c,
}: {
  controller: SettingsController;
  section?: "discovery" | "delivery";
}) {
  const { t } = useTranslation();
  const [connectOpen, setConnectOpen] = useState(false);
  const peers = useChat((s) => s.peers);
  const policyOwner = usePrivacy((s) => s.owner);
  const loaded = usePrivacy((s) => s.loaded);
  const loading = usePrivacy((s) => s.loading);
  const busy = usePrivacy((s) => s.busy);
  const snapshot = usePrivacy((s) => s.snapshot);
  const s = c.settings;
  const invisible =
    policyOwner === c.owner && loaded && !loading && !busy && snapshot
      ? snapshot.invisible
      : null;
  const availability = networkControlState({
    loaded: !!s,
    saving: c.saving,
    relayEnabled: s?.post_office_enabled ?? false,
    physicalOnly: s?.physical_lan_only ?? false,
    invisible,
    send: s?.post_office_send_enabled ?? false,
    receive: s?.post_office_receive_enabled ?? false,
  });
  const turnMissing = [
    !s?.calls_enabled && t("settings.calls"),
    !s?.post_office_enabled && t("settings.postOffice"),
    !s?.post_office_send_enabled && t("settings.postOfficeSend"),
    s?.physical_lan_only && t("settings.discoveryScopeRouted"),
  ].filter(Boolean);
  const turnInactive = turnMissing.length > 0;
  const relays = selectablePostOffices(peers);
  const indirect = savedIndirectPostOffice(peers, s?.bridge_hub_id ?? "");
  const icon = <ShieldCheck className="h-4 w-4" />;
  return (
    <>
      {section !== "delivery" && (
        <>
          {s && (
            <SettingsSection title={t("settings.sections.deviceDiscovery")}>
              <SettingsRow
                id="setting-discovery-scope"
                icon={icon}
                title={t("settings.discoveryScope")}
                desc={t(
                  s.physical_lan_only
                    ? "settings.discoveryScopeLocalDesc"
                    : "settings.discoveryScopeRoutedDesc",
                )}
                control={
                  <AppSelect
                    id="setting-discovery-scope"
                    value={s.physical_lan_only ? "local" : "routed"}
                    disabled={c.saving}
                    onChange={(event) =>
                      void c.update(
                        { physical_lan_only: event.target.value === "local" },
                        "connection",
                      )
                    }
                    className={`${SELECT_CLASS} w-56`}
                  >
                    <option value="local">
                      {t("settings.discoveryScopeLocal")}
                    </option>
                    <option value="routed">
                      {t("settings.discoveryScopeRouted")}
                    </option>
                  </AppSelect>
                }
              />
              <DiscoveryPortSetting
                key={JSON.stringify([c.owner, s.discovery_port])}
                port={s.discovery_port ?? 47474}
                saving={c.saving}
                update={c.update}
              />
              <div className="flex justify-end py-2 max-[700px]:justify-start">
                <Button
                  type="button"
                  variant="ghost"
                  size="sm"
                  onClick={() => setConnectOpen(true)}
                >
                  {t("settings.addDeviceAddress")}
                </Button>
              </div>
              <OfflineConnectDialog
                key={c.owner}
                open={connectOpen}
                onOpenChange={setConnectOpen}
                includeSharedNetwork
              />
            </SettingsSection>
          )}
          <SettingsSection title={t("settings.sections.crossNetwork")}>
            <PrivacySettings />
            {s && (
              <>
                <SettingsRow
                  id="setting-bridge-discovery"
                  icon={icon}
                  title={t("settings.bridgeDiscovery")}
                  desc={t("settings.bridgeDiscoveryDesc")}
                  reason={
                    <InactiveHelp reason={availability.directory.reason} />
                  }
                  control={
                    <Switch
                      id="setting-bridge-discovery"
                      checked={s.bridge_discovery_enabled}
                      disabled={availability.directory.disabled}
                      onCheckedChange={(on) =>
                        void c.update(
                          { bridge_discovery_enabled: on },
                          "connection",
                        )
                      }
                    />
                  }
                />
                <SettingsRow
                  id="setting-origin-sharing"
                  icon={icon}
                  title={t("settings.originSharing")}
                  desc={t("settings.originSharingDesc")}
                  reason={
                    !s.origin_sharing_enabled &&
                    (availability.directory.disabled ? (
                      <InactiveHelp reason={availability.directory.reason} />
                    ) : (
                      !s.bridge_discovery_enabled &&
                      t("settings.originRequiresBridge")
                    ))
                  }
                  control={
                    <Switch
                      id="setting-origin-sharing"
                      checked={s.origin_sharing_enabled ?? false}
                      disabled={
                        c.saving ||
                        (!s.origin_sharing_enabled &&
                          (availability.directory.disabled ||
                            !s.bridge_discovery_enabled))
                      }
                      onCheckedChange={(on) =>
                        void c.update(
                          { origin_sharing_enabled: on },
                          "connection",
                        )
                      }
                    />
                  }
                />
              </>
            )}
          </SettingsSection>
        </>
      )}
      {section !== "discovery" && (
        <>
          {s && (
            <SettingsSection title={t("settings.sections.offlineDelivery")}>
              <SettingsRow
                id="setting-post-office"
                icon={icon}
                title={t("settings.postOffice")}
                desc={t("settings.postOfficeDesc")}
                control={
                  <Switch
                    id="setting-post-office"
                    checked={s.post_office_enabled}
                    disabled={c.saving}
                    onCheckedChange={(on) =>
                      void c.update({ post_office_enabled: on }, "delivery")
                    }
                  />
                }
              />
              <p
                role="status"
                data-testid="post-office-status"
                className="mb-1 mt-2 pl-7 text-xs leading-relaxed text-muted-foreground"
              >
                {t(
                  {
                    disabled: "settings.postOfficeStatusDisabled",
                    available: "settings.postOfficeStatusAvailable",
                    unavailable: "settings.postOfficeStatusUnavailable",
                  }[postOfficeAvailability(s.post_office_enabled, peers)],
                )}
              </p>
              <details className="ml-7">
                <DisclosureSummary className="cursor-pointer py-2 text-[13px] font-medium">
                  {t("settings.assist.advanced")}
                </DisclosureSummary>
                {(
                  [
                    {
                      id: "post-office-send",
                      key: "postOfficeSend",
                      field: "post_office_send_enabled",
                    },
                    {
                      id: "post-office-receive",
                      key: "postOfficeReceive",
                      field: "post_office_receive_enabled",
                    },
                  ] as const
                ).map((option) => (
                  <SettingsRow
                    key={option.id}
                    id={`setting-${option.id}`}
                    title={t(`settings.${option.key}`)}
                    desc={t(`settings.${option.key}Desc`)}
                    reason={<InactiveHelp reason={availability.relay.reason} />}
                    control={
                      <Switch
                        id={`setting-${option.id}`}
                        checked={s[option.field]}
                        disabled={availability.relay.disabled}
                        onCheckedChange={(on) =>
                          void c.update({ [option.field]: on }, "delivery")
                        }
                      />
                    }
                  />
                ))}
                <SettingsRow
                  id="setting-bridge-hub"
                  title={t("settings.bridgeHub")}
                  desc={
                    <>
                      {t("settings.bridgeHubDesc")}
                      <p className="mt-1">
                        {t("settings.relayPreferenceHint")}
                      </p>
                    </>
                  }
                  reason={<InactiveHelp reason={availability.relay.reason} />}
                  control={
                    <AppSelect
                      id="setting-bridge-hub"
                      value={s.bridge_hub_id}
                      disabled={availability.relay.disabled}
                      onChange={(e) =>
                        void c.update(
                          { bridge_hub_id: e.target.value },
                          "delivery",
                        )
                      }
                      className={`${SELECT_CLASS} w-48`}
                    >
                      <option value="">
                        {t("settings.bridgeHubAutomatic")}
                      </option>
                      {s.bridge_hub_id &&
                        !relays.some(
                          (peer) => peer.user_id === s.bridge_hub_id,
                        ) && (
                          <option value={s.bridge_hub_id} disabled>
                            {indirect
                              ? t("settings.bridgeHubRemote", {
                                  name: indirect.name,
                                })
                              : t("settings.bridgeHubUnavailable", {
                                  id: s.bridge_hub_id.slice(0, 8),
                                })}
                          </option>
                        )}
                      {relays.map((peer) => (
                        <option key={peer.user_id} value={peer.user_id}>
                          {peer.name} · {peer.user_id.slice(0, 8)}
                        </option>
                      ))}
                    </AppSelect>
                  }
                />
                {(["call_turn_office", "alternate_turn_office"] as const).map(
                  (field) => {
                    const primary = field === "call_turn_office";
                    if (!primary && !s.call_turn_office) return null;
                    const id = primary
                      ? "setting-call-turn-office"
                      : "setting-alternate-turn-office";
                    const selected = s[field] ?? "";
                    const choices = relays.filter(
                      (peer) => primary || peer.user_id !== s.call_turn_office,
                    );
                    return (
                      <SettingsRow
                        key={field}
                        id={id}
                        reason={
                          turnInactive
                            ? t("settings.turnRequires", {
                                items: turnMissing.join(" · "),
                              })
                            : undefined
                        }
                        title={t(
                          primary
                            ? "settings.callTurnOffice"
                            : "settings.alternateTurnOffice",
                        )}
                        desc={
                          primary && !turnInactive
                            ? [
                                t("settings.callTurnOfficeDesc"),
                                s.alternate_turn_office &&
                                  t("settings.turnAlternateReset"),
                              ]
                                .filter(Boolean)
                                .join(" ")
                            : undefined
                        }
                        control={
                          <AppSelect
                            id={id}
                            className={`${SELECT_CLASS} w-48`}
                            value={selected}
                            disabled={c.saving || turnInactive}
                            onChange={(e) => {
                              const value = e.target.value;
                              void c.update(
                                {
                                  [field]: value,
                                  ...(primary &&
                                  s.alternate_turn_office &&
                                  (!value || value === s.alternate_turn_office)
                                    ? { alternate_turn_office: "" }
                                    : {}),
                                },
                                "delivery",
                              );
                            }}
                          >
                            <option value="">
                              {t(
                                primary
                                  ? "settings.callTurnDefault"
                                  : "settings.noAlternateTurnOffice",
                              )}
                            </option>
                            {selected &&
                              !choices.some(
                                (peer) => peer.user_id === selected,
                              ) && (
                                <option value={selected} disabled>
                                  {t("settings.bridgeHubUnavailable", {
                                    id: selected.slice(0, 8),
                                  })}
                                </option>
                              )}
                            {choices.map((peer) => (
                              <option key={peer.user_id} value={peer.user_id}>
                                {peer.name} · {peer.user_id}
                              </option>
                            ))}
                          </AppSelect>
                        }
                      />
                    );
                  },
                )}
              </details>
              {availability.partialReceive && (
                <p
                  role="status"
                  className="mt-3 text-xs leading-relaxed text-muted-foreground"
                >
                  {t("settings.partialReceiveWarning")}
                </p>
              )}
            </SettingsSection>
          )}
          <Preferences controller={c} receive />
          <PeerMailboxSettings controller={c} />
          {c.owner && s?.peer_mailbox?.send && (
            <NetworkActivity
              key={JSON.stringify([c.identity, c.owner])}
              owner={c.owner}
              mailbox
            />
          )}
        </>
      )}
    </>
  );
}

function DiscoveryPortSetting({
  port,
  saving,
  update,
}: {
  port: number;
  saving: boolean;
  update: SettingsController["update"];
}) {
  const { t } = useTranslation();
  const [draft, setDraft] = useState<string | null>(null);
  const editing = draft !== null;
  useEffect(() => {
    if (editing) document.getElementById("setting-discovery-port")?.focus();
  }, [editing]);
  const candidate = Number(draft);
  const canSave =
    editing &&
    !saving &&
    Number.isInteger(candidate) &&
    candidate >= 1 &&
    candidate <= 65535 &&
    candidate !== port;

  return (
    <SettingsRow
      id="setting-discovery-port"
      icon={<LockKeyhole className="h-4 w-4" />}
      title={t("settings.discoveryPort")}
      desc={t("settings.discoveryPortDesc")}
      control={
        <form
          className="flex max-w-full flex-wrap items-center gap-2"
          onSubmit={async (event) => {
            event.preventDefault();
            if (
              canSave &&
              (await update({ discovery_port: candidate }, "connection"))
            ) {
              setDraft(null);
            }
          }}
        >
          <Input
            id="setting-discovery-port"
            aria-describedby="setting-discovery-port-help"
            type="number"
            min={1}
            max={65535}
            required
            value={draft ?? port}
            onChange={(event) => setDraft(event.target.value)}
            disabled={!editing || saving}
            className="w-24 tabular-nums disabled:bg-muted disabled:text-muted-foreground disabled:opacity-100"
          />
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="text-muted-foreground"
            disabled={saving}
            onClick={() => setDraft(editing ? null : String(port))}
          >
            {t(editing ? "common.cancel" : "settings.editDiscoveryPort")}
          </Button>
          {editing && (
            <Button
              type="submit"
              variant="outline"
              size="sm"
              disabled={!canSave}
            >
              {t("common.save")}
            </Button>
          )}
        </form>
      }
    />
  );
}
