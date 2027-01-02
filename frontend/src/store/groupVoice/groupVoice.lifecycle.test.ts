import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  joinGroupVoice,
  startGroupVoice,
  stopGroupVoice,
  muteGroupVoice,
  shareGroupVoice,
  handleGroupVoiceSignal,
  parseGroupVoice,
  useGroupVoice,
} from "./index";
import { openVoiceFanout } from "./fanout";
import { useAuth } from "../auth";
import { useSettings } from "../settings";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("./fanout", () => ({ openVoiceFanout: vi.fn() }));
const sdp =
  "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=candidate:local 1 udp 1 127.0.0.1 4000 typ host";
class Peer extends EventTarget {
  static all: Peer[] = [];
  signalingState = "stable";
  connectionState = "new";
  iceGatheringState = "complete";
  localDescription: { type: string; sdp: string } | null = null;
  ontrack: ((event: { track: { kind: string } }) => void) | null = null;
  onconnectionstatechange: (() => void) | null = null;
  setConfiguration = vi.fn();
  addTrack = vi.fn();
  close = vi.fn();
  createOffer = vi.fn(async () => ({ type: "offer", sdp }));
  createAnswer = vi.fn(async () => ({ type: "answer", sdp }));
  setLocalDescription = vi.fn(
    async (description: { type: string; sdp: string }) => {
      this.localDescription = description;
      this.signalingState =
        description.type === "offer" ? "have-local-offer" : "stable";
    },
  );
  setRemoteDescription = vi.fn(async (_description: unknown) => {});
  constructor() {
    super();
    Peer.all.push(this);
  }
}
const invite = () => ({
  group: "g",
  meeting: "meeting",
  host: "host",
  expires: Date.now() + 120000,
});
const signal = (from: string, kind: string, extra = {}, meeting = "meeting") =>
  handleGroupVoiceSignal(
    {
      from,
      payload: JSON.stringify({
        protocol: "group-voice-1",
        group: "g",
        meeting,
        kind,
        ...extra,
      }),
    },
    "local",
  );
const fields = (args: Parameters<typeof invoke>[1]): Record<string, unknown> =>
  args &&
  !Array.isArray(args) &&
  !(args instanceof ArrayBuffer) &&
  !ArrayBuffer.isView(args)
    ? args
    : {};
const sent = () =>
  vi.mocked(invoke).mock.calls.flatMap(([command, args]) => {
    const { payload, target } = fields(args);
    return command === "send_call_signal" && typeof payload === "string"
      ? [{ to: target, packet: parseGroupVoice(payload) }]
      : [];
  });
