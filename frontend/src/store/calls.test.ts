import { describe, it, expect, vi, beforeEach, afterEach } from "vitest";

// Capture outbound signaling: `calls.signal` → invoke("send_call_signal", {target, payload}).
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { useChat } from "./chat";
import { acceptedCallHistory } from "./directCallHistory";
import { observeCallPeerRoster, useCalls } from "./calls";
import { useCallWhiteboard, WHITEBOARD_CHANNEL } from "./callWhiteboard";
import { applyChatCallSignal, stopChatCalls } from "./chatRuntimeEffects";
import { useSettings } from "./settings";
import { useAuth } from "./auth";

// --- Minimal WebRTC + media stubs (test env is "node", so no DOM/WebRTC). ---

/** A no-op RTCPeerConnection whose ICE gathering is already "complete" (so the non-trickle
 * wait resolves at once) and whose localDescription is a fixed SDP. */
const COMPLETE_SDP =
  "v=0\r\na=candidate:1 1 udp 2130706431 127.0.0.1 49152 typ host\r\n";

class FakePc extends EventTarget {
  iceGatheringState = "complete";
  connectionState = "new";
  localDescription = { sdp: COMPLETE_SDP };
  ontrack: ((e: unknown) => void) | null = null;
  onconnectionstatechange: (() => void) | null = null;
  addTrack() {}
  addTransceiver() {}
  getTransceivers(): { sender: unknown; currentDirection: string }[] {
    return [];
  }
  async createOffer() {
    return { type: "offer", sdp: "OFFER" };
  }
  async createAnswer() {
    return { type: "answer", sdp: "ANSWER" };
  }
  setLocalDescription = vi.fn(async () => {});
  setRemoteDescription = vi.fn(async () => {});
  close() {}
}

const fakeTrack = () => ({ stop() {}, enabled: true });
/** A capture stream that only has a video track when video was requested. */
const fakeStream = (video: boolean) => ({
  getTracks: () => (video ? [fakeTrack(), fakeTrack()] : [fakeTrack()]),
  getVideoTracks: () => (video ? [fakeTrack()] : []),
  getAudioTracks: () => [fakeTrack()],
});

const offer = (from: string, callId: string, video = true, name = "Bob") => ({
  from,
  payload: JSON.stringify({ callId, kind: "offer", sdp: "X", name, video }),
});

/** Flush pending microtasks (e.g. a setRemoteDescription().then(...)). */
const flush = () => new Promise((r) => setTimeout(r, 0));

let getUserMedia: ReturnType<typeof vi.fn>;

beforeEach(() => {
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  invoke.mockReset();
  invoke.mockResolvedValue(undefined);
  vi.stubGlobal(
    "RTCPeerConnection",
    FakePc as unknown as typeof RTCPeerConnection,
  );
  getUserMedia = vi
    .fn()
    .mockImplementation((c: { video?: boolean }) =>
      Promise.resolve(fakeStream(!!c?.video)),
    );
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia } });
  useSettings.setState({ callsEnabled: true }); // feature on for most tests; gate tested below
  useCalls.getState().teardown();
});

afterEach(() => {
  useCalls.getState().teardown();
  vi.unstubAllGlobals();
});

it("uses the site ICE configuration for the actual peer connection", async () => {
  const servers = [
    {
      urls: ["turn:office:3478"],
      username: "test-device",
      credential: "test-grant",
    },
  ];
  invoke.mockImplementation(async (command) =>
    command === "call_ice_servers" ? servers : undefined,
  );
  const options: RTCConfiguration[] = [];
  vi.stubGlobal(
    "RTCPeerConnection",
    class extends FakePc {
      constructor(config: RTCConfiguration) {
        super();
        options.push(config);
      }
    },
  );
  await useCalls
    .getState()
    .startCall({ accountId: "bob", name: "Bob", deviceIds: ["bob"] }, false);
  expect(options).toEqual([{ iceServers: servers }]);
});

it("rings the currently reachable devices after native offer preparation", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  invoke.mockImplementation((command) =>
    command === "call_ice_servers" ? gate : Promise.resolve(),
  );
  let devices = ["old"];
  const starting = useCalls
    .getState()
    .startCall(
      { accountId: "bob", name: "Bob", deviceIds: devices },
      false,
      () => devices,
    );
  await flush();
  devices = ["mac", "windows"];
  release();
  await starting;
  const offers = invoke.mock.calls
    .filter(([command]) => command === "send_call_signal")
    .map(([, args]) => args as { target: string; payload: string });
  expect(offers.map((o) => o.target)).toEqual(devices);
  expect(offers.every((o) => JSON.parse(o.payload).selectBeforeMedia)).toBe(
    true,
  );
});

it("cancelling while site credentials are pending releases capture and suppresses the offer", async () => {
  let resolve!: (servers: RTCIceServer[]) => void;
  invoke.mockImplementation((command) =>
    command === "call_ice_servers"
      ? new Promise<RTCIceServer[]>((done) => {
          resolve = done;
        })
      : Promise.resolve(),
  );
  const stop = vi.fn();
  getUserMedia.mockResolvedValue({
    getTracks: () => [{ stop }],
    getVideoTracks: () => [],
  });
  const starting = useCalls
    .getState()
    .startCall({ accountId: "bob", name: "Bob", deviceIds: ["bob"] }, false);
  await flush();
  useCalls.getState().hangup();
  resolve([]);
  await starting;
  expect(stop).toHaveBeenCalledOnce();
  expect(useCalls.getState().phase).toBe("idle");
  expect(
    invoke.mock.calls.some(([command]) => command === "send_call_signal"),
  ).toBe(false);
});

describe("onSignal — incoming offer", () => {
  it("ignores a repeated offer and a late offer after cancellation", () => {
    const incoming = offer("bob", "reordered");
    useCalls.getState().onSignal(incoming);
    useCalls.getState().onSignal(incoming);
    expect(invoke).not.toHaveBeenCalledWith(
      "send_call_signal",
      expect.anything(),
    );
    const cancel = (id: string) => ({
      from: "bob",
      payload: JSON.stringify({ callId: id, kind: "bye", reason: "hangup" }),
    });
    useCalls.getState().onSignal(cancel("reordered"));
    useCalls.getState().onSignal(incoming);
    expect(useCalls.getState().phase).toBe("idle");
    useCalls.getState().onSignal(cancel("cancel-first"));
    useCalls.getState().onSignal(offer("bob", "cancel-first"));
    expect(useCalls.getState().phase).toBe("idle");
    useCalls.getState().onSignal(offer("carol", "cancel-first"));
    expect(useCalls.getState().peerId).toBe("carol");
  });

  it("acknowledges ringing only for an admitted offer requesting it", () => {
    const incoming = offer("bob", "ring");
    incoming.payload = JSON.stringify({
      ...JSON.parse(incoming.payload),
      acknowledgeRing: true,
    });
    useCalls.getState().onSignal(incoming);
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "bob",
      payload: JSON.stringify({ callId: "ring", kind: "ringing" }),
    });
  });

  it("keeps group-protocol payloads out of the personal call receiver", () => {
    useCalls.getState().onSignal({
      from: "bob",
      payload: JSON.stringify({
        protocol: "group-voice-1",
        group: "a".repeat(64),
        kind: "offer",
        callId: "unexpected",
        sdp: "offer",
        name: "Bob",
        video: false,
      }),
    });
    expect(useCalls.getState().phase).toBe("idle");
  });

  it("a cancelled accept's late media failure cannot end a newer incoming call", async () => {
    let rejectMedia!: (error: unknown) => void;
    getUserMedia.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectMedia = reject;
        }),
    );
    getUserMedia.mockRejectedValueOnce(new Error("old mic failed"));
    useCalls.getState().onSignal(offer("bob", "old"));
    const pending = useCalls.getState().accept();
    useCalls.getState().teardown();
    useCalls.getState().onSignal(offer("carol", "new"));

    rejectMedia(new Error("old camera failed"));
    await pending;

    expect(useCalls.getState()).toMatchObject({
      phase: "incoming",
      callId: "new",
      peerId: "carol",
      error: null,
    });
  });

  it("rings: phase=incoming, peer bound to the AUTHENTICATED from (not a payload field)", () => {
    // The payload self-asserts a different sender; the store must use the event `from`.
    useCalls.getState().onSignal({
      from: "bob-device",
      payload: JSON.stringify({
        callId: "c1",
        kind: "offer",
        sdp: "X",
        name: "Bob",
        video: true,
        from: "mallory",
      }),
    });
    const s = useCalls.getState();
    expect(s.phase).toBe("incoming");
    expect(s.peerId).toBe("bob-device");
    expect(s.peerName).toBe("Bob");
    expect(s.callId).toBe("c1");
  });

  it("ignores a malformed payload without throwing", () => {
    expect(() =>
      useCalls.getState().onSignal({ from: "bob", payload: "not json" }),
    ).not.toThrow();
    expect(useCalls.getState().phase).toBe("idle");
  });

  it("ignores valid JSON that is not a call signal", () => {
    for (const payload of [
      "null",
      "[]",
      "{}",
      '{"kind":"offer","callId":"c1","sdp":42,"video":true}',
      '{"kind":"offer","callId":"","sdp":"X","video":true}',
      '{"kind":"answer","callId":"c1","sdp":42}',
      '{"kind":"bye","callId":"c1","reason":"unknown"}',
      '{"kind":"ping","callId":"c1"}',
    ]) {
      expect(() =>
        useCalls.getState().onSignal({ from: "bob", payload }),
      ).not.toThrow();
      expect(useCalls.getState().phase).toBe("idle");
    }
  });

  it("accepts every defined bye reason without interpreting an idle call", () => {
    for (const reason of ["hangup", "decline", "busy", "failed"]) {
      useCalls.getState().onSignal({
        from: "bob",
        payload: JSON.stringify({ callId: "c1", kind: "bye", reason }),
      });
      expect(useCalls.getState().phase).toBe("idle");
    }
  });

  it.each([true, false])(
    "reports disabled calling without ringing (video=%s)",
    (video) => {
      useSettings.setState({ callsEnabled: false });
      useCalls.getState().onSignal(offer("bob", "c1", video));
      expect(useCalls.getState().phase).toBe("idle");
      expect(invoke).toHaveBeenCalledWith("send_call_signal", {
        target: "bob",
        payload: JSON.stringify({
          callId: "c1",
          kind: "bye",
          reason: "failed",
          callsDisabled: true,
        }),
      });
    },
  );
});

describe("onSignal — busy", () => {
  it("replies bye/busy to a second caller and keeps the active call", () => {
    useCalls.getState().onSignal(offer("bob", "c1"));
    expect(useCalls.getState().phase).toBe("incoming");
    invoke.mockClear();

    useCalls.getState().onSignal(offer("carol", "c2"));

    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "carol",
      payload: JSON.stringify({ callId: "c2", kind: "bye", reason: "busy" }),
    });
    // The original call is untouched.
    expect(useCalls.getState().peerId).toBe("bob");
    expect(useCalls.getState().phase).toBe("incoming");
  });
});

describe("onSignal — bye routing is scoped to the current call", () => {
  it("a bye from the peer ends the ringing call (decline surfaces a reason)", () => {
    useCalls.getState().onSignal(offer("bob", "c1"));
    useCalls.getState().onSignal({
      from: "bob",
      payload: JSON.stringify({ callId: "c1", kind: "bye", reason: "decline" }),
    });
    const s = useCalls.getState();
    expect(s.phase).toBe("idle");
    expect(s.endedReason).toBe("decline");
  });

  it("ignores a bye for a DIFFERENT call id", () => {
    useCalls.getState().onSignal(offer("bob", "c1"));
    useCalls.getState().onSignal({
      from: "bob",
      payload: JSON.stringify({
        callId: "OTHER",
        kind: "bye",
        reason: "hangup",
      }),
    });
    expect(useCalls.getState().phase).toBe("incoming");
  });

  it("ignores a bye from a DIFFERENT peer", () => {
    useCalls.getState().onSignal(offer("bob", "c1"));
    useCalls.getState().onSignal({
      from: "mallory",
      payload: JSON.stringify({ callId: "c1", kind: "bye", reason: "hangup" }),
    });
    expect(useCalls.getState().phase).toBe("incoming");
  });
});

