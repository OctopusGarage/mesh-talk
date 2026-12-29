import {
  monitorGroupVoiceQuality,
  measureGroupPath,
  improvedGroupPath,
  selectRouteCandidates,
  type MediaRoute,
} from "./quality";
import { invoke } from "@tauri-apps/api/core";
import { create } from "zustand";
import { calls } from "@/lib/api/calls";
import { subscribeDocumentInvalidation } from "@/lib/syncInvalidation";
import type { CallSignalEvent, VoiceRelay } from "@/lib/types";
import { gatherComplete, hasSiteRelay, useCalls } from "../calls";
import {
  addMemberMediaCandidate,
  meetingIceCredential,
  type MemberMediaAddress,
} from "./mediaRoute";
import { useAuth } from "../auth";
import {
  VoiceSelection,
  clearVoiceSelection,
  audience,
  deviceId,
  supportsDistributedAudio,
  type VoiceTarget,
} from "./selection";
import { openVoiceFanout } from "./fanout";
import { DISTRIBUTED_CAPACITY } from "./trackPacket";
import { useSettings } from "../settings";

import {
  PROTOCOL,
  DISTRIBUTED_PROTOCOL,
  CAPACITY,
  ANNOUNCEMENT_LIMIT,
  parseGroupVoice,
  type Kind,
  type Packet,
} from "./packet";
export { parseGroupVoice } from "./packet";
const TIMEOUT = 20_000;
type Invite = {
  extended?: true;
  group: string;
  meeting: string;
  host: string;
  expires: number;
  carrier?: string;
};
type Leg = {
  adaptive: boolean;
  siteRelay: boolean;
  standby?: Leg;
  incoming?: MediaStream;
  stopQuality?: () => void;
  nextTrial: number;
  lastTrial?: MediaRoute;
  selection?: "measuring" | "select" | "ack";
  trialTimer?: ReturnType<typeof setTimeout>;
  sampleTimer?: ReturnType<typeof setTimeout>;
  offering: boolean;
  recoverable: boolean;
  repair: "available" | "requested" | "cooldown";
  connection: string;
  revision: number;
  pc: RTCPeerConnection;
  abort: AbortController;
  timer: ReturnType<typeof setTimeout>;
};
type Session = {
  selection?: VoiceSelection;
  fanout?: Awaited<ReturnType<typeof openVoiceFanout>>;
  invite: Invite;
  self: string;
  owner: string;
  iceLookup?: Promise<RTCIceServer[]>;
  referrals: Set<string>;
  carriers: Map<string, string>;
  forwarding: number;
  carrying: boolean;
  mappings: Map<
    string,
    {
      carrier: string;
      target: string;
      finish: (address: MemberMediaAddress | null) => void;
    }
  >;
  microphone: MediaStream | null;
  roster: Map<string, string>;
  invited: Set<string>;
  pending: Set<string>;
  joinQueue: Map<string, { account: string; supportsDistributed?: boolean }>;
  canceledJoin?: string;
  revision: number;
  confirm?: (sender: string, revision: number) => void;
  cancelConfirm?: () => void;
  legs: Map<string, Leg>;
  expected: Map<
    string,
    { timer: ReturnType<typeof setTimeout>; revision: number }
  >;
  timer?: ReturnType<typeof setTimeout>;
  unsubscribe?: () => void;
};
type State = {
  active: { group: string; host: boolean; joining: boolean } | null;
  invites: Record<string, Invite>;
  audio: Record<string, MediaStream>;
  connected: boolean;
  muted: boolean;
  extended: boolean;
  sharing: boolean;
  forwardingAudio: boolean;
  relayEligible: boolean;
  error: string | null;
};
export const useGroupVoice = create<State>(() => ({
  active: null,
  invites: {},
  audio: {},
  connected: false,
  extended: false,
  sharing: false,
  forwardingAudio: false,
  relayEligible: false,
  muted: false,
  error: null,
}));
let session: Session | null = null;
let generation = 0;
// Closing the carrier's own audio cannot revoke a host withdrawal already in flight.
let closingCarrier: {
  group: string;
  meeting: string;
  host: string;
  self: string;
  owner: string;
  targets: Set<string>;
  expires: number;
} | null = null;
// An authenticated withdrawal can arrive while membership IPC is still pending.
const pendingInvites = new Map<string, symbol>();
const inviteKey = (group: string, host: string, meeting: string) =>
  JSON.stringify([group, host, meeting]);

function member(groupId: string, deviceId: string) {
  return invoke<string | null>("group_voice_member", {
    groupId,
    deviceId,
  }).catch(() => null);
}

function envelope(
  room: Pick<Session, "owner" | "invite">,
  direction: "open" | "seal",
  peer: string,
  data: string,
) {
  const { group, meeting } = room.invite;
  return invoke<string>("group_voice_envelope", {
    owner: room.owner,
    request: { direction, peer, group, meeting, data },
  });
}

const carriable = (kind: Kind) =>
  [
    "track",
    "announce",
    "join",
    "ready",
    "roster",
    "leave",
    "end",
    "offer",
    "answer",
    "repair",
    "route",
  ].includes(kind);