const flush = async () => {
  for (let turn = 0; turn < 30; turn++) await Promise.resolve();
};
let track: { kind: string; enabled: boolean; stop: ReturnType<typeof vi.fn> };
let membership: Map<string, string | null>;
beforeEach(() => {
  vi.useFakeTimers();
  Peer.all = [];
  membership = new Map();
  track = { kind: "audio", enabled: true, stop: vi.fn() };
  vi.stubGlobal("navigator", {
    mediaDevices: {
      getUserMedia: vi.fn().mockResolvedValue({
        getTracks: () => [track],
        getAudioTracks: () => [track],
      }),
    },
  });
  vi.stubGlobal("RTCPeerConnection", Peer);
  vi.stubGlobal(
    "MediaStream",
    class {
      constructor(public tracks: unknown[]) {}
    },
  );
  vi.mocked(invoke).mockImplementation(async (command, args) =>
    command === "group_voice_member"
      ? membership.has(String(fields(args).deviceId))
        ? membership.get(String(fields(args).deviceId))
        : `account:${fields(args).deviceId}`
      : undefined,
  );
  useSettings.setState({
    callsEnabled: true,
    owner: "owner",
    voiceRelay: "off",
    assistance: undefined,
  });
});
afterEach(() => {
  stopGroupVoice();
  useSettings.setState({ callsEnabled: false });
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});
async function joined() {
  await joinGroupVoice(invite(), "local", "owner");
  signal("host", "roster", { devices: ["host", "local"], revision: 1 });
  await flush();
  expect(useGroupVoice.getState().active).toEqual({
    group: "g",
    host: false,
    joining: false,
  });
}
describe("group voice lifecycle", () => {
  it("uses one owner-scoped site configuration lookup for concurrently negotiated peers", async () => {
    let resolve!: (servers: RTCIceServer[]) => void;
    const lookup = new Promise<RTCIceServer[]>((done) => {
      resolve = done;
    });
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === "call_ice_servers"
        ? lookup
        : command === "group_voice_member"
          ? `account:${fields(args).deviceId}`
          : undefined,
    );
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "other", "local"],
      revision: 1,
    });
    await flush();
    expect(Peer.all).toHaveLength(2);
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "call_ice_servers"),
    ).toEqual([["call_ice_servers", { owner: "owner" }]]);
    const servers = [
      {
        urls: "turn:office.example",
        username: "participant",
        credential: "temporary",
      },
    ];
    resolve(servers);
    await flush();
    for (const pc of Peer.all) {
      expect(pc.setConfiguration).toHaveBeenCalledWith({ iceServers: servers });
      expect(pc.setConfiguration.mock.invocationCallOrder[0]).toBeLessThan(
        pc.createOffer.mock.invocationCallOrder[0],
      );
    }
  });

  it("reconnects only the failed peer with fresh ICE and rejects an obsolete answer", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "other", "local"],
      revision: 1,
    });
    await flush();
    const first = sent().find(
      ({ to, packet }) => to === "host" && packet?.kind === "offer",
    )?.packet;
    if (first?.kind !== "offer") throw new Error("missing offer");
    signal("host", "answer", {
      sdp,
      revision: 1,
      connection: first.connection,
      recovery: true,
    });
    await flush();
    const [host, other] = Peer.all;
    for (const pc of [host, other]) {
      pc.connectionState = "connected";
      pc.onconnectionstatechange?.();
    }
    host.connectionState = "failed";
    host.onconnectionstatechange?.();
    await flush();
    expect(Peer.all).toHaveLength(3);
    expect(other.close).not.toHaveBeenCalled();
    expect(useGroupVoice.getState().connected).toBe(true);
    const replacement = sent()
      .filter(({ to, packet }) => to === "host" && packet?.kind === "offer")
      .pop()?.packet;
    expect(replacement).toMatchObject({ replaces: first.connection });
    signal("host", "answer", {
      sdp,
      revision: 1,
      connection: first.connection,
    });
    await flush();
    expect(Peer.all[2].setRemoteDescription).not.toHaveBeenCalled();
    expect(track.stop).not.toHaveBeenCalled();
  });

  it("publishes a gathered TURN candidate when another interface keeps gathering", async () => {
    let release!: (servers: RTCIceServer[]) => void;
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === "call_ice_servers"
        ? new Promise<RTCIceServer[]>((resolve) => {
            release = resolve;
          })
        : command === "group_voice_member"
          ? String(fields(args).deviceId)
          : undefined,
    );
    await joined();
    const pc = Peer.all[0];
    pc.iceGatheringState = "gathering";
    pc.createOffer.mockResolvedValueOnce({
      type: "offer",
      sdp: sdp.replace("typ host", "typ relay"),
    });
    release([]);
    await flush();
    expect(sent().some((item) => item.packet?.kind === "offer")).toBe(false);
    await vi.advanceTimersByTimeAsync(4000);
    expect(sent().some((item) => item.packet?.kind === "offer")).toBe(true);
  });

  it("forwards a late host withdrawal once per admitted target after releasing the microphone", async () => {
    const original = useAuth.getState().user;
    useAuth.setState({
      user: { id: "owner", username: "carrier", display_name: "Carrier" },
    });
    try {
      await joinGroupVoice(invite(), "local", "owner", ["leaf", "late"]);
      signal("host", "roster", {
        devices: ["host", "local", "leaf"],
        revision: 1,
      });
      await flush();
      signal("host", "end");
      await flush();
      expect(track.stop).toHaveBeenCalledOnce();
      const withdrawal = {
        origin: "host",
        target: "leaf",
        sealed: "opaque",
        ending: true,
      };
      signal("stranger", "via", withdrawal);
      signal("host", "via", { ...withdrawal, target: "outsider" });
      signal("host", "via", withdrawal);
      signal("host", "via", withdrawal);
      await flush();
      await vi.advanceTimersByTimeAsync(8100);
      signal("host", "via", { ...withdrawal, target: "late" });
      await flush();
      expect(
        sent()
          .filter((x) => x.packet?.kind === "via")
          .map((x) => x.to),
      ).toEqual(["leaf"]);
    } finally {
      useAuth.setState({ user: original });
    }
  });

  it("carries sealed negotiation through the host only after the endpoint send fails", async () => {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "group_voice_member")
        return String(fields(args).deviceId);
      if (command === "group_voice_envelope") return "opaque";
      if (command === "send_call_signal" && fields(args).target === "other")
        throw new Error("no direct path");
    });
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "other", "local"],
      revision: 1,
    });
    await flush();
    expect(sent()).toContainEqual({
      to: "host",
      packet: {
        group: "g",
        meeting: "meeting",
        kind: "via",
        origin: "local",
        target: "other",
        sealed: "opaque",
      },
    });
  });

  it.each([true, false])(
    "keeps existing audio until a measured route improvement is acknowledged (%s)",
    async (improves) => {
      const withRelay =
        sdp + "\r\na=candidate:turn 1 udp 100 192.0.2.8 4000 typ relay";
      class MeasuredPeer extends Peer {
        packets = 0;
        override createOffer = vi.fn(async () => ({
          type: "offer",
          sdp: withRelay,
        }));
        getStats = vi.fn(async () => {
          this.packets += 100;
          const replacement = Peer.all[0] !== this;
          return new Map<string, unknown>([
            [
              "in",
              {
                type: "inbound-rtp",
                kind: "audio",
                id: "in",
                packetsReceived: this.packets,
                packetsLost: replacement && improves ? 0 : this.packets / 5,
              },
            ],
            [
              "transport",
              { type: "transport", selectedCandidatePairId: "pair" },
            ],
            [
              "pair",
              {
                localCandidateId: "local",
                remoteCandidateId: "remote",
                currentRoundTripTime: 0.1,
              },
            ],
            ["local", { candidateType: "host" }],
            ["remote", { candidateType: replacement ? "relay" : "host" }],
          ]);
        });
      }
      vi.stubGlobal("RTCPeerConnection", MeasuredPeer);
      vi.mocked(invoke).mockImplementation(async (cmd, args) =>
        cmd === "call_ice_servers"
          ? [{ urls: "turn:example" }]
          : cmd === "group_voice_member"
            ? String(fields(args).deviceId)
            : undefined,
      );
      await joined();
      const first = sent().find(
        ({ packet }) => packet?.kind === "offer",
      )?.packet;
      if (first?.kind !== "offer") throw new Error("initial offer missing");
      signal("host", "answer", {
        connection: first.connection,
        revision: 1,
        sdp,
        adaptive: true,
        recovery: true,
      });
      await flush();
      const old = Peer.all[0];
      old.connectionState = "connected";
      old.onconnectionstatechange?.();
      old.ontrack?.({ track: { kind: "audio" } });
      const originalAudio = useGroupVoice.getState().audio.host;
      await vi.advanceTimersByTimeAsync(16000);
      const probe = sent().find(
        ({ packet }) =>
          packet?.kind === "offer" && packet.replaces === first.connection,
      )?.packet;
      if (probe?.kind !== "offer") throw new Error("quality offer missing");
      expect(probe.probe).toBe("turn");
      expect(probe.sdp).not.toContain("typ host");
      signal("host", "answer", {
        connection: probe.connection,
        revision: 1,
        sdp,
        recovery: true,
        adaptive: true,
      });
      await flush();
      const trial = Peer.all[1] as MeasuredPeer;
      trial.getStats.mockResolvedValueOnce(new Map());
      trial.connectionState = "connected";
      trial.onconnectionstatechange?.();
      trial.ontrack?.({ track: { kind: "audio" } });
      await flush();
      await vi.advanceTimersByTimeAsync(2000);
      expect(sent().some(({ packet }) => packet?.kind === "route")).toBe(false);
      await vi.advanceTimersByTimeAsync(350);
      expect(useGroupVoice.getState().audio.host).toBe(originalAudio);
      expect(old.close).not.toHaveBeenCalled();
      const decision = sent()
        .filter(({ packet }) => packet?.kind === "route")
        .pop()?.packet;
      expect(decision).toMatchObject({
        phase: improves ? "select" : "keep",
        connection: probe.connection,
      });
      if (improves) {
        await vi.advanceTimersByTimeAsync(2500);
        expect(
          sent().filter(
            ({ packet }) =>
              packet?.kind === "route" && packet.phase === "select",
          ),
        ).toHaveLength(2);
        signal("host", "route", {
          phase: "ack",
          connection: probe.connection,
          revision: 1,
        });
        await flush();
        expect(useGroupVoice.getState().audio.host).not.toBe(originalAudio);
        expect(old.close).toHaveBeenCalledOnce();
      } else expect(trial.close).toHaveBeenCalledOnce();
      expect(navigator.mediaDevices.getUserMedia).toHaveBeenCalledOnce();
    },
  );

  it("retires the affected leg when the owner-scoped ICE configuration is denied", async () => {
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command === "call_ice_servers") throw new Error("owner unavailable");
      if (command === "group_voice_member")
        return `account:${fields(args).deviceId}`;
    });
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", { devices: ["host", "local"], revision: 1 });
    await flush();
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(Peer.all[0].createOffer).not.toHaveBeenCalled();
    expect(sent().some((entry) => entry.packet?.kind === "offer")).toBe(false);
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("does not negotiate after leaving during the site configuration lookup", async () => {
    let grant!: (servers: RTCIceServer[]) => void;
    vi.mocked(invoke).mockImplementation(async (cmd, args) =>
      cmd === "call_ice_servers"
        ? new Promise<RTCIceServer[]>((resolve) => {
            grant = resolve;
          })
        : cmd === "group_voice_member"
          ? `account:${fields(args).deviceId}`
          : undefined,
    );
    await joined();
    stopGroupVoice();
    grant([{ urls: "stun:office.example" }]);
    await flush();
    expect(Peer.all[0].createOffer).not.toHaveBeenCalled();
    expect(Peer.all[0].setConfiguration).not.toHaveBeenCalled();
  });
  it("expires invites without capture and retires unanswered joins", async () => {
    await joinGroupVoice(
      { ...invite(), expires: Date.now() },
      "local",
      "owner",
    );
    expect(navigator.mediaDevices.getUserMedia).not.toHaveBeenCalled();
    expect(useGroupVoice.getState().error).toBe("groupVoice.expired");
    await joinGroupVoice(invite(), "local", "owner");
    expect(sent().some((item) => item.packet?.kind === "join")).toBe(true);
    await vi.advanceTimersByTimeAsync(20000);
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.denied",
    });
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("matches answers to connections and cleans remote audio on stop", async () => {
    await joined();
    const pc = Peer.all[0];
    const offer = sent().find((item) => item.packet?.kind === "offer")?.packet;
    if (offer?.kind !== "offer") throw new Error("missing offer");
    expect(pc.addTrack).toHaveBeenCalledWith(track, expect.anything());
    signal("host", "answer", { sdp, revision: 1, connection: "stale" });
    await flush();
    expect(pc.setRemoteDescription).not.toHaveBeenCalled();
    signal("host", "answer", {
      sdp,
      revision: 1,
      connection: offer.connection,
    });
    await flush();
    expect(pc.setRemoteDescription).toHaveBeenCalledWith({
      type: "answer",
      sdp,
    });
    pc.ontrack?.({ track: { kind: "video" } });
    expect(useGroupVoice.getState().audio).toEqual({});
    pc.ontrack?.({ track: { kind: "audio" } });
    expect(useGroupVoice.getState().audio.host).toBeDefined();
    muteGroupVoice();
    expect(track.enabled).toBe(false);
    muteGroupVoice();
    expect(track.enabled).toBe(true);
    const late = pc.ontrack;
    muteGroupVoice();
    vi.mocked(invoke).mockClear();
    stopGroupVoice(true, true);
    expect(useGroupVoice.getState().muted).toBe(false);
    late?.({ track: { kind: "audio" } });
    expect(useGroupVoice.getState().audio).toEqual({});
    expect(pc.close).toHaveBeenCalledOnce();
    expect(pc.ontrack).toBeNull();
    expect(pc.onconnectionstatechange).toBeNull();
    expect(track.stop).toHaveBeenCalledOnce();
    expect(sent().map(({ to, packet }) => [to, packet?.kind])).toEqual([
      ["host", "leave"],
    ]);
  });
  it("clears establishment deadlines and bounds disconnected recovery", async () => {
    await joined();
    const pc = Peer.all[0];
    pc.connectionState = "connected";
    pc.onconnectionstatechange?.();
    await vi.advanceTimersByTimeAsync(25000);
    expect(useGroupVoice.getState().active).not.toBeNull();
    pc.connectionState = "disconnected";
    pc.onconnectionstatechange?.();
    await vi.advanceTimersByTimeAsync(19999);
    expect(pc.close).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1);
    expect(pc.close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.failed",
    });
  });
  it("rejects duplicate-account rosters and permits only the current host to end", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    membership.set("outsider", "account:host");
    signal("host", "roster", {
      devices: ["host", "local", "outsider"],
      revision: 1,
    });
    await flush();
    expect(Peer.all).toHaveLength(0);
    expect(useGroupVoice.getState().active?.joining).toBe(true);
    signal("host", "roster", { devices: ["host", "local"], revision: 2 });
    await flush();
    signal("outsider", "end");
    await flush();
    expect(useGroupVoice.getState().active).not.toBeNull();
    signal("host", "end");
    await flush();
    expect(useGroupVoice.getState().active).toBeNull();
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("rechecks access only for this owner's document invalidations", async () => {
    await joined();
    membership.set("local", null);
    notifySyncInvalidation({ owner: "other", kind: "state" });
    notifySyncInvalidation({
      owner: "owner",
      kind: "state",
      scope: "read_receipts",
    });
    await flush();
    expect(track.stop).not.toHaveBeenCalled();
    notifySyncInvalidation({
      owner: "owner",
      kind: "state",
      scope: "documents",
    });
    await flush();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.access",
    });
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("answers only an expected offer and closes a departing member's leg", async () => {
    await startGroupVoice("g", "local", "owner", ["host"]);
    const meeting = sent()[0]?.packet?.meeting;
    expect(meeting).toBeDefined();
    signal("host", "join", {}, meeting);
    await flush();
    signal(
      "host",
      "offer",
      { sdp, revision: 99, connection: "wrong" },
      meeting,
    );
    await flush();
    expect(Peer.all).toHaveLength(0);
    signal(
      "host",
      "offer",
      { sdp, revision: 1, connection: "expected" },
      meeting,
    );
    await flush();
    expect(Peer.all).toHaveLength(1);
    expect(Peer.all[0].setRemoteDescription).toHaveBeenCalledWith({
      type: "offer",
      sdp,
    });
    expect(
      sent().some(
        (item) =>
          item.packet?.kind === "answer" &&
          item.packet.connection === "expected",
      ),
    ).toBe(true);
    signal("host", "leave", {}, meeting);
    await flush();
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState().active?.host).toBe(true);
  });
  it("does not send a roster update when a fifth device tries to join", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b", "c", "d"], "mesh");
    const meeting = sent()[0]?.packet?.meeting;
    expect(meeting).toBeDefined();

    const members = ["local"];
    for (const participant of ["a", "b", "c"]) {
      signal(participant, "join", {}, meeting);
      await flush();
      const revision = members.length;
      for (const existing of members.slice(1)) {
        signal(existing, "ready", { revision }, meeting);
      }
      await flush();
      members.push(participant);
      expect(sent()).toContainEqual({
        to: participant,
        packet: {
          group: "g",
          meeting,
          kind: "roster",
          revision,
          devices: [...members],
        },
      });
    }

    vi.mocked(invoke).mockClear();
    signal("d", "join", {}, meeting);
    await flush();
    expect(
      vi
        .mocked(invoke)
        .mock.calls.some(([command]) => command === "send_call_signal"),
    ).toBe(false);
  });

  it("rolls back an unacknowledged admission without admitting the new device", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b"]);
    const meeting = sent()[0]?.packet?.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    expect(
      sent().some(
        (item) =>
          item.to === "a" &&
          item.packet?.kind === "roster" &&
          item.packet.revision === 1,
      ),
    ).toBe(true);
    signal("b", "join", {}, meeting);
    await flush();
    expect(
      sent().some(
        (item) =>
          item.to === "a" &&
          item.packet?.kind === "roster" &&
          item.packet.revision === 2,
      ),
    ).toBe(true);
    await vi.advanceTimersByTimeAsync(10000);
    await flush();
    expect(
      sent().some((item) => item.to === "b" && item.packet?.kind === "roster"),
    ).toBe(false);
    expect(sent()).toContainEqual({
      to: "a",
      packet: {
        group: "g",
        meeting,
        kind: "roster",
        revision: 3,
        devices: ["local", "a"],
      },
    });
    stopGroupVoice(true, true);
    expect(
      sent().some((item) => item.to === "a" && item.packet?.kind === "end"),
    ).toBe(true);
    expect(track.stop).toHaveBeenCalledOnce();
  });

  it("cancels a pending join on leave and ignores its late acknowledgement", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b"]);
    const meeting = sent()[0]?.packet?.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal("b", "join", {}, meeting);
    await flush();
    signal("b", "leave", {}, meeting);
    await flush();
    signal("a", "ready", { revision: 2 }, meeting);
    await flush();
    expect(
      sent().some((item) => item.to === "b" && item.packet?.kind === "roster"),
    ).toBe(false);
    expect(sent()).toContainEqual({
      to: "a",
      packet: {
        group: "g",
        meeting,
        kind: "roster",
        revision: 3,
        devices: ["local", "a"],
      },
    });
  });

  it("cleans microphone ownership when the join transport rejects", async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "group_voice_member") return "account";
      throw new Error("offline");
    });
    await joinGroupVoice(invite(), "local", "owner");
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.unreachable",
    });
    expect(track.stop).toHaveBeenCalledOnce();
  });

  it("removes failed answer legs and rejects callbacks retained after cancellation", async () => {
    await joined();
    const pc = Peer.all[0];
    const offer = sent().find((item) => item.packet?.kind === "offer")?.packet;
    if (offer?.kind !== "offer") throw new Error("missing offer");
    const lateState = pc.onconnectionstatechange;
    pc.setRemoteDescription.mockRejectedValueOnce(new Error("invalid answer"));
    signal("host", "answer", {
      sdp,
      revision: 1,
      connection: offer.connection,
    });
    await flush();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.failed",
    });
    expect(pc.close).toHaveBeenCalledOnce();
    pc.connectionState = "failed";
    lateState?.();
    expect(pc.close).toHaveBeenCalledOnce();
  });

  it("drops removed roster legs and acknowledges the new host revision", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 1,
    });
    await flush();
    expect(Peer.all).toHaveLength(2);
    signal("host", "roster", { devices: ["host", "local"], revision: 2 });
    await flush();
    expect(Peer.all[1].close).toHaveBeenCalledOnce();
    expect(Peer.all[0].close).not.toHaveBeenCalled();
    expect(sent()).toContainEqual({
      to: "host",
      packet: { group: "g", meeting: "meeting", kind: "ready", revision: 2 },
    });
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 1,
    });
    await flush();
    expect(Peer.all).toHaveLength(2);
  });

  it.each([
    {
      name: "a replay of the applied revision",
      devices: ["host", "local"],
      revision: 1,
    },
    {
      name: "a newer roster missing the local participant",
      devices: ["host", "peer"],
      revision: 2,
    },
    {
      name: "a newer roster missing its host",
      devices: ["local", "peer"],
      revision: 2,
    },
  ])("preserves live media on $name", async ({ devices, revision }) => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 1,
    });
    await flush();
    expect(Peer.all).toHaveLength(2);

    signal("host", "roster", { devices, revision });
    await flush();

    expect(useGroupVoice.getState().active?.joining).toBe(false);
    expect(Peer.all).toHaveLength(2);
    for (const pc of Peer.all) expect(pc.close).not.toHaveBeenCalled();
    expect(sent().some(({ packet }) => packet?.kind === "ready")).toBe(false);
  });

  it("withdraws outstanding invites when a host leaves and ignores unrelated withdrawals", async () => {
    await startGroupVoice("g", "local", "owner", ["peer"]);
    stopGroupVoice(true);
    expect(
      sent().some(({ to, packet }) => to === "peer" && packet?.kind === "end"),
    ).toBe(true);
    signal("host", "announce");
    await flush();
    signal("other", "end");
    signal("host", "end", {}, "old");
    expect(useGroupVoice.getState().invites.g).toBeDefined();
    signal("host", "end");
    expect(useGroupVoice.getState().invites.g).toBeUndefined();
    signal("host", "announce");
    signal("host", "end");
    await flush();
    expect(useGroupVoice.getState().invites.g).toBeUndefined();
  });
  it("bounds and expires authenticated announcements without opening media", async () => {
    for (let index = 0; index < 18; index++) {
      handleGroupVoiceSignal(
        {
          from: "host",
          payload: JSON.stringify({
            protocol: "group-voice-1",
            group: `g${index}`,
            meeting: "m",
            kind: "announce",
          }),
        },
        "local",
      );
      await flush();
    }
    expect(Object.keys(useGroupVoice.getState().invites)).toHaveLength(16);
    expect(useGroupVoice.getState().invites.g0).toBeUndefined();
    expect(useGroupVoice.getState().invites.g17).toMatchObject({
      host: "host",
      meeting: "m",
    });
    expect(navigator.mediaDevices.getUserMedia).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(120001);
    signal("host", "announce");
    await flush();
    expect(Object.keys(useGroupVoice.getState().invites)).toEqual(["g"]);
    membership.set("intruder", null);
    signal("intruder", "announce");
    await flush();
    expect(useGroupVoice.getState().invites.g.host).toBe("host");
  });

  it("removes revoked remote membership while preserving other active media", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 1,
    });
    await flush();
    expect(navigator.mediaDevices.getUserMedia).toHaveBeenCalledExactlyOnceWith(
      {
        audio: true,
      },
    );
    const hostAudio = { kind: "audio" };
    const peerAudio = { kind: "audio" };
    Peer.all[0].ontrack?.({ track: hostAudio });
    Peer.all[1].ontrack?.({ track: peerAudio });
    expect(useGroupVoice.getState().audio).toEqual({
      host: { tracks: [hostAudio] },
      peer: { tracks: [peerAudio] },
    });
    membership.set("peer", null);
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    await flush();
    expect(Peer.all[1].close).toHaveBeenCalledOnce();
    expect(Peer.all[0].close).not.toHaveBeenCalled();
    expect(useGroupVoice.getState().audio).toEqual({
      host: { tracks: [hostAudio] },
    });
    expect(useGroupVoice.getState().active).not.toBeNull();
    membership.set("host", null);
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    await flush();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.ended",
    });
    expect(track.stop).toHaveBeenCalledOnce();
  });

  it("bounds missing new-member offers and retains the existing host leg", async () => {
    await joined();
    Peer.all[0].connectionState = "connected";
    Peer.all[0].onconnectionstatechange?.();
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 2,
    });
    await flush();
    expect(Peer.all).toHaveLength(1);
    await vi.advanceTimersByTimeAsync(20000);
    expect(useGroupVoice.getState().error).toBe("groupVoice.failed");
    expect(useGroupVoice.getState().active).not.toBeNull();
    expect(Peer.all[0].close).not.toHaveBeenCalled();
  });

  it("offers microphone recovery only for denied capture and never announces", async () => {
    vi.mocked(navigator.mediaDevices.getUserMedia).mockRejectedValueOnce(
      new DOMException("blocked", "NotAllowedError"),
    );
    await startGroupVoice("g", "local", "owner", ["host"]);
    expect(useGroupVoice.getState().error).toBe("voiceCapture.permission");
    expect(sent()).toEqual([]);
  });
  it("contains microphone acquisition failure and never announces an unusable room", async () => {
    vi.mocked(navigator.mediaDevices.getUserMedia).mockRejectedValueOnce(
      new Error("permission denied"),
    );
    await startGroupVoice("g", "local", "owner", ["host"]);
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.unable",
    });
    expect(sent()).toEqual([]);
  });
  it.each([
    null,
    [],
    { protocol: "wrong" },
    { protocol: "group-voice-1", group: "", meeting: "m", kind: "join" },
    { protocol: "group-voice-1", group: "g", meeting: "m", kind: "unknown" },
    {
      protocol: "group-voice-1",
      group: "g",
      meeting: "m",
      kind: "ready",
      revision: -1,
    },
    {
      protocol: "group-voice-1",
      group: "g",
      meeting: "m",
      kind: "offer",
      revision: 1,
      connection: "c",
      sdp: "missing media",
    },
  ])("rejects malformed control packets %j", (value) => {
    expect(parseGroupVoice(JSON.stringify(value))).toBeNull();
  });
  it("rejects malformed JSON and oversized packets before signaling", () => {
    expect(parseGroupVoice("{")).toBeNull();
    expect(parseGroupVoice("x".repeat(32769))).toBeNull();
    expect(
      handleGroupVoiceSignal({ from: "host", payload: "{" }, "local"),
    ).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
  });
  it.each(["failed", "closed"])(
    "retires a %s media connection immediately",
    async (state) => {
      await joined();
      const pc = Peer.all[0];
      pc.connectionState = state;
      pc.onconnectionstatechange?.();
      expect(pc.close).toHaveBeenCalledOnce();
      expect(useGroupVoice.getState()).toMatchObject({
        active: null,
        error: "groupVoice.failed",
      });
    },
  );
  it("times out an unestablished media leg", async () => {
    await joined();
    await vi.advanceTimersByTimeAsync(20000);
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.failed",
    });
  });
  it("closes a partially created leg if installing microphone tracks fails", async () => {
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends Peer {
        constructor() {
          super();
          this.addTrack.mockImplementation(() => {
            throw new Error("device lost");
          });
        }
      },
    );
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", { devices: ["host", "local"], revision: 1 });
    await flush();
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.failed",
    });
  });
  it("ignores packets for another meeting, group or local identity", async () => {
    signal("host", "leave");
    await flush();
    await joined();
    signal("host", "end", {}, "other");
    for (const [group, self] of [
      ["other", "local"],
      ["g", "other"],
    ])
      handleGroupVoiceSignal(
        {
          from: "host",
          payload: JSON.stringify({
            protocol: "group-voice-1",
            group,
            meeting: "meeting",
            kind: "end",
          }),
        },
        self,
      );
    signal("local", "end");
    await flush();
    expect(useGroupVoice.getState().active).not.toBeNull();
    expect(Peer.all[0].close).not.toHaveBeenCalled();
  });
  it("revalidates a joining account after existing peers acknowledge", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b"]);
    const meeting = sent()[0]?.packet?.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal("b", "join", {}, meeting);
    await flush();
    membership.set("b", null);
    signal("a", "ready", { revision: 2 }, meeting);
    await flush();
    expect(
      sent().some((item) => item.to === "b" && item.packet?.kind === "roster"),
    ).toBe(false);
    expect(sent()).toContainEqual({
      to: "a",
      packet: {
        group: "g",
        meeting,
        kind: "roster",
        revision: 3,
        devices: ["local", "a"],
      },
    });
  });
  it("rolls back admission if a prior member leaves during acknowledgement", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b"]);
    const meeting = sent()[0]?.packet?.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal("b", "join", {}, meeting);
    await flush();
    signal("a", "leave", {}, meeting);
    await flush();
    signal("a", "ready", { revision: 2 }, meeting);
    await flush();
    expect(
      sent().some((item) => item.to === "b" && item.packet?.kind === "roster"),
    ).toBe(false);
    expect(useGroupVoice.getState().active?.host).toBe(true);
  });
  it.each([1, 2])(
    "cancels admission during membership lookup %i before microphone capture",
    async (lookup) => {
      let finish!: (value: string) => void;
      let count = 0;
      vi.mocked(invoke).mockImplementation(async (command) => {
        if (command !== "group_voice_member") return;
        if (++count === lookup)
          return new Promise<string>((resolve) => {
            finish = resolve;
          });
        return "account";
      });
      const joining = joinGroupVoice(invite(), "local", "owner");
      await flush();
      stopGroupVoice();
      finish("account");
      await joining;
      expect(navigator.mediaDevices.getUserMedia).not.toHaveBeenCalled();
      expect(useGroupVoice.getState().active).toBeNull();
    },
  );
  it("does not announce to unauthorized peers or continue announcements after stop", async () => {
    let finish!: (value: string) => void;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command !== "group_voice_member") return;
      if (fields(args).deviceId === "denied") return null;
      if (fields(args).deviceId === "pending")
        return new Promise<string>((resolve) => {
          finish = resolve;
        });
      return "account";
    });
    const starting = startGroupVoice("g", "local", "owner", [
      "denied",
      "pending",
      "later",
    ]);
    await flush();
    stopGroupVoice();
    finish("account");
    await starting;
    expect(sent()).toEqual([]);
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("releases the microphone and reports when no announcement succeeds", async () => {
    vi.mocked(invoke).mockImplementation(async (command) => {
      if (command === "group_voice_member") return "account";
      throw new Error("offline");
    });
    await startGroupVoice("g", "local", "owner", ["host"]);
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.unreachable",
    });
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("rejects a signal from a revoked sender and a pending check after stop", async () => {
    await joined();
    membership.set("host", null);
    signal("host", "end");
    await flush();
    expect(useGroupVoice.getState().active).not.toBeNull();
    let finish!: (value: string) => void;
    vi.mocked(invoke).mockImplementation(async (command) =>
      command === "group_voice_member"
        ? new Promise<string>((resolve) => {
            finish = resolve;
          })
        : undefined,
    );
    signal("host", "end");
    await flush();
    stopGroupVoice();
    finish("account:host");
    await flush();
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("keeps cancellation authoritative over an in-flight offer failure", async () => {
    let reject!: (error: Error) => void;
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends Peer {
        constructor() {
          super();
          this.createOffer.mockImplementation(
            () =>
              new Promise((_resolve, failed) => {
                reject = failed;
              }),
          );
        }
      },
    );
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", { devices: ["host", "local"], revision: 1 });
    await flush();
    stopGroupVoice();
    reject(new Error("cancelled"));
    await flush();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: null,
    });
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
  });
  it("does not send a prepared offer after the room is stopped", async () => {
    let finish!: (value: { type: string; sdp: string }) => void;
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends Peer {
        constructor() {
          super();
          this.createOffer.mockImplementation(
            () =>
              new Promise((resolve) => {
                finish = resolve;
              }),
          );
        }
      },
    );
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", { devices: ["host", "local"], revision: 1 });
    await flush();
    stopGroupVoice();
    finish({ type: "offer", sdp });
    await flush();
    expect(sent().some((item) => item.packet?.kind === "offer")).toBe(false);
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
  });
  it("ignores a late capture rejection after cancellation", async () => {
    let reject!: (error: Error) => void;
    vi.mocked(navigator.mediaDevices.getUserMedia).mockImplementation(
      () =>
        new Promise((_resolve, failed) => {
          reject = failed;
        }),
    );
    const joining = joinGroupVoice(invite(), "local", "owner");
    await flush();
    stopGroupVoice();
    reject(new Error("cancelled permission"));
    await joining;
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: null,
    });
  });
  it("coalesces document invalidations during a membership refresh", async () => {
    await joined();
    let finish!: (value: string) => void;
    let delayed = true;
    vi.mocked(invoke).mockImplementation(async (command, args) => {
      if (command !== "group_voice_member") return;
      if (fields(args).deviceId === "local" && delayed) {
        delayed = false;
        return new Promise<string>((resolve) => {
          finish = resolve;
        });
      }
      return `account:${fields(args).deviceId}`;
    });
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    await flush();
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    notifySyncInvalidation({ owner: "owner", kind: "state" });
    const before = vi.mocked(invoke).mock.calls.length;
    finish("account:local");
    await flush();
    expect(vi.mocked(invoke).mock.calls.length - before).toBe(2);
    expect(useGroupVoice.getState().active).not.toBeNull();
  });
  it("does not restore a departed host through a later roster", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 1,
    });
    await flush();
    signal("host", "leave");
    await flush();
    expect(useGroupVoice.getState().active).not.toBeNull();
    signal("host", "roster", {
      devices: ["host", "local", "peer"],
      revision: 2,
    });
    await flush();
    expect(
      sent().some(
        (item) => item.packet?.kind === "ready" && item.packet.revision === 2,
      ),
    ).toBe(false);
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(Peer.all[1].close).not.toHaveBeenCalled();
  });
  it("cancels pending roster admission on stop without publishing a rollback", async () => {
    await startGroupVoice("g", "local", "owner", ["a", "b"]);
    const meeting = sent()[0]?.packet?.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal("b", "join", {}, meeting);
    await flush();
    stopGroupVoice();
    await flush();
    expect(
      sent().some(
        (item) => item.packet?.kind === "roster" && item.packet.revision === 3,
      ),
    ).toBe(false);
    expect(track.stop).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState().active).toBeNull();
  });
  it("does not publish a gathered offer when cancellation wins before its continuation", async () => {
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends Peer {
        constructor() {
          super();
          this.iceGatheringState = "gathering";
        }
      },
    );
    await joinGroupVoice(invite(), "local", "owner");
    signal("host", "roster", { devices: ["host", "local"], revision: 1 });
    await flush();
    const pc = Peer.all[0];
    expect(pc.localDescription).not.toBeNull();
    pc.iceGatheringState = "complete";
    pc.dispatchEvent(new Event("icegatheringstatechange"));
    stopGroupVoice();
    await flush();
    expect(sent().some((item) => item.packet?.kind === "offer")).toBe(false);
    expect(pc.close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: null,
    });
  });
});