describe("call lifetime", () => {
  it("a cancelled answer cannot arm a timer against a newer call", async () => {
    let finishSignal!: () => void;
    const pendingSignal = new Promise<void>((resolve) => {
      finishSignal = resolve;
    });
    invoke.mockImplementation((command) =>
      command === "send_call_signal" ? pendingSignal : Promise.resolve(),
    );
    useCalls.getState().onSignal(offer("bob", "old"));
    const pending = useCalls.getState().accept();
    await vi.waitFor(() =>
      expect(invoke).toHaveBeenCalledWith(
        "send_call_signal",
        expect.anything(),
      ),
    );
    useCalls.getState().teardown();
    useCalls.getState().onSignal(offer("carol", "new"));

    vi.useFakeTimers();
    try {
      finishSignal();
      await pending;
      expect(vi.getTimerCount()).toBe(0);
      expect(useCalls.getState()).toMatchObject({
        phase: "incoming",
        callId: "new",
        peerId: "carol",
      });
    } finally {
      vi.useRealTimers();
    }
  });

  it("an incoming call's own media failure ends that call", async () => {
    getUserMedia.mockRejectedValue(new Error("microphone unavailable"));
    useCalls.getState().onSignal(offer("bob", "current"));

    await useCalls.getState().accept();

    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      callId: null,
      endedReason: "failed",
      error: "microphone unavailable",
    });
  });

  it("a late answer completion cannot put a newer call into connecting", async () => {
    let finishAnswer!: () => void;
    class DeferredPc extends FakePc {
      setRemoteDescription = vi.fn(
        () =>
          new Promise<void>((resolve) => {
            finishAnswer = resolve;
          }),
      );
    }
    vi.stubGlobal(
      "RTCPeerConnection",
      DeferredPc as unknown as typeof RTCPeerConnection,
    );
    await useCalls.getState().startCall(
      {
        name: "Bob",
        accountId: "bob",
        deviceIds: ["bob-device"],
      },
      false,
    );
    const oldId = useCalls.getState().callId!;
    useCalls.getState().onSignal({
      from: "bob-device",
      payload: JSON.stringify({ callId: oldId, kind: "answer", sdp: "ANSWER" }),
    });
    useCalls.getState().teardown();
    useCalls.getState().onSignal(offer("carol", "new"));

    finishAnswer();
    await flush();

    expect(useCalls.getState()).toMatchObject({
      phase: "incoming",
      callId: "new",
      peerId: "carol",
    });
  });

  it.each([false, true])(
    "a late answer rejection cannot end a newer incoming call (reuse id: %s)",
    async (reuseId) => {
      let rejectAnswer!: (error: unknown) => void;
      class RejectingPc extends FakePc {
        setRemoteDescription = vi.fn(
          () =>
            new Promise<void>((_, reject) => {
              rejectAnswer = reject;
            }),
        );
      }
      vi.stubGlobal(
        "RTCPeerConnection",
        RejectingPc as unknown as typeof RTCPeerConnection,
      );
      await useCalls.getState().startCall(
        {
          name: "Bob",
          accountId: "bob",
          deviceIds: ["bob-device"],
        },
        false,
      );
      const oldId = useCalls.getState().callId!;
      useCalls.getState().onSignal({
        from: "bob-device",
        payload: JSON.stringify({ callId: oldId, kind: "answer", sdp: "BAD" }),
      });
      useCalls.getState().teardown();
      const nextId = reuseId ? oldId : "new";
      useCalls.getState().onSignal(offer("carol", nextId));

      rejectAnswer(new Error("old answer rejected"));
      await flush();

      expect(useCalls.getState()).toMatchObject({
        phase: "incoming",
        callId: nextId,
        peerId: "carol",
        error: null,
      });
    },
  );

  it("a current answer rejection ends the failed call", async () => {
    class RejectingPc extends FakePc {
      setRemoteDescription = vi.fn(async () => {
        throw new Error("invalid answer");
      });
    }
    vi.stubGlobal(
      "RTCPeerConnection",
      RejectingPc as unknown as typeof RTCPeerConnection,
    );
    await useCalls.getState().startCall(
      {
        name: "Bob",
        accountId: "bob",
        deviceIds: ["bob-device"],
      },
      false,
    );
    const callId = useCalls.getState().callId!;

    useCalls.getState().onSignal({
      from: "bob-device",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "BAD" }),
    });
    await flush();

    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      callId: null,
      endedReason: "failed",
    });
  });
});

describe("local actions send the right signal", () => {
  it("decline() sends bye/decline to the caller and resets", () => {
    useCalls.getState().onSignal(offer("bob", "c1"));
    invoke.mockClear();
    useCalls.getState().decline();
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "bob",
      payload: JSON.stringify({ callId: "c1", kind: "bye", reason: "decline" }),
    });
    expect(useCalls.getState().phase).toBe("idle");
  });
});

describe("outgoing call (engine happy path)", () => {
  it("a login switch during a pending grant stops media and sends no offer", async () => {
    let resolveGrant!: () => void;
    const grant = new Promise<void>((resolve) => {
      resolveGrant = resolve;
    });
    invoke.mockImplementation((command) =>
      command === "initiate_privacy_contact"
        ? grant
        : Promise.resolve(undefined),
    );
    const stop = vi.fn();
    getUserMedia.mockResolvedValueOnce({
      getTracks: () => [{ stop, enabled: true }],
      getVideoTracks: () => [],
      getAudioTracks: () => [],
    });
    const call = useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "b".repeat(32), deviceIds: ["bob"] },
        false,
      );
    await flush();
    expect(invoke).toHaveBeenCalledWith("initiate_privacy_contact", {
      forCall: true,
      owner: "alice",
      account: "b".repeat(32),
    });
    useAuth.setState({
      user: { id: "carol", username: "carol", display_name: "Carol" },
    });
    resolveGrant();
    await call;
    expect(
      invoke.mock.calls.some(([command]) => command === "send_call_signal"),
    ).toBe(false);
    expect(useCalls.getState().phase).toBe("idle");
    expect(stop).toHaveBeenCalledOnce();
  });

  it("a login switch while opening media neither grants permission nor sends an offer", async () => {
    const stop = vi.fn();
    const stream = {
      getTracks: () => [{ stop, enabled: true }],
      getVideoTracks: () => [],
      getAudioTracks: () => [],
    };
    let resolveMedia!: (value: typeof stream) => void;
    getUserMedia.mockReturnValueOnce(
      new Promise<typeof stream>((resolve) => {
        resolveMedia = resolve;
      }),
    );
    const call = useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "b".repeat(32), deviceIds: ["bob"] },
        false,
      );
    await flush();
    useAuth.setState({
      user: { id: "carol", username: "carol", display_name: "Carol" },
    });
    resolveMedia(stream);
    await call;
    expect(invoke).not.toHaveBeenCalled();
    expect(useCalls.getState().phase).toBe("idle");
    expect(stop).toHaveBeenCalledOnce();
  });

  it("a cancelled call's late permission failure cannot end a newer call", async () => {
    let rejectGrant!: (reason: Error) => void;
    const pending = new Promise((_, reject) => {
      rejectGrant = reject;
    });
    invoke.mockImplementation((command, args) =>
      command === "initiate_privacy_contact" && args.account === "b".repeat(32)
        ? pending
        : Promise.resolve(undefined),
    );
    const first = useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "b".repeat(32), deviceIds: ["bob"] },
        false,
      );
    await flush();
    expect(invoke).toHaveBeenCalledWith("initiate_privacy_contact", {
      forCall: true,
      owner: "alice",
      account: "b".repeat(32),
    });
    useCalls.getState().hangup();
    const stop = vi.fn();
    getUserMedia.mockResolvedValueOnce({
      getTracks: () => [{ stop, enabled: true }],
      getVideoTracks: () => [],
      getAudioTracks: () => [],
    });
    await useCalls
      .getState()
      .startCall(
        { name: "Carol", accountId: "c".repeat(32), deviceIds: ["carol"] },
        false,
      );
    const secondId = useCalls.getState().callId;
    rejectGrant(new Error("late disk error"));
    await first;
    expect(useCalls.getState().callId).toBe(secondId);
    expect(useCalls.getState().phase).toBe("outgoing");
    expect(useCalls.getState().error).toBeNull();
    expect(stop).not.toHaveBeenCalled();
  });
  it("grants reply permission for an explicit outgoing call before sending any signal", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "b".repeat(32), deviceIds: ["bob"] },
        true,
      );
    expect(invoke).toHaveBeenCalledWith("initiate_privacy_contact", {
      forCall: true,
      owner: "alice",
      account: "b".repeat(32),
    });
    const grant = invoke.mock.calls.findIndex(
      (c) => c[0] === "initiate_privacy_contact",
    );
    const signal = invoke.mock.calls.findIndex(
      (c) => c[0] === "send_call_signal",
    );
    expect(grant).toBeGreaterThanOrEqual(0);
    expect(signal).toBeGreaterThan(grant);
  });
  it("does not disclose an offer if the durable permission grant fails", async () => {
    invoke.mockImplementation(async (command) => {
      if (command === "initiate_privacy_contact") throw new Error("disk full");
    });
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "b".repeat(32), deviceIds: ["bob"] },
        true,
      );
    expect(invoke.mock.calls.some((c) => c[0] === "send_call_signal")).toBe(
      false,
    );
    expect(useCalls.getState().phase).toBe("idle");
  });
  it("startCall captures media, sends an offer, and goes outgoing", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    const s = useCalls.getState();
    expect(s.phase).toBe("outgoing");
    expect(s.peerId).toBe("bob");
    const call = invoke.mock.calls.find((c) => c[0] === "send_call_signal");
    expect(call).toBeTruthy();
    const arg = call![1] as { target: string; payload: string };
    expect(arg.target).toBe("bob");
    const msg = JSON.parse(arg.payload);
    expect(msg.kind).toBe("offer");
    expect(msg.sdp).toBe(COMPLETE_SDP);
  });

  it("ends the call as failed if the offer can't be delivered to any device", async () => {
    invoke.mockRejectedValue(new Error("unknown peer")); // send_call_signal rejects
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    // No swallowed failure: the caller is told at once rather than waiting out the timeout.
    expect(useCalls.getState().phase).toBe("idle");
    expect(useCalls.getState().endedReason).toBe("failed");
  });

  it("an answer FROM THE PEER for THIS call advances to connecting", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    const callId = useCalls.getState().callId!;
    useCalls.getState().onSignal({
      from: "bob",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "ANSWER" }),
    });
    await flush();
    expect(useCalls.getState().phase).toBe("connecting");
  });

  it("an answer from a DIFFERENT peer is ignored (no media hijack)", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    const callId = useCalls.getState().callId!;
    useCalls.getState().onSignal({
      from: "mallory",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "EVIL" }),
    });
    await flush();
    expect(useCalls.getState().phase).toBe("outgoing");
  });

  it("if the call is torn down during getUserMedia, the camera is released and no offer is sent", async () => {
    let stopped = 0;
    const trk = () => ({ stop: () => stopped++, enabled: true });
    const t1 = trk();
    const t2 = trk();
    const heldStream = {
      getTracks: () => [t1, t2],
      getVideoTracks: () => [t1],
      getAudioTracks: () => [t2],
    };
    let release!: (s: unknown) => void;
    getUserMedia.mockImplementationOnce(
      () => new Promise((r) => (release = r)),
    );
    const pending = useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    useCalls.getState().hangup(); // user bails while the camera is opening
    release(heldStream); // getUserMedia now resolves
    await pending;
    expect(useCalls.getState().phase).toBe("idle");
    expect(stopped).toBe(2); // both tracks stopped — camera/mic released, not leaked
    const offerSent = invoke.mock.calls.some((c) => {
      try {
        return (
          JSON.parse((c[1] as { payload: string }).payload).kind === "offer"
        );
      } catch {
        return false;
      }
    });
    expect(offerSent).toBe(false); // never dialed the abandoned peer
  });

  it("startCall is a no-op while a call is already active", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    const callId = useCalls.getState().callId;
    await useCalls
      .getState()
      .startCall(
        { name: "Carol", accountId: "carol-acct", deviceIds: ["carol"] },
        true,
      );
    expect(useCalls.getState().peerId).toBe("bob");
    expect(useCalls.getState().callId).toBe(callId);
  });
});