async function send(
  to: string,
  invite: Invite,
  kind: Kind,
  extra = {},
  closing?: Session,
) {
  const { group, meeting } = invite;
  const payload = JSON.stringify({
    protocol: invite.extended ? DISTRIBUTED_PROTOCOL : PROTOCOL,
    group,
    meeting,
    kind,
    ...extra,
  });
  const room = closing ?? session;
  const turn = generation;
  const current = () =>
    closing ? generation === turn && !session : session === room;
  try {
    await calls.signal(to, payload);
  } catch (error) {
    if (
      !room ||
      useSettings.getState().assistance?.receive_calls === false ||
      !current() ||
      room.invite !== invite ||
      !(room.roster.has(to) || room.carriers.has(to)) ||
      !carriable(kind)
    )
      throw error;
    const preferred = room.carriers.get(to);
    const carriers = [
      ...new Set([...(preferred ? [preferred] : []), ...room.roster.keys()]),
    ].filter((id) => id !== room.self && id !== to);
    if (!carriers.length) throw error;
    const sealed = await envelope(room, "seal", to, payload);
    for (const carrier of carriers) {
      if (!current() || !(room.roster.has(to) || room.carriers.has(to)))
        throw error;
      if (!room.roster.has(carrier) && carrier !== preferred) continue;
      try {
        await calls.signal(
          carrier,
          JSON.stringify({
            protocol: invite.extended ? DISTRIBUTED_PROTOCOL : PROTOCOL,
            group,
            meeting,
            kind: "via",
            ...(kind === "end" ? { ending: true } : {}),
            origin: room.self,
            target: to,
            sealed,
          }),
        );
        return;
      } catch {
        /* Try the remaining admitted member. */
      }
    }
    throw error;
  }
}

async function carryNegotiation(
  room: Session,
  from: string,
  packet: Extract<Packet, { kind: "via" }>,
) {
  const { origin, target, sealed } = packet;
  const known = (id: string) =>
    room.roster.has(id) ||
    room.carriers.has(id) ||
    room.referrals.has(id) ||
    room.invite.carrier === id;
  if (
    room.forwarding >= CAPACITY ||
    room.self === origin ||
    !known(from) ||
    !known(origin) ||
    !known(target)
  )
    return;
  room.forwarding++;
  try {
    if (target === room.self) {
      const inner = parseGroupVoice(
        await envelope(room, "open", origin, sealed),
      );
      if (
        session === room &&
        known(from) &&
        inner &&
        inner.group === packet.group &&
        inner.meeting === packet.meeting &&
        (!packet.ending || inner.kind === "end") &&
        carriable(inner.kind)
      )
        await applyPacket(inner, origin, room.self);
    } else if (origin === from && canAssist(room)) {
      const targetAccount = await member(packet.group, target);
      if (
        session === room &&
        canAssist(room) &&
        known(origin) &&
        targetAccount &&
        (room.roster.get(target) === targetAccount ||
          room.referrals.has(target))
      )
        await calls.signal(
          target,
          JSON.stringify({
            protocol: packet.extended ? DISTRIBUTED_PROTOCOL : PROTOCOL,
            ...packet,
          }),
        );
    }
  } finally {
    room.forwarding--;
  }
}

function retireMedia(room: Session, device?: string) {
  if (room.carrying)
    void invoke("group_voice_media_retire", {
      owner: room.owner,
      group: room.invite.group,
      meeting: room.invite.meeting,
      device,
    }).catch(() => {});
}

function requestMemberMedia(
  room: Session,
  target: string,
  leg: Leg,
  sdp: string,
) {
  const ice = meetingIceCredential(sdp);
  if (useSettings.getState().assistance?.receive_calls === false)
    return Promise.resolve([]);
  const carriers = [...room.roster.keys()]
    .filter((id) => id !== target && id !== room.self)
    .sort();
  if (!ice || leg.abort.signal.aborted) return Promise.resolve([]);
  return Promise.all(
    carriers.map(
      (carrier) =>
        new Promise<MemberMediaAddress | null>((resolve) => {
          const key = JSON.stringify([leg.connection, carrier]);
          const cancel = () => finish(null);
          const finish = (path: MemberMediaAddress | null) => {
            clearTimeout(timer);
            leg.abort.signal.removeEventListener("abort", cancel);
            room.mappings.delete(key);
            resolve(path);
          };
          const timer = setTimeout(cancel, 1500);
          room.mappings.set(key, { carrier, target, finish });
          leg.abort.signal.addEventListener("abort", cancel, { once: true });
          void send(carrier, room.invite, "assist", {
            target,
            connection: leg.connection,
            ...ice,
          }).catch(cancel);
        }),
    ),
  ).then((paths) =>
    paths.filter((path): path is MemberMediaAddress => path !== null),
  );
}

function canAssist(room: Session) {
  const prefs = useSettings.getState();
  return (
    prefs.owner === room.owner &&
    prefs.assistance?.enabled !== false &&
    (room.fanout
      ? useGroupVoice.getState().sharing
      : prefs.voiceRelay !== "off")
  );
}

async function grantMemberMedia(
  room: Session,
  from: string,
  packet: Extract<Packet, { kind: "assist" }>,
) {
  if (
    room.forwarding >= CAPACITY ||
    !canAssist(room) ||
    packet.target === from ||
    packet.target === room.self ||
    !room.roster.has(packet.target)
  )
    return;
  room.forwarding++;
  try {
    const { group, meeting, connection, target, username, password } = packet;
    room.carrying = true;
    const [address, port] = await invoke<[string, number]>(
      "group_voice_media_grant",
      {
        owner: room.owner,
        group,
        grant: {
          meeting,
          connection,
          origin: from,
          target,
          ice: { username, password },
        },
      },
    );
    if (
      session !== room ||
      !room.roster.has(from) ||
      !room.roster.has(target)
    ) {
      retireMedia(room, from);
      return;
    }
    await send(from, room.invite, "mapped", {
      connection,
      target,
      address,
      port,
    });
  } finally {
    room.forwarding--;
  }
}

function hasConnectedPeer(room: Session) {
  return [...room.legs.values()].some(
    (leg) =>
      leg.pc.connectionState === "connected" ||
      leg.standby?.pc.connectionState === "connected",
  );
}

function releasePeer(leg: Leg) {
  clearTimeout(leg.trialTimer);
  clearTimeout(leg.sampleTimer);
  leg.stopQuality?.();
  clearTimeout(leg.timer);
  leg.abort.abort();
  leg.pc.ontrack = null;
  leg.pc.onconnectionstatechange = null;
  leg.pc.close();
}

