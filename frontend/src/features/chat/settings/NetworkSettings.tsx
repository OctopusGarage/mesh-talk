import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { useEffect, useState } from "react";
import { chat } from "@/lib/api/chat";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  scheduleRefreshDeadline,
  observeVisibleDeadline,
} from "@/lib/recoveryRefresh";
import {
  isNativeWindowMinimized,
  subscribeNativeWindowMinimized,
} from "@/lib/nativeWindowVisibility";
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

const defaults = {
  enabled: true,
  messages: true,
  files: true,
  metered_files: false,
  sharers_only: false,
  receive_messages: true,
  receive_files: true,
  receive_calls: true,
};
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
const services = ["history", "files", "calls", "mailbox"] as const;
type Snapshot = Awaited<ReturnType<typeof chat.groupFileSharingStatus>>;
const sampleMs = 2000;

function NetworkActivity({
  owner,
  automatic = false,
  mailbox = false,
}: {
  owner: string;
  automatic?: boolean;
  mailbox?: boolean;
}) {
  const { t } = useTranslation();
  const [status, setStatus] = useState<Snapshot>();
  // A null request keeps the last totals visible without a final background read.
  const [request, refresh] = useState<{ until: number } | null>({ until: 0 });
  const watchUntil = request?.until ?? 0;
  const pauseUntil = mailbox ? 0 : (status?.activity?.pause_until ?? 0) * 1000;
  const [, updatePause] = useState(0);
  useEffect(
    () =>
      observeVisibleDeadline(
        pauseUntil,
        () => updatePause((n) => n + 1),
        60_000,
      ),
    [pauseUntil],
  );
  const [changing, setChanging] = useState(false);
  const [rates, setRates] = useState<number[]>();
  useEffect(() => {
    if (!watchUntil) return;
    const stop = () => refresh(null);
    const check = () => {
      if (
        document.hidden ||
        isNativeWindowMinimized() ||
        Date.now() >= watchUntil
      )
        stop();
    };
    check();
    const cancel = scheduleRefreshDeadline(watchUntil - Date.now(), stop);
    const unsubscribe = subscribeNativeWindowMinimized(check);
    document.addEventListener("visibilitychange", check);
    window.addEventListener("pagehide", stop);
    return () => {
      cancel();
      unsubscribe();
      document.removeEventListener("visibilitychange", check);
      window.removeEventListener("pagehide", stop);
    };
  }, [watchUntil]);

  useEffect(() => {
    if (mailbox) return;
    let active = true;
    const subscription = listen("assistance-pause-changed", () => {
      if (active) refresh({ until: 0 });
    }).catch(() => undefined);
    return () => {
      active = false;
      void subscription.then((stop) => stop?.());
    };
  }, [mailbox]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState(false);
  useEffect(() => {
    if (!request) return;
    let live = true;
    let cancel: (() => void) | undefined;
    let previous: Snapshot["activity"] | undefined;
    let sampledAt = 0;
    setRates(undefined);
    const read = async () => {
      if (
        !live ||
        (watchUntil &&
          (Date.now() >= watchUntil ||
            document.hidden ||
            isNativeWindowMinimized()))
      )
        return;
      try {
        const result = await readWithDeadline(() =>
          chat.groupFileSharingStatus(owner),
        );
        if (!live) return;
        if (
          watchUntil &&
          (Date.now() >= watchUntil ||
            document.hidden ||
            isNativeWindowMinimized())
        ) {
          refresh(null);
          return;
        }
        const now = performance.now();
        const elapsed = now - sampledAt;
        const current = result.activity;
        const last = previous;
        setRates(
          last &&
            current &&
            elapsed > 0 &&
            elapsed <= sampleMs * 2 &&
            services.every((key) => current[key] >= last[key])
            ? services.map((key) =>
                Math.round(((current[key] - last[key]) * 1000) / elapsed),
              )
            : undefined,
        );
        previous = current;
        sampledAt = now;
        setStatus(result);
        setError(false);
        setBusy(false);
        if (watchUntil)
          cancel = scheduleRefreshDeadline(sampleMs, () => void read());
      } catch {
        if (live) {
          setError(true);
          setBusy(false);
          refresh(null);
        }
      }
    };
    void read();
    return () => {
      live = false;
      cancel?.();
    };
  }, [owner, request, watchUntil]);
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
            refresh({ until: 0 });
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
  const remaining = Math.ceil((pauseUntil - Date.now()) / 60_000);
  const paused = remaining > 0;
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
        {!mailbox && (
          <Button
            variant="ghost"
            size="sm"
            disabled={busy || changing}
            onClick={() =>
              refresh(watchUntil ? null : { until: Date.now() + 60_000 })
            }
          >
            {t(watchUntil ? "settings.assist.stop" : "settings.assist.watch")}
          </Button>
        )}
        <Button
          variant="ghost"
          size="sm"
          disabled={busy || changing || !!watchUntil}
          onClick={() => {
            setBusy(true);
            refresh({ until: 0 });
          }}
        >
          {t("settings.assist.refresh")}
        </Button>
      </div>
      {!mailbox && paused && (
        <p role="status">
          {t("settings.assist.until", {
            time: time(activity.pause_until),
            remaining,
          })}
        </p>
      )}
      {!!watchUntil && (
        <div className="flex flex-wrap justify-between gap-2 font-medium">
          <span>
            {t(
              !rates
                ? "settings.assist.sampling"
                : rates.some((rate) => rate > 0) ||
                    services.some((key) => activity.active?.[key])
                  ? "settings.assist.active"
                  : "settings.assist.idle",
            )}
          </span>
          {rates && (
            <span className="tabular-nums">
              {humanSize(rates.reduce((sum, rate) => sum + rate, 0))}/s
            </span>
          )}
        </div>
      )}
      <dl className="space-y-1">
        {rows.map(([name, value], index) => (
          <div key={name} className="flex flex-wrap justify-between gap-x-3">
            <dt>{name}</dt>
            <dd className="flex flex-wrap gap-2 tabular-nums">
              {!!watchUntil && activity.active && (
                <span>
                  {t("settings.assist.openTasks", {
                    amount: activity.active[services[index]],
                  })}
                </span>
              )}
              {!!watchUntil && rates && (
                <span
                  className={
                    rates[index]
                      ? "font-medium text-primary"
                      : "text-muted-foreground"
                  }
                >
                  {humanSize(rates[index])}/s
                </span>
              )}
              <span>{value}</span>
            </dd>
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
    refresh(null);
    setChanging(true);
    try {
      await chat.setGroupFileSharingOverride(
        owner,
        status.network_cost,
        !status.override_enabled,
      );
      refresh({ until: 0 });
    } catch {
      setError(true);
      setBusy(false);
    } finally {
      setChanging(false);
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
          disabled={busy || changing}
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
              key={c.identity + c.owner}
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
