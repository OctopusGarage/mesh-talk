import { DisclosureSummary } from "@/components/ui/disclosure-summary";
import { AppSelect } from "@/components/ui/app-select";
import { HostPermissionRecovery, PermissionLink } from "../DevicePermissions";
import { LinkedClipboard } from "../LinkedClipboard";
import { RemoteViewStage } from "@/features/chat/FeatureStage";
import { useLayoutEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { chat } from "@/lib/api/chat";
import { deviceSummary } from "../personalDevice";
import { readWithDeadline } from "@/lib/readDeadline";
import {
  isDeviceSyncInvalidation,
  isDocumentInvalidation,
  subscribeSyncInvalidation,
} from "@/lib/syncInvalidation";
import {
  isLinuxDesktop,
  supportsLinkedInputHost,
  lacksSystemWindowPicker,
} from "@/lib/platform";
import { useLinkedActivity, clearLinkedActivity } from "@/store/linkedView";
import {
  defaultLimits,
  grantHours,
  sessionMinutes,
  type LinkedLimits,
} from "@/lib/api/calls";
import { linkedDeadline } from "@/store/linkedControl";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import {
  desktopPolicy,
  detachDesktop,
  useDesktopPolicy,
  type PreparationFailure,
  pausePreparedInput,
  prepareView,
  revokePreparedView,
  usePreparedView,
} from "@/store/preparedView";
import { SELECT_CLASS } from "./primitives";
import type { SettingsController } from "./useSettingsController";

function RecentVisits({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const visits = useLinkedActivity((s) =>
    s.owner === owner ? s.visits : undefined,
  );
  if (!visits?.length) return null;
  return (
    <details>
      <DisclosureSummary className="cursor-pointer">
        {t("linkedView.recentVisits")}
      </DisclosureSummary>
      <ol className="max-h-56 overflow-y-auto text-xs">
        {visits.map((visit, index) => (
          <li key={index} className="py-2">
            <div>
              {new Date(visit.startedAt).toLocaleString()} –{" "}
              {new Date(visit.endedAt).toLocaleString()}
            </div>
            {t(visit.host ? "linkedView.sharedWith" : "linkedView.viewedFrom")}{" "}
            <bdi className="break-all font-mono">{visit.peer}</bdi>
            <div>
              {t(visit.control ? "linkedView.control" : "linkedView.readOnly")}{" "}
              ·{" "}
              {visit.route === "turn"
                ? "TURN"
                : t(
                    visit.route === "mapped"
                      ? "direct.mappedShort"
                      : visit.route === "direct"
                        ? "direct.directShort"
                        : "linkedView.unknownRoute",
                  )}
            </div>
            {t(`linkedView.${visit.outcome}`)}
          </li>
        ))}
      </ol>
      <Button
        size="sm"
        variant="outline"
        onClick={() => clearLinkedActivity(owner)}
      >
        {t("linkedView.clearVisits")}
      </Button>
    </details>
  );
}

function focusAfterRevocation(button: HTMLButtonElement) {
  if (document.activeElement !== button) return;
  (
    button
      .closest("section")
      ?.querySelector<HTMLElement>("#setting-remote-view") ??
    document.querySelector<HTMLElement>('[data-testid="sidebar-overflow"]')
  )?.focus();
}

function AccessStatus() {
  const { t } = useTranslation();
  const summary = useRef<HTMLDivElement>(null);
  const status = usePreparedView((s) => s.status);
  if (!status) return null;
  const policy = useDesktopPolicy.getState();
  const permission = t(
    status.control ? "linkedView.readyControl" : "linkedView.ready",
  );
  const activity = status.activeInput
    ? t("linkedView.controlActive")
    : status.controlPending
      ? t("linkedView.control") + " · " + t("call.connecting")
      : status.phase === "sharing"
        ? t("linkedView.sharing")
        : status.phase === "connecting"
          ? t("call.connecting")
          : undefined;
  return (
    <div className="flex min-w-0 flex-wrap items-center justify-between gap-2">
      <div
        role="status"
        ref={summary}
        tabIndex={-1}
        className="min-w-0 flex-1 basis-52 text-sm"
      >
        <div className="flex flex-wrap items-baseline gap-x-2">
          {status.peerName && (
            <bdi className="truncate font-medium" title={status.peerName}>
              {status.peerName}
            </bdi>
          )}
          <bdi className="min-w-0 select-text break-all font-mono text-xs">
            {status.peer}
          </bdi>
        </div>
        {activity && <strong className="mr-2">{activity}</strong>}
        {status.route && (
          <span className="mr-2">
            {status.route === "turn"
              ? "TURN"
              : t(
                  status.route === "mapped"
                    ? "direct.mappedShort"
                    : "direct.directShort",
                )}
          </span>
        )}
        {status.phase === "choosing" ? (
          <span>{t("linkedView.choose")}</span>
        ) : (
          <span>
            {status.saved ? (
              t("linkedView.remembered")
            ) : Number.isFinite(status.until) ? (
              <>
                {permission} {new Date(status.until).toLocaleString()}
              </>
            ) : (
              t(
                status.control
                  ? "linkedView.longControl"
                  : "linkedView.longView",
              )
            )}
          </span>
        )}
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {status.activeInput && <LinkedClipboard />}
        {status.control && !status.saved && status.phase !== "choosing" && (
          <Button
            size="sm"
            variant="outline"
            onClick={(event) => {
              const focused = document.activeElement === event.currentTarget;
              pausePreparedInput();
              if (focused) summary.current?.focus();
            }}
          >
            {t("linkedView.pauseInput")}
          </Button>
        )}
        {status.disconnect && (
          <Button
            size="sm"
            variant="outline"
            onClick={(event) => {
              const focused = document.activeElement === event.currentTarget;
              status.disconnect?.();
              if (focused) summary.current?.focus();
            }}
          >
            {t("linkedView.disconnect")}
          </Button>
        )}
        <Button
          size="sm"
          variant="outline"
          onClick={(event) => {
            focusAfterRevocation(event.currentTarget);
            if (status.saved && policy.owner)
              void desktopPolicy(policy.owner, "forget");
            else revokePreparedView();
          }}
        >
          {t("linkedView.revoke")}
        </Button>
      </div>
    </div>
  );
}

function RevocationNotice({
  owner,
  pending,
}: {
  owner: string;
  pending: boolean;
}) {
  const { t } = useTranslation();
  const peer = useDesktopPolicy((s) =>
    s.owner === owner ? s.saved?.peer : undefined,
  );
  return (
    <div className="shrink-0 border-b bg-accent px-4 py-2">
      {peer && (
        <p className="break-all text-sm">
          {t("linkedView.remembered")} · <bdi>{peer}</bdi>
        </p>
      )}
      {pending ? (
        <p role="status">{t("linkedView.revoking")}</p>
      ) : (
        <>
          <p role="alert">{t("linkedView.revokeFailed")}</p>
          <Button
            variant="outline"
            size="sm"
            onClick={(event) => {
              focusAfterRevocation(event.currentTarget);
              void desktopPolicy(owner, "forget");
            }}
          >
            {t("linkedView.revoke")}
          </Button>
        </>
      )}
    </div>
  );
}

export function PreparedViewBanner({ owner }: { owner: string }) {
  const { t } = useTranslation();
  const lostMembership = usePreparedView((s) => s.lostMembershipFor === owner);
  const enabled = useSettings((s) => s.owner === owner && s.callsEnabled);
  const active = usePreparedView((s) => s.status !== null);
  const revocation = useDesktopPolicy((s) =>
    s.owner === owner ? s.revocation : undefined,
  );
  const ready = useChat((s) => s.ready);
  const runtime = useChat(runtimeKey);
  useLayoutEffect(() => {
    if (enabled && ready && supportsLinkedInputHost())
      void desktopPolicy(owner, "restore");
    else if (!enabled) detachDesktop();
    window.addEventListener("pagehide", detachDesktop);
    return () => {
      window.removeEventListener("pagehide", detachDesktop);
      detachDesktop();
    };
  }, [owner, enabled, ready, runtime]);
  if (revocation)
    return (
      <RevocationNotice owner={owner} pending={revocation === "pending"} />
    );
  if (!active) {
    if (!enabled || !ready || !lostMembership) return null;
    return (
      <div className="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b bg-accent px-4 py-2 text-sm">
        <p role="status">{t("linkedView.devicesFailed")}</p>
        <Button
          size="sm"
          variant="outline"
          onClick={() =>
            usePreparedView.setState({ lostMembershipFor: undefined })
          }
        >
          {t("common.close")}
        </Button>
      </div>
    );
  }
  return (
    <div className="shrink-0 border-b bg-accent px-4 py-2">
      <RemoteViewStage />
      <AccessStatus />
    </div>
  );
}

const runtimeKey = (s: ReturnType<typeof useChat.getState>) =>
  `${s.runEpoch}:${s.identityEpoch}`;

const DEFAULT_REMOTE_SCHEDULE = {
  enabled: false,
  workday_start_minutes: 9 * 60,
  workday_end_minutes: 18 * 60,
  active_weekdays: [false, true, true, true, true, true, false] as [
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
    boolean,
  ],
};
const WEEKDAY_ORDER = [1, 2, 3, 4, 5, 6, 0] as const;

function weekdayLabel(day: number, locale: string) {
  const date = new Date(Date.UTC(2023, 0, 1 + day));
  return new Intl.DateTimeFormat(locale, {
    weekday: "short",
    timeZone: "UTC",
  }).format(date);
}

function formatTime(minutes: number) {
  const hour = Math.floor(minutes / 60)
    .toString()
    .padStart(2, "0");
  const minute = (minutes % 60).toString().padStart(2, "0");
  return `${hour}:${minute}`;
}

function parseTime(value: string) {
  const match = /^(\d{2}):(\d{2})$/.exec(value);
  if (!match) return undefined;
  const hour = Number(match[1]);
  const minute = Number(match[2]);
  if (!Number.isInteger(hour) || !Number.isInteger(minute)) return undefined;
  if (hour < 0 || hour > 23 || minute < 0 || minute > 59) return undefined;
  return hour * 60 + minute;
}

export function PreparedViewSettings({
  owner,
  controller,
}: {
  owner: string;
  controller?: SettingsController;
}) {
  const enabled = useSettings((s) => s.owner === owner && s.callsEnabled);
  const account = useChat((s) => s.myAccountId);
  const self = useChat((s) => s.myId);
  const ready = useChat((s) => s.ready);
  const runtime = useChat(runtimeKey);
  if (!enabled || !account || !self || !ready) return null;
  return (
    <AccessSetup
      key={JSON.stringify([owner, account, self, runtime])}
      owner={owner}
      controller={controller}
      account={account}
      self={self}
      runtime={runtime}
    />
  );
}

function AccessSetup({
  owner,
  controller,
  account,
  self,
  runtime,
}: {
  owner: string;
  controller?: SettingsController;
  account: string;
  self: string;
  runtime: string;
}) {
  const { t, i18n } = useTranslation();
  const active = usePreparedView((s) => s.status !== null);
  const policy = useDesktopPolicy();
  const [devices, setDevices] = useState<Record<string, string> | null>(null);
  const [peer, setPeer] = useState("");
  const [allDisplays, setAllDisplays] = useState(false);
  const [allowRestart, setAllowRestart] = useState(false);
  const [limits, setLimits] = useState<LinkedLimits>(defaultLimits);
  const [failure, setFailure] = useState<PreparationFailure>();
  const [cancelled, setCancelled] = useState(false);
  const loadButton = useRef<HTMLButtonElement>(null);
  const deviceSelect = useRef<HTMLSelectElement>(null);
  const focusDevices = useRef(false);
  useLayoutEffect(() => {
    if (!devices || !focusDevices.current) return;
    focusDevices.current = false;
    if (document.activeElement === document.body) deviceSelect.current?.focus();
  }, [devices]);
  useLayoutEffect(() => {
    if (
      (cancelled || failure) &&
      !active &&
      document.activeElement === document.body
    )
      loadButton.current?.focus();
  }, [cancelled, failure, active]);
  const [busy, setBusy] = useState(false);
  const controls: Pick<SettingsController, "settings" | "saving" | "update"> =
    controller ?? {
      settings: null,
      saving: false,
      update: async () => false,
    };
  const [scheduleError, setScheduleError] = useState<
    "scheduleDayError" | "scheduleTimeError"
  >();
  const schedule =
    controls.settings?.remote_access_schedule ?? DEFAULT_REMOTE_SCHEDULE;
  const scheduleDays =
    schedule.active_weekdays ?? DEFAULT_REMOTE_SCHEDULE.active_weekdays;
  const nativeCapture = supportsLinkedInputHost();
  const linuxWake = isLinuxDesktop();
  const showScheduleFields = nativeCapture
    ? schedule.enabled
    : linuxWake && controls.settings?.remote_access_wake_enabled === true;
  // A rendered button may still receive a click before React commits an
  // invalidation. Check the exact snapshot again in the picker gesture.
  const snapshot = useRef<Record<string, string> | null>(null);
  const approval = useRef<ReturnType<typeof prepareView> | null>(null);
  const subscription = useRef<(() => void) | null>(null);
  useLayoutEffect(
    () => () => {
      subscription.current?.();
      subscription.current = null;
      snapshot.current = null;
      approval.current = null;
    },
    [],
  );
  function current() {
    const settings = useSettings.getState();
    const session = useChat.getState();
    return (
      settings.owner === owner &&
      settings.callsEnabled &&
      session.ready &&
      session.myAccountId === account &&
      session.myId === self &&
      runtimeKey(session) === runtime
    );
  }
  function discard() {
    subscription.current?.();
    subscription.current = null;
    snapshot.current = null;
    setDevices(null);
    setPeer("");
    setAllDisplays(false);
    setAllowRestart(false);
    setLimits(defaultLimits);
    setBusy(false);
  }
  const load = async () => {
    if (subscription.current || !current()) return;
    const fromButton = document.activeElement === loadButton.current;
    setCancelled(false);
    approval.current = null;
    setBusy(true);
    setFailure(undefined);
    const unsubscribe = subscribeSyncInvalidation((change) => {
      if (change.origin === "favorites-store") return;
      if (
        isDeviceSyncInvalidation(change, owner) ||
        (change.owner === owner && isDocumentInvalidation(change))
      ) {
        discard();
        setFailure("devicesFailed");
      }
    });
    subscription.current = unsubscribe;
    const deadline = linkedDeadline(10_000);
    try {
      const [rows, directory] = await Promise.all([
        readWithDeadline(() => chat.getDeviceSyncStatus(owner)),
        readWithDeadline(() => chat.getDeviceDirectory(owner, account)),
      ]);
      if (subscription.current !== unsubscribe) return;
      if (!current() || deadline.remaining() === 0) {
        discard();
        setFailure("devicesFailed");
        return;
      }
      const choices = Object.fromEntries(
        rows
          .filter(
            (d) =>
              d.device_id !== self &&
              !directory.phones.includes(d.device_id) &&
              !directory.revoked.includes(d.device_id),
          )
          .map((d) => [
            d.device_id,
            deviceSummary(
              directory.names[d.device_id] || t("personal.linkedDevice"),
              directory.info[d.device_id],
            ),
          ]),
      );
      if (!Object.keys(choices).length) {
        unsubscribe();
        subscription.current = null;
      }
      snapshot.current = choices;
      // Disabling the button during lookup can move focus to the document.
      // Respect any other destination selected while the lookup was pending.
      focusDevices.current =
        fromButton &&
        (document.activeElement === loadButton.current ||
          document.activeElement === document.body);
      setDevices(choices);
      setBusy(false);
    } catch {
      if (subscription.current !== unsubscribe) return;
      discard();
      setFailure("devicesFailed");
    }
  };
  const prepare = (control: boolean) => {
    if (!peer || !devices || devices !== snapshot.current || !current()) return;
    discard();
    setFailure(undefined);
    const attempt = prepareView(owner, peer, control, devices[peer], limits);
    approval.current = attempt;
    void attempt.then((result) => {
      if (approval.current !== attempt) return;
      approval.current = null;
      if (result === "cancelled") setCancelled(true);
      else if (result !== "ready") setFailure(result);
    });
  };
  return (
    <section className="space-y-2 border-t py-3 text-sm">
      <h3
        id="setting-remote-view"
        tabIndex={-1}
        className="flex scroll-mb-12 flex-wrap items-center gap-2 font-medium"
      >
        {t("linkedView.access")} <RemoteViewStage />
      </h3>
      {policy.owner === owner && policy.error && (
        <p role="alert">{t("linkedView.policyError")}</p>
      )}
      {policy.owner === owner && policy.revocation ? (
        <RevocationNotice
          owner={owner}
          pending={policy.revocation === "pending"}
        />
      ) : active ? (
        <AccessStatus />
      ) : policy.owner === owner && policy.saved ? (
        <div className="space-y-2">
          <p className="break-all">
            {t("linkedView.remembered")} · {policy.saved.peer} ·{" "}
            {t("linkedView.hostControlFailed")}{" "}
            <PermissionLink target="input" />
          </p>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void desktopPolicy(owner, "restore")}
          >
            {t("common.retry")}
          </Button>
          <Button
            variant="outline"
            size="sm"
            onClick={(event) => {
              focusAfterRevocation(event.currentTarget);
              void desktopPolicy(owner, "forget");
            }}
          >
            {t("linkedView.revoke")}
          </Button>
        </div>
      ) : lacksSystemWindowPicker() ||
        typeof navigator.mediaDevices?.getDisplayMedia !== "function" ||
        typeof RTCPeerConnection === "undefined" ? (
        <p>{t("linkedView.unsupported")}</p>
      ) : (
        <>
          <p className="text-xs text-muted-foreground">
            {t("linkedView.detail")}
          </p>
          {!devices || Object.keys(devices).length === 0 ? (
            <>
              {cancelled && <p role="status">{t("call.shareNotStarted")}</p>}
              <Button
                ref={loadButton}
                size="sm"
                variant="outline"
                disabled={busy}
                aria-busy={busy}
                onClick={() => void load()}
              >
                {t("personal.devices")}
              </Button>
              {busy ? (
                <p role="status">{t("common.loading")}</p>
              ) : (
                devices && <p>{t("personal.noOtherDevices")}</p>
              )}
            </>
          ) : (
            <>
              <AppSelect
                ref={deviceSelect}
                className={SELECT_CLASS + " w-full"}
                value={peer}
                aria-label={t("personal.devices")}
                onChange={(e) => {
                  setPeer(e.target.value);
                  setAllDisplays(false);
                  setAllowRestart(false);
                  setLimits(defaultLimits);
                  setFailure(undefined);
                }}
              >
                <option value="">—</option>
                {Object.entries(devices).map(([id, name]) => (
                  <option key={id} value={id}>
                    {name} · {id}
                  </option>
                ))}
              </AppSelect>
              {peer && <p className="break-all font-mono text-xs">{peer}</p>}
              {peer && (
                <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                  {(["windowHours", "visitMinutes"] as const).map((field) => {
                    const window = field === "windowHours";
                    const values = window ? grantHours : sessionMinutes;
                    return (
                      <label
                        key={field}
                        className="flex min-w-0 flex-col gap-1 text-xs"
                      >
                        {t(
                          window
                            ? "linkedView.accessDuration"
                            : "linkedView.visitDuration",
                        )}
                        <AppSelect
                          className={SELECT_CLASS + " w-full"}
                          value={limits[field]}
                          onChange={(e) => {
                            setAllDisplays(false);
                            setAllowRestart(false);
                            const value = Number(e.target.value);
                            if (values.some((v) => v === value))
                              setLimits((prev) => ({
                                ...prev,
                                [field]: value,
                              }));
                          }}
                        >
                          {values.map((value) => (
                            <option key={value} value={value}>
                              {value === 0
                                ? t(
                                    window
                                      ? "linkedView.untilStop"
                                      : "linkedView.untilAccess",
                                  )
                                : t(
                                    window
                                      ? "linkedView.hours"
                                      : "linkedView.minutes",
                                    { n: value },
                                  )}
                            </option>
                          ))}
                        </AppSelect>
                      </label>
                    );
                  })}
                </div>
              )}
              <Button size="sm" disabled={!peer} onClick={() => prepare(false)}>
                {limits.windowHours
                  ? t("linkedView.enable", {
                      n: limits.windowHours,
                      count: limits.windowHours,
                    })
                  : t("linkedView.choose")}
              </Button>
            </>
          )}
          {peer && supportsLinkedInputHost() && (
            <>
              <p className="text-xs">{t("linkedView.inputDetail")}</p>
              <Button variant="outline" size="sm" onClick={() => prepare(true)}>
                {limits.windowHours
                  ? t("linkedView.prepareInput", {
                      n: limits.windowHours,
                      count: limits.windowHours,
                    })
                  : t("linkedView.longControl")}
              </Button>
              <label className="flex items-start gap-2 text-xs">
                <input
                  type="checkbox"
                  className="mt-0.5"
                  checked={allDisplays}
                  disabled={busy || limits.windowHours !== 0}
                  onChange={(event) => {
                    setAllDisplays(event.target.checked);
                    setAllowRestart(false);
                  }}
                />
                {t("linkedView.allDisplays")}
              </label>
              <label className="flex items-start gap-2 text-xs">
                <input
                  type="checkbox"
                  className="mt-0.5"
                  checked={allowRestart}
                  disabled={!allDisplays || busy || limits.windowHours !== 0}
                  onChange={(event) => setAllowRestart(event.target.checked)}
                />
                <span className="break-all">
                  {limits.windowHours !== 0 &&
                    t("linkedView.restartWindow", {
                      window: t("linkedView.untilStop"),
                    })}{" "}
                  {t("linkedView.rememberHint")} · {devices?.[peer]} · {peer}
                </span>
              </label>
              <Button
                variant="outline"
                size="sm"
                disabled={
                  busy ||
                  limits.windowHours !== 0 ||
                  !allDisplays ||
                  !allowRestart
                }
                onClick={() => {
                  if (
                    !allDisplays ||
                    !allowRestart ||
                    limits.windowHours !== 0 ||
                    !current() ||
                    !devices ||
                    devices !== snapshot.current
                  )
                    return;
                  discard();
                  void desktopPolicy(owner, {
                    peer,
                    minutes: limits.visitMinutes,
                  });
                }}
              >
                {t("linkedView.remember")}
              </Button>
            </>
          )}
          {nativeCapture && (
            <label className="flex items-start justify-between gap-3 rounded border px-3 py-2">
              <div className="space-y-1">
                <p className="text-sm font-medium">
                  {t("linkedView.keepAwakeTitle")}
                </p>
                <p className="text-xs text-muted-foreground">
                  {t("linkedView.keepAwakeDescription")}
                </p>
              </div>
              <Switch
                id="setting-remote-keep-awake"
                checked={controls.settings?.keep_awake_remote_access ?? true}
                disabled={controls.saving}
                onCheckedChange={(on) =>
                  void controls.update(
                    { keep_awake_remote_access: on },
                    "notifications",
                  )
                }
              />
            </label>
          )}
          {linuxWake && (
            <div className="space-y-2 rounded border px-3 py-2">
              <label className="flex items-start justify-between gap-3">
                <div className="space-y-1">
                  <p className="text-sm font-medium">
                    {t("linkedView.wakeScheduleTitle")}
                  </p>
                  <p className="text-xs text-muted-foreground">
                    {t("linkedView.wakeScheduleDescription")}
                  </p>
                </div>
                <Switch
                  id="setting-remote-wake-schedule"
                  checked={
                    controls.settings?.remote_access_wake_enabled ?? false
                  }
                  disabled={controls.saving}
                  onCheckedChange={(enabled) =>
                    void controls.update(
                      { remote_access_wake_enabled: enabled },
                      "notifications",
                    )
                  }
                />
              </label>
              {controls.settings?.remote_access_wake_enabled && (
                <label className="flex min-w-0 flex-col gap-1 text-xs">
                  {t("linkedView.wakeLead")}
                  <AppSelect
                    id="setting-remote-wake-lead"
                    className={SELECT_CLASS + " w-full"}
                    value={String(
                      controls.settings?.remote_access_wake_lead_minutes ?? 5,
                    )}
                    disabled={controls.saving}
                    onChange={(event) =>
                      void controls.update(
                        {
                          remote_access_wake_lead_minutes: Number(
                            event.target.value,
                          ),
                        },
                        "notifications",
                      )
                    }
                  >
                    {[0, 5, 10, 15, 30, 60].map((minutes) => (
                      <option key={minutes} value={minutes}>
                        {t("linkedView.wakeLeadMinutes", { count: minutes })}
                      </option>
                    ))}
                  </AppSelect>
                </label>
              )}
              <p className="text-xs text-muted-foreground">
                {t("linkedView.wakeScheduleHint")}
              </p>
            </div>
          )}
          {(nativeCapture || showScheduleFields) && (
            <div className="space-y-2 rounded border px-3 py-2">
              {nativeCapture && (
                <label className="flex items-start justify-between gap-3">
                  <div className="space-y-1">
                    <p className="text-sm font-medium">
                      {t("linkedView.workdayScheduleTitle")}
                    </p>
                    <p className="text-xs text-muted-foreground">
                      {t("linkedView.workdayScheduleDescription")}
                    </p>
                  </div>
                  <Switch
                    id="setting-remote-workday-schedule"
                    checked={schedule.enabled}
                    disabled={controls.saving}
                    onCheckedChange={(enabled) =>
                      void controls.update(
                        {
                          remote_access_schedule: {
                            ...schedule,
                            enabled,
                          },
                        },
                        "notifications",
                      )
                    }
                  />
                </label>
              )}
              {showScheduleFields && (
                <div className="space-y-2">
                  {scheduleError && (
                    <p role="alert" className="text-xs text-destructive">
                      {t(`linkedView.${scheduleError}`)}
                    </p>
                  )}
                  <div className="flex flex-wrap gap-2">
                    {WEEKDAY_ORDER.map((day) => {
                      const active = scheduleDays[day] ?? false;
                      return (
                        <label
                          key={day}
                          className="inline-flex items-center gap-1 text-xs"
                        >
                          <input
                            id={`setting-remote-schedule-day-${day}`}
                            type="checkbox"
                            checked={active}
                            disabled={controls.saving}
                            onChange={(event) => {
                              const nextDays = [...scheduleDays] as [
                                boolean,
                                boolean,
                                boolean,
                                boolean,
                                boolean,
                                boolean,
                                boolean,
                              ];
                              nextDays[day] = event.target.checked;
                              if (!nextDays.some(Boolean)) {
                                setScheduleError("scheduleDayError");
                                return;
                              }
                              setScheduleError(undefined);
                              void controls.update(
                                {
                                  remote_access_schedule: {
                                    ...schedule,
                                    active_weekdays: nextDays,
                                  },
                                },
                                "notifications",
                              );
                            }}
                          />
                          {weekdayLabel(day, i18n.language)}
                        </label>
                      );
                    })}
                  </div>
                  <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">
                    <label className="flex min-w-0 flex-col gap-1 text-xs">
                      {t("linkedView.scheduleStart")}
                      <input
                        id="setting-remote-schedule-start"
                        type="time"
                        className={SELECT_CLASS + " w-full"}
                        value={formatTime(schedule.workday_start_minutes)}
                        disabled={controls.saving}
                        onChange={(event) => {
                          const minutes = parseTime(event.target.value);
                          if (
                            minutes === undefined ||
                            minutes >= schedule.workday_end_minutes
                          ) {
                            setScheduleError("scheduleTimeError");
                            return;
                          }
                          setScheduleError(undefined);
                          void controls.update(
                            {
                              remote_access_schedule: {
                                ...schedule,
                                workday_start_minutes: minutes,
                              },
                            },
                            "notifications",
                          );
                        }}
                      />
                    </label>
                    <label className="flex min-w-0 flex-col gap-1 text-xs">
                      {t("linkedView.scheduleEnd")}
                      <input
                        id="setting-remote-schedule-end"
                        type="time"
                        className={SELECT_CLASS + " w-full"}
                        value={formatTime(schedule.workday_end_minutes)}
                        disabled={controls.saving}
                        onChange={(event) => {
                          const minutes = parseTime(event.target.value);
                          if (
                            minutes === undefined ||
                            minutes <= schedule.workday_start_minutes
                          ) {
                            setScheduleError("scheduleTimeError");
                            return;
                          }
                          setScheduleError(undefined);
                          void controls.update(
                            {
                              remote_access_schedule: {
                                ...schedule,
                                workday_end_minutes: minutes,
                              },
                            },
                            "notifications",
                          );
                        }}
                      />
                    </label>
                  </div>
                </div>
              )}
              <p className="text-xs text-muted-foreground">
                {t("linkedView.scheduleWorkdays")}
              </p>
            </div>
          )}
          {failure && (
            <p role="alert">
              {t(`linkedView.${failure}`)}{" "}
              <HostPermissionRecovery reason={failure} />
            </p>
          )}
        </>
      )}
      <RecentVisits owner={owner} />
    </section>
  );
}