describe("voice vs video are distinct call kinds", () => {
  it("a voice call captures audio-only and advertises video:false in the offer", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        false,
      );
    expect(getUserMedia).toHaveBeenCalledWith({ audio: true, video: false });
    expect(useCalls.getState().hasVideo).toBe(false);
    const call = invoke.mock.calls.find((c) => c[0] === "send_call_signal")!;
    const msg = JSON.parse((call[1] as { payload: string }).payload);
    expect(msg.video).toBe(false);
  });

  it("a video call captures video and advertises video:true", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob-acct", deviceIds: ["bob"] },
        true,
      );
    expect(getUserMedia).toHaveBeenCalledWith({ audio: true, video: true });
    expect(useCalls.getState().hasVideo).toBe(true);
  });

  it("the callee MIRRORS the caller's kind (a voice offer is accepted audio-only)", async () => {
    useCalls.getState().onSignal(offer("bob", "c1", false)); // voice offer
    await useCalls.getState().accept();
    await flush();
    expect(getUserMedia).toHaveBeenCalledWith({ audio: true, video: false });
    expect(useCalls.getState().hasVideo).toBe(false);
  });
});

const signals = (kind: string) =>
  invoke.mock.calls.filter(
    ([command, args]) =>
      command === "send_call_signal" && JSON.parse(args.payload).kind === kind,
  );
describe("multi-device fan-out", () => {
  const target = {
    name: "Bob",
    accountId: "bob-acct",
    deviceIds: ["d1", "d2"],
  };

  it("takes the incoming avatar identity from the authenticated device mapping", () => {
    const event = offer("d1", "incoming-avatar");
    const payload = JSON.stringify({
      ...JSON.parse(event.payload),
      accountId: "pretender",
    });
    useCalls.getState().onSignal({ ...event, payload }, target.accountId);
    expect(useCalls.getState().peerAccountId).toBe(target.accountId);
    useCalls.getState().teardown();
    expect(useCalls.getState().peerAccountId).toBeNull();
    useCalls.getState().onSignal(offer("unknown", "next-call"));
    expect(useCalls.getState().peerAccountId).toBeNull();
    const linked = {
      user_id: "unknown",
      account_id: "late",
      name: "Bob",
      addr: "",
      post_office: false,
    };
    observeCallPeerRoster([linked]);
    expect(useCalls.getState().peerAccountId).toBe("late");
    observeCallPeerRoster([{ ...linked, account_id: "changed" }]);
    expect(useCalls.getState().peerAccountId).toBe("late");
  });

  it("delivers a live invitation to a sibling discovered while the original device is ringing", async () => {
    let devices = ["windows"];
    const offers = () =>
      invoke.mock.calls
        .filter(
          ([command, args]) =>
            command === "send_call_signal" &&
            JSON.parse(args.payload).kind === "offer",
        )
        .map(([, args]) => args.target);
    await useCalls
      .getState()
      .startCall({ ...target, deviceIds: devices }, false, () => devices);
    const callId = useCalls.getState().callId!;
    devices = ["windows", "mac"];
    observeCallPeerRoster([]);
    observeCallPeerRoster([]);
    expect(offers()).toEqual(["windows", "mac"]);
    useCalls.getState().onSignal({
      from: "mac",
      payload: JSON.stringify({ kind: "ringing", callId, pickup: "request" }),
    });
    devices.push("later");
    observeCallPeerRoster([]);
    expect(offers()).toEqual(["windows", "mac"]);
    expect(useCalls.getState().peerId).toBe("mac");
  });

  it("retries only unacknowledged offers once after a directory renewal", async () => {
    vi.useFakeTimers();
    try {
      const devices = ["ringing", "renewing", "declined"];
      let first = true;
      invoke.mockImplementation(async (command, args) => {
        if (
          command === "send_call_signal" &&
          args.target === "renewing" &&
          first
        ) {
          first = false;
          throw { kind: "relay-unreachable", message: "lease unavailable" };
        }
      });
      await useCalls
        .getState()
        .startCall({ ...target, deviceIds: devices }, false, () => devices);
      const callId = useCalls.getState().callId!;
      const signal = (from: string, fields: object) =>
        useCalls
          .getState()
          .onSignal({ from, payload: JSON.stringify({ callId, ...fields }) });
      signal("ringing", { kind: "ringing" });
      signal("declined", { kind: "bye", reason: "decline" });
      await vi.advanceTimersByTimeAsync(13_000);
      const offers = invoke.mock.calls
        .filter(
          ([cmd, args]) =>
            cmd === "send_call_signal" &&
            JSON.parse(args.payload).kind === "offer",
        )
        .map(([, args]) => args.target);
      expect(offers).toEqual([...devices, "renewing"]);
      expect(useCalls.getState().phase).toBe("outgoing");
    } finally {
      useCalls.getState().teardown();
      vi.useRealTimers();
    }
  });

  it.each([false, true])(
    "limits initial invitations to 64 distinct devices (live roster: %s)",
    async (live) => {
      const unique = Array.from({ length: 70 }, (_, i) => `device-${i}`);
      const devices = [unique[0], ...unique];
      await useCalls
        .getState()
        .startCall(
          { ...target, deviceIds: devices },
          false,
          live ? () => devices : undefined,
        );
      observeCallPeerRoster([]);
      expect(signals("offer").map(([, args]) => args.target)).toEqual(
        unique.slice(0, 64),
      );
    },
  );

  it("does not open capture or grant contact permission without a reachable device", async () => {
    await useCalls.getState().startCall({ ...target, deviceIds: [] }, false);
    expect(useCalls.getState().phase).toBe("idle");
    expect(getUserMedia).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("uses the same device budget for later roster updates", async () => {
    const devices = Array.from({ length: 63 }, (_, i) => `device-${i}`);
    await useCalls
      .getState()
      .startCall({ ...target, deviceIds: devices }, false, () => devices);
    devices.push("new-device", "over-budget");
    observeCallPeerRoster([]);
    expect(signals("offer").map(([, args]) => args.target)).toEqual(
      devices.slice(0, 64),
    );
  });

  it("releases capture without sending an offer when the account loses its last route during preparation", async () => {
    await useCalls.getState().startCall(target, false, () => []);
    expect(signals("offer")).toHaveLength(0);
    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      localStream: null,
      endedReason: "failed",
    });
  });

  it("does not redial a departed device when its directory lease is renewed", async () => {
    vi.useFakeTimers();
    try {
      let devices = ["d1"];
      await useCalls
        .getState()
        .startCall({ ...target, deviceIds: devices }, false, () => devices);
      devices = [];
      await vi.advanceTimersByTimeAsync(6_000);
      expect(signals("offer")).toHaveLength(1);
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        localStream: null,
        endedReason: "failed",
      });
    } finally {
      useCalls.getState().teardown();
      vi.useRealTimers();
    }
  });

  it("rings EVERY device of the account", async () => {
    await useCalls.getState().startCall(target, true);
    const rung = invoke.mock.calls
      .filter((c) => c[0] === "send_call_signal")
      .map((c) => (c[1] as { target: string }).target);
    expect(rung).toContain("d1");
    expect(rung).toContain("d2");
    expect(useCalls.getState().phase).toBe("outgoing");
  });

  it("first device to answer wins and the others are cancelled", async () => {
    await useCalls.getState().startCall(target, true);
    const callId = useCalls.getState().callId!;
    invoke.mockClear();
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "ANSWER" }),
    });
    await flush();
    expect(useCalls.getState().phase).toBe("connecting");
    expect(useCalls.getState()).toMatchObject({
      peerId: "d2",
      peerAccountId: target.accountId,
    });
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "d1", // the losing device is told to stop ringing
      payload: JSON.stringify({
        callId,
        kind: "bye",
        reason: "hangup",
        answeredElsewhere: true,
      }),
    });
  });

  it("a decline from one device keeps ringing the rest; ends only when all are gone", async () => {
    await useCalls.getState().startCall(target, true);
    const callId = useCalls.getState().callId!;
    useCalls.getState().onSignal({
      from: "d1",
      payload: JSON.stringify({ callId, kind: "bye", reason: "decline" }),
    });
    expect(useCalls.getState().phase).toBe("outgoing"); // d2 still ringing
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "bye", reason: "busy" }),
    });
    expect(useCalls.getState().phase).toBe("idle"); // all devices gone
    expect(useCalls.getState().endedReason).toBe("decline");
  });

  it.each([
    ["disabled", "disabled", "disabled"],
    ["failed", "disabled", "disabled"],
    ["disabled", "busy", "busy"],
    ["decline", "disabled", "decline"],
  ])("combines %s and %s as %s", async (first, second, expected) => {
    await useCalls.getState().startCall(target, false);
    const callId = useCalls.getState().callId;
    function reply(from: string, outcome: string) {
      const result =
        outcome === "disabled"
          ? { reason: "failed", callsDisabled: true }
          : { reason: outcome };
      useCalls.getState().onSignal({
        from,
        payload: JSON.stringify({ callId, kind: "bye", ...result }),
      });
    }
    reply("d1", first);
    expect(useCalls.getState().phase).toBe("outgoing");
    reply("d2", second);
    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      endedReason: expected,
    });
  });

  it("lets another device answer a video call when calling is disabled on its sibling", async () => {
    await useCalls.getState().startCall(target, true);
    const callId = useCalls.getState().callId;
    useCalls.getState().onSignal({
      from: "d1",
      payload: JSON.stringify({
        callId,
        kind: "bye",
        reason: "failed",
        callsDisabled: true,
      }),
    });
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "ANSWER" }),
    });
    await flush();
    expect(useCalls.getState()).toMatchObject({
      phase: "connecting",
      peerId: "d2",
      endedReason: null,
    });
  });

  it("finishes immediately when the only reachable device declines", async () => {
    invoke.mockImplementation(async (command, args) => {
      if (command === "send_call_signal" && args.target === "d1")
        throw new Error("No live route");
    });
    await useCalls.getState().startCall(target, false);
    const callId = useCalls.getState().callId;
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "bye", reason: "decline" }),
    });
    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      endedReason: "decline",
    });
  });

  it("explains sibling pickup only for a cancellation by the original caller", () => {
    useCalls.getState().onSignal(offer("caller", "c"));
    const payload = JSON.stringify({
      callId: "c",
      kind: "bye",
      reason: "hangup",
      answeredElsewhere: true,
    });
    useCalls.getState().onSignal({ from: "stranger", payload });
    expect(useCalls.getState().phase).toBe("incoming");
    useCalls.getState().onSignal({ from: "caller", payload });
    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      endedReason: "answeredElsewhere",
    });
    expect(getUserMedia).not.toHaveBeenCalled();
  });

  it.each(["renewed", "cancelled"] as const)(
    "keeps the prepared answer scoped to its call when the relay is %s",
    async (outcome) => {
      vi.useFakeTimers();
      try {
        const answers: string[] = [];
        invoke.mockImplementation(async (cmd, args) => {
          if (
            cmd === "send_call_signal" &&
            JSON.parse(args.payload).kind === "answer"
          ) {
            answers.push(args.payload);
            if (answers.length === 1)
              throw { kind: "relay-unreachable", message: "lease unavailable" };
          }
        });
        useCalls.getState().onSignal(offer("caller", "renewal"));
        const accepting = useCalls.getState().accept();
        await vi.advanceTimersByTimeAsync(0);
        expect(answers).toHaveLength(1);
        if (outcome === "cancelled") useCalls.getState().hangup();
        await vi.advanceTimersByTimeAsync(6_000);
        await accepting;
        expect(answers).toEqual(
          outcome === "cancelled" ? [answers[0]] : [answers[0], answers[0]],
        );
        expect(getUserMedia).toHaveBeenCalledTimes(1);
        expect(useCalls.getState().phase).toBe(
          outcome === "cancelled" ? "idle" : "connecting",
        );
      } finally {
        vi.useRealTimers();
      }
    },
  );

  it("recovers a lost pickup request without capturing before the grant", async () => {
    vi.useFakeTimers();
    try {
      const mic = fakeTrack();
      getUserMedia.mockResolvedValueOnce({
        ...fakeStream(true),
        getTracks: () => [mic],
        getAudioTracks: () => [mic],
      });
      const invitation = offer("caller", "lost-request");
      invitation.payload = JSON.stringify({
        ...JSON.parse(invitation.payload),
        selectBeforeMedia: true,
      });
      useCalls.getState().onSignal(invitation);
      const accepting = useCalls.getState().accept();
      useCalls.getState().toggleMic();
      expect(useCalls.getState().micOn).toBe(false);
      await vi.advanceTimersByTimeAsync(6_000);
      expect(
        signals("ringing").filter(
          ([, args]) => JSON.parse(args.payload).pickup === "request",
        ),
      ).toHaveLength(2);
      expect(getUserMedia).not.toHaveBeenCalled();
      useCalls.getState().onSignal({
        from: "caller",
        payload: JSON.stringify({
          callId: "lost-request",
          kind: "ringing",
          pickup: "grant",
        }),
      });
      await accepting;
      expect(mic.enabled).toBe(false);
      await vi.advanceTimersByTimeAsync(6_000);
      expect(
        signals("ringing").filter(
          ([, args]) => JSON.parse(args.payload).pickup === "request",
        ),
      ).toHaveLength(2);
      expect(getUserMedia).toHaveBeenCalledTimes(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("bounds unanswered pickup retries and releases the call without opening capture", async () => {
    vi.useFakeTimers();
    try {
      const invitation = offer("caller", "unconfirmed");
      invitation.payload = JSON.stringify({
        ...JSON.parse(invitation.payload),
        selectBeforeMedia: true,
      });
      useCalls.getState().onSignal(invitation);
      const accepting = useCalls.getState().accept();
      await vi.advanceTimersByTimeAsync(60_000);
      await accepting;
      expect(signals("ringing")).toHaveLength(3);
      expect(useCalls.getState().phase).toBe("idle");
      expect(getUserMedia).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("repeats a lost grant only for the selected device", async () => {
    await useCalls.getState().startCall(target, false);
    const payload = JSON.stringify({
      callId: useCalls.getState().callId,
      kind: "ringing",
      pickup: "request",
    });
    for (const from of ["d1", "d2", "d1"])
      useCalls.getState().onSignal({ from, payload });
    expect(
      signals("ringing").filter(
        ([, args]) => JSON.parse(args.payload).pickup === "grant",
      ),
    ).toHaveLength(2);
    expect(useCalls.getState().peerId).toBe("d1");
    expect(signals("bye")).toHaveLength(1);
  });

  it("a cancelled pickup cannot capture after a delayed or unrelated grant", async () => {
    const callId = "pickup";
    const invitation = offer("caller", callId);
    invitation.payload = JSON.stringify({
      ...JSON.parse(invitation.payload),
      selectBeforeMedia: true,
    });
    useCalls.getState().onSignal(invitation);
    const pickup = useCalls.getState().accept();
    const grant = JSON.stringify({ callId, kind: "ringing", pickup: "grant" });
    useCalls.getState().onSignal({ from: "other", payload: grant });
    expect(getUserMedia).not.toHaveBeenCalled();
    useCalls.getState().onSignal({
      from: "caller",
      payload: JSON.stringify({
        callId,
        kind: "bye",
        reason: "hangup",
        answeredElsewhere: true,
      }),
    });
    useCalls.getState().onSignal({ from: "caller", payload: grant });
    await pickup;
    expect(getUserMedia).not.toHaveBeenCalled();
    expect(useCalls.getState().endedReason).toBe("answeredElsewhere");
  });

  it("a duplicate decline from a removed device cannot cancel the remaining ring", async () => {
    await useCalls.getState().startCall(target, false);
    const callId = useCalls.getState().callId!;
    const decline = {
      from: "d1",
      payload: JSON.stringify({ callId, kind: "bye", reason: "decline" }),
    };

    useCalls.getState().onSignal(decline);
    useCalls.getState().onSignal(decline);

    expect(useCalls.getState()).toMatchObject({ phase: "outgoing", callId });
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "ANSWER" }),
    });
    await flush();
    expect(useCalls.getState()).toMatchObject({
      phase: "connecting",
      peerId: "d2",
    });
  });

  it("a late second answer (after one already won) is ignored", async () => {
    await useCalls.getState().startCall(target, true);
    const callId = useCalls.getState().callId!;
    useCalls.getState().onSignal({
      from: "d1",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "A1" }),
    });
    await flush();
    expect(useCalls.getState().peerId).toBe("d1");
    useCalls.getState().onSignal({
      from: "d2",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "A2" }),
    });
    await flush();
    expect(useCalls.getState().peerId).toBe("d1"); // unchanged; the late answer is ignored
  });
});