function closeLeg(room: Session, device: string) {
  clearTimeout(room.expected.get(device)?.timer);
  room.expected.delete(device);
  const leg = room.legs.get(device);
  if (!leg) return;
  room.legs.delete(device);
  releasePeer(leg);
  if (leg.standby) releasePeer(leg.standby);
  useGroupVoice.setState(({ audio }) => ({
    connected: hasConnectedPeer(room),
    audio: Object.fromEntries(
      Object.entries(audio).filter(([id]) => id !== device),
    ),
  }));
}

export function stopGroupVoice(notify: boolean = false, end: boolean = false) {
  const room = session;
  generation++;
  closingCarrier = null;
  pendingInvites.clear();
  session = null;
  if (notify && room?.selection) room.selection.finish(!!room.invite.extended);
  else clearVoiceSelection();
  if (room) {
    room.fanout?.close();
    retireMedia(room);
    if (notify && room.self === room.invite.host)
      for (const device of room.invited)
        if (!room.roster.has(device))
          void send(device, room.invite, "end", {}, room).catch(() => {});
    if (notify)
      for (const device of new Set([...room.roster.keys(), room.invite.host]))
        if (device !== room.self)
          void send(
            device,
            room.invite,
            end && room.self === room.invite.host ? "end" : "leave",
            {},
            room,
          ).catch(() => {});
    room.unsubscribe?.();
    room.cancelConfirm?.();
    clearTimeout(room.timer);
    for (const device of room.expected.keys()) closeLeg(room, device);
    for (const device of room.legs.keys()) closeLeg(room, device);
    room.microphone?.getTracks().forEach((track) => track.stop());
  }
  useGroupVoice.setState({
    active: null,
    audio: {},
    connected: false,
    extended: false,
    sharing: false,
    forwardingAudio: false,
    relayEligible: false,
    muted: false,
    invites: {},
    error: null,
  });
}

function fail(room: Session, message: string) {
  if (session !== room) return;
  stopGroupVoice(true);
  useGroupVoice.setState({ error: message });
}

function applyRelayMode(mode: VoiceRelay) {
  if (!session?.fanout) return;
  if (useSettings.getState().assistance?.enabled === false) mode = "off";
  session.fanout.setSharing(mode);
  useGroupVoice.setState({ sharing: mode !== "off" });
}

export function shareGroupVoice(enabled: boolean) {
  const resume =
    useSettings.getState().voiceRelay === "auto" ? "auto" : "always";
  applyRelayMode(enabled ? resume : "off");
}

export function muteGroupVoice() {
  const muted = !useGroupVoice.getState().muted;
  session?.microphone?.getAudioTracks().forEach((track) => {
    track.enabled = !muted;
  });
  useGroupVoice.setState({ muted });
}

async function openRoom(
  invite: Invite,
  self: string,
  owner: string,
  selection?: VoiceSelection,
) {
  if (
    !self ||
    !owner ||
    session ||
    !useSettings.getState().callsEnabled ||
    useCalls.getState().phase !== "idle"
  )
    return null;
  const room: Session = {
    selection,
    invite,
    self,
    owner,
    referrals: new Set(),
    carriers: new Map(invite.carrier ? [[invite.host, invite.carrier]] : []),
    forwarding: 0,
    carrying: false,
    mappings: new Map(),
    microphone: null,
    roster: new Map(),
    revision: 0,
    invited: new Set(),
    pending: new Set(),
    joinQueue: new Map(),
    legs: new Map(),
    expected: new Map(),
  };
  closingCarrier = null;
  session = room;
  useGroupVoice.setState({
    active: { group: invite.group, host: invite.host === self, joining: true },
    error: null,
    extended: false,
    sharing: false,
    forwardingAudio: false,
    relayEligible: false,
    muted: false,
  });
  try {
    const account = await member(invite.group, self);
    if (session !== room) return null;
    if (
      !account ||
      (invite.host !== self && !(await member(invite.group, invite.host)))
    )
      throw new Error("Admission denied");
    if (session !== room) return null;
    room.roster.set(self, account);
    if (selection?.distributed(account)) invite.extended = true;
    let microphone: MediaStream;
    try {
      microphone = await navigator.mediaDevices.getUserMedia({ audio: true });
    } catch (error) {
      if (
        error instanceof Error &&
        ["NotAllowedError", "SecurityError"].includes(error.name)
      ) {
        if (session === room) fail(room, "voiceCapture.permission");
        return null;
      }
      throw error;
    }
    if (session !== room) {
      microphone.getTracks().forEach((track) => track.stop());
      return null;
    }
    room.microphone = microphone;
    microphone.getAudioTracks().forEach((track) => {
      track.enabled = !useGroupVoice.getState().muted;
    });
    if (invite.extended) {
      const fanout = await openVoiceFanout(
        { owner, group: invite.group, meeting: invite.meeting },
        self,
        microphone,
        (device, control) => send(device, invite, "track", { control }),
        (connected) => {
          if (
            session === room &&
            connected !== useGroupVoice.getState().connected
          ) {
            if (connected) selection?.heard();
            useGroupVoice.setState({ connected });
          }
        },
        (relayEligible, forwardingAudio) => {
          const current = useGroupVoice.getState();
          if (
            session === room &&
            (current.relayEligible !== relayEligible ||
              current.forwardingAudio !== forwardingAudio)
          )
            useGroupVoice.setState({ relayEligible, forwardingAudio });
        },
        selection && {
          requireCandidate: selection.canFallback,
          congested: () => selection.congested(),
        },
      ).catch((error) => {
        if (!selection?.canFallback) throw error;
        return null;
      });
      if (session !== room) {
        fanout?.close();
        return null;
      }
      if (!fanout) {
        // No invitation has left the host yet. Reuse the same capture.
        delete invite.extended;
      } else {
        room.fanout = fanout;
        const prefs = useSettings.getState();
        if (prefs.owner === owner && prefs.voiceRelay !== "off")
          applyRelayMode(prefs.voiceRelay);
        useGroupVoice.setState({ extended: true });
      }
    }
    let checking = false;
    let dirty = false;
    const recheck = async () => {
      if (checking) return;
      checking = true;
      while (dirty && session === room) {
        dirty = false;
        const checks = [...room.roster].map(async ([device, accountId]) => {
          const actual = await member(invite.group, device);
          if (
            session !== room ||
            room.roster.get(device) !== accountId ||
            actual === accountId
          )
            return;
          if (device === self) {
            fail(room, "groupVoice.access");
          } else {
            removeParticipant(room, device);
          }
        });
        await Promise.all(checks);
      }
      checking = false;
    };
    room.unsubscribe = subscribeDocumentInvalidation(owner, () => {
      dirty = true;
      void recheck();
    });
    return room;
  } catch {
    fail(room, "groupVoice.unable");
    return null;
  }
}