const protocol = "group-voice-1";
function wire(kind: string, extra: object = {}) {
  return JSON.stringify({
    protocol,
    group: "g",
    meeting: "meeting",
    kind,
    ...extra,
  });
}

function relayBackend(
  extra: (command: string, args: Record<string, unknown>) => unknown = () =>
    undefined,
) {
  vi.mocked(invoke).mockImplementation(async (command, args) => {
    const input = fields(args);
    if (command === "group_voice_member")
      return membership.has(String(input.deviceId))
        ? membership.get(String(input.deviceId))
        : "account:" + input.deviceId;
    return extra(command, input);
  });
}

async function threePeers() {
  await joinGroupVoice(invite(), "local", "owner");
  signal("host", "roster", {
    devices: ["host", "other", "local"],
    revision: 1,
  });
  await flush();
}

function lastPacket(to: string, kind: string) {
  return sent()
    .reverse()
    .find((x) => x.to === to && x.packet?.kind === kind)?.packet;
}

describe("group voice routes and distributed admission", () => {
  it("admits distributed members into the shared session, dispatches controls, and announces departures", async () => {
    const shared = {
      close: vi.fn(),
      sync: vi.fn(),
      setSharing: vi.fn(),
      control: vi.fn().mockResolvedValue(undefined),
    };
    useSettings.setState({ voiceRelay: "auto" });
    let onConnected!: (value: boolean) => void;
    let sendTrack!: Parameters<typeof openVoiceFanout>[3];
    vi.mocked(openVoiceFanout).mockImplementation(
      async (_scope, _self, _mic, send, connected) => {
        onConnected = connected;
        sendTrack = send;
        return shared;
      },
    );
    await startGroupVoice("g", "local", "owner", ["a", "b"], "distributed");
    const meeting = lastPacket("a", "announce")!.meeting;
    const distributed = (from: string, kind: string, payload = {}) =>
      signal(from, kind, { protocol: "group-voice-3", ...payload }, meeting);
    distributed("a", "join");
    await flush();
    distributed("b", "join");
    await flush();
    distributed("a", "ready", { revision: 2 });
    await flush();
    expect(Array.from(shared.sync.mock.calls.slice(-1)[0]![0])).toEqual([
      "local",
      "a",
      "b",
    ]);
    expect(Peer.all).toHaveLength(0);
    expect(shared.setSharing).toHaveBeenNthCalledWith(1, "auto");
    shareGroupVoice(false);
    expect(shared.setSharing).toHaveBeenLastCalledWith("off");
    shareGroupVoice(true);
    expect(shared.setSharing).toHaveBeenLastCalledWith("auto");
    expect(useSettings.getState().voiceRelay).toBe("auto");
    useSettings.getState().setCallsEnabled(true, "off");
    expect(shared.setSharing).toHaveBeenLastCalledWith("off");
    expect(useGroupVoice.getState().sharing).toBe(false);
    shareGroupVoice(true);
    expect(shared.setSharing).toHaveBeenLastCalledWith("always");
    expect(useGroupVoice.getState().sharing).toBe(true);
    const control = {
      op: "want",
      receiverKey: "04" + "c".repeat(128),
      hosts: [],
    } as const;
    await sendTrack("b", {
      op: "want",
      receiverKey: "04" + "c".repeat(128),
      hosts: [],
    });
    expect(lastPacket("b", "track")).toMatchObject({ control });
    distributed("a", "track", { control });
    distributed("outsider", "track", { control });
    await flush();
    expect(shared.control).toHaveBeenCalledExactlyOnceWith("a", control);
    onConnected(true);
    expect(useGroupVoice.getState().connected).toBe(true);
    distributed("b", "leave");
    await flush();
    expect(lastPacket("a", "roster")).toMatchObject({
      devices: ["local", "a"],
      revision: 3,
    });
    stopGroupVoice();
    onConnected(true);
    expect(useGroupVoice.getState().connected).toBe(false);
    expect(shared.close).toHaveBeenCalledOnce();
  });

  it("closes late distributed setup after the meeting has already stopped", async () => {
    let finish!: (value: Awaited<ReturnType<typeof openVoiceFanout>>) => void;
    vi.mocked(openVoiceFanout).mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    const starting = startGroupVoice(
      "g",
      "local",
      "owner",
      ["a"],
      "distributed",
    );
    await flush();
    stopGroupVoice();
    const fanout = {
      close: vi.fn(),
      sync: vi.fn(),
      setSharing: vi.fn(),
      control: vi.fn(),
    };
    finish(fanout);
    await starting;
    expect(fanout.close).toHaveBeenCalledOnce();
    expect(lastPacket("a", "announce")).toBeUndefined();
  });

  it("adds only authorized member media mappings and retires the carrier grant on roster removal", async () => {
    useSettings.setState({ voiceRelay: "always" });
    const credential = { username: "abcd", password: "x".repeat(24) };
    const ice =
      sdp +
      "\r\na=ice-ufrag:" +
      credential.username +
      "\r\na=ice-pwd:" +
      credential.password;
    class IcePeer extends Peer {
      override createOffer = vi.fn(async () => ({ type: "offer", sdp: ice }));
    }
    vi.stubGlobal("RTCPeerConnection", IcePeer);
    relayBackend((cmd) =>
      cmd === "group_voice_media_grant" ? ["192.0.2.14", 4545] : undefined,
    );
    await threePeers();
    const request = lastPacket("host", "assist");
    expect(request).toMatchObject({
      kind: "assist",
      target: "other",
      ...credential,
    });
    if (request?.kind !== "assist") throw new Error("missing mapping request");
    const mapped = {
      connection: request.connection,
      target: "other",
      address: "192.0.2.9",
      port: 9000,
    };
    signal("outsider", "mapped", mapped);
    signal("host", "mapped", { ...mapped, target: "local" });
    await flush();
    expect(lastPacket("other", "offer")).toBeUndefined();
    signal("host", "mapped", mapped);
    await flush();
    expect(lastPacket("other", "offer")).toMatchObject({
      sdp: expect.stringContaining("192.0.2.9 9000 typ relay"),
    });
    await vi.advanceTimersByTimeAsync(1500);
    expect(lastPacket("host", "offer")).toMatchObject({ sdp: ice });
    useSettings.setState({ voiceRelay: "off" });
    signal("host", "assist", {
      target: "other",
      connection: "blocked",
      ...credential,
    });
    await flush();
    expect(invoke).not.toHaveBeenCalledWith(
      "group_voice_media_grant",
      expect.anything(),
    );
    useSettings.setState({ voiceRelay: "always" });
    for (const target of ["host", "local", "outsider", "other"])
      signal("host", "assist", {
        target,
        connection: "request",
        ...credential,
      });
    await flush();
    expect(lastPacket("host", "mapped")).toMatchObject({
      address: "192.0.2.14",
      port: 4545,
      target: "other",
    });
    expect(
      vi
        .mocked(invoke)
        .mock.calls.filter(([cmd]) => cmd === "group_voice_media_grant"),
    ).toHaveLength(1);
    signal("host", "roster", { devices: ["host", "local"], revision: 2 });
    await flush();
    expect(invoke).toHaveBeenCalledWith("group_voice_media_retire", {
      owner: "owner",
      group: "g",
      meeting: "meeting",
      device: "other",
    });
  });

  it("opens a relayed invitation only as its addressed recipient and forwards opaque packets while admitted", async () => {
    useSettings.setState({ voiceRelay: "always" });
    const previous = useAuth.getState().user;
    useAuth.setState({
      user: { id: "owner", username: "local", display_name: "Local" },
    });
    try {
      relayBackend((cmd) =>
        cmd === "group_voice_envelope" ? wire("announce") : undefined,
      );
      signal("other", "via", {
        origin: "host",
        target: "stranger",
        sealed: "opaque",
      });
      await flush();
      expect(invoke).not.toHaveBeenCalledWith(
        "group_voice_envelope",
        expect.anything(),
      );
      signal("other", "via", {
        origin: "host",
        target: "local",
        sealed: "opaque",
      });
      await flush();
      expect(Object.values(useGroupVoice.getState().invites)).toContainEqual(
        expect.objectContaining({ host: "host", carrier: "other" }),
      );
      await threePeers();
      signal("host", "via", {
        origin: "host",
        target: "other",
        sealed: "opaque",
      });
      signal("host", "via", {
        origin: "other",
        target: "other",
        sealed: "not-from-origin",
      });
      await flush();
      expect(lastPacket("other", "via")).toMatchObject({
        origin: "host",
        target: "other",
        sealed: "opaque",
      });
      expect(
        sent().filter(({ packet }) => packet?.kind === "via"),
      ).toHaveLength(1);
      relayBackend((cmd) =>
        cmd === "group_voice_envelope" ? wire("end") : undefined,
      );
      signal("other", "via", {
        origin: "host",
        target: "local",
        sealed: "closing",
        ending: true,
      });
      await flush();
      expect(track.stop).toHaveBeenCalledOnce();
    } finally {
      useAuth.setState({ user: previous });
    }
  });

  it("introduces an eligible referral, and carries the announcement when the host has no direct path", async () => {
    relayBackend((cmd, args) => {
      if (cmd === "group_voice_envelope") return "sealed";
      if (cmd === "send_call_signal" && args.target === "new")
        throw Error("direct unavailable");
    });
    await startGroupVoice("g", "local", "owner", ["a"], "mesh");
    const meeting = lastPacket("a", "announce")!.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    membership.set("denied", null);
    signal(
      "a",
      "introduce",
      { devices: ["local", "a", "denied", "new"] },
      meeting,
    );
    await flush();
    expect(lastPacket("a", "via")).toMatchObject({
      origin: "local",
      target: "new",
      sealed: "sealed",
    });
    expect(lastPacket("denied", "announce")).toBeUndefined();
  });

  it("allows a referral to be introduced again after both delivery paths fail", async () => {
    let available = false;
    relayBackend((cmd, args) => {
      if (cmd === "group_voice_envelope") return "sealed";
      if (cmd !== "send_call_signal" || available) return;
      const packet = parseGroupVoice(String(args.payload));
      if (args.target === "new" || packet?.kind === "via") {
        throw Error("referral temporarily unreachable");
      }
    });
    await startGroupVoice("g", "local", "owner", ["a"], "mesh");
    const meeting = lastPacket("a", "announce")!.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal("a", "introduce", { devices: ["new"] }, meeting);
    await flush();
    expect(lastPacket("a", "via")).toMatchObject({ target: "new" });
    available = true;
    signal("a", "introduce", { devices: ["new"] }, meeting);
    await flush();
    expect(
      sent().filter(
        (entry) => entry.to === "new" && entry.packet?.kind === "announce",
      ),
    ).toHaveLength(2);
  });

  it("asks the initial offerer to repair and rejects mismatched replacement credentials", async () => {
    await startGroupVoice("g", "local", "owner", ["a"], "mesh");
    const meeting = lastPacket("a", "announce")!.meeting;
    signal("a", "join", {}, meeting);
    await flush();
    signal(
      "a",
      "offer",
      { connection: "first", revision: 1, sdp, recovery: true },
      meeting,
    );
    await flush();
    const first = Peer.all[0];
    first.connectionState = "failed";
    first.onconnectionstatechange?.();
    first.onconnectionstatechange?.();
    await flush();
    expect(lastPacket("a", "repair")).toMatchObject({
      connection: "first",
      revision: 1,
    });
    expect(
      sent().filter(({ packet }) => packet?.kind === "repair"),
    ).toHaveLength(1);
    signal(
      "a",
      "offer",
      {
        connection: "bad",
        replaces: "stale",
        revision: 1,
        sdp,
        recovery: true,
      },
      meeting,
    );
    await flush();
    expect(Peer.all).toHaveLength(1);
    signal(
      "a",
      "offer",
      {
        connection: "repaired",
        replaces: "first",
        revision: 1,
        sdp,
        recovery: true,
      },
      meeting,
    );
    await flush();
    expect(first.close).toHaveBeenCalledOnce();
    expect(lastPacket("a", "answer")).toMatchObject({ connection: "repaired" });
  });

  it.each(["keep", "retire"] as const)(
    "settles the answerer's %s decision without closing an unrelated leg",
    async (decision) => {
      await startGroupVoice("g", "local", "owner", ["a"], "mesh");
      const meeting = lastPacket("a", "announce")!.meeting;
      signal("a", "join", {}, meeting);
      await flush();
      signal(
        "a",
        "offer",
        {
          connection: "first",
          revision: 1,
          sdp,
          recovery: true,
          adaptive: true,
        },
        meeting,
      );
      await flush();
      const first = Peer.all[0];
      first.connectionState = "connected";
      first.onconnectionstatechange?.();
      first.ontrack?.({ track: { kind: "audio" } });
      signal(
        "a",
        "offer",
        {
          connection: "trial",
          replaces: "first",
          revision: 1,
          sdp,
          recovery: true,
          adaptive: true,
          probe: "direct",
        },
        meeting,
      );
      await flush();
      const trial = Peer.all[1];
      expect(trial).toBeDefined();
      expect(first.close).not.toHaveBeenCalled();
      const route = (phase: string) =>
        signal(
          "a",
          "route",
          { connection: "trial", revision: 1, phase },
          meeting,
        );
      if (decision === "retire") {
        route("select");
        await flush();
        trial.connectionState = "connected";
        trial.onconnectionstatechange?.();
        trial.ontrack?.({ track: { kind: "audio" } });
        await flush();
        expect(lastPacket("a", "route")).toMatchObject({ phase: "ack" });
        route("select");
        await flush();
      }
      route(decision);
      await flush();
      expect(
        decision === "keep" ? trial.close : first.close,
      ).toHaveBeenCalledOnce();
      expect(
        decision === "keep" ? first.close : trial.close,
      ).not.toHaveBeenCalled();
    },
  );
});

