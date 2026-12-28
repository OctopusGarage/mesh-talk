import type { RosterTicket } from "@/lib/syncInvalidation";
import {
  isRefreshVisible,
  scheduleRefreshDeadline,
  startRecoveryRefresh,
  subscribeRefreshActivation,
  RECOVERY_REFRESH_MS,
} from "@/lib/recoveryRefresh";
import {
  isDocumentInvalidation,
  subscribeSyncInvalidation,
  supportsPushState,
} from "@/lib/syncInvalidation";
import { readWithDeadline } from "@/lib/readDeadline";
import { create } from "zustand";
import type { TFunction } from "i18next";
import { presence as presenceApi } from "@/lib/api";
import type { PresenceInfo, PresenceMap } from "@/lib/types";
import type { PresenceStatus } from "@/lib/presence";
import { errorMessage } from "@/lib/error";
import { captureRuntimeOwner } from "./ownership";

import { openContactLastSeen, openDeviceLastSeen } from "@/lib/contactLastSeen";
import type { AccountInfo } from "@/lib/types";

type ContactScope = { account: string; contacts: () => readonly AccountInfo[] };
let activeHistory:
  | {
      owner: string;
      account: string;
      devices: ReturnType<typeof openDeviceLastSeen>;
      journal: ReturnType<typeof openContactLastSeen>;
    }
  | undefined;

export function ensureDeviceHistory(
  owner: string,
  account: string,
  ids: string[],
) {
  if (activeHistory?.owner === owner && activeHistory.account === account)
    activeHistory.devices.ensureRoster(ids);
}

export function forgetContactLastSeen(
  owner: string,
  account: string,
  id: string,
) {
  if (activeHistory?.owner === owner && activeHistory.account === account)
    activeHistory.journal.forget(id);
}

const POLL_MS = 2000;
const MAX_HISTORY = 1024;
const RECOVERY_STABLE_MS = 5000;
const QUALITY_STABLE_MS = 30_000;
const CONTACT_LAYOUT_WAIT_MS = 500;
let epoch = 0;
type PresenceFailure =
  | { kind: "request"; message: string }
  | { kind: "timeout" }
  | { kind: "invalid" };
interface PresenceState {
  deviceHistory?: {
    owner: string;
    account: string;
    entries: ReadonlyMap<string, number>;
  };
  map: PresenceMap;
  /** Layout only. Status, group counts and actions always consume map. */
  contactLayout?: PresenceMap;
  unavailable: boolean;
  failure: PresenceFailure | null;
  clear: () => void;
  start: (scope?: ContactScope) => () => void;
}
export const OFFLINE: PresenceInfo = { online: false, last_seen_secs: null };
// last_seen_secs is whole seconds. Keep recently seen chats through 10:00.
export const OFFLINE_FOLD_AGE_SECS = 10 * 60 + 1;
const EMPTY: PresenceMap = {};

function reconcile(
  prev: PresenceMap,
  next: PresenceMap,
  baseline?: PresenceMap,
): PresenceMap {
  let changed = Object.keys(prev).length !== Object.keys(next).length;
  const merged: PresenceMap = {};
  for (const [key, value] of Object.entries(next)) {
    const displayed = prev[key];
    const observed = baseline?.[key];
    const encoded = (displayed || observed) && JSON.stringify(value);
    if (displayed && JSON.stringify(displayed) === encoded) {
      merged[key] = displayed;
      continue;
    }
    // A deadline may have aged the displayed row since the last observation.
    // A renewal can still reuse that original row without a second map pass.
    merged[key] =
      observed && observed !== displayed && JSON.stringify(observed) === encoded
        ? observed
        : value;
    changed = true;
  }
  return changed ? merged : prev;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return !!value && typeof value === "object" && !Array.isArray(value);
}