export async function startGroupVoice(
  group: string,
  self: string,
  owner: string,
  members: VoiceTarget[],
  mode: "auto" | "mesh" | "distributed" = "auto",
) {
  const invite: Invite = {
    group,
    host: self,
    meeting: crypto.randomUUID(),
    expires: 0,
  };
  const targets = audience(members, self);
  if (!targets.size) {
    if (
      !session &&
      useSettings.getState().callsEnabled &&
      useCalls.getState().phase === "idle"
    )
      useGroupVoice.setState({ error: "groupVoice.noPeers" });
    return;
  }
  const room = await openRoom(
    invite,
    self,
    owner,
    new VoiceSelection(owner, self, group, targets, mode),
  );
  if (!room || session !== room) return;
  let announced = false;
  for (const device of targets.keys()) {
    if (session !== room) return;
    if (!(await member(group, device)) || session !== room) continue;
    try {
      room.invited.add(device);
      await send(device, invite, "announce");
      if (session !== room) return;
      if (!announced)
        useGroupVoice.setState({
          active: { group, host: true, joining: false },
        });
      announced = true;
    } catch {
      room.invited.delete(device);
      // Continue announcing to the remaining eligible devices.
    }
  }
  if (!announced) fail(room, "groupVoice.unreachable");
}

export async function joinGroupVoice(
  invite: Invite,
  self: string,
  owner: string,
  reachable: VoiceTarget[] = [],
) {
  if (Date.now() >= invite.expires) {
    useGroupVoice.setState({
      error: "groupVoice.expired",
    });
    return;
  }
  const room = await openRoom(invite, self, owner);
  if (!room || session !== room) return;
  for (const id of reachable.slice(0, ANNOUNCEMENT_LIMIT).map(deviceId))
    if (id !== self && id !== invite.host) room.referrals.add(id);
  room.timer = setTimeout(() => fail(room, "groupVoice.denied"), TIMEOUT);
  try {
    await send(
      invite.host,
      invite,
      "join",
      invite.extended
        ? {}
        : { supportsDistributed: supportsDistributedAudio() },
    );
  } catch {
    fail(room, "groupVoice.unreachable");
  }
}

function expectOffer(room: Session, device: string, revision: number) {
  if (
    device !== room.self &&
    !room.expected.has(device) &&
    !room.legs.has(device)
  )
    room.expected.set(device, {
      revision,
      timer: setTimeout(() => legFailed(room, device), TIMEOUT),
    });
}

function makeLeg(
  room: Session,
  device: string,
  connection: string,
  revision: number,
  offering: boolean,
  recoverable: boolean,
  repairing: boolean,
  standby?: Leg,
) {
  if (!room.microphone || room.legs.get(device) !== standby) return null;
  clearTimeout(room.expected.get(device)?.timer);
  room.expected.delete(device);
  const pc = new RTCPeerConnection({ iceServers: [] });
  const abort = new AbortController();
  const leg: Leg = {
    adaptive: false,
    siteRelay: false,
    standby,
    nextTrial: standby?.nextTrial ?? 0,
    lastTrial: standby?.lastTrial,
    offering,
    recoverable,
    repair: repairing ? "cooldown" : "available",
    connection,
    revision,
    pc,
    abort,
    timer: setTimeout(() => legFailed(room, device), TIMEOUT),
  };
  standby?.stopQuality?.();
  if (standby) {
    leg.trialTimer = setTimeout(() => rejectTrial(room, device, leg), TIMEOUT);
    standby.stopQuality = undefined;
    clearTimeout(standby.timer);
  }
  room.legs.set(device, leg);
  try {
    for (const track of room.microphone.getAudioTracks())
      pc.addTrack(track, room.microphone);
    pc.ontrack = (event) => {
      if (
        session !== room ||
        room.legs.get(device) !== leg ||
        event.track.kind !== "audio"
      )
        return;
      leg.incoming = new MediaStream([event.track]);
      publishAudio(room, device, leg);
    };
    pc.onconnectionstatechange = () => {
      if (session !== room || room.legs.get(device) !== leg) return;
      useGroupVoice.setState({ connected: hasConnectedPeer(room) });
      if (pc.connectionState !== "connected") {
        leg.stopQuality?.();
        leg.stopQuality = undefined;
      }
      if (pc.connectionState === "connected") {
        publishAudio(room, device, leg);
        observeQuality(room, device, leg);
        clearTimeout(leg.timer);
        if (leg.repair === "requested") leg.repair = "available";
        // A flapping path gets one attempt until its replacement stays connected.
        if (leg.repair === "cooldown")
          leg.timer = setTimeout(() => {
            leg.repair = "available";
          }, TIMEOUT);
      }
      if (pc.connectionState === "disconnected" && leg.repair !== "requested") {
        clearTimeout(leg.timer);
        leg.timer = setTimeout(() => recoverLeg(room, device, leg), TIMEOUT);
      }
      if (pc.connectionState === "failed") recoverLeg(room, device, leg);
      if (pc.connectionState === "closed") legFailed(room, device);
    };
    return leg;
  } catch (error) {
    if (leg.standby) legFailed(room, device);
    else closeLeg(room, device);
    throw error;
  }
}