describe("non-trickle ICE preparation ownership", () => {
  const peers: GatheringPc[] = [];
  class GatheringPc extends FakePc {
    iceGatheringState = "gathering";
    localDescription = { sdp: "v=0\r\n" };
    close = vi.fn();
    constructor() {
      super();
      peers.push(this);
    }
    complete(sdp = COMPLETE_SDP) {
      this.localDescription = { sdp };
      this.iceGatheringState = "complete";
      this.dispatchEvent(new Event("icegatheringstatechange"));
    }
  }
  const begin = (kind: "offer" | "answer") => {
    if (kind === "answer") {
      useCalls.getState().onSignal(offer("bob", "gathering-call"));
      return useCalls.getState().accept();
    }
    return useCalls
      .getState()
      .startCall({ name: "Bob", accountId: "bob", deviceIds: ["bob"] }, true);
  };

  beforeEach(() => {
    vi.useFakeTimers();
    peers.length = 0;
    vi.stubGlobal("RTCPeerConnection", GatheringPc);
  });
  afterEach(() => vi.useRealTimers());

  for (const kind of ["offer", "answer"] as const) {
    it(`releases ${kind} capture when a site configuration lookup outlives its call`, async () => {
      let grant!: (servers: RTCIceServer[]) => void;
      invoke.mockImplementation((command) =>
        command === "call_ice_servers"
          ? new Promise<RTCIceServer[]>((resolve) => {
              grant = resolve;
            })
          : Promise.resolve(),
      );
      const stop = vi.fn();
      getUserMedia.mockResolvedValueOnce({
        getTracks: () => [{ stop }],
        getVideoTracks: () => [],
      });
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(0);
      const callId = replaceCurrentCall();
      grant([]);
      await pending;
      expect(stop).toHaveBeenCalledOnce();
      expect(peers).toHaveLength(0);
      expect(useCalls.getState()).toMatchObject({
        phase: "incoming",
        peerId: "carol",
        callId,
        localStream: null,
      });
      expect(vi.getTimerCount()).toBe(1);
    });

    it(`gives ${kind} ICE gathering its own budget after a cold issuer lookup`, async () => {
      let grant!: (servers: RTCIceServer[]) => void;
      invoke.mockImplementation((cmd) =>
        cmd === "call_ice_servers"
          ? new Promise<RTCIceServer[]>((done) => {
              grant = done;
            })
          : Promise.resolve(),
      );
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(14_000);
      grant([]);
      await vi.advanceTimersByTimeAsync(9_000);
      peers[0].complete();
      await pending;
      expect(signals(kind)).toHaveLength(1);
    });
  }

  it("gives local contact authorization its own budget after ICE completes", async () => {
    let allow!: () => void;
    invoke.mockImplementation((cmd) =>
      cmd === "initiate_privacy_contact"
        ? new Promise<void>((resolve) => {
            allow = resolve;
          })
        : Promise.resolve(),
    );
    const pending = begin("offer");
    await vi.advanceTimersByTimeAsync(12_000);
    peers[0].complete();
    await vi.advanceTimersByTimeAsync(9_000);
    allow();
    await pending;
    expect(signals("offer")).toHaveLength(1);
  });

  it("leaves time for answer publication after slow native ICE gathering", async () => {
    let attempts = 0;
    invoke.mockImplementation(async (cmd, args) => {
      if (
        cmd === "send_call_signal" &&
        JSON.parse(args.payload).kind === "answer" &&
        ++attempts === 1
      ) {
        throw { kind: "relay-unreachable", message: "lease unavailable" };
      }
    });
    const pending = begin("answer");
    await vi.advanceTimersByTimeAsync(17_000);
    peers[0].complete();
    await vi.advanceTimersByTimeAsync(5_000);
    await pending;
    expect(attempts).toBe(2);
    expect(useCalls.getState().phase).toBe("connecting");
  });

  it.each(["hangup", "permanent failure"] as const)(
    "does not repeat answer publication after %s",
    async (outcome) => {
      let rejectAnswer!: (reason: unknown) => void;
      invoke.mockImplementation((cmd, args) =>
        cmd === "send_call_signal" && JSON.parse(args.payload).kind === "answer"
          ? new Promise<void>((_, reject) => {
              rejectAnswer = reject;
            })
          : Promise.resolve(),
      );
      const pending = begin("answer");
      await vi.advanceTimersByTimeAsync(0);
      peers[0].complete();
      await vi.advanceTimersByTimeAsync(0);
      expect(signals("answer")).toHaveLength(1);
      if (outcome === "hangup") useCalls.getState().hangup();
      rejectAnswer({
        kind: outcome === "hangup" ? "relay-unreachable" : "invalid-input",
        message: "answer rejected",
      });
      await pending;
      await vi.advanceTimersByTimeAsync(5_000);
      expect(signals("answer")).toHaveLength(1);
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        endedReason: outcome === "hangup" ? null : "failed",
      });
    },
  );

  const replaceCurrentCall = () => {
    const callId = useCalls.getState().callId!;
    useCalls.getState().hangup();
    useCalls.getState().onSignal(offer("carol", callId));
    return callId;
  };
  const expectReplacement = (callId: string) => {
    expect(useCalls.getState()).toMatchObject({
      phase: "incoming",
      callId,
      peerId: "carol",
      error: null,
    });
    expect(peers[0].close).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(1);
  };

  for (const kind of ["offer", "answer"] as const) {
    for (const outcome of ["resolve", "reject"] as const) {
      it(`ignores stale ${kind} capture on ${outcome} when a replacement reuses the call id`, async () => {
        const stop = vi.fn();
        const stream = {
          getTracks: () => [{ stop }],
          getVideoTracks: () => [],
        };
        let settle!: () => void;
        getUserMedia.mockImplementationOnce(
          () =>
            new Promise((resolve, reject) => {
              settle = () =>
                outcome === "resolve"
                  ? resolve(stream)
                  : reject(new Error("cancelled"));
            }),
        );
        const pending = begin(kind);
        const callId = replaceCurrentCall();
        settle();
        await pending;
        expect(useCalls.getState()).toMatchObject({
          phase: "incoming",
          peerId: "carol",
          callId,
          localStream: null,
          error: null,
        });
        expect(getUserMedia).toHaveBeenCalledTimes(1);
        expect(stop).toHaveBeenCalledTimes(outcome === "resolve" ? 1 : 0);
        expect(peers).toHaveLength(0);
        expect(vi.getTimerCount()).toBe(1);
      });
    }

    it(`retires ${kind} after native local-description completion but before its continuation`, async () => {
      let finishDescription!: () => void;
      class DeferredDescriptionPc extends GatheringPc {
        setLocalDescription = vi.fn(
          () =>
            new Promise<void>((resolve) => {
              finishDescription = resolve;
            }),
        );
      }
      vi.stubGlobal("RTCPeerConnection", DeferredDescriptionPc);
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(0);
      // Native work succeeds first; retirement wins before its queued JS continuation.
      finishDescription();
      const replacement = replaceCurrentCall();
      await pending;
      expectReplacement(replacement);
      expect(signals(kind)).toHaveLength(0);
    });

    it(`retires ${kind} after ICE completes but before publication continues`, async () => {
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(0);
      peers[0].complete();
      const replacement = replaceCurrentCall();
      await pending;
      expectReplacement(replacement);
      expect(signals(kind)).toHaveLength(0);
    });

    it(`publishes a usable TURN ${kind} while other interfaces are still gathering`, async () => {
      invoke.mockImplementation(async (command) =>
        command === "call_ice_servers"
          ? [{ urls: "turn:site.example" }]
          : undefined,
      );
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(0);
      const pc = peers[0];
      pc.localDescription = { sdp: COMPLETE_SDP };
      await vi.advanceTimersByTimeAsync(4000);
      expect(signals(kind)).toHaveLength(0);
      const sdp =
        COMPLETE_SDP + "a=candidate:2 1 UDP 1 192.0.2.5 50000 typ relay\r\n";
      pc.localDescription = { sdp };
      pc.dispatchEvent(new Event("icecandidate"));
      await vi.advanceTimersByTimeAsync(0);
      expect(signals(kind)).toHaveLength(1);
      await pending;
      pc.complete();
      expect(signals(kind)).toHaveLength(1);
      expect(JSON.parse(signals(kind)[0][1].payload).sdp).toBe(sdp);
    });

    it(`waits for actual gathered candidates before publishing an ${kind}`, async () => {
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(2_001);
      expect(peers).toHaveLength(1);
      expect(signals(kind)).toHaveLength(0);
      if (kind === "offer")
        expect(invoke).not.toHaveBeenCalledWith(
          "initiate_privacy_contact",
          expect.anything(),
        );
      peers[0].complete();
      await pending;
      expect(signals(kind)).toHaveLength(1);
      expect(JSON.parse(signals(kind)[0][1].payload).sdp).toBe(COMPLETE_SDP);
    });

    it(`retires an unfinished ${kind} preparation at the existing call deadline`, async () => {
      const stop = vi.fn();
      getUserMedia.mockResolvedValueOnce({
        getTracks: () => [{ stop }],
        getVideoTracks: () => [],
      });
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(20_000);
      await pending;
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        failureKind: "timeout",
        localStream: null,
      });
      expect(stop).toHaveBeenCalledOnce();
      expect(peers[0].close).toHaveBeenCalledOnce();
      expect(vi.getTimerCount()).toBe(0);
      expect(signals(kind)).toHaveLength(0);
      peers[0].complete();
      expect(signals(kind)).toHaveLength(0);
    });

    for (const reuseId of [false, true]) {
      it(`settles cancelled ${kind} preparation without affecting a replacement call${reuseId ? " with the same wire id" : ""}`, async () => {
        const pending = begin(kind);
        await vi.advanceTimersByTimeAsync(0);
        const old = peers[0];
        const replacementId = reuseId
          ? useCalls.getState().callId!
          : "replacement";
        useCalls.getState().hangup();
        useCalls.getState().onSignal(offer("carol", replacementId));
        await pending;
        old.complete();
        await vi.advanceTimersByTimeAsync(0);
        expect(useCalls.getState()).toMatchObject({
          phase: "incoming",
          callId: replacementId,
          peerId: "carol",
        });
        expect(old.close).toHaveBeenCalledOnce();
        expect(signals(kind)).toHaveLength(0);
        expect(vi.getTimerCount()).toBe(1); // Only the replacement call's deadline.
      });
    }

    it(`rejects a completed ${kind} without any candidate instead of sending empty SDP`, async () => {
      const pending = begin(kind);
      await vi.advanceTimersByTimeAsync(0);
      peers[0].complete("v=0\r\n");
      await pending;
      expect(signals(kind)).toHaveLength(0);
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        failureKind: "connection",
        localStream: null,
      });
      expect(peers[0].close).toHaveBeenCalledOnce();
    });
  }

  it("a retired caller cannot publish after a delayed privacy acknowledgment", async () => {
    let acknowledge!: () => void;
    invoke.mockImplementation((command: string) =>
      command === "initiate_privacy_contact"
        ? new Promise<void>((resolve) => {
            acknowledge = resolve;
          })
        : Promise.resolve(),
    );
    const pending = begin("offer");
    await vi.advanceTimersByTimeAsync(0);
    peers[0].complete();
    await vi.advanceTimersByTimeAsync(0);
    expect(acknowledge).toBeTypeOf("function");
    const replacement = replaceCurrentCall();
    acknowledge();
    await pending;
    expectReplacement(replacement);
    expect(signals("offer")).toHaveLength(0);
  });

  it("a retired caller's late send failure cannot terminate a replacement call", async () => {
    let rejectSend!: (error: Error) => void;
    invoke.mockImplementation((command: string, args: { payload?: string }) =>
      command === "send_call_signal" &&
      JSON.parse(args.payload!).kind === "offer"
        ? new Promise<void>((_, reject) => {
            rejectSend = reject;
          })
        : Promise.resolve(),
    );
    const pending = begin("offer");
    await vi.advanceTimersByTimeAsync(0);
    peers[0].complete();
    await vi.advanceTimersByTimeAsync(0);
    expect(signals("offer")).toHaveLength(1);
    const replacement = replaceCurrentCall();
    rejectSend(new Error("retired signaling failed"));
    await pending;
    expectReplacement(replacement);
    expect(signals("offer")).toHaveLength(1);
  });
});