// Validate every field consumed by ageing/presentation before acknowledging a
// revision. A malformed person must not partially install accompanying groups.
function validPresenceMap(value: unknown): value is PresenceMap {
  const seconds = (value: unknown) =>
    typeof value === "number" && Number.isFinite(value) && value >= 0;
  const optionalString = (value: unknown) =>
    value === undefined || typeof value === "string";
  return (
    isRecord(value) &&
    Object.values(value).every((person) => {
      if (
        !isRecord(person) ||
        typeof person.online !== "boolean" ||
        !(person.last_seen_secs === null || seconds(person.last_seen_secs)) ||
        !(
          person.connection_weak === undefined ||
          typeof person.connection_weak === "boolean"
        )
      )
        return false;
      for (const key of [
        "reconnect_expires_in_secs",
        "online_expires_in_secs",
        "member_count",
        "online_count",
        "unbound_member_count",
      ]) {
        if (person[key] !== undefined && !seconds(person[key])) return false;
      }
      if (
        person.member_keys !== undefined &&
        (!Array.isArray(person.member_keys) ||
          !person.member_keys.every((key) => typeof key === "string"))
      )
        return false;
      return (
        person.devices === undefined ||
        (Array.isArray(person.devices) &&
          person.devices.every(
            (device) =>
              isRecord(device) &&
              typeof device.user_id === "string" &&
              Array.isArray(device.evidence) &&
              device.evidence.every((evidence) => {
                if (
                  !isRecord(evidence) ||
                  typeof evidence.source !== "string" ||
                  ![
                    "local",
                    "routed",
                    "directory",
                    "authenticated",
                    "unscoped",
                    "self",
                  ].includes(evidence.source) ||
                  !seconds(evidence.last_seen_secs) ||
                  !seconds(evidence.expires_in_secs) ||
                  !(
                    evidence.origin_hops === undefined ||
                    seconds(evidence.origin_hops)
                  )
                )
                  return false;
                const office = evidence.post_office;
                if (
                  office !== undefined &&
                  (!isRecord(office) ||
                    typeof office.endpoint !== "string" ||
                    !optionalString(office.user_id) ||
                    !optionalString(office.name))
                )
                  return false;
                const origin = evidence.registration_origin;
                return (
                  origin === undefined ||
                  (isRecord(origin) &&
                    typeof origin.user_id === "string" &&
                    typeof origin.name === "string" &&
                    seconds(origin.expires_in_secs))
                );
              }),
          ))
      );
    })
  );
}

/** Local/current-device evidence outranks a quality hint inherited from another path. */
function hasFreshLocalEvidence(devices: PresenceInfo["devices"]): boolean {
  return !!devices?.some((device) =>
    device.evidence.some(
      (e) =>
        (e.source === "local" || e.source === "self") && e.expires_in_secs > 0,
    ),
  );
}

// Intermediate snapshots need current evidence, but recovery confirmation
// can still change who counts as online before publication.
function ageRows(snapshot: PresenceMap, elapsed: number): PresenceMap {
  const next: PresenceMap = {};
  for (const [key, value] of Object.entries(snapshot)) {
    const devices = value.devices
      ?.map((device) => ({
        ...device,
        evidence: device.evidence
          .map((e) => ({
            ...e,
            last_seen_secs: e.last_seen_secs + Math.floor(elapsed),
            expires_in_secs: Math.max(0, e.expires_in_secs - elapsed),
            ...(e.registration_origin
              ? {
                  registration_origin:
                    e.registration_origin.expires_in_secs > elapsed
                      ? {
                          ...e.registration_origin,
                          expires_in_secs:
                            e.registration_origin.expires_in_secs - elapsed,
                        }
                      : undefined,
                }
              : {}),
          }))
          .filter((e) => e.expires_in_secs > 0),
      }))
      .filter((device) => device.evidence.length > 0);
    next[key] = {
      ...value,
      ...(value.reconnect_expires_in_secs == null
        ? {}
        : {
            reconnect_expires_in_secs: Math.max(
              0,
              value.reconnect_expires_in_secs - elapsed,
            ),
          }),
      ...(value.online_expires_in_secs == null
        ? {}
        : {
            online_expires_in_secs: Math.max(
              0,
              value.online_expires_in_secs - elapsed,
            ),
            connection_weak:
              !hasFreshLocalEvidence(devices) &&
              (value.connection_weak ||
                (value.online && devices?.length === 0)),
          }),
      // Groups have counts, never person-level status. The host owns topology
      // tolerance and legacy snapshots retain their short lease.
      online:
        !value.member_keys &&
        value.online &&
        (value.online_expires_in_secs != null
          ? value.online_expires_in_secs > elapsed
          : devices
            ? devices.length > 0
            : elapsed < 15),
      last_seen_secs:
        value.last_seen_secs == null
          ? null
          : value.last_seen_secs + Math.floor(elapsed),
      ...(devices ? { devices } : {}),
    };
  }
  return next;
}