function publishAudio(room: Session, device: string, leg: Leg) {
  if (!leg.incoming || (leg.standby && leg.pc.connectionState !== "connected"))
    return;
  if (leg.standby && leg.selection !== "ack") {
    if (leg.offering && !leg.selection) void evaluateTrial(room, device, leg);
    if (!leg.offering && leg.selection === "select") {
      leg.selection = "ack";
      publishAudio(room, device, leg);
      clearTimeout(leg.trialTimer);
      leg.trialTimer = setTimeout(() => retireStandby(leg), TIMEOUT * 2);
      void routeDecision(room, device, leg, "ack");
    }
    return;
  }
  const stream = leg.incoming;
  if (session === room && useGroupVoice.getState().audio[device] !== stream)
    useGroupVoice.setState(({ audio }) => ({
      audio: { ...audio, [device]: stream },
    }));
}

function routeDecision(
  room: Session,
  device: string,
  leg: Leg,
  phase: "select" | "ack" | "keep" | "retire",
) {
  return send(device, room.invite, "route", {
    phase,
    connection: leg.connection,
    revision: leg.revision,
  }).catch(() => {});
}
function retireStandby(leg: Leg) {
  clearTimeout(leg.trialTimer);
  clearTimeout(leg.sampleTimer);
  if (leg.standby) {
    releasePeer(leg.standby);
    leg.standby = undefined;
  }
}
function rejectTrial(room: Session, device: string, leg: Leg) {
  if (session !== room || room.legs.get(device) !== leg || !leg.standby) return;
  void routeDecision(room, device, leg, "keep");
  legFailed(room, device);
}
async function evaluateTrial(room: Session, device: string, leg: Leg) {
  const old = leg.standby;
  if (!old) return;
  leg.selection = "measuring";
  const snapshots = () =>
    Promise.all([measureGroupPath(old.pc), measureGroupPath(leg.pc)]);
  try {
    const before = await snapshots();
    if (leg.abort.signal.aborted) return;
    // DTLS may connect before the first inbound RTP report is published.
    if (before.some((sample) => !sample || sample.received === 0)) {
      leg.sampleTimer = setTimeout(() => {
        if (!leg.abort.signal.aborted && leg.standby)
          void evaluateTrial(room, device, leg);
      }, 350);
      return;
    }
    leg.sampleTimer = setTimeout(async () => {
      try {
        const after = await snapshots();
        if (leg.abort.signal.aborted || !leg.standby) return;
        if (!improvedGroupPath(before, after)) {
          rejectTrial(room, device, leg);
          return;
        }
        leg.selection = "select";
        void routeDecision(room, device, leg, "select");
        leg.sampleTimer = setTimeout(() => {
          if (leg.standby && leg.selection === "select")
            void routeDecision(room, device, leg, "select");
        }, 2500);
      } catch {
        rejectTrial(room, device, leg);
      }
    }, 2000);
  } catch {
    rejectTrial(room, device, leg);
  }
}

function observeQuality(room: Session, device: string, leg: Leg) {
  if (
    !leg.adaptive ||
    !leg.offering ||
    leg.standby ||
    leg.stopQuality ||
    leg.pc.connectionState !== "connected" ||
    typeof leg.pc.getStats !== "function"
  )
    return;
  leg.stopQuality = monitorGroupVoiceQuality(leg.pc, (current) => {
    if (
      session !== room ||
      room.legs.get(device) !== leg ||
      Date.now() < leg.nextTrial ||
      leg.pc.connectionState !== "connected"
    )
      return;
    const alternatives: MediaRoute[] = [];
    if (leg.siteRelay) alternatives.push("turn");
    if (room.roster.size >= 3) alternatives.push("member");
    alternatives.push("direct");
    const choices = alternatives.filter((route) => route !== current);
    const route =
      choices.find((route) => route !== leg.lastTrial) ?? choices[0];
    if (!route) return;
    leg.lastTrial = route;
    leg.nextTrial = Date.now() + 60000;
    void negotiate(
      room,
      device,
      leg.revision,
      undefined,
      leg.connection,
      leg,
      route,
    );
  });
}

function removeParticipant(room: Session, device: string) {
  retireMedia(room, device);
  room.roster.delete(device);
  room.fanout?.sync(room.roster.keys());
  closeLeg(room, device);
  if (room.fanout && room.self === room.invite.host) {
    const devices = [...room.roster.keys()];
    const revision = ++room.revision;
    for (const peer of devices)
      if (peer !== room.self)
        void send(peer, room.invite, "roster", { devices, revision }).catch(
          () => {},
        );
  }
  closeIfAlone(room);
}

function closeIfAlone(room: Session) {
  if (
    room.self !== room.invite.host &&
    room.roster.size === 1 &&
    !room.legs.size
  )
    fail(room, "groupVoice.ended");
}

function legFailed(room: Session, device: string) {
  if (session !== room) return;
  const failed = room.legs.get(device),
    old = failed?.standby;
  if (failed && old?.pc.connectionState === "connected") {
    releasePeer(failed);
    failed.standby = undefined;
    room.legs.set(device, old);
    publishAudio(room, device, old);
    observeQuality(room, device, old);
    useGroupVoice.setState({ connected: true });
    return;
  }
  retireMedia(room, device);
  room.roster.delete(device);
  closeLeg(room, device);
  closeIfAlone(room);
  useGroupVoice.setState({ error: "groupVoice.failed" });
}

function recoverLeg(room: Session, device: string, leg: Leg) {
  if (session !== room || room.legs.get(device) !== leg) return;
  if (leg.repair === "requested") return;
  if (!leg.recoverable || leg.repair === "cooldown") {
    legFailed(room, device);
    return;
  }
  if (leg.offering) {
    closeLeg(room, device);
    void negotiate(room, device, leg.revision, undefined, leg.connection);
  } else {
    leg.repair = "requested";
    clearTimeout(leg.timer);
    leg.timer = setTimeout(() => legFailed(room, device), TIMEOUT);
    void send(device, room.invite, "repair", {
      connection: leg.connection,
      revision: leg.revision,
    }).catch(() => {});
  }
}