it("queues a third admission until the existing participant confirms the pending roster", async () => {
  await startGroupVoice("g", "local", "owner", ["a", "b", "c", "d"], "mesh");
  const meeting = lastPacket("a", "announce")!.meeting;
  signal("a", "join", {}, meeting);
  await flush();
  for (const from of ["b", "c", "d"]) signal(from, "join", {}, meeting);
  await flush();
  expect(lastPacket("a", "roster")).toMatchObject({
    revision: 2,
    devices: ["local", "a", "b"],
  });
  expect(lastPacket("c", "roster")).toBeUndefined();
  signal("d", "leave", {}, meeting);
  signal("a", "ready", { revision: 2 }, meeting);
  await flush();
  expect(lastPacket("b", "roster")).toMatchObject({
    revision: 3,
    devices: ["local", "a", "b", "c"],
  });
  signal("a", "ready", { revision: 3 }, meeting);
  signal("b", "ready", { revision: 3 }, meeting);
  await flush();
  expect(lastPacket("c", "roster")).toMatchObject({
    revision: 3,
    devices: ["local", "a", "b", "c"],
  });
  expect(lastPacket("d", "roster")).toBeUndefined();
});

it("honors a matching repair for the offerer and rejects stale credentials during replacement", async () => {
  await joined();
  const first = lastPacket("host", "offer");
  if (first?.kind !== "offer") throw Error("missing initial offer");
  signal("host", "answer", {
    connection: first.connection,
    revision: 1,
    sdp,
    recovery: true,
  });
  await flush();
  signal("host", "repair", { connection: first.connection, revision: 2 });
  await flush();
  expect(Peer.all).toHaveLength(1);
  signal("host", "repair", { connection: first.connection, revision: 1 });
  await flush();
  expect(Peer.all).toHaveLength(2);
  expect(Peer.all[0].close).toHaveBeenCalledOnce();
  expect(lastPacket("host", "offer")).toMatchObject({
    replaces: first.connection,
  });
  Peer.all[1].connectionState = "connected";
  Peer.all[1].onconnectionstatechange?.();
  await vi.advanceTimersByTimeAsync(20000);
  const replacement = lastPacket("host", "offer");
  if (replacement?.kind !== "offer") throw Error("missing replacement");
  signal("host", "answer", {
    connection: replacement.connection,
    revision: 1,
    sdp,
    recovery: true,
  });
  await flush();
  signal("host", "repair", { connection: replacement.connection, revision: 1 });
  await flush();
  expect(Peer.all).toHaveLength(3);
});