describe("call deadlines cancel remote ringing", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());
  it("gives an acknowledged ring its own deadline without extending it on duplicates", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: ["d1", "d2"] },
        false,
      );
    const callId = useCalls.getState().callId;
    const ring = (from: string) =>
      useCalls.getState().onSignal({
        from,
        payload: JSON.stringify({ callId, kind: "ringing" }),
      });
    await vi.advanceTimersByTimeAsync(10_000);
    ring("d1");
    await vi.advanceTimersByTimeAsync(15_000);
    expect(useCalls.getState().phase).toBe("outgoing");
    ring("d1");
    ring("d2");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(useCalls.getState().phase).toBe("idle");
  });
  it("preserves the original ringing deadline after its first acknowledging device declines", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: ["d1", "d2"] },
        false,
      );
    const callId = useCalls.getState().callId;
    const signal = (from: string, fields: object) =>
      useCalls
        .getState()
        .onSignal({ from, payload: JSON.stringify({ callId, ...fields }) });
    signal("d1", { kind: "ringing" });
    await vi.advanceTimersByTimeAsync(15_000);
    signal("d1", { kind: "bye", reason: "decline" });
    signal("d2", { kind: "ringing" });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(useCalls.getState().phase).toBe("idle");
  });

  it("allows a cold directory retry and its return receipt before starting the ring deadline", async () => {
    const devices = ["mac", "windows"];
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: devices },
        false,
        () => devices,
      );
    const callId = useCalls.getState().callId;
    await vi.advanceTimersByTimeAsync(26_000);
    useCalls.getState().onSignal({
      from: "mac",
      payload: JSON.stringify({ callId, kind: "ringing" }),
    });
    expect(useCalls.getState()).toMatchObject({
      phase: "outgoing",
      remoteRinging: true,
    });
    await vi.advanceTimersByTimeAsync(20_000);
    expect(useCalls.getState().phase).toBe("idle");
  });
  it("retires an unacknowledged account invitation at its delivery deadline", async () => {
    const devices = ["mac"];
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: devices },
        false,
        () => devices,
      );
    await vi.advanceTimersByTimeAsync(45_000);
    expect(useCalls.getState()).toMatchObject({
      phase: "idle",
      failureKind: "timeout",
    });
    expect(vi.getTimerCount()).toBe(0);
  });
  it("outgoing timeout cancels every still-ringing device", async () => {
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: ["d1", "d2"] },
        false,
      );
    const callId = useCalls.getState().callId;
    invoke.mockClear();
    await vi.advanceTimersByTimeAsync(20_000);
    for (const target of ["d1", "d2"])
      expect(invoke).toHaveBeenCalledWith("send_call_signal", {
        target,
        payload: JSON.stringify({ callId, kind: "bye", reason: "failed" }),
      });
    expect(useCalls.getState().phase).toBe("idle");
  });
  it("an unanswered incoming offer expires independently and releases busy state", async () => {
    useCalls.getState().onSignal(offer("bob", "lost-caller"));
    await vi.advanceTimersByTimeAsync(20_000);
    expect(useCalls.getState().phase).toBe("idle");
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "bob",
      payload: JSON.stringify({
        callId: "lost-caller",
        kind: "bye",
        reason: "failed",
      }),
    });
    useCalls.getState().onSignal(offer("carol", "next"));
    expect(useCalls.getState().callId).toBe("next");
  });
  it("expiry during media permission releases late capture without answering", async () => {
    let resolve!: (value: unknown) => void;
    const stop = vi.fn();
    getUserMedia.mockImplementationOnce(
      () =>
        new Promise((r) => {
          resolve = r;
        }),
    );
    useCalls.getState().onSignal(offer("bob", "waiting"));
    const accepting = useCalls.getState().accept();
    await vi.advanceTimersByTimeAsync(20_000);
    resolve({
      getTracks: () => [{ stop }],
      getVideoTracks: () => [],
      getAudioTracks: () => [],
    });
    await accepting;
    expect(stop).toHaveBeenCalledOnce();
    expect(useCalls.getState().phase).toBe("idle");
    expect(
      invoke.mock.calls.filter(
        ([cmd, arg]) =>
          cmd === "send_call_signal" &&
          JSON.parse(arg.payload).kind === "answer",
      ),
    ).toHaveLength(0);
  });
});