async function negotiate(
  room: Session,
  device: string,
  revision: number,
  offer?: {
    sdp: string;
    connection: string;
    recovery?: true;
    replaces?: string;
  },
  replaces?: string,
  standby?: Leg,
  probe?: MediaRoute,
) {
  let leg: Leg | null = null;
  try {
    const connection = offer?.connection ?? crypto.randomUUID();
    leg = makeLeg(
      room,
      device,
      connection,
      revision,
      !offer,
      !!offer?.recovery,
      !!(replaces || offer?.replaces),
      standby,
    );
    if (!leg) return;
    const { pc, abort } = leg;
    // Concurrent legs share the lookup, but later joins obtain fresh credentials.
    room.iceLookup ??= calls.iceServers(room.owner).finally(() => {
      room.iceLookup = undefined;
    });
    const servers = await room.iceLookup;
    if (abort.signal.aborted) return;
    leg.siteRelay = hasSiteRelay(servers);
    if (servers?.length) pc.setConfiguration({ iceServers: servers });
    if (offer) await pc.setRemoteDescription({ type: "offer", sdp: offer.sdp });
    await pc.setLocalDescription(
      offer ? await pc.createAnswer() : await pc.createOffer(),
    );
    const [gathered, paths] = await Promise.all([
      gatherComplete(pc, abort.signal, true),
      requestMemberMedia(room, device, leg, pc.localDescription?.sdp ?? ""),
    ]);
    const sdp = paths.reduce(
      (result, path, index) => addMemberMediaCandidate(result, path, index),
      gathered,
    );
    if (session === room && room.legs.get(device) === leg)
      await send(device, room.invite, offer ? "answer" : "offer", {
        sdp: probe ? selectRouteCandidates(sdp, probe) : sdp,
        adaptive: true,
        ...(!offer && probe ? { probe } : {}),
        recovery: true,
        ...(replaces ? { replaces } : {}),
        connection,
        revision,
      });
  } catch {
    if ((!leg && !standby) || (leg && room.legs.get(device) === leg))
      legFailed(room, device);
  }
}

async function admitParticipant(
  room: Session,
  from: string,
  account: string,
  supportsDistributed?: boolean,
) {
  const { self } = room;
  if (
    room.pending.has(from) ||
    room.roster.has(from) ||
    [...room.roster.values()].includes(account) ||
    room.roster.size + room.pending.size + room.joinQueue.size >=
      (room.invite.extended ? DISTRIBUTED_CAPACITY : CAPACITY)
  )
    return;
  if (room.pending.size) {
    room.joinQueue.set(from, { account, supportsDistributed });
    return;
  }
  room.pending.add(from);
  const existing = [...room.roster.keys()];
  const devices = [...existing, from];
  const revision = ++room.revision;
  try {
    const awaiting = new Set(existing.filter((device) => device !== self));
    if (awaiting.size) {
      const ready = new Promise<boolean>((resolve) => {
        const complete = (ok: boolean) => {
          clearTimeout(timer);
          room.confirm = undefined;
          room.cancelConfirm = undefined;
          resolve(ok);
        };
        const timer = setTimeout(() => complete(false), TIMEOUT / 2);
        room.cancelConfirm = () => complete(false);
        room.confirm = (sender, receivedRevision) => {
          if (receivedRevision !== revision) return;
          awaiting.delete(sender);
          if (!awaiting.size) complete(true);
        };
      });
      try {
        await Promise.all(
          [...awaiting].map((device) =>
            send(device, room.invite, "roster", { devices, revision }),
          ),
        );
        if (!(await ready)) throw new Error("Roster confirmation timed out");
      } finally {
        room.cancelConfirm?.();
      }
    }
    if (
      session !== room ||
      (await member(room.invite.group, from)) !== account ||
      session !== room
    )
      throw new Error("Participant no longer authorized");
    if (
      room.canceledJoin === from ||
      existing.some((id) => !room.roster.has(id))
    )
      throw new Error("Meeting roster changed");
    room.roster.set(from, account);
    if (!room.fanout) expectOffer(room, from, revision);
    await send(from, room.invite, "roster", { devices, revision });
    if (session !== room || room.roster.get(from) !== account) return;
    if (room.canceledJoin === from)
      throw new Error("Join canceled during roster delivery");
    room.selection?.admitted(room.roster.size, supportsDistributed);
    room.fanout?.sync(room.roster.keys());
  } catch {
    retireMedia(room, from);
    room.roster.delete(from);
    room.fanout?.sync(room.roster.keys());
    closeLeg(room, from);
    if (session === room) {
      const rollbackRevision = ++room.revision;
      for (const device of room.roster.keys())
        if (device !== self)
          void send(device, room.invite, "roster", {
            devices: [...room.roster.keys()],
            revision: rollbackRevision,
          }).catch(() => {});
    }
  } finally {
    room.pending.delete(from);
    room.canceledJoin = undefined;
    const next = room.joinQueue.entries().next().value;
    if (session === room && next) {
      room.joinQueue.delete(next[0]);
      void admitParticipant(
        room,
        next[0],
        next[1].account,
        next[1].supportsDistributed,
      );
    }
  }
}