it("retires a member relay grant that arrives after its requester leaves", async () => {
  useSettings.setState({ voiceRelay: "always" });
  let finish!: (address: [string, number]) => void;
  const grant = new Promise<[string, number]>((resolve) => {
    finish = resolve;
  });
  relayBackend((cmd) =>
    cmd === "group_voice_media_grant" ? grant : undefined,
  );
  await threePeers();
  signal("other", "assist", {
    target: "host",
    connection: "pending",
    username: "abcd",
    password: "a".repeat(22),
  });
  await flush();
  expect(invoke).toHaveBeenCalledWith(
    "group_voice_media_grant",
    expect.anything(),
  );
  signal("other", "leave");
  await flush();
  finish(["192.0.2.17", 12345]);
  await flush();
  expect(lastPacket("other", "mapped")).toBeUndefined();
  expect(invoke).toHaveBeenCalledWith("group_voice_media_retire", {
    owner: "owner",
    group: "g",
    meeting: "meeting",
    device: "other",
  });
});

it("rejects an invalid decrypted envelope before capture, and rejects invalid existing-peer answers", async () => {
  const previous = useAuth.getState().user;
  useAuth.setState({
    user: { id: "owner", username: "local", display_name: "Local" },
  });
  try {
    relayBackend((cmd) =>
      cmd === "group_voice_envelope"
        ? wire("announce", { meeting: "unrelated" })
        : undefined,
    );
    signal("other", "via", {
      origin: "host",
      target: "local",
      sealed: "wrong-meeting",
    });
    await flush();
    expect(navigator.mediaDevices.getUserMedia).not.toHaveBeenCalled();
    expect(invoke).toHaveBeenCalledWith(
      "group_voice_envelope",
      expect.anything(),
    );
    await joined();
    const first = lastPacket("host", "offer");
    if (first?.kind !== "offer") throw Error("missing initial offer");
    Peer.all[0].setRemoteDescription.mockRejectedValueOnce(
      Error("unusable SDP"),
    );
    signal("host", "answer", {
      connection: first.connection,
      revision: 1,
      sdp,
    });
    await flush();
    expect(Peer.all[0].close).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState().error).toBe("groupVoice.failed");
  } finally {
    useAuth.setState({ user: previous });
  }
});