describe("terminal negotiation and timer ownership", () => {
  it("retains an owner-bound outgoing retry intent after signaling failure and clears it on dismissal", async () => {
    const target = { name: "Bob", accountId: "bob", deviceIds: ["bob-device"] };
    invoke.mockImplementation(async (command: string) => {
      if (command === "send_call_signal") throw new Error("unreachable");
    });
    await useCalls.getState().startCall(target, false);
    expect(useCalls.getState()).toMatchObject({
      failureKind: "connection",
      retryTarget: {
        target,
        video: false,
        owner: "alice",
        generation: useAuth.getState().generation,
      },
    });
    useCalls.getState().clearEnded();
    expect(useCalls.getState().retryTarget).toBeNull();
  });

  it.each(["outgoing", "incoming"])(
    "reports a missing WebRTC runtime before %s capture",
    async (direction) => {
      vi.stubGlobal("RTCPeerConnection", undefined);
      if (direction === "incoming") {
        useCalls.getState().onSignal(offer("bob", "unsupported"));
        await useCalls.getState().accept();
        expect(invoke).toHaveBeenCalledWith("send_call_signal", {
          target: "bob",
          payload: JSON.stringify({
            callId: "unsupported",
            kind: "bye",
            reason: "failed",
          }),
        });
      } else {
        await useCalls
          .getState()
          .startCall(
            { name: "Bob", accountId: "bob", deviceIds: ["bob"] },
            true,
          );
        expect(invoke).not.toHaveBeenCalled();
      }
      expect(getUserMedia).not.toHaveBeenCalled();
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        failureKind: "runtime",
        retryTarget: null,
      });
    },
  );

  it("distinguishes capture denial from connection failure", async () => {
    getUserMedia.mockRejectedValue(new Error("microphone denied"));
    await useCalls
      .getState()
      .startCall({ name: "Bob", accountId: "bob", deviceIds: ["bob"] }, false);
    expect(useCalls.getState().failureKind).toBe("capture");
    useCalls.getState().teardown();
    expect(useCalls.getState().retryTarget).toBeNull();
  });

  for (const connected of [false, true]) {
    it(`reports a media connection failure ${connected ? "after connection" : "during negotiation"} and releases capture`, async () => {
      const peers: FakePc[] = [];
      const close = vi.fn();
      class ObservedPc extends FakePc {
        constructor() {
          super();
          peers.push(this);
        }
        close = close;
      }
      vi.stubGlobal("RTCPeerConnection", ObservedPc);
      const stop = vi.fn();
      getUserMedia.mockResolvedValueOnce({
        getTracks: () => [{ stop }],
        getAudioTracks: () => [],
        getVideoTracks: () => [],
      });
      await useCalls
        .getState()
        .startCall(
          { name: "Bob", accountId: "bob", deviceIds: ["bob-device"] },
          false,
        );
      const callId = useCalls.getState().callId;
      const peer = peers[0];
      if (connected) {
        useCalls.getState().onSignal({
          from: "bob-device",
          payload: JSON.stringify({ callId, kind: "answer", sdp: "ANSWER" }),
        });
        peer.connectionState = "connected";
        peer.onconnectionstatechange?.();
      }
      invoke.mockClear();
      peer.connectionState = "failed";
      peer.onconnectionstatechange?.();
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        endedReason: "failed",
        localStream: null,
        remoteStream: null,
      });
      expect(stop).toHaveBeenCalledOnce();
      expect(close).toHaveBeenCalledOnce();
      expect(invoke).toHaveBeenCalledWith("send_call_signal", {
        target: "bob-device",
        payload: JSON.stringify({ callId, kind: "bye", reason: "failed" }),
      });
    });
  }

  it("an invalid first answer cancels the loser and terminates the selected device", async () => {
    class InvalidPc extends FakePc {
      setRemoteDescription = vi.fn(async () => {
        throw new Error("bad SDP");
      });
    }
    vi.stubGlobal("RTCPeerConnection", InvalidPc);
    await useCalls
      .getState()
      .startCall(
        { name: "Bob", accountId: "bob", deviceIds: ["d1", "d2"] },
        false,
      );
    const callId = useCalls.getState().callId;
    invoke.mockClear();
    useCalls.getState().onSignal({
      from: "d1",
      payload: JSON.stringify({ callId, kind: "answer", sdp: "BAD" }),
    });
    await flush();
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "d2",
      payload: JSON.stringify({
        callId,
        kind: "bye",
        reason: "hangup",
        answeredElsewhere: true,
      }),
    });
    expect(invoke).toHaveBeenCalledWith("send_call_signal", {
      target: "d1",
      payload: JSON.stringify({ callId, kind: "bye", reason: "failed" }),
    });
    expect(useCalls.getState().phase).toBe("idle");
  });
  it("a retired incoming deadline cannot expire a newer offer", async () => {
    vi.useFakeTimers();
    try {
      useCalls.getState().onSignal(offer("bob", "old"));
      await vi.advanceTimersByTimeAsync(15_000);
      useCalls.getState().decline();
      useCalls.getState().onSignal(offer("carol", "new"));
      await vi.advanceTimersByTimeAsync(5_000);
      expect(useCalls.getState()).toMatchObject({
        phase: "incoming",
        callId: "new",
      });
      await vi.advanceTimersByTimeAsync(15_000);
      expect(useCalls.getState().phase).toBe("idle");
    } finally {
      useCalls.getState().teardown();
      vi.useRealTimers();
    }
  });
});

describe("window sharing", () => {
  async function connectedVideo(direction = "sendrecv") {
    const connections: FakePc[] = [];
    const camera = { ...fakeTrack(), kind: "video" };
    getUserMedia.mockResolvedValueOnce({
      ...fakeStream(true),
      getVideoTracks: () => [camera],
    });
    const sender = {
      track: camera,
      replaceTrack: vi.fn(async (_track: unknown) => {}),
    };
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends FakePc {
        constructor() {
          super();
          connections.push(this);
        }
        getTransceivers() {
          return [{ sender, currentDirection: direction }];
        }
      },
    );
    useCalls.getState().onSignal(offer("bob", "window-call"));
    await useCalls.getState().accept();
    const [connection] = connections;
    connection.connectionState = "connected";
    connection.onconnectionstatechange?.();
    return { camera, sender };
  }

  function capture(surface: string) {
    const track = Object.assign(new EventTarget(), {
      kind: "video",
      readyState: "live",
      stop: vi.fn(),
      contentHint: "",
      getSettings: () => ({ displaySurface: surface }),
    });
    return {
      track,
      stream: { getTracks: () => [track], getVideoTracks: () => [track] },
    };
  }

  it("stops the active window capture when the user locks the app", async () => {
    const { useAppLock } = await import("./appLock");
    await connectedVideo();
    const { track, stream } = capture("window");
    // Some capture implementations omit the optional encoding hint.
    Reflect.deleteProperty(track, "contentHint");
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia: async () => stream },
    });
    try {
      await useCalls.getState().startWindowShare();
      expect(useCalls.getState().sharedWindow).toBe(stream);
      await useAppLock.getState().lock();
      expect(track.stop).toHaveBeenCalledOnce();
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        sharedWindow: null,
      });
    } finally {
      useAppLock.setState({ locked: false });
    }
  });

  it("restores the camera when the selected window ends", async () => {
    const { sender, camera } = await connectedVideo();
    const { track, stream } = capture("window");
    const getDisplayMedia = vi.fn(async () => stream);
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia },
    });

    await useCalls.getState().startWindowShare();
    expect(track.contentHint).toBe("detail");
    expect(getDisplayMedia).toHaveBeenCalledWith({
      video: { displaySurface: "window", frameRate: { max: 15 } },
      audio: false,
    });
    expect(sender.replaceTrack).toHaveBeenCalledWith(track);
    expect(useCalls.getState().sharedWindow).toBe(stream);
    track.dispatchEvent(new Event("ended"));
    await flush();
    expect(sender.replaceTrack).toHaveBeenLastCalledWith(camera);
    expect(track.stop).toHaveBeenCalledOnce();
    expect(useCalls.getState().sharedWindow).toBeNull();
  });

  it("rejects entire-screen capture before replacing the camera", async () => {
    const { sender } = await connectedVideo();
    const { track, stream } = capture("monitor");
    vi.stubGlobal("navigator", {
      mediaDevices: {
        getUserMedia,
        getDisplayMedia: async () => stream,
      },
    });
    await useCalls.getState().startWindowShare();
    expect(sender.replaceTrack).not.toHaveBeenCalled();
    expect(track.stop).toHaveBeenCalledOnce();
    expect(useCalls.getState().windowShareError).toBe("windowRequired");
  });

  it("keeps video connected without opening capture on hosts without a system picker", async () => {
    vi.stubGlobal("window", { __MESH_TALK_SYSTEM_WINDOW_PICKER__: false });
    const { sender } = await connectedVideo();
    const getDisplayMedia = vi.fn();
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia },
    });
    await useCalls.getState().startWindowShare();
    expect(useCalls.getState()).toMatchObject({
      phase: "connected",
      windowShareAvailable: false,
    });
    expect(getDisplayMedia).not.toHaveBeenCalled();
    expect(sender.replaceTrack).not.toHaveBeenCalled();
  });

  it("does not request capture if video was never negotiated for sending", async () => {
    const { sender } = await connectedVideo("inactive");
    const getDisplayMedia = vi.fn();
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia },
    });
    await useCalls.getState().startWindowShare();
    expect(useCalls.getState().windowShareAvailable).toBe(false);
    expect(getDisplayMedia).not.toHaveBeenCalled();
    expect(sender.replaceTrack).not.toHaveBeenCalled();
  });

  it.each([
    ["NotAllowedError", "shareNotStarted"],
    ["AbortError", "shareNotStarted"],
    ["NotReadableError", "shareFailed"],
  ])("preserves the active call after %s", async (name, expected) => {
    const { sender } = await connectedVideo();
    vi.stubGlobal("navigator", {
      mediaDevices: {
        getUserMedia,
        getDisplayMedia: async () => {
          throw new DOMException("Capture failed", name);
        },
      },
    });
    await useCalls.getState().startWindowShare();
    expect(sender.replaceTrack).not.toHaveBeenCalled();
    expect(useCalls.getState()).toMatchObject({
      phase: "connected",
      sharedWindow: null,
      windowShareBusy: false,
      windowShareError: expected,
    });
  });

  it("releases a capture granted after hangup before using its track", async () => {
    const { sender } = await connectedVideo();
    const { track, stream } = capture("window");
    let grant!: (value: typeof stream) => void;
    vi.stubGlobal("navigator", {
      mediaDevices: {
        getUserMedia,
        getDisplayMedia: () =>
          new Promise<typeof stream>((resolve) => {
            grant = resolve;
          }),
      },
    });
    const started = useCalls.getState().startWindowShare();
    useCalls.getState().hangup();
    grant(stream);
    await started;
    expect(track.stop).toHaveBeenCalledOnce();
    expect(sender.replaceTrack).not.toHaveBeenCalled();
    expect(useCalls.getState().sharedWindow).toBeNull();
  });
  it("ignores capture without a call and duplicate requests", async () => {
    const getDisplayMedia = vi.fn();
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia },
    });
    await useCalls.getState().startWindowShare();
    await useCalls.getState().stopWindowShare();
    expect(getDisplayMedia).not.toHaveBeenCalled();
    await connectedVideo();
    const { stream } = capture("window");
    getDisplayMedia.mockResolvedValue(stream);
    await useCalls.getState().stopWindowShare();
    await useCalls.getState().startWindowShare();
    await useCalls.getState().startWindowShare();
    expect(getDisplayMedia).toHaveBeenCalledOnce();
  });
  it("restores camera when capture ends during replacement", async () => {
    const { sender, camera } = await connectedVideo();
    const { stream, track } = capture("window");
    sender.replaceTrack.mockImplementationOnce(async () => {
      track.readyState = "ended";
    });
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia: async () => stream },
    });
    await useCalls.getState().startWindowShare();
    expect(sender.replaceTrack).toHaveBeenLastCalledWith(camera);
    expect(track.stop).toHaveBeenCalledOnce();
    expect(useCalls.getState()).toMatchObject({
      sharedWindow: null,
      windowShareBusy: false,
    });
  });
  it("reports restoration failure, releases capture and retries the disabled camera explicitly", async () => {
    const { camera, sender } = await connectedVideo();
    const { stream, track } = capture("window");
    vi.stubGlobal("navigator", {
      mediaDevices: { getUserMedia, getDisplayMedia: async () => stream },
    });
    await useCalls.getState().startWindowShare();
    sender.replaceTrack.mockRejectedValueOnce(new Error("unavailable"));
    await useCalls.getState().stopWindowShare();
    expect(track.stop).toHaveBeenCalledOnce();
    expect(useCalls.getState()).toMatchObject({
      sharedWindow: null,
      windowShareBusy: false,
      windowShareError: "restoreFailed",
      camOn: false,
    });
    expect(camera.enabled).toBe(false);
    sender.replaceTrack.mockRejectedValueOnce(new Error("still unavailable"));
    useCalls.getState().toggleCam();
    await flush();
    expect(camera.enabled).toBe(false);
    useCalls.getState().toggleCam();
    await flush();
    expect(sender.replaceTrack).toHaveBeenLastCalledWith(camera);
    expect(camera.enabled).toBe(true);
    expect(useCalls.getState().windowShareError).toBeNull();
  });
  it.each(["resolve", "reject"])(
    "ignores stale replacement %s",
    async (outcome) => {
      const { sender } = await connectedVideo();
      const { stream, track } = capture("window");
      let resolve!: () => void;
      let reject!: (error: Error) => void;
      sender.replaceTrack.mockImplementationOnce(
        () =>
          new Promise<void>((yes, no) => {
            resolve = yes;
            reject = no;
          }),
      );
      vi.stubGlobal("navigator", {
        mediaDevices: { getUserMedia, getDisplayMedia: async () => stream },
      });
      const started = useCalls.getState().startWindowShare();
      await Promise.resolve();
      useCalls.getState().hangup();
      if (outcome === "resolve") resolve();
      else reject(new Error("retired"));
      await started;
      expect(track.stop).toHaveBeenCalledOnce();
      expect(useCalls.getState()).toMatchObject({
        phase: "idle",
        sharedWindow: null,
        windowShareError: null,
      });
    },
  );
});