async function applyHostRoster(
  room: Session,
  packet: Extract<Packet, { kind: "roster" }>,
) {
  const {
    self,
    invite: { host },
  } = room;
  if (
    packet.revision <= room.revision ||
    !packet.devices.includes(self) ||
    !packet.devices.includes(host)
  )
    return;
  const entries = await Promise.all(
    packet.devices.map(
      async (device) => [device, await member(packet.group, device)] as const,
    ),
  );
  if (
    session !== room ||
    packet.revision <= room.revision ||
    entries.some(([, id]) => id === null) ||
    new Set(entries.map(([, id]) => id)).size !== entries.length
  )
    return;
  const initial = useGroupVoice.getState().active?.joining;
  if (!initial && !room.roster.has(host)) return;
  room.revision = packet.revision;
  for (const device of room.roster.keys()) {
    if (!packet.devices.includes(device)) {
      retireMedia(room, device);
      room.roster.delete(device);
      closeLeg(room, device);
    }
  }
  for (const [device, id] of entries) {
    if (!room.fanout && !initial && !room.roster.has(device))
      expectOffer(room, device, packet.revision);
    if (id) room.roster.set(device, id);
  }
  room.fanout?.sync(room.roster.keys());
  if (!initial)
    void send(host, room.invite, "ready", {
      revision: packet.revision,
    }).catch(() => {});
  clearTimeout(room.timer);
  useGroupVoice.setState({
    active: { group: packet.group, host: false, joining: false },
  });
  if (
    initial &&
    room.referrals.size &&
    useSettings.getState().assistance?.enabled !== false
  )
    void send(host, room.invite, "introduce", {
      devices: [...room.referrals].filter((id) => !room.roster.has(id)),
    }).catch(() => {});
  // The joining device alone offers to existing members.
  if (initial && !room.fanout)
    for (const device of packet.devices)
      if (device !== self) void negotiate(room, device, packet.revision);
}

async function receiveAnnouncement(
  packet: Pick<Packet, "group" | "meeting" | "extended">,
  from: string,
  self: string,
  turn: number,
  carrier?: string,
) {
  const key = inviteKey(packet.group, from, packet.meeting);
  if (pendingInvites.size >= 16 || pendingInvites.has(key)) return;
  const token = Symbol();
  pendingInvites.set(key, token);
  try {
    if (
      (await member(packet.group, from)) &&
      (await member(packet.group, self)) &&
      !session &&
      turn === generation &&
      pendingInvites.get(key) === token &&
      useSettings.getState().callsEnabled
    ) {
      useGroupVoice.setState(({ invites }) => {
        const now = Date.now();
        const retained = Object.entries(invites)
          .filter(
            ([key, invite]) => key !== packet.group && invite.expires > now,
          )
          .slice(-15);
        return {
          invites: Object.fromEntries([
            ...retained,
            [
              packet.group,
              {
                extended: packet.extended,
                group: packet.group,
                meeting: packet.meeting,
                host: from,
                ...(carrier ? { carrier } : {}),
                expires: now + 120_000,
              },
            ],
          ]),
        };
      });
    }
  } finally {
    if (pendingInvites.get(key) === token) pendingInvites.delete(key);
  }
}

async function applyAnswer(
  room: Session,
  from: string,
  packet: Pick<
    Extract<Packet, { sdp: string }>,
    "connection" | "revision" | "sdp" | "recovery" | "adaptive"
  >,
) {
  const leg = room.legs.get(from);
  if (
    leg?.connection !== packet.connection ||
    leg.revision !== packet.revision ||
    leg.pc.signalingState !== "have-local-offer"
  )
    return;
  try {
    await leg.pc.setRemoteDescription({ type: "answer", sdp: packet.sdp });
    leg.recoverable = packet.recovery === true;
    leg.adaptive = packet.adaptive === true;
    observeQuality(room, from, leg);
  } catch {
    if (room.legs.get(from) === leg) legFailed(room, from);
  }
}