it("withdraws an active relay when assistance is paused and ignores retired status", async () => {
  const shared = {
    sync: vi.fn(),
    control: vi.fn(),
    setSharing: vi.fn(),
    close: vi.fn(),
  };
  vi.mocked(openVoiceFanout).mockResolvedValueOnce(shared);
  useSettings.setState({ voiceRelay: "always" });
  await startGroupVoice("g", "local", "owner", ["a", "b"], "distributed");
  const report = vi.mocked(openVoiceFanout).mock.calls.slice(-1)[0]![5]!;
  report(true, false);
  expect(useGroupVoice.getState().relayEligible).toBe(true);
  report(true, true);
  expect(useGroupVoice.getState().forwardingAudio).toBe(true);
  const current = useGroupVoice.getState();
  report(true, true);
  expect(useGroupVoice.getState()).toBe(current);
  useSettings.setState({
    assistance: {
      enabled: false,
      messages: true,
      files: true,
      metered_files: false,
      receive_calls: true,
      receive_messages: true,
      receive_files: true,
    },
  });
  expect(shared.setSharing).toHaveBeenLastCalledWith("off");
  expect(useGroupVoice.getState().sharing).toBe(false);
  shareGroupVoice(true);
  expect(shared.setSharing).toHaveBeenLastCalledWith("off");
  useSettings.setState({ assistance: undefined });
  expect(shared.setSharing).toHaveBeenLastCalledWith("always");
  useSettings.setState({ owner: "other" });
  expect(shared.setSharing).toHaveBeenLastCalledWith("off");
  stopGroupVoice();
  report(true, true);
  expect(useGroupVoice.getState().forwardingAudio).toBe(false);
});