/** Age each source independently, including during IPC failure or silence. */
export function agePresence(
  snapshot: PresenceMap,
  elapsed: number,
): PresenceMap {
  const next = ageRows(snapshot, elapsed);
  for (const value of Object.values(next)) {
    if (value.member_keys) {
      let online = 0;
      for (const key of value.member_keys) {
        if (next[key]?.online) online++;
      }
      value.online_count = online;
    }
  }
  return next;
}

export const usePresence = create<PresenceState>((set, get) => ({
  map: EMPTY,
  unavailable: false,
  failure: null,
  clear: () => {
    void activeHistory?.journal
      .checkpoint(Math.floor(Date.now() / 1000), true)
      ?.catch(() => {});
    activeHistory = undefined;
    epoch++;
    set({
      deviceHistory: undefined,
      contactLayout: undefined,
      map: EMPTY,
      unavailable: false,
      failure: null,
    });
  },
  start: (scope) => {
    const lease = captureRuntimeOwner();
    get().clear();
    const session = ++epoch;
    let cancelled = false;
    const current = () => !cancelled && epoch === session && lease.current();
    let nextPoll = 0;
    // Expiry can run while hidden or just before a foreground repair. Preserve
    // one immutable input to sidebar grouping, never the roster or row content.
    let resumePoll = Infinity;
    let cancelLayoutWait: (() => void) | undefined;
    const releaseLayout = () => {
      cancelLayoutWait?.();
      cancelLayoutWait = undefined;
      resumePoll = Infinity;
      if (current() && get().contactLayout) set({ contactLayout: undefined });
    };
    const stopLayout = subscribeRefreshActivation(
      () => {
        if (!current()) return;
        if (!get().contactLayout) set({ contactLayout: get().map });
        if (!isRefreshVisible()) {
          cancelLayoutWait?.();
          cancelLayoutWait = undefined;
          resumePoll = Infinity;
        } else if (!cancelLayoutWait) {
          resumePoll = nextPoll + 1;
          cancelLayoutWait = scheduleRefreshDeadline(
            CONTACT_LAYOUT_WAIT_MS,
            releaseLayout,
          );
        }
      },
      { background: false },
    );
    let lastApplied = 0;
    let inFlight = 0;
    let dirty = false;
    let pendingTicket: RosterTicket | undefined;
    let baseline: PresenceMap = {};
    const journal =
      scope && lease.owner && scope.account
        ? openContactLastSeen(lease.owner, scope.account, lease.current)
        : undefined;
    if (journal && scope && lease.owner) {
      const owner = lease.owner;
      const devices = openDeviceLastSeen(
        owner,
        scope.account,
        current,
        (entries) =>
          set({
            deviceHistory: {
              owner,
              account: scope.account,
              entries: new Map(entries),
            },
          }),
      );
      activeHistory = { owner, account: scope.account, journal, devices };
      devices.checkpoint(Math.floor(Date.now() / 1000));
      void journal
        .load()
        .then(() => {
          if (!current()) return;
          const now = Math.floor(Date.now() / 1000);
          const merged = ageRows(baseline, baselineAge());
          for (const [id, at] of journal.entries) {
            if (merged[id]?.last_seen_secs == null) {
              merged[id] = {
                ...(merged[id] ?? { online: false, devices: [] }),
                last_seen_secs: Math.max(0, now - at),
              };
            }
          }
          baseline = merged;
          baselineAt = performance.now();
          publishAge();
        })
        .catch(() => {
          /* Live presence remains independent of history storage. */
        });
    }
    let groups: PresenceMap = {};
    let groupsRevision = "";
    let lastGroupsApplied = 0;
    let repairPending = false;
    // Presentation hysteresis only: delivery continues independently.
    const recoveryConfirmations = new Map<
      string,
      { since: number; deadlineAt: number }
    >();
    const qualityConfirmations = new Map<
      string,
      { since: number; deadlineAt: number }
    >();
    let baselineAt = performance.now();
    let expiryTimer: ReturnType<typeof setTimeout> | undefined;
    const baselineAge = () =>
      Math.max(0, (performance.now() - baselineAt) / 1000);
    const publishAge = () => {
      if (current()) {
        const previous = get().map;
        const map = reconcile(previous, agePresence(baseline, baselineAge()));
        if (map !== previous) set({ map });
        scheduleExpiry();
      }
    };
    // Deadline ageing is independent of the two-second IPC poll. A grace ending
    // between poll ticks must not remain visible beyond the approved bound.
    const scheduleExpiry = () => {
      clearTimeout(expiryTimer);
      if (!current()) return;
      const elapsed = baselineAge();
      let next = Infinity;
      const consider = (deadline: number) => {
        if (deadline > elapsed) next = Math.min(next, deadline - elapsed);
      };
      for (const value of Object.values(baseline)) {
        // Publish the presentation boundary even when no further IPC arrives.
        if (!value.member_keys && value.last_seen_secs != null)
          consider(OFFLINE_FOLD_AGE_SECS - value.last_seen_secs);
        if (value.online_expires_in_secs != null)
          consider(value.online_expires_in_secs);
        if (value.reconnect_expires_in_secs != null)
          consider(value.reconnect_expires_in_secs);
        if (value.devices) {
          for (const device of value.devices)
            for (const evidence of device.evidence) {
              consider(evidence.expires_in_secs);
              if (evidence.registration_origin)
                consider(evidence.registration_origin.expires_in_secs);
            }
        } else if (value.online) consider(15);
      }
      if (Number.isFinite(next))
        expiryTimer = setTimeout(
          publishAge,
          Math.max(1, Math.ceil(next * 1000)),
        );
    };
    const poll = async (
      invalidate = false,
      repair = false,
      ticket?: RosterTicket,
    ) => {
      if (!current() || (ticket && !ticket.current())) return;
      repairPending ||= repair;
      if (inFlight >= 2) {
        if (invalidate || repair) {
          dirty = true;
          pendingTicket = ticket;
        }
        return;
      }
      inFlight++;
      const pollId = ++nextPoll;
      let requested = performance.now();
      const revision = repairPending ? "" : groupsRevision;
      repairPending = false;
      const fail = (failure: PresenceFailure) => {
        if (current() && pollId > lastApplied) {
          lastApplied = pollId;
          recoveryConfirmations.clear();
          qualityConfirmations.clear();
          set({ unavailable: true, failure });
          publishAge();
          if (pollId >= resumePoll) releaseLayout();
        }
      };
      const timeout = setTimeout(() => fail({ kind: "timeout" }), 10000);
      try {
        let response;
        if (ticket) {
          const [observed, conditional] = await Promise.all([
            ticket.read(lease.owner!),
            readWithDeadline(() => {
              requested = performance.now();
              return presenceApi.groupsIfChanged(lease.owner!, revision);
            }),
          ]);
          if ("unchanged" in conditional && conditional.unchanged === true) {
            requested = observed.requestedAt;
            // Retention uses the groups currently applied when this read finishes.
            response = {
              people: observed.value.people,
              groups_revision: groupsRevision,
            };
          } else response = conditional;
        } else
          response = await readWithDeadline(() => presenceApi.get(revision));
        if (!current()) return;
        const isEnvelope = isRecord(response) && "groups_revision" in response;
        const delta = isEnvelope
          ? (response as unknown as import("@/lib/types").PresenceDelta)
          : undefined;
        if (
          delta &&
          (typeof delta.groups_revision !== "string" ||
            !/^[a-f0-9]{64}$/i.test(delta.groups_revision) ||
            !validPresenceMap(delta.people) ||
            (delta.groups !== undefined && !validPresenceMap(delta.groups)))
        ) {
          fail({ kind: "invalid" });
          return;
        }
        if (!delta && !validPresenceMap(response)) {
          fail({ kind: "invalid" });
          return;
        }
        if (delta?.groups !== undefined && pollId > lastGroupsApplied) {
          const previousGroups = groups;
          groups = delta.groups;
          groupsRevision = delta.groups_revision;
          lastGroupsApplied = pollId;
          if (pollId <= lastApplied) {
            // A late group reply can still replace metadata. Keep the newer
            // people at their current age and count them only at publication.
            const people = ageRows(baseline, baselineAge());
            for (const key of Object.keys(previousGroups)) delete people[key];
            baseline = ageRows({ ...people, ...groups }, 0);
            baselineAt = performance.now();
            publishAge();
          }
        }
        const next = delta
          ? { ...delta.people, ...groups }
          : (response as PresenceMap);
        if (!next || typeof next !== "object" || Array.isArray(next)) {
          fail({ kind: "invalid" });
          return;
        }
        if (current() && pollId > lastApplied) {
          const old = ageRows(baseline, baselineAge());
          if (journal && scope) {
            const now = Math.floor(Date.now() / 1000);
            const latency = Math.max(
              0,
              Math.floor((performance.now() - requested) / 1000),
            );
            activeHistory?.devices.observe(
              next[scope.account]?.devices ?? [],
              now,
              latency,
            );
            let immediate = false;
            for (const { account_id: id } of scope.contacts()) {
              const value = next[id];
              if (value?.last_seen_secs != null && !value.member_keys)
                immediate =
                  journal.observe(id, now - latency - value.last_seen_secs) ||
                  immediate;
              if (old[id]?.online && !value?.online) immediate = true;
            }
            void journal.checkpoint(now, immediate)?.catch(() => {
              /* Retry dirty observations on the next checkpoint. */
            });
          }
          // A successful empty snapshot withdraws presence immediately, while
          // retaining only bounded, session-local history that was actually observed.
          const history: PresenceMap = {};
          let historyCount = 0;
          for (const [key, value] of Object.entries(old)) {
            if (
              !(key in next) &&
              !value.member_keys &&
              value.last_seen_secs != null &&
              historyCount < MAX_HISTORY
            ) {
              historyCount++;
              history[key] = {
                online: false,
                last_seen_secs: value.last_seen_secs,
                devices: [],
              };
            }
          }
          const aged = ageRows(
            next,
            Math.max(0, (performance.now() - requested) / 1000),
          );
          const withHistory = Object.fromEntries(
            Object.entries(aged).map(([key, value]) => [
              key,
              value.last_seen_secs == null &&
              !value.member_keys &&
              old[key]?.last_seen_secs != null
                ? { ...value, last_seen_secs: old[key].last_seen_secs }
                : value,
            ]),
          );
          // A single successful refresh must not flash green between losses.
          // Initial discovery and explicit withdrawal retain their immediate behavior.
          const confirmedAt = performance.now();
          for (const key of recoveryConfirmations.keys()) {
            if (!(key in withHistory)) recoveryConfirmations.delete(key);
          }
          for (const [key, value] of Object.entries(withHistory)) {
            if (value.member_keys) continue;
            if (!value.online || (value.reconnect_expires_in_secs ?? 0) <= 0) {
              recoveryConfirmations.delete(key);
              continue;
            }
            const recovering =
              old[key] &&
              !old[key].online &&
              presenceStatus(old[key]) === "reconnecting";
            if (!recovering && !recoveryConfirmations.has(key)) continue;
            if (
              !recoveryConfirmations.has(key) &&
              recoveryConfirmations.size >= MAX_HISTORY
            )
              continue;
            const deadlineAt =
              confirmedAt + (value.reconnect_expires_in_secs ?? 0) * 1000;
            const confirmation = recoveryConfirmations.get(key) ?? {
              since: confirmedAt,
              deadlineAt,
            };
            // Allow one second for integer observation-age rounding. Re-querying
            // one unchanged origin must not count as renewed public evidence.
            const renewed = deadlineAt - confirmation.deadlineAt > 1000;
            if (
              confirmedAt - confirmation.since < RECOVERY_STABLE_MS ||
              !renewed
            ) {
              recoveryConfirmations.set(key, confirmation);
              withHistory[key] = { ...value, online: false };
            } else {
              recoveryConfirmations.delete(key);
            }
          }
          for (const key of qualityConfirmations.keys()) {
            if (!(key in withHistory)) qualityConfirmations.delete(key);
          }
          for (const [key, value] of Object.entries(withHistory)) {
            if (value.member_keys) continue;
            if (
              !value.online ||
              value.connection_weak !== false ||
              hasFreshLocalEvidence(value.devices)
            ) {
              qualityConfirmations.delete(key);
              continue;
            }
            if (!old[key]?.connection_weak && !qualityConfirmations.has(key))
              continue;
            const deadlineAt =
              confirmedAt + (value.reconnect_expires_in_secs ?? 0) * 1000;
            const confirmation = qualityConfirmations.get(key) ?? {
              since: confirmedAt,
              deadlineAt,
            };
            if (
              confirmedAt - confirmation.since < QUALITY_STABLE_MS ||
              deadlineAt - confirmation.deadlineAt <= 1000
            ) {
              if (
                qualityConfirmations.has(key) ||
                qualityConfirmations.size < MAX_HISTORY
              )
                qualityConfirmations.set(key, confirmation);
              withHistory[key] = { ...value, connection_weak: true };
            } else {
              qualityConfirmations.delete(key);
            }
          }
          lastApplied = pollId;
          // Ageing builds a new map. Share this immutable snapshot until the
          // next deadline, even when a renewal only changes the time origin.
          const previous = get();
          baseline = reconcile(
            previous.map,
            agePresence({ ...history, ...withHistory }, 0),
            baseline,
          );
          baselineAt = performance.now();
          if (
            baseline !== previous.map ||
            previous.unavailable ||
            previous.failure
          )
            set({ map: baseline, unavailable: false, failure: null });
          if (pollId >= resumePoll) releaseLayout();
          scheduleExpiry();
        }
      } catch (error) {
        fail({ kind: "request", message: errorMessage(error) });
      } finally {
        inFlight--;
        clearTimeout(timeout);
        // Only a real invalidation requests follow-up work; failures and ticks
        // cannot recursively retry a failing native read.
        if (current() && dirty) {
          dirty = false;
          const ticket = pendingTicket;
          pendingTicket = undefined;
          queueMicrotask(() => void poll(true, false, ticket));
        }
      }
    };
    void poll();
    const unlisten = subscribeSyncInvalidation((change) => {
      if (
        change.owner === lease.owner &&
        (change.kind === "roster" || isDocumentInvalidation(change))
      )
        void poll(true, false, change.rosterObservation);
    });
    const stopRecovery = startRecoveryRefresh(
      () => {
        publishAge();
        void poll(false, true);
      },
      {
        background: false,
        intervalMs: () =>
          supportsPushState(lease.owner) ? RECOVERY_REFRESH_MS : POLL_MS,
      },
    );
    return () => {
      cancelled = true;
      stopLayout();
      cancelLayoutWait?.();
      stopRecovery();
      clearTimeout(expiryTimer);
      unlisten();
      if (epoch === session) get().clear();
    };
  },
}));