describe("call-owned collaborative whiteboard", () => {
  it.each(["auth generation", "second call after declined ring", "teardown"])(
    "retires the original peer snapshot on %s",
    async (retirement) => {
      const channel = {
        label: WHITEBOARD_CHANNEL,
        ordered: true,
        readyState: "open",
        bufferedAmount: 0,
        close: vi.fn(),
        send: vi.fn(),
        onmessage: null as ((e: { data: string }) => void) | null,
      };
      class IncomingPc extends FakePc {
        ondatachannel: ((e: { channel: typeof channel }) => void) | null = null;
        async createAnswer() {
          this.ondatachannel?.({ channel });
          return super.createAnswer();
        }
      }
      vi.stubGlobal("RTCPeerConnection", IncomingPc);
      const advertise = (user_id: string, account_id: string) =>
        observeCallPeerRoster([
          { user_id, account_id, name: user_id, addr: "", post_office: false },
        ]);
      useCalls.getState().onSignal(offer("bob-device", "board-call"));
      if (retirement === "teardown") advertise("bob-device", "bob-account");
      await useCalls.getState().accept();
      const late = channel.onmessage;
      const receive = (kind: string) =>
        late?.({ data: JSON.stringify({ kind, board: "original-board" }) });
      if (retirement === "auth generation")
        advertise("bob-device", "bob-account");
      receive("hello");
      receive("invite");
      useCallWhiteboard.getState().accept();
      expect(
        useCallWhiteboard.getState().commit({
          kind: "pen",
          points: [{ x: 0, y: 0 }],
          width: 1,
          color: "#ffffff",
        }),
      ).toBe(true);
      useCalls.getState().hangup();
      if (retirement === "second call after declined ring") {
        useCalls.getState().onSignal(offer("carol-device", "late-roster-call"));
        advertise("carol-device", "carol-account");
        expect(useCallWhiteboard.getState().peerAccountId).toBeNull();
        advertise("bob-device", "bob-account");
        useCalls.getState().decline();
      }
      advertise("bob-device", "different-account");
      expect(useCallWhiteboard.getState()).toMatchObject({
        phase: "ended",
        peerAccountId: "bob-account",
        objects: [expect.anything()],
      });
      if (retirement === "auth generation")
        useAuth.setState((s) => ({ generation: s.generation + 1 }));
      else if (retirement === "second call after declined ring") {
        useCalls.getState().onSignal(offer("carol-device", "new-call"));
        useCalls.getState().decline();
        expect(useCallWhiteboard.getState()).toMatchObject({
          phase: "ended",
          peerAccountId: "bob-account",
          objects: [expect.anything()],
        });
        useCalls.getState().onSignal(offer("carol-device", "another-call"));
        await useCalls.getState().accept();
        useCalls.getState().hangup();
      } else useCalls.getState().teardown();
      receive("hello");
      expect(useCallWhiteboard.getState()).toMatchObject({
        phase: "unavailable",
        boardId: null,
        peerAccountId: null,
        objects: [],
      });
    },
  );
});

describe("call data-channel negotiation", () => {
  function channel() {
    return {
      label: WHITEBOARD_CHANNEL,
      ordered: true,
      readyState: "open",
      bufferedAmount: 0,
      close: vi.fn(),
      send: vi.fn(),
    };
  }
  const target = { name: "Bob", accountId: "bob", deviceIds: ["bob-device"] };

  it("opens an ordered board for the account being called", async () => {
    const board = channel();
    const negotiated = channel();
    const create = vi.fn((_label: string, opts: RTCDataChannelInit) =>
      opts.negotiated ? negotiated : board,
    );
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends FakePc {
        createDataChannel = create;
      },
    );
    await useCalls.getState().startCall(target, false);
    expect(create).toHaveBeenCalledWith(WHITEBOARD_CHANNEL, { ordered: true });
    expect(board.send).toHaveBeenCalledOnce();
    expect(useCallWhiteboard.getState().peerAccountId).toBe("bob");
    useAuth.setState((s) => ({ user: s.user }));
    expect(board.close).not.toHaveBeenCalled();
    stopChatCalls();
    expect(board.close).toHaveBeenCalledOnce();
    expect(negotiated.close).toHaveBeenCalledOnce();
  });

  it.each([2, undefined, 3])(
    "selects only the answered reliable stream (%s)",
    async (whiteboardStream) => {
      const fallback = channel(),
        reserved = channel();
      class Outgoing extends FakePc {
        createDataChannel(_label: string, options: RTCDataChannelInit) {
          if (options.negotiated) {
            expect(options).toEqual({ negotiated: true, id: 2, ordered: true });
            return reserved;
          }
          return fallback;
        }
      }
      vi.stubGlobal("RTCPeerConnection", Outgoing);
      await useCalls.getState().startCall(target, false);
      useCalls.getState().onSignal({
        from: "bob-device",
        payload: JSON.stringify({
          kind: "answer",
          callId: useCalls.getState().callId,
          sdp: "ANSWER",
          whiteboardStream,
        }),
      });
      const [chosen, unused] =
        whiteboardStream === 2 ? [reserved, fallback] : [fallback, reserved];
      expect(unused.close).toHaveBeenCalledOnce();
      expect(chosen.close).not.toHaveBeenCalled();
      expect(useCallWhiteboard.getState().peerAccountId).toBe("bob");
      useCalls.getState().hangup();
      expect(chosen.close).toHaveBeenCalledOnce();
    },
  );

  it("rejects duplicate and retired incoming channels", async () => {
    let deliver!: (event: { channel: ReturnType<typeof channel> }) => void;
    vi.stubGlobal(
      "RTCPeerConnection",
      class extends FakePc {
        ondatachannel: typeof deliver | null = null;
        async createAnswer() {
          deliver = this.ondatachannel!;
          return super.createAnswer();
        }
      },
    );
    const peer = {
      user_id: "bob-device",
      account_id: "bob",
      name: "Bob",
      addr: "",
      post_office: false,
    };
    const direct = offer(peer.user_id, "incoming");
    applyChatCallSignal(direct, "alice", [peer]);
    await useCalls.getState().accept();
    const accepted = channel();
    deliver({ channel: accepted });
    expect(useCallWhiteboard.getState().peerAccountId).toBe(peer.account_id);
    const duplicate = channel();
    deliver({ channel: duplicate });
    expect(duplicate.close).toHaveBeenCalledOnce();
    useCalls.getState().hangup();
    const retired = channel();
    deliver({ channel: retired });
    expect(retired.close).toHaveBeenCalledOnce();
    expect(accepted.close).toHaveBeenCalledOnce();
  });

  it("routes group signaling without passing it to the direct call receiver", () => {
    const onSignal = vi.spyOn(useCalls.getState(), "onSignal");
    try {
      applyChatCallSignal(
        {
          from: "alice",
          payload: JSON.stringify({
            protocol: "group-voice-1",
            kind: "leave",
            group: "work",
            meeting: "meeting",
          }),
        },
        "alice",
        [],
      );
      expect(onSignal).not.toHaveBeenCalled();
    } finally {
      onSignal.mockRestore();
    }
  });
});

it("records a connected incoming call once and excludes ringing time", async () => {
  const previous = useChat.getState().myAccountId;
  useChat.setState({ myAccountId: "self-account" });
  const pc = new FakePc();
  vi.stubGlobal(
    "RTCPeerConnection",
    class {
      constructor() {
        return pc;
      }
    },
  );
  const now = vi.spyOn(performance, "now");
  const meta = { revision: 12, writer_device: "alice", content_hash: [1] };
  invoke.mockResolvedValue(meta);
  try {
    useCalls
      .getState()
      .onSignal(offer("bob-device", "history-call", false), "bob-account");
    await useCalls.getState().accept();
    now.mockReturnValue(10000);
    pc.connectionState = "connected";
    pc.onconnectionstatechange?.();
    pc.connectionState = "disconnected";
    pc.onconnectionstatechange?.();
    expect(useCalls.getState().reconnecting).toBe(true);
    now.mockReturnValue(15000);
    pc.connectionState = "connected";
    pc.onconnectionstatechange?.();
    expect(useCalls.getState().reconnecting).toBe(false);
    now.mockReturnValue(18500);
    useCalls.getState().hangup();
    useCalls.getState().teardown();
    await flush();
    const writes = invoke.mock.calls
      .filter(([cmd]) => cmd === "put_account_document")
      .map(([, args]) => args);
    expect(writes).toHaveLength(2);
    expect(writes[0].key).toEqual(writes[1].key);
    expect(writes[1]).toMatchObject({
      owner: "alice",
      expectedAccount: "self-account",
      expected: meta,
      key: { peer_account: "bob-account", call_id: "history-call" },
    });
    expect(JSON.parse(atob(writes[0].payloadBase64))).toMatchObject({
      seconds: null,
      outcome: "interrupted",
    });
    expect(JSON.parse(atob(writes[1].payloadBase64))).toEqual({
      seconds: 8,
      outcome: "completed",
      outgoing: false,
      video: false,
    });
  } finally {
    now.mockRestore();
    useChat.setState({ myAccountId: previous });
  }
});

describe("call history write boundaries", () => {
  const peer = { accountId: "bob" };
  let previous: ReturnType<typeof useChat.getState>;
  beforeEach(() => {
    previous = useChat.getState();
    useChat.setState({
      myAccountId: "local-account",
      active: { kind: "account", id: "bob", name: "Bob" },
    });
  });
  afterEach(() => useChat.setState(previous));

  it("skips withdrawn incoming offers and reports a failed outgoing setup without duration", async () => {
    const reload = vi.fn().mockRejectedValue(new Error("reload unavailable"));
    const setError = vi.fn();
    useChat.setState({ reload, setError });
    acceptedCallHistory("incoming", peer, false, false)!.end(false, true);
    acceptedCallHistory("unknown", { accountId: null }, false, false)!.end(
      true,
      false,
    );
    expect(invoke).not.toHaveBeenCalledWith(
      "put_account_document",
      expect.anything(),
    );
    acceptedCallHistory("outgoing", peer, true, true)!.end(true, true);
    await flush();
    const writes = invoke.mock.calls.filter(
      ([command]) => command === "put_account_document",
    );
    expect(writes).toHaveLength(1);
    expect(JSON.parse(atob(writes[0][1].payloadBase64))).toEqual({
      outgoing: true,
      video: true,
      seconds: null,
      outcome: "failed",
    });
    expect(reload).toHaveBeenCalledOnce();
    expect(setError).toHaveBeenCalledWith("reload unavailable");
  });

  it("reports a failed checkpoint and still saves an interrupted call", async () => {
    const setError = vi.fn();
    const reload = vi.fn().mockResolvedValue(true);
    useChat.setState({ setError, reload });
    invoke.mockRejectedValueOnce(new Error("storage unavailable"));
    const history = acceptedCallHistory("interrupted", peer, true, false)!;
    history.connected();
    await flush();
    expect(setError).toHaveBeenCalledWith("storage unavailable");
    history.end(true, false);
    await flush();
    const writes = invoke.mock.calls.filter(
      ([command]) => command === "put_account_document",
    );
    expect(writes).toHaveLength(2);
    expect(writes[1][1].expected).toBeNull();
    expect(JSON.parse(atob(writes[1][1].payloadBase64))).toMatchObject({
      seconds: expect.any(Number),
      outcome: "interrupted",
    });
    expect(reload).toHaveBeenCalledOnce();
  });

  it.each(["write", "reload"] as const)(
    "keeps a late %s failure out of the next account",
    async (operation) => {
      let reject!: (error: Error) => void;
      const held = new Promise<boolean>((_, fail) => {
        reject = fail;
      });
      const reload = vi.fn(() => held);
      const setError = vi.fn();
      useChat.setState({ reload, setError });
      if (operation === "write") invoke.mockReturnValueOnce(held);
      acceptedCallHistory("retiring", peer, true, false)!.end(true, false);
      await flush();
      expect(invoke).toHaveBeenCalledOnce();
      expect(reload).toHaveBeenCalledTimes(operation === "reload" ? 1 : 0);
      useChat.setState({ myAccountId: "new-account" });
      reject(new Error("old account failure"));
      await flush();
      expect(setError).not.toHaveBeenCalled();
    },
  );

  it("retires queued writes on account switch", async () => {
    const history = acceptedCallHistory("retired", peer, true, false)!;
    history.connected();
    useChat.setState({ myAccountId: "new-account" });
    history.end(false, false);
    await flush();
    expect(invoke).not.toHaveBeenCalledWith(
      "put_account_document",
      expect.anything(),
    );
  });
});