describe("automatic group voice selection before announcement", () => {
  const peers = ["a", "b", "c", "d"];
  const start = (devices = peers) =>
    startGroupVoice("g", "local", "owner", devices);
  beforeEach(() => {
    vi.stubGlobal("AudioContext", class {});
    vi.stubGlobal("AudioWorkletNode", class {});
    vi.mocked(openVoiceFanout).mockResolvedValue({
      sync: vi.fn(),
      close: vi.fn(),
      setSharing: vi.fn(),
      control: vi.fn(),
    });
  });
  it("counts accounts including the host once, keeps every device and rechecks access", async () => {
    membership.set("removed", null);
    await startGroupVoice("g", "local", "owner", [
      "local",
      "a",
      "a",
      { user_id: "b", account_id: "peer" },
      { user_id: "c", account_id: "peer" },
      { user_id: "d", account_id: "account:local" },
      { user_id: "removed", account_id: null },
    ]);
    expect(openVoiceFanout).not.toHaveBeenCalled();
    expect(sent().map(({ to }) => to)).toEqual(peers);
    expect(
      sent().every(
        ({ packet }) => packet?.kind === "announce" && !packet.extended,
      ),
    ).toBe(true);
  });
  it("retains unknown devices, bounds invitations and respects local support", async () => {
    vi.stubGlobal("AudioWorkletNode", undefined);
    await start(Array.from({ length: 80 }, (_, i) => String(i)));
    expect(openVoiceFanout).not.toHaveBeenCalled();
    expect(sent()).toHaveLength(64);
    stopGroupVoice(true);
    vi.stubGlobal("RTCPeerConnection", undefined);
    vi.stubGlobal("AudioWorkletNode", class {});
    await start(["a"]);
    expect(lastPacket("a", "announce")?.extended).toBe(true);
    expect(vi.mocked(openVoiceFanout).mock.calls[0][6]?.requireCandidate).toBe(
      false,
    );
  });
  it("reuses capture when startup fails and announces only mesh", async () => {
    vi.mocked(openVoiceFanout).mockRejectedValueOnce(Error("worklet failed"));
    await start();
    expect(navigator.mediaDevices.getUserMedia).toHaveBeenCalledOnce();
    expect(track.stop).not.toHaveBeenCalled();
    expect(sent()).toHaveLength(4);
    expect(
      sent().every(
        ({ packet }) => packet?.kind === "announce" && !packet.extended,
      ),
    ).toBe(true);
    expect(useGroupVoice.getState()).toMatchObject({
      extended: false,
      error: null,
    });
  });
  it("never silently downgrades manual starts or incoming rooms", async () => {
    vi.mocked(openVoiceFanout).mockRejectedValue(Error("failed"));
    await startGroupVoice("g", "local", "owner", peers, "distributed");
    await joinGroupVoice({ ...invite(), extended: true }, "local", "owner");
    expect(sent()).toEqual([
      {
        to: "host",
        packet: expect.objectContaining({ kind: "leave", extended: true }),
      },
    ]);
    expect(track.stop).toHaveBeenCalledTimes(2);
    expect(useGroupVoice.getState().active).toBeNull();
  });
  it("does not revive a retired call when distributed startup rejects", async () => {
    let reject!: (e: Error) => void;
    vi.mocked(openVoiceFanout).mockReturnValueOnce(
      new Promise((_, fail) => {
        reject = fail;
      }),
    );
    const pending = start();
    await flush();
    stopGroupVoice();
    reject(Error("late"));
    await pending;
    expect(sent()).toEqual([]);
    expect(track.stop).toHaveBeenCalledOnce();
  });
  it("reports missing local support only on a compatible join", async () => {
    vi.stubGlobal("AudioWorkletNode", undefined);
    await joinGroupVoice(invite(), "local", "owner");
    expect(lastPacket("host", "join")).toMatchObject({
      supportsDistributed: false,
    });
  });
  it.each([
    [false, false],
    [true, true],
    [undefined, true],
    ["false", true],
  ])(
    "uses only an admitted client's explicit incompatibility (%s)",
    async (hint, large) => {
      await startGroupVoice("g", "local", "owner", peers, "mesh");
      const meeting = lastPacket("a", "announce")!.meeting;
      membership.set("outsider", null);
      signal("outsider", "join", { supportsDistributed: false }, meeting);
      signal("a", "join", { supportsDistributed: hint }, meeting);
      await flush();
      stopGroupVoice(true);
      await start();
      expect(useGroupVoice.getState().extended).toBe(large);
    },
  );
  async function admitted() {
    await start();
    const meeting = lastPacket("a", "announce")!.meeting;
    expect(lastPacket("a", "announce")?.extended).toBe(true);
    signal("a", "join", { protocol: "group-voice-3" }, meeting);
    await flush();
    return vi.mocked(openVoiceFanout).mock.calls[0];
  }
  it("keeps capacity after five participants even when audio stalls", async () => {
    const call = await admitted();
    const meeting = lastPacket("a", "announce")!.meeting;
    for (let i = 1; i < peers.length; i++) {
      signal(peers[i], "join", { protocol: "group-voice-3" }, meeting);
      await flush();
      for (const id of peers.slice(0, i))
        signal(
          id,
          "ready",
          { protocol: "group-voice-3", revision: i + 1 },
          meeting,
        );
      await flush();
    }
    expect(lastPacket("d", "roster")).toMatchObject({
      devices: ["local", ...peers],
    });
    call[4](true);
    call[4](false);
    call[6]!.congested();
    stopGroupVoice(true);
    await start();
    expect(useGroupVoice.getState().extended).toBe(true);
  });

  it("ignores a join directed to a non-host", async () => {
    await joinGroupVoice(invite(), "local", "owner");
    signal("a", "join", { supportsDistributed: false });
    await flush();
    expect(lastPacket("a", "roster")).toBeUndefined();
  });

  it.each(["leave", "stop"])(
    "discards pending admission on %s during roster delivery",
    async (action) => {
      await startGroupVoice("g", "local", "owner", peers, "mesh");
      const meeting = lastPacket("a", "announce")!.meeting;
      let finish!: () => void;
      const pending = new Promise<void>((resolve) => {
        finish = resolve;
      });
      relayBackend((command, args) =>
        command === "send_call_signal" &&
        parseGroupVoice(String(args.payload))?.kind === "roster"
          ? pending
          : undefined,
      );
      signal("a", "join", { supportsDistributed: false }, meeting);
      await flush();
      expect(lastPacket("a", "roster")).toBeDefined();
      if (action === "stop") stopGroupVoice();
      else signal("a", "leave", {}, meeting);
      await flush();
      finish();
      await flush();
      expect(vi.getTimerCount()).toBe(0);
      stopGroupVoice(true);
      await start();
      expect(useGroupVoice.getState().extended).toBe(true);
    },
  );

  it.each(["small", "stalled", "congested"])(
    "tries mesh once after a %s distributed meeting without switching live",
    async (reason) => {
      const call = await admitted();
      if (reason !== "stalled") call[4](true);
      if (reason === "congested") call[6]!.congested();
      else vi.advanceTimersByTime(30_000);
      expect(useGroupVoice.getState().extended).toBe(true);
      stopGroupVoice(true);
      await start([...peers].reverse());
      expect(useGroupVoice.getState().extended).toBe(false);
      stopGroupVoice(true);
      await start();
      expect(useGroupVoice.getState().extended).toBe(true);
    },
  );
  it.each(["expired", "changed", "locked", "override", "recovered"])(
    "ignores an inapplicable congestion hint (%s)",
    async (reason) => {
      const call = await admitted();
      call[4](true);
      call[6]!.congested();
      if (reason === "recovered") vi.advanceTimersByTime(21_000);
      stopGroupVoice(true);
      if (reason === "locked") stopGroupVoice();
      if (reason === "expired") vi.advanceTimersByTime(600_000);
      await startGroupVoice(
        "g",
        "local",
        "owner",
        reason === "changed" ? [...peers, "e"] : peers,
        reason === "override" ? "distributed" : "auto",
      );
      expect(useGroupVoice.getState().extended).toBe(true);
    },
  );
});