export function presenceStatus(p: PresenceInfo): PresenceStatus {
  return p.online
    ? p.connection_weak
      ? "reconnecting"
      : "online"
    : (p.reconnect_expires_in_secs ?? 0) > 0
      ? "reconnecting"
      : "offline";
}

export function presenceLabel(p: PresenceInfo, t: TFunction): string {
  if (p.online)
    return t(p.connection_weak ? "presence.onlineWeak" : "presence.online");
  if (presenceStatus(p) === "reconnecting") return t("presence.reconnecting");
  const s = p.last_seen_secs;
  if (s == null) return t("presence.offline");
  const elapsedMinutes = Math.floor(s / 60);
  const hours = Math.floor(elapsedMinutes / 60);
  const minutes = elapsedMinutes % 60;
  const history =
    s < 5
      ? t("presence.lastSeenJustNow")
      : s < 60
        ? t("presence.lastSeenSecs", { count: s })
        : s < 3600
          ? t("presence.lastSeenMins", { count: elapsedMinutes })
          : minutes === 0
            ? t("presence.lastSeenHours", { count: hours })
            : t("presence.lastSeenHoursMins", { hours, minutes });
  return t("presence.offlineHistory", { history });
}

export function groupPresenceLabel(p: PresenceInfo, t: TFunction): string {
  if (p.member_count == null) return t("presence.groupUpdating");
  const summary = t("presence.groupSummary", {
    total: p.member_count,
    online: p.online_count ?? 0,
  });
  return p.unbound_member_count
    ? t("presence.groupUnbound", { summary, count: p.unbound_member_count })
    : summary;
}

export function usePresenceFor(id: string | undefined): PresenceInfo {
  return usePresence((s) => (id ? (s.map[id] ?? OFFLINE) : OFFLINE));
}

/** Recovery is presentation only and excludes groups and the local account. */
export function hasReconnectingPresence(
  map: PresenceMap,
  ownAccount?: string | null,
): boolean {
  return Object.entries(map).some(
    ([key, p]) =>
      key !== ownAccount &&
      !p.member_keys &&
      !p.online &&
      presenceStatus(p) === "reconnecting",
  );
}