async function applyPacket(packet: Packet, from: string, self: string) {
  if (!self || from === self || !useSettings.getState().callsEnabled) return;
  const permission = useSettings.getState().assistance;
  if (
    packet.kind === "via" &&
    (packet.target === self
      ? permission?.receive_calls === false
      : permission?.enabled === false)
  )
    return;
  const room = session;
  const closing = closingCarrier;
  if (
    !room &&
    packet.kind === "via" &&
    packet.ending &&
    closing &&
    Date.now() < closing.expires &&
    self === closing.self &&
    closing.group === packet.group &&
    closing.meeting === packet.meeting &&
    from === closing.host &&
    packet.origin === from &&
    packet.target !== self &&
    useAuth.getState().user?.id === closing.owner &&
    closing.targets.delete(packet.target)
  ) {
    if (
      (await member(packet.group, packet.target)) &&
      closingCarrier === closing &&
      Date.now() < closing.expires &&
      useAuth.getState().user?.id === closing.owner
    )
      await calls.signal(
        packet.target,
        JSON.stringify({
          protocol: packet.extended ? DISTRIBUTED_PROTOCOL : PROTOCOL,
          ...packet,
        }),
      );
    return;
  }
  if (
    packet.kind === "via" &&
    !room &&
    packet.target === self &&
    packet.origin !== self &&
    packet.origin !== from
  ) {
    const owner = useAuth.getState().user?.id,
      turn = generation;
    const key = inviteKey(packet.group, from, packet.meeting);
    if (!owner || pendingInvites.size >= 16 || pendingInvites.has(key)) return;
    const token = Symbol();
    pendingInvites.set(key, token);
    try {
      if (!(await member(packet.group, from)) || turn !== generation) return;
      const invite = {
        group: packet.group,
        meeting: packet.meeting,
        extended: packet.extended,
        host: packet.origin,
        expires: 0,
      };
      const inner = parseGroupVoice(
        await envelope({ owner, invite }, "open", packet.origin, packet.sealed),
      );
      if (
        turn !== generation ||
        session ||
        inner?.group !== packet.group ||
        inner.meeting !== packet.meeting
      )
        return;
      if (inner.kind === "announce")
        await receiveAnnouncement(inner, packet.origin, self, turn, from);
      if (inner.kind === "end") await applyPacket(inner, packet.origin, self);
    } finally {
      if (pendingInvites.get(key) === token) pendingInvites.delete(key);
    }
    return;
  }
  if (packet.kind === "end" && !room) {
    pendingInvites.delete(inviteKey(packet.group, from, packet.meeting));
    const invites = useGroupVoice.getState().invites;
    const invite = invites[packet.group];
    if (invite?.host === from && invite.meeting === packet.meeting) {
      const remaining = { ...invites };
      delete remaining[packet.group];
      useGroupVoice.setState({ invites: remaining });
    }
    return;
  }
  if (packet.kind === "announce") {
    if (!room) await receiveAnnouncement(packet, from, self, generation);
    return;
  }
  if (
    !room ||
    room.self !== self ||
    room.invite.group !== packet.group ||
    room.invite.meeting !== packet.meeting ||
    !!room.invite.extended !== !!packet.extended
  )
    return;
  if (packet.kind === "leave" && room.joinQueue.delete(from)) return;
  if (packet.kind === "leave" && room.pending.has(from)) {
    room.canceledJoin = from;
    room.cancelConfirm?.();
    return;
  }
  if (packet.kind === "leave" && room.roster.has(from)) {
    removeParticipant(room, from);
    return;
  }
  const account = await member(packet.group, from);
  if (!account || session !== room) return;
  const host = room.invite.host;
  switch (packet.kind) {
    case "track":
      if (room.roster.get(from) === account)
        await room.fanout?.control(from, packet.control);
      return;
    case "end":
      if (from === host) {
        stopGroupVoice();
        closingCarrier = {
          group: packet.group,
          meeting: packet.meeting,
          host,
          self,
          owner: room.owner,
          targets: new Set([...room.roster.keys(), ...room.referrals]),
          expires: Date.now() + 8000,
        };
      }
      return;
    case "ready":
      if (self === host) room.confirm?.(from, packet.revision);
      return;
    case "join":
      if (self === host)
        await admitParticipant(room, from, account, packet.supportsDistributed);
      return;
    case "roster":
      if (from === host) await applyHostRoster(room, packet);
      return;
    case "route": {
      const leg = room.legs.get(from);
      if (
        room.roster.get(from) !== account ||
        leg?.connection !== packet.connection ||
        leg.revision !== packet.revision ||
        !leg.standby
      )
        return;
      if (packet.phase === "keep") {
        legFailed(room, from);
        return;
      }
      if (!leg.offering && packet.phase === "select") {
        if (leg.selection === "ack") void routeDecision(room, from, leg, "ack");
        else {
          leg.selection = "select";
          publishAudio(room, from, leg);
        }
      }
      if (
        leg.offering &&
        leg.selection === "select" &&
        packet.phase === "ack"
      ) {
        leg.selection = "ack";
        publishAudio(room, from, leg);
        retireStandby(leg);
        void routeDecision(room, from, leg, "retire");
        observeQuality(room, from, leg);
      }
      if (!leg.offering && leg.selection === "ack" && packet.phase === "retire")
        retireStandby(leg);
      return;
    }
    case "introduce":
      if (useSettings.getState().assistance?.receive_calls === false) return;
      if (self !== host || room.roster.get(from) !== account) return;
      for (const id of packet.devices) {
        if (
          room.invited.size >= ANNOUNCEMENT_LIMIT ||
          session !== room ||
          !room.roster.has(from)
        )
          return;
        if (
          id === self ||
          room.roster.has(id) ||
          room.invited.has(id) ||
          !(await member(packet.group, id)) ||
          session !== room ||
          !room.roster.has(from) ||
          room.invited.has(id)
        )
          continue;
        room.carriers.set(id, from);
        room.invited.add(id);
        try {
          await send(id, room.invite, "announce");
        } catch {
          room.invited.delete(id);
          room.carriers.delete(id);
        }
      }
      return;
    case "assist":
      if (room.roster.get(from) === account)
        await grantMemberMedia(room, from, packet);
      return;
    case "mapped": {
      const mapping = room.mappings.get(
        JSON.stringify([packet.connection, from]),
      );
      if (
        room.roster.get(from) === account &&
        useSettings.getState().assistance?.receive_calls !== false &&
        mapping?.carrier === from &&
        mapping.target === packet.target
      )
        mapping.finish(packet);
      return;
    }
    case "via":
      if (
        room.roster.get(from) === account ||
        room.referrals.has(from) ||
        room.invite.carrier === from
      )
        await carryNegotiation(room, from, packet);
      return;
    case "repair": {
      const leg = room.legs.get(from);
      if (
        room.roster.get(from) === account &&
        leg?.offering &&
        leg.recoverable &&
        leg.repair === "available" &&
        leg.connection === packet.connection &&
        leg.revision === packet.revision
      )
        recoverLeg(room, from, leg);
      return;
    }
    case "offer":
    case "answer":
      if (room.roster.get(from) !== account) return;
      if (packet.kind === "offer") {
        if (packet.replaces) {
          const old = room.legs.get(from);
          if (
            !old ||
            old.offering ||
            !old.recoverable ||
            old.repair === "cooldown" ||
            old.connection !== packet.replaces ||
            old.revision !== packet.revision
          )
            return;
          if (
            packet.probe &&
            old.pc.connectionState === "connected" &&
            !old.standby
          ) {
            await negotiate(
              room,
              from,
              packet.revision,
              packet,
              undefined,
              old,
              packet.probe,
            );
          } else {
            closeLeg(room, from);
            await negotiate(room, from, packet.revision, packet);
          }
        } else if (room.expected.get(from)?.revision === packet.revision)
          await negotiate(room, from, packet.revision, packet);
      } else {
        await applyAnswer(room, from, packet);
      }
  }
}

export function handleGroupVoiceSignal(event: CallSignalEvent, self: string) {
  const packet = parseGroupVoice(event.payload);
  if (!packet) return false;
  void applyPacket(packet, event.from, self).catch(() => {});
  return true;
}

useSettings.subscribe((state, previous) => {
  if (previous.callsEnabled && !state.callsEnabled) stopGroupVoice();
  else if (session?.fanout && state.owner !== session.owner)
    shareGroupVoice(false);
  else if (
    state.voiceRelay !== previous.voiceRelay ||
    state.assistance?.enabled !== previous.assistance?.enabled
  )
    applyRelayMode(state.voiceRelay);
});