describe("shared file bandwidth during a call", () => {
  afterEach(() => vi.useRealTimers());

  function feedback(
    sent: number,
    report: number,
    fractionLost: number,
    roundTripTime = 0.1,
  ) {
    return new Map<string, unknown>([
      ["local", { packetsSent: sent }],
      [
        "remote",
        {
          id: "remote",
          type: "remote-inbound-rtp",
          localId: "local",
          reportsReceived: report,
          fractionLost,
          roundTripTime,
        },
      ],
    ]) as unknown as RTCStatsReport;
  }
  const reports = () =>
    invoke.mock.calls.filter(([cmd]) => cmd === "report_call_pressure");

  it("samples only a connected call, ignores stale feedback and releases on disconnect and hangup", async () => {
    const peer = new FakePc();
    let counter = 0;
    const getStats = vi.fn(async () => feedback(++counter * 90, counter, 0.12));
    Object.assign(peer, { getStats });
    vi.stubGlobal(
      "RTCPeerConnection",
      class {
        constructor() {
          return peer;
        }
      },
    );
    useCalls.getState().onSignal(offer("bob", "pressure-call"));
    await useCalls.getState().accept();
    vi.useFakeTimers();
    const connect = () => {
      peer.connectionState = "connected";
      peer.onconnectionstatechange?.();
      peer.onconnectionstatechange?.();
    };
    connect();
    await vi.advanceTimersByTimeAsync(4000);
    expect(reports()).toEqual([]);
    getStats
      .mockResolvedValueOnce(feedback(250, counter, 0.9))
      .mockResolvedValueOnce(feedback(269, counter, 0.9));
    await vi.advanceTimersByTimeAsync(4000);
    expect(reports()).toEqual([]);
    await vi.advanceTimersByTimeAsync(2000);
    expect(reports()).toEqual([
      [
        "report_call_pressure",
        { owner: "alice", congested: true, uploadKib: 192 },
      ],
    ]);
    peer.connectionState = "disconnected";
    peer.onconnectionstatechange?.();
    await vi.advanceTimersByTimeAsync(6000);
    expect(getStats).toHaveBeenCalledTimes(5);
    connect();
    await vi.advanceTimersByTimeAsync(6000);
    useCalls.getState().teardown();
    await vi.advanceTimersByTimeAsync(6000);
    expect(getStats).toHaveBeenCalledTimes(8);
    expect(reports().map(([, body]) => body.congested)).toEqual([
      true,
      false,
      true,
      false,
    ]);
  });

  it("counts fresh six-second audio reports, ignores duplicate polls and forgets stale pressure", async () => {
    vi.useFakeTimers();
    const { callPressure } = await import("./callPressure");
    const leg = callPressure("alice");
    for (let i = 0; i <= 11; i++) {
      const index = Math.min(2, Math.floor(i / 3));
      const stats = feedback(i * 100, index, 0.12);
      const row = stats.get("remote");
      delete row.reportsReceived;
      row.timestamp = index * 6000;
      row.roundTripTimeMeasurements = 0;
      leg.sample(stats);
      if (i < 6) expect(reports()).toEqual([]);
      if (i === 6) expect(reports()).toHaveLength(1);
      await vi.advanceTimersByTimeAsync(2000);
    }
    expect(reports().map(([, body]) => body.congested)).toEqual([true, false]);
  });

  it("renews sustained pressure after a failed hint, then releases on missing data", async () => {
    vi.useFakeTimers();
    const { callPressure } = await import("./callPressure");
    const leg = callPressure("alice");
    invoke.mockRejectedValueOnce(new Error("temporarily locked"));
    for (let i = 1; i <= 5; i++) {
      leg.sample(feedback(i * 100, i, 0.08));
      await vi.advanceTimersByTimeAsync(2000);
    }
    leg.sample();
    leg.sample();
    await vi.advanceTimersByTimeAsync(1);
    expect(reports().map(([, body]) => body.congested)).toEqual([
      true,
      true,
      false,
    ]);
  });

  it("tracks only selected ICE capacity, backs off on persistent loss and recovers on a faster uplink", async () => {
    vi.useFakeTimers();
    const { callPressure } = await import("./callPressure");
    const leg = callPressure("alice");
    let count = 0;
    const sample = async (bps: number, loss = 0.1) => {
      const data = new Map(feedback(++count * 100, count, loss));
      data.set("transport", {
        type: "transport",
        selectedCandidatePairId: "active",
      });
      data.set("active", {
        type: "candidate-pair",
        availableOutgoingBitrate: bps,
      });
      data.set("unused", {
        type: "candidate-pair",
        availableOutgoingBitrate: 10000,
      });
      leg.sample(data as unknown as RTCStatsReport);
      await vi.advanceTimersByTimeAsync(4000);
    };
    await sample(2000000);
    await sample(2000000);
    await sample(2000000);
    await sample(2000000);
    await sample(512000);
    await sample(4000000);
    await sample(4000000, 0);
    await sample(4000000, 0);
    expect(reports().map(([, body]) => body.uploadKib)).toEqual([
      167,
      125,
      48,
      80,
      undefined,
    ]);
  });

  it("preserves stricter sender caps and restores a pending video update on teardown", async () => {
    const { videoBudget } = await import("./videoBudget");
    const audio = { track: { kind: "audio" }, setParameters: vi.fn() };
    let resolve!: () => void;
    const pending = new Promise<void>((done) => {
      resolve = done;
    });
    let encodings = [
      { rid: "v", maxBitrate: 120000, scaleResolutionDownBy: 2 },
    ];
    const send = vi.fn(async (params: { encodings: typeof encodings }) => {
      await pending;
      encodings = params.encodings;
    });
    const video = {
      track: { kind: "video" },
      getParameters: () => ({ encodings: structuredClone(encodings) }),
      setParameters: send,
    };
    const budget = videoBudget({
      getSenders: () => [audio, video],
    } as unknown as RTCPeerConnection);
    budget(200000);
    budget(100000);
    budget();
    expect(send).toHaveBeenCalledTimes(1);
    expect(send.mock.calls[0][0].encodings[0]).toMatchObject({
      maxBitrate: 120000,
      maxFramerate: 8,
    });
    resolve();
    await flush();
    expect(send).toHaveBeenCalledTimes(2);
    expect(encodings).toEqual([
      { rid: "v", maxBitrate: 120000, scaleResolutionDownBy: 2 },
    ]);
    expect(audio.setParameters).not.toHaveBeenCalled();
  });

  it("restores the previous cap if a pending rate change fails during release", async () => {
    const { videoBudget } = await import("./videoBudget");
    const sender = {
      track: { kind: "video" },
      getParameters: () => ({ encodings: [{ maxBitrate: 800000 }] }),
      setParameters: vi.fn().mockResolvedValue(undefined),
    };
    const budget = videoBudget({
      getSenders: () => [sender],
    } as unknown as RTCPeerConnection);
    budget(400000);
    await flush();
    sender.setParameters.mockRejectedValueOnce(new Error("renegotiated"));
    budget(160000);
    budget();
    await flush();
    expect(sender.setParameters.mock.calls[2][0].encodings).toEqual([
      { maxBitrate: 800000 },
    ]);
  });

  it("keeps file pacing when a WebView rejects video controls and retries on the next sample", async () => {
    const { callPressure } = await import("./callPressure");
    const sender = {
      track: { kind: "video" },
      getParameters: () => ({ encodings: [{ maxFramerate: 10 }] }),
      setParameters: vi
        .fn()
        .mockRejectedValueOnce(new Error("unsupported"))
        .mockResolvedValue(undefined),
    };
    const leg = callPressure("alice", {
      getSenders: () => [sender],
    } as unknown as RTCPeerConnection);
    for (let i = 1; i <= 4; i++) {
      leg.sample(feedback(i * 100, i, 0.1));
      await flush();
    }
    expect(sender.setParameters).toHaveBeenCalledTimes(2);
    expect(sender.setParameters.mock.calls[1][0].encodings[0]).toMatchObject({
      maxFramerate: 10,
      maxBitrate: 600000,
    });
    leg.release();
    await flush();
    expect(sender.setParameters.mock.calls[2][0].encodings).toEqual([
      { maxFramerate: 10 },
    ]);
    expect(reports().map(([, body]) => body.congested)).toEqual([true, false]);
  });

  it("keeps sparse audio feedback independent of more frequent healthy video reports", async () => {
    vi.useFakeTimers();
    const { callPressure } = await import("./callPressure");
    const leg = callPressure("alice");
    for (let i = 0; i <= 12; i++) {
      const report = Math.floor(i / 3);
      const data = new Map(feedback(i * 100, report, report <= 2 ? 0.12 : 0));
      data.set("camera", { packetsSent: i * 60 });
      data.set("video", {
        type: "remote-inbound-rtp",
        id: "video",
        localId: "camera",
        reportsReceived: i,
        fractionLost: 0,
      });
      leg.sample(data as unknown as RTCStatsReport);
      await vi.advanceTimersByTimeAsync(2000);
      if (i === 5) expect(reports()).toHaveLength(0);
      if (i === 6 || i === 10)
        expect(reports().map(([, body]) => body.congested)).toEqual([true]);
    }
    expect(reports().map(([, body]) => body.congested)).toEqual([true, false]);
  });

  it("expires a stalled leg even as a second leg keeps renewing the same owner", async () => {
    vi.useFakeTimers();
    const { uploadHint } = await import("./callPressure");
    const stalled = uploadHint("alice");
    const current = uploadHint("alice");
    const other = uploadHint("bob");
    stalled(48);
    other(192);
    await vi.advanceTimersByTimeAsync(4000);
    current(128);
    await vi.advanceTimersByTimeAsync(6000);
    current(128);
    await vi.advanceTimersByTimeAsync(1);
    stalled();
    current();
    other();
    await vi.advanceTimersByTimeAsync(1);
    expect(reports().map(([, body]) => [body.owner, body.uploadKib])).toEqual([
      ["alice", 48],
      ["bob", 192],
      ["alice", 48],
      ["alice", 128],
      ["alice", undefined],
      ["bob", undefined],
    ]);
  });

  it("shares pressure across legs, distinguishes a slow route from rising RTT and coalesces recovery", async () => {
    const { callPressure } = await import("./callPressure");
    const first = callPressure("alice");
    const second = callPressure("alice");
    for (let i = 1; i <= 3; i++) {
      first.sample(feedback(i * 90, i, 0, 0.5));
      second.sample(feedback(10, i, 0.4));
    }
    expect(reports()).toEqual([]);
    let done!: () => void;
    invoke.mockReturnValueOnce(
      new Promise<void>((resolve) => {
        done = resolve;
      }),
    );
    for (let i = 4; i <= 6; i++) {
      first.sample(feedback(i * 90, i, 0, 0.7));
      second.sample(feedback(i * 90, i, 0.15));
    }
    first.release();
    second.sample(feedback(630, 7, 0));
    second.sample(feedback(720, 8, 0));
    expect(reports()).toHaveLength(1);
    done();
    await flush();
    expect(reports().map(([, body]) => body.congested)).toEqual([true, false]);
  });
});
