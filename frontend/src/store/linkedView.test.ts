import {
  desktopPolicy,
  detachDesktop,
  useDesktopPolicy,
  prepareView,
  pausePreparedInput,
  prepareIncomingView,
  revokePreparedView,
  usePreparedView,
} from "./preparedView";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  chooseDisplay,
  releaseDisplay,
  LinkedView,
  dispatchLinkedView,
  stopLinkedView,
  clearLinkedActivity,
  useLinkedActivity,
} from "./linkedView";
import { calls, desktops, linkedInput } from "@/lib/api/calls";
import { chat } from "@/lib/api/chat";
import { gatherComplete } from "./calls";

vi.mock("./calls", () => ({
  gatherComplete: vi.fn(async () => "local"),
  hasSiteRelay: () => false,
}));
const id = "11111111-1111-4111-8111-111111111111";
const frame = (type = "offer", from = "viewer", session = id) =>
  dispatchLinkedView({
    from,
    payload:
      "linked-view/1 " + JSON.stringify({ id: session, type, sdp: "remote" }),
  });
const picker = vi.fn();
const update = vi.fn();
const stop = vi.fn();
const track = {
  readyState: "live",
  stop,
  getSettings: () => ({ displaySurface: "window" }),
};
const capture = { getTracks: () => [track], getVideoTracks: () => [track] };
const host = () => new LinkedView("viewer", "owner", true, update);
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("navigator", { mediaDevices: { getDisplayMedia: picker } });
  vi.spyOn(calls, "signal").mockResolvedValue();
  vi.spyOn(calls, "iceServers").mockResolvedValue([]);
  vi.spyOn(chat, "getDeviceSyncStatus").mockResolvedValue([]);
});
afterEach(() => {
  revokePreparedView();
  stopLinkedView();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});
it("only a selected sender can request approval and the request never opens capture", () => {
  expect(dispatchLinkedView({ from: "viewer", payload: "{}" })).toBe(false);
  frame();
  expect(host().start()).toBe(true);
  expect(host().start()).toBe(false);
  frame("offer", "other");
  dispatchLinkedView({ from: "viewer", payload: "linked-view/1 {" });
  expect(update).not.toHaveBeenCalled();
  frame();
  frame();
  expect(update).toHaveBeenCalledTimes(1);
  expect(update).toHaveBeenCalledWith({ phase: "approve" });
  expect(picker).not.toHaveBeenCalled();
  frame("stop", "viewer", id.replace("1", "2"));
  expect(update).toHaveBeenCalledTimes(1);
  frame("stop");
  expect(update).toHaveBeenLastCalledWith({
    phase: "ended",
    endReason: "peerEnded",
  });
  expect(calls.signal).not.toHaveBeenCalled();
});
it.each([
  [true, undefined, true],
  [false, undefined, false],
  [true, "browser", false],
  [true, "", false],
] as const)(
  "limits missing surface metadata to Linux portal viewing (native %s, surface %s)",
  async (native, displaySurface, accepted) => {
    vi.stubGlobal("window", native ? { __TAURI_INTERNALS__: {} } : {});
    vi.stubGlobal("navigator", {
      userAgent: "X11; Linux x86_64",
      mediaDevices: { getDisplayMedia: picker },
    });
    const selected = { ...track, getSettings: () => ({ displaySurface }) };
    picker.mockResolvedValueOnce({
      getTracks: () => [selected],
      getVideoTracks: () => [selected],
    });
    const watch = vi.spyOn(linkedInput, "watch");
    const result = chooseDisplay(
      "owner",
      vi.fn(),
      new AbortController().signal,
    );
    if (accepted) {
      expect(await result).toBe(selected);
      releaseDisplay(await result);
    } else await expect(result).rejects.toThrow("Unsupported capture");
    expect(watch).not.toHaveBeenCalled();
    expect(stop).toHaveBeenCalledOnce();
  },
);
it("rejects approval after elapsed setup time before the timer fires", async () => {
  const view = host();
  view.start();
  frame();
  picker.mockResolvedValue(capture);
  vi.spyOn(performance, "now").mockReturnValue(performance.now() + 60_000);
  await view.approve();
  expect(picker).not.toHaveBeenCalled();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    endReason: "setupExpired",
  });
  expect(vi.getTimerCount()).toBe(0);
});

it("expires waiting and rejects late approval", async () => {
  const view = host();
  view.start();
  frame();
  vi.advanceTimersByTime(60000);
  await view.approve();
  expect(picker).not.toHaveBeenCalled();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    endReason: "setupExpired",
  });
  expect(vi.getTimerCount()).toBe(0);
});
it("treats an aborted display picker as cancellation without offering permission repair", async () => {
  const view = host();
  view.start();
  frame();
  picker.mockRejectedValueOnce(new DOMException("closed", "AbortError"));
  await view.approve();
  expect(update).toHaveBeenLastCalledWith({
    phase: "ended",
    endReason: "pickerCancelled",
  });
  await view.approve();
  expect(picker).toHaveBeenCalledOnce();
  expect(calls.iceServers).not.toHaveBeenCalled();
});
it("stops a late picker result after runtime replacement without disturbing the new host", async () => {
  const view = host();
  view.start();
  frame();
  picker.mockResolvedValueOnce(capture);
  const pending = view.approve();
  expect(update.mock.lastCall![0]).toMatchObject({
    phase: "connecting",
    choosingDisplay: true,
  });
  stopLinkedView();
  const next = host();
  expect(next.start()).toBe(true);
  await pending;
  expect(stop).toHaveBeenCalledOnce();
  expect(chat.getDeviceSyncStatus).not.toHaveBeenCalled();
  expect(calls.signal).not.toHaveBeenCalled();
  expect(host().start()).toBe(false);
});
it("rechecks the certified device before negotiating", async () => {
  const view = host();
  view.start();
  frame();
  picker.mockResolvedValueOnce(capture);
  await view.approve();
  expect(stop).toHaveBeenCalledOnce();
  expect(calls.iceServers).not.toHaveBeenCalled();
  expect(update).toHaveBeenLastCalledWith({ phase: "failed" });
});
it("negotiates send-only once and releases the track when the viewer stops", async () => {
  const { video, close } = mockConnection();
  const view = host();
  view.start();
  frame();
  picker.mockResolvedValueOnce(capture);
  await view.approve();
  await view.approve();
  expect(video.direction).toBe("sendonly");
  expect(video.sender.replaceTrack).toHaveBeenCalledWith(track);
  expect(calls.signal).toHaveBeenCalledWith(
    "viewer",
    expect.stringContaining('"type":"answer"'),
  );
  frame("stop");
  expect(close).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["replace", "cancel", "late", "pending", "reject"])(
  "keeps attended display replacement scoped to the visit on %s",
  async (mode) => {
    const { video } = mockConnection();
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    const view = host();
    view.start();
    frame();
    picker.mockResolvedValueOnce(capture);
    await view.approve();
    Object.assign(pc, { connectionState: "connected" });
    pc.onconnectionstatechange!({} as Event);
    const next = { ...track, stop: vi.fn() };
    const stream = { getTracks: () => [next], getVideoTracks: () => [next] };
    let finish!: () => void;
    if (mode === "cancel") picker.mockRejectedValueOnce(new Error("cancel"));
    else picker.mockResolvedValueOnce(stream);
    if (mode === "pending")
      video.sender.replaceTrack.mockReturnValueOnce(
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
      );
    if (mode === "reject")
      video.sender.replaceTrack.mockRejectedValueOnce(new Error("unsupported"));
    const task = view.changeDisplay();
    await view.changeDisplay();
    if (mode === "late") view.close();
    if (mode === "pending") {
      await vi.advanceTimersByTimeAsync(1);
      view.close();
      expect(next.stop).toHaveBeenCalledOnce();
      finish();
    }
    await task;
    expect(picker).toHaveBeenCalledTimes(2);
    if (mode === "replace") {
      expect(video.sender.replaceTrack).toHaveBeenLastCalledWith(next);
      expect(stop).toHaveBeenCalledOnce();
      expect(next.stop).not.toHaveBeenCalled();
    } else if (mode === "cancel" || mode === "reject")
      expect(stop).not.toHaveBeenCalled();
    view.close();
    expect(stop).toHaveBeenCalledOnce();
    expect(next.stop).toHaveBeenCalledTimes(mode === "cancel" ? 0 : 1);
  },
);

function mockConnection() {
  const video = {
    receiver: { track: { kind: "video" } },
    sender: {
      replaceTrack: vi.fn(),
      getParameters: () => ({ encodings: [{}] }),
      setParameters: vi.fn(),
    },
    direction: "",
  };
  const close = vi.fn();
  vi.stubGlobal(
    "RTCPeerConnection",
    class {
      getTransceivers = () => [video];
      setRemoteDescription = vi.fn();
      setLocalDescription = vi.fn();
      createAnswer = vi.fn();
      createOffer = vi.fn();
      addTransceiver = vi.fn();
      close = close;
    },
  );
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      device_id: "viewer",
      phase: "disabled",
      pending_attachments: 0,
      error: null,
    },
  ]);
  return { video, close };
}

function incoming(from: string, session = id) {
  const event = {
    from,
    payload:
      "linked-view/1 " +
      JSON.stringify({ id: session, type: "offer", sdp: "remote" }),
  };
  prepareIncomingView(event);
  dispatchLinkedView(event);
}

function mockInputHost() {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  vi.stubGlobal("navigator", {
    userAgent: "Windows NT 10.0",
    mediaDevices: { getDisplayMedia: picker },
  });
  vi.spyOn(linkedInput, "watch").mockResolvedValue({
    generation: 42,
    release: vi.fn(),
  });
}

function prepareCapture() {
  const cloneStop = vi.fn();
  const source = {
    ...track,
    enabled: true,
    muted: false,
    clone: vi.fn(() => ({
      ...track,
      muted: false,
      enabled: false,
      stop: cloneStop,
    })),
  };
  picker.mockResolvedValueOnce({
    getTracks: () => [source],
    getVideoTracks: () => [source],
  });
  return { source, cloneStop };
}

it("does not treat an aborted native observer after capture as picker dismissal", async () => {
  mockInputHost();
  prepareCapture();
  vi.mocked(linkedInput.watch).mockRejectedValueOnce(
    new DOMException("observer", "AbortError"),
  );
  expect(await prepareView("owner", "viewer")).toBe("prepareFailed");
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(calls.iceServers).not.toHaveBeenCalled();
});

it("allows repeat viewing by the selected PC only, without reopening the picker", async () => {
  const { video } = mockConnection();
  const { source, cloneStop } = prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  expect(source.enabled).toBe(false);
  incoming("outsider");
  expect(source.clone).not.toHaveBeenCalled();
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(1);
  expect(video.sender.replaceTrack).toHaveBeenCalledOnce();
  expect(source.clone.mock.results[0].value.enabled).toBe(true);
  frame("stop");
  expect(cloneStop).toHaveBeenCalledOnce();
  expect(stop).not.toHaveBeenCalled();
  incoming("viewer");
  expect(source.clone).toHaveBeenCalledOnce();
  incoming("viewer", id.replace("1", "2"));
  await vi.advanceTimersByTimeAsync(1);
  expect(video.sender.replaceTrack).toHaveBeenCalledTimes(2);
  expect(picker).toHaveBeenCalledOnce();
  revokePreparedView();
  expect(cloneStop).toHaveBeenCalledTimes(2);
  expect(stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
  incoming("viewer", id.replace("1", "3"));
  expect(source.clone).toHaveBeenCalledTimes(2);
});
it.each(["replace", "clear", "revoke"])(
  "attributes a delayed peer stop only to its interrupted prepared visit after %s",
  async (mode) => {
    const { close } = mockConnection();
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    const { cloneStop } = prepareCapture();
    expect(await prepareView("owner", "viewer")).toBe("ready");
    incoming("viewer");
    await vi.advanceTimersByTimeAsync(1);
    Object.assign(pc, { connectionState: "connected" });
    pc.onconnectionstatechange!({} as Event);
    Object.assign(pc, { connectionState: "disconnected" });
    pc.onconnectionstatechange!({} as Event);
    expect(close).toHaveBeenCalledOnce();
    expect(cloneStop).toHaveBeenCalledOnce();
    const outcomes = () =>
      useLinkedActivity.getState().visits.map((v) => v.outcome);
    expect(outcomes()).toEqual(["connectionLost"]);
    expect(calls.signal).toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"type":"interrupted"'),
    );
    const stopVisit = (from: string, visit: string) => {
      const frame = {
        from,
        payload: "linked-view/1 " + JSON.stringify({ type: "stop", id: visit }),
      };
      prepareIncomingView(frame);
      dispatchLinkedView(frame);
    };
    if (mode === "clear") clearLinkedActivity("owner");
    if (mode === "revoke") revokePreparedView();
    if (mode === "replace") {
      incoming("viewer", id.replace("1", "2"));
      stopVisit("other", id);
      stopVisit("viewer", id.replace("1", "3"));
      expect(outcomes()).toEqual(["connectionLost"]);
    }
    stopVisit("viewer", id);
    stopVisit("viewer", id);
    expect(outcomes()).toEqual(
      mode === "clear"
        ? []
        : [mode === "replace" ? "peerEnded" : "connectionLost"],
    );
    if (mode === "replace") {
      expect(usePreparedView.getState().status?.phase).toBe("connecting");
      expect(close).toHaveBeenCalledOnce();
    }
  },
);

it.each(["host", "relay", "unsupported"])(
  "applies best-effort %s video limits only after connection",
  async (route) => {
    const { video } = mockConnection();
    if (route === "unsupported")
      video.sender.setParameters.mockRejectedValue(new Error("unsupported"));
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    const view = host();
    view.start();
    frame();
    picker.mockResolvedValueOnce(capture);
    await view.approve();
    expect(video.sender.setParameters).not.toHaveBeenCalled();
    Object.assign(pc, {
      connectionState: "connected",
      getStats: async () => selectedPair(route === "relay" ? "relay" : "host"),
    });
    pc.onconnectionstatechange!({} as Event);
    await vi.advanceTimersByTimeAsync(1);
    expect(video.sender.setParameters).toHaveBeenCalledWith({
      encodings: [
        {
          maxBitrate: route === "relay" ? 2000000 : 4000000,
          maxFramerate: route === "relay" ? 10 : 15,
        },
      ],
      degradationPreference: "balanced",
    });
    expect(update).toHaveBeenLastCalledWith(
      expect.objectContaining({ phase: "sharing" }),
    );
    view.close();
  },
);

it.each(["connecting", "sharing"])(
  "ends only the selected %s visit and preserves the original grant",
  async (phase) => {
    const { close } = mockConnection();
    mockInputHost();
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    const { source, cloneStop } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    const authorize = vi
      .spyOn(linkedInput, "authorize")
      .mockResolvedValue("token");
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    expect(await prepareView("owner", "viewer", true, "Laptop")).toBe("ready");
    const status = () => usePreparedView.getState().status!;
    const until = status().until;
    expect(status().disconnect).toBeUndefined();
    incoming("viewer");
    if (phase === "sharing") {
      await vi.advanceTimersByTimeAsync(1);
      Object.defineProperty(pc, "connectionState", { value: "connected" });
      Object.assign(pc, { getStats: async () => selectedPair("relay") });
      pc.onconnectionstatechange!({} as Event);
      await vi.advanceTimersByTimeAsync(1);
      expect(status().route).toBe("turn");
    }
    expect(status().phase).toBe(phase);
    const disconnect = status().disconnect!;
    disconnect();
    await vi.advanceTimersByTimeAsync(1);
    expect(status().route).toBeUndefined();
    expect(useLinkedActivity.getState().visits).toEqual(
      phase === "sharing"
        ? [
            {
              peer: "viewer",
              host: true,
              control: false,
              route: "turn",
              startedAt: expect.any(Number),
              endedAt: expect.any(Number),
              outcome: "ended",
            },
          ]
        : [],
    );
    expect(status()).toMatchObject({
      phase: "ready",
      peer: "viewer",
      peerName: "Laptop",
      control: true,
      until,
    });
    expect(status().disconnect).toBeUndefined();
    expect(cloneStop).toHaveBeenCalledOnce();
    expect(stop).not.toHaveBeenCalled();
    expect(end).not.toHaveBeenCalled();
    expect(calls.signal).toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"type":"stop"'),
    );
    if (phase === "connecting") expect(calls.signal).toHaveBeenCalledOnce();
    else expect(close).toHaveBeenCalledOnce();
    incoming("viewer");
    expect(status().phase).toBe("ready");
    incoming("viewer", id.replace("1", "2"));
    await vi.advanceTimersByTimeAsync(1);
    disconnect();
    expect(status()).toMatchObject({
      phase: "connecting",
      control: true,
      until,
    });
    expect(authorize).toHaveBeenCalledOnce();
    expect(source.clone).toHaveBeenCalledTimes(2);
    expect(cloneStop).toHaveBeenCalledOnce();
    revokePreparedView();
    expect(end).toHaveBeenCalledExactlyOnceWith("token");
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each(["picker", "idle", "negotiating"])(
  "retires a muted source before its event while %s",
  async (when) => {
    mockConnection();
    const { source } = prepareCapture();
    source.muted = when === "picker";
    expect(await prepareView("owner", "viewer")).toBe(
      when === "picker" ? "prepareFailed" : "ready",
    );
    if (when === "idle") source.muted = true;
    incoming("viewer");
    if (when === "negotiating") source.muted = true;
    await vi.advanceTimersByTimeAsync(1);
    expect(usePreparedView.getState().status).toBeNull();
    expect(stop).toHaveBeenCalledOnce();
    expect(calls.signal).not.toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"answer"'),
    );
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("revokes an interrupted clone even if setup timeout fires before the media event", async () => {
  mockConnection();
  const { source, cloneStop } = prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(1);
  source.clone.mock.results[0].value.readyState = "ended";
  await vi.advanceTimersByTimeAsync(60_000);
  expect(usePreparedView.getState().status).toBeNull();
  expect(stop).toHaveBeenCalledOnce();
  expect(cloneStop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it("ignores late mute callbacks from a released visit but retires the current clone", async () => {
  mockConnection();
  const { source, cloneStop } = prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(1);
  const first = source.clone.mock.results[0].value;
  const stale = first.onmute;
  frame("stop");
  expect(first.onmute).toBeNull();
  expect(first.onended).toBeNull();
  incoming("viewer", id.replace("1", "2"));
  await vi.advanceTimersByTimeAsync(1);
  stale();
  expect(usePreparedView.getState().status?.phase).toBe("connecting");
  source.clone.mock.results[1].value.onmute();
  expect(usePreparedView.getState().status).toBeNull();
  expect(cloneStop).toHaveBeenCalledTimes(2);
  expect(stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["source", "clone"])(
  "blocks queued input after %s mute before event delivery",
  async (target) => {
    mockConnection();
    mockInputHost();
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    const { source, cloneStop } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    source.clone.mockImplementation(() => ({
      ...track,
      muted: false,
      enabled: false,
      stop: cloneStop,
      getSettings: source.getSettings,
    }));
    vi.spyOn(linkedInput, "authorize").mockResolvedValue("grant");
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    const deliver = vi.spyOn(linkedInput, "deliver").mockResolvedValue();
    expect(await prepareView("owner", "viewer", true)).toBe("ready");
    const event = {
      from: "viewer",
      payload:
        "linked-view/1 " +
        JSON.stringify({
          id,
          type: "offer",
          sdp: "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
        }),
    };
    prepareIncomingView(event);
    dispatchLinkedView(event);
    await vi.advanceTimersByTimeAsync(1);
    const channel = {
      label: "mesh-linked-input/1/" + id,
      ordered: true,
      readyState: "open",
      bufferedAmount: 0,
      close: vi.fn(),
      send: vi.fn(),
      onmessage: undefined as undefined | ((event: { data: string }) => void),
    };
    pc.ondatachannel!({ channel } as unknown as RTCDataChannelEvent);
    await vi.advanceTimersByTimeAsync(1);
    expect(deliver).toHaveBeenCalledOnce();
    const { epoch } = JSON.parse(channel.send.mock.calls[0][0]);
    channel.onmessage!({
      data: JSON.stringify({
        epoch,
        seq: 1,
        input: { kind: "key", key: "k", command: false },
      }),
    });
    const interrupted =
      target === "source" ? source : source.clone.mock.results[0].value;
    interrupted.muted = true;
    await vi.advanceTimersByTimeAsync(1);
    expect(deliver).toHaveBeenCalledOnce();
    expect(end).toHaveBeenCalledWith("grant");
    expect(channel.close).toHaveBeenCalledOnce();
    expect(usePreparedView.getState().status).toBeNull();
    interrupted.muted = false;
    incoming("viewer", id.replace("1", "2"));
    expect(source.clone).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("retires pending capture when local authorization is canceled", async () => {
  mockConnection();
  prepareCapture();
  const result = prepareView("owner", "viewer");
  revokePreparedView();
  expect(await result).toBe("cancelled");
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
});
it("rechecks membership after a sync change and drops the reserved capture", async () => {
  mockConnection();
  prepareCapture();
  await prepareView("owner", "viewer");
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([]);
  notifySyncInvalidation({
    owner: "owner",
    kind: "state",
    scope: "sync_status",
  });
  await vi.advanceTimersByTimeAsync(1);
  expect(usePreparedView.getState().status).toBeNull();
  expect(usePreparedView.getState().lostMembershipFor).toBe("owner");
  expect(stop).toHaveBeenCalledOnce();
});
function rosterChanged() {
  notifySyncInvalidation({
    owner: "owner",
    kind: "state",
    scope: "sync_status",
  });
}

it("coalesces invalidations during the first read before accepting offers", async () => {
  mockConnection();
  const { source } = prepareCapture();
  const read = vi.mocked(chat.getDeviceSyncStatus);
  const roster = await read("owner");
  read.mockClear();
  let resolve!: (rows: typeof roster) => void;
  read
    .mockImplementationOnce(
      () =>
        new Promise((done) => {
          resolve = done;
        }),
    )
    .mockResolvedValue([]);
  const opening = prepareView("owner", "viewer");
  await vi.advanceTimersByTimeAsync(1);
  for (let i = 0; i < 20; i++) rosterChanged();
  incoming("viewer");
  expect(source.clone).not.toHaveBeenCalled();
  expect(read).toHaveBeenCalledOnce();
  resolve(roster);
  expect(await opening).toBe("devicesFailed");
  expect(read).toHaveBeenCalledTimes(2);
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  rosterChanged();
  expect(read).toHaveBeenCalledTimes(2);
  expect(vi.getTimerCount()).toBe(0);
});

it("does not let an old membership read retire a replacement grant", async () => {
  mockConnection();
  const old = prepareCapture();
  old.source.stop = vi.fn();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  let finish!: () => void;
  vi.mocked(chat.getDeviceSyncStatus).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve([]);
      }),
  );
  rosterChanged();
  revokePreparedView();
  expect(old.source.stop).toHaveBeenCalledOnce();
  prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  finish();
  await vi.advanceTimersByTimeAsync(1);
  expect(stop).not.toHaveBeenCalled();
  expect(usePreparedView.getState().status?.phase).toBe("ready");
  expect(vi.getTimerCount()).toBe(1);
});

it("stops a connected visit on removal but ignores unrelated sync events", async () => {
  const { close } = mockConnection();
  const pc = new RTCPeerConnection();
  vi.stubGlobal("RTCPeerConnection", function () {
    return pc;
  });
  const { cloneStop } = prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(1);
  Object.defineProperty(pc, "connectionState", { value: "connected" });
  pc.onconnectionstatechange!({} as Event);
  expect(usePreparedView.getState().status?.phase).toBe("sharing");
  const read = vi
    .mocked(chat.getDeviceSyncStatus)
    .mockClear()
    .mockResolvedValue([]);
  notifySyncInvalidation({
    owner: "other",
    kind: "state",
    scope: "sync_status",
  });
  notifySyncInvalidation({
    owner: "owner",
    kind: "state",
    scope: "read_receipts",
  });
  expect(read).not.toHaveBeenCalled();
  rosterChanged();
  await vi.advanceTimersByTimeAsync(1);
  expect(close).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(cloneStop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["initial", "answer"])(
  "retires the entire prepared grant on a failed %s visit check",
  async (stage) => {
    mockConnection();
    const { source, cloneStop } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    mockInputHost();
    vi.spyOn(linkedInput, "authorize").mockResolvedValue("token");
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    expect(await prepareView("owner", "viewer", true)).toBe("ready");
    const read = vi.mocked(chat.getDeviceSyncStatus);
    if (stage === "answer") {
      read
        .mockResolvedValueOnce(await read("owner"))
        .mockRejectedValueOnce(new Error("roster unavailable"));
    } else read.mockResolvedValueOnce([]);
    incoming("viewer");
    await vi.advanceTimersByTimeAsync(1);
    expect(usePreparedView.getState().status).toBeNull();
    expect(stop).toHaveBeenCalledOnce();
    expect(cloneStop).toHaveBeenCalledOnce();
    expect(end).toHaveBeenCalledExactlyOnceWith("token");
    expect(calls.signal).not.toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"answer"'),
    );
    incoming("viewer", id.replace("1", "2"));
    expect(source.clone).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each(["elapsed", "rollback"])(
  "retires the capture before admitting a late visit (%s)",
  async (clock) => {
    mockConnection();
    prepareCapture();
    expect(await prepareView("owner", "viewer")).toBe("ready");
    if (clock === "elapsed")
      vi.spyOn(performance, "now").mockReturnValue(
        performance.now() + 8 * 3600000,
      );
    else vi.setSystemTime(Date.now() - 1);
    incoming("viewer");
    expect(usePreparedView.getState().status).toBeNull();
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each([0, 30, 240] as const)(
  "enforces host visit minutes %i independently of grant expiry",
  async (visitMinutes) => {
    mockConnection();
    const pc = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    mockInputHost();
    const { cloneStop } = prepareCapture();
    const limits = { windowHours: 1 as const, visitMinutes };
    expect(await prepareView("owner", "viewer", false, undefined, limits)).toBe(
      "ready",
    );
    expect(linkedInput.watch).toHaveBeenCalledWith(
      "owner",
      expect.any(Function),
      limits,
    );
    incoming("viewer");
    await vi.advanceTimersByTimeAsync(1);
    expect(calls.signal).toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"visitMinutes":' + visitMinutes),
    );
    Object.assign(pc, { connectionState: "connected" });
    pc.onconnectionstatechange!({} as Event);
    await vi.advanceTimersByTimeAsync(600001);
    expect(cloneStop).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(1200000);
    expect(cloneStop).toHaveBeenCalledTimes(visitMinutes === 30 ? 1 : 0);
    await vi.advanceTimersByTimeAsync(1800000);
    expect(stop).toHaveBeenCalledOnce();
    expect(cloneStop).toHaveBeenCalledOnce();
    expect(usePreparedView.getState().status).toBeNull();
  },
);

it("keeps an open-ended grant local to the current capture and adds no idle timer", async () => {
  mockConnection();
  prepareCapture();
  expect(
    await prepareView("owner", "viewer", false, undefined, {
      windowHours: 0,
      visitMinutes: 0,
    }),
  ).toBe("ready");
  expect(vi.getTimerCount()).toBe(0);
  vi.advanceTimersByTime(30 * 86400000);
  expect(usePreparedView.getState().status?.phase).toBe("ready");
  revokePreparedView();
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
});

it("refuses invalid limits before opening the system picker", async () => {
  expect(
    await prepareView("owner", "viewer", false, undefined, {
      windowHours: 8,
      visitMinutes: -1 as 10,
    }),
  ).toBe("prepareFailed");
  expect(picker).not.toHaveBeenCalled();
});

it("does not renew the original grant when an offer arrives before expiry", async () => {
  mockConnection();
  const { cloneStop } = prepareCapture();
  await prepareView("owner", "viewer");
  vi.advanceTimersByTime(8 * 3600000 - 5);
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(5);
  expect(cloneStop).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

async function startViewer(
  stats = new Map<string, unknown>(),
  control = false,
) {
  mockConnection();
  const channel = {
    label: "",
    ordered: true,
    readyState: "open",
    bufferedAmount: 0,
    send: vi.fn(),
    close: vi.fn(),
    onmessage: null as null | ((event: { data: string }) => void),
  };
  const pc = {
    connectionState: "connecting",
    onconnectionstatechange: undefined as undefined | (() => void),
    onicecandidateerror: null as
      null | ((event: { errorCode: number; url?: string }) => void),
    createDataChannel: (label: string) => Object.assign(channel, { label }),
    addTransceiver: vi.fn(),
    createOffer: vi.fn(),
    setLocalDescription: vi.fn(),
    setRemoteDescription: vi.fn().mockResolvedValue(undefined),
    getStats: async () => stats,
    close: vi.fn(),
    ontrack: undefined as
      undefined | ((event: { track: MediaStreamTrack }) => void),
  };
  vi.stubGlobal("RTCPeerConnection", function () {
    return pc;
  });
  vi.stubGlobal("MediaStream", class {});
  const view = new LinkedView(
    "viewer",
    "owner",
    false,
    update,
    undefined,
    control,
  );
  expect(view.start()).toBe(true);
  if (control) {
    vi.spyOn(linkedInput, "verifyController").mockResolvedValue();
    await view.verify();
    channel.onmessage!({ data: JSON.stringify({ epoch: id }) });
  }
  await vi.advanceTimersByTimeAsync(1);
  const video = {
    kind: "video",
    readyState: "live",
    muted: false,
    stop: vi.fn(),
    onmute: null as null | (() => void),
  };
  pc.ontrack!({ track: video as unknown as MediaStreamTrack });
  const stream = update.mock.lastCall![0].stream as MediaStream;
  let callback: VideoFrameRequestCallback;
  const player = {
    srcObject: stream,
    paused: false,
    requestVideoFrameCallback: vi.fn((next: VideoFrameRequestCallback) => {
      callback = next;
      return 7;
    }),
    cancelVideoFrameCallback: vi.fn(),
  };
  const present = (offset = 0) =>
    callback(performance.now(), {
      presentationTime: performance.now() + offset,
    } as VideoFrameCallbackMetadata);
  const play = () =>
    view.firstFrame(stream, player as unknown as HTMLVideoElement);
  return { view, video, pc, stream, channel, player, play, present };
}

it.each([
  ["turn:relay.test:3478?transport=tcp", false, "relayUnreachable"],
  ["turns:relay.test:5349", false, "relayUnreachable"],
  ["stun:discovery.test:3478", false, undefined],
  ["", false, undefined],
  ["turn:relay.test:3478", true, "relayQuota"],
] as const)(
  "classifies empty ICE gathering for %s (quota %s) without sending an offer",
  async (url, quota, endReason) => {
    const { close } = mockConnection();
    let closedWhileGathering = false;
    vi.mocked(gatherComplete).mockImplementationOnce(async (pc) => {
      const report = (errorCode: number) =>
        pc.onicecandidateerror!.call(pc, {
          errorCode,
          url,
        } as RTCPeerConnectionIceErrorEvent);
      report(701);
      if (quota) report(486);
      report(701);
      closedWhileGathering = close.mock.calls.length > 0;
      throw new Error("No media candidate");
    });
    const view = new LinkedView("viewer", "owner", false, update);
    expect(view.start()).toBe(true);
    await vi.advanceTimersByTimeAsync(1);
    expect(gatherComplete).toHaveBeenCalledOnce();
    expect(closedWhileGathering).toBe(false);
    expect(update).toHaveBeenLastCalledWith({ phase: "failed", endReason });
    expect(close).toHaveBeenCalledOnce();
    expect(calls.signal).toHaveBeenCalledOnce();
    expect(calls.signal).toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"type":"stop"'),
    );
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each([486, 701])(
  "reports TURN quota only on confirmed allocation rejection (%s)",
  async (errorCode) => {
    const { pc } = await startViewer();
    pc.onicecandidateerror!({ errorCode });
    pc.onicecandidateerror!({ errorCode: 701, url: "turn:relay.test" });
    expect(pc.close).not.toHaveBeenCalled();
    pc.connectionState = "failed";
    pc.onconnectionstatechange!();
    expect(update).toHaveBeenLastCalledWith({
      phase: "failed",
      endReason: errorCode === 486 ? "relayQuota" : "connectionLost",
    });
    expect(pc.onicecandidateerror).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("allows a working route after a TURN rejection without relabeling later connection loss", async () => {
  const { pc, play } = await startViewer();
  pc.onicecandidateerror!({ errorCode: 486 });
  play();
  expect(update.mock.lastCall![0].phase).toBe("viewing");
  pc.connectionState = "disconnected";
  pc.onconnectionstatechange!();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    endReason: "connectionLost",
  });
  expect(vi.getTimerCount()).toBe(0);
});

it("preserves explicit cancellation even when a TURN allocation failed", async () => {
  const { pc, view } = await startViewer();
  pc.onicecandidateerror!({ errorCode: 486 });
  view.close();
  expect(update).toHaveBeenLastCalledWith({ phase: "ended" });
  expect(pc.onicecandidateerror).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it("only treats a matching prepared interruption as network loss during playback", async () => {
  const { view, play, pc } = await startViewer();
  play();
  const visit = JSON.parse(
    vi.mocked(calls.signal).mock.calls[0][1].slice("linked-view/1 ".length),
  ).id;
  const interrupt = (id: string) =>
    dispatchLinkedView({
      from: "viewer",
      payload: "linked-view/1 " + JSON.stringify({ type: "interrupted", id }),
    });
  interrupt(id);
  expect(pc.close).not.toHaveBeenCalled();
  interrupt(visit);
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    endReason: "connectionLost",
  });
  expect(pc.close).toHaveBeenCalledOnce();
  const cancel = vi.fn();
  const unwatch = view.watchRecovery(cancel);
  frame("stop", "other", visit);
  frame("stop", "viewer", id);
  expect(cancel).not.toHaveBeenCalled();
  frame("stop", "viewer", visit);
  expect(cancel).toHaveBeenCalledOnce();
  unwatch();
});

it.each(["disconnected", "failed"])(
  "retires control on %s and ignores late events after a fresh attempt",
  async (state) => {
    const { pc, play, present, channel, video } = await startViewer(
      undefined,
      true,
    );
    play();
    present();
    const late = pc.onconnectionstatechange!;
    pc.connectionState = state;
    late();
    expect(update).toHaveBeenLastCalledWith({
      phase: "failed",
      endReason: "connectionLost",
    });
    expect(channel.close).toHaveBeenCalledOnce();
    expect(video.stop).toHaveBeenCalledOnce();
    expect(pc.close).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
    const next = new LinkedView(
      "viewer",
      "owner",
      false,
      update,
      undefined,
      true,
    );
    expect(next.start()).toBe(true);
    late();
    expect(update).toHaveBeenLastCalledWith({ phase: "verify" });
    expect(linkedInput.verifyController).toHaveBeenCalledOnce();
  },
);

it.each(["timer", "wall", "elapsed"])(
  "reports visit expiry even when the deadline timer is delayed (%s)",
  async (delayed) => {
    const { view, play, pc } = await startViewer();
    play();
    if (delayed !== "timer") {
      if (delayed === "wall") vi.setSystemTime(Date.now() + 600000);
      else
        vi.spyOn(performance, "now").mockReturnValue(
          performance.now() + 600000,
        );
      view.receive("{}");
    } else vi.advanceTimersByTime(600000);
    expect(update).toHaveBeenLastCalledWith({
      phase: "ended",
      endReason: "visitExpired",
    });
    expect(pc.close).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("ends a frozen live visit on the existing heartbeat without another input", async () => {
  const { channel, play, present, player } = await startViewer(undefined, true);
  play();
  present();
  await vi.advanceTimersByTimeAsync(1100);
  present();
  await vi.advanceTimersByTimeAsync(1000);
  expect(channel.close).not.toHaveBeenCalled();
  channel.onmessage!({ data: JSON.stringify({ epoch: id }) });
  await vi.advanceTimersByTimeAsync(1950);
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playbackStopped",
  });
  expect(player.cancelVideoFrameCallback).toHaveBeenCalledWith(7);
  present();
  expect(player.requestVideoFrameCallback).toHaveBeenCalledTimes(3);
  expect(vi.getTimerCount()).toBe(0);
});

it("accepts sub-millisecond frame clock skew without extending the deadline", async () => {
  const { view, play, present, channel } = await startViewer(undefined, true);
  const key = { kind: "key", key: "k", command: false } as const;
  channel.send.mockClear();
  play();
  present(0.10000009537);
  view.input(key);
  expect(channel.send).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(2000);
  view.input(key);
  expect(channel.send).toHaveBeenCalledOnce();
  expect(channel.close).toHaveBeenCalledOnce();
});

it.each([2, NaN, -2000])(
  "rejects an invalid presentation offset of %s ms",
  async (offset) => {
    const { play, present, channel } = await startViewer(undefined, true);
    play();
    present(offset);
    expect(channel.close).toHaveBeenCalledOnce();
    expect(update).toHaveBeenLastCalledWith({
      phase: "failed",
      videoFailure: "playbackStopped",
    });
  },
);

it("keeps ordinary viewing free of presentation callbacks", async () => {
  const { play, player } = await startViewer();
  play();
  await vi.advanceTimersByTimeAsync(5000);
  expect(player.requestVideoFrameCallback).not.toHaveBeenCalled();
  expect(update.mock.lastCall![0].phase).toBe("viewing");
});

it("ends control if the player cannot observe presentation", async () => {
  const { play, player, channel } = await startViewer(undefined, true);
  Object.assign(player, { requestVideoFrameCallback: undefined });
  play();
  expect(channel.close).toHaveBeenCalledOnce();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playerUnsupported",
  });
});

it("distinguishes a detached player from unsupported playback", async () => {
  const { play, player, channel } = await startViewer(undefined, true);
  player.srcObject = {} as MediaStream;
  play();
  expect(channel.close).toHaveBeenCalledOnce();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playbackStopped",
  });
});

it("rejects a key during stalled playback before the next heartbeat", async () => {
  const { view, play, present, channel } = await startViewer(undefined, true);
  play();
  const key = { kind: "key", key: "k", command: false } as const;
  channel.send.mockClear();
  view.input(key);
  expect(channel.send).not.toHaveBeenCalled();
  present();
  await vi.advanceTimersByTimeAsync(2050);
  view.input(key);
  expect(channel.send).not.toHaveBeenCalled();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playbackStopped",
  });
});

it("releases the frame callback on downgrade and leaves viewing available", async () => {
  const { view, play, present, player } = await startViewer(undefined, true);
  play();
  expect(update.mock.lastCall![0]).toMatchObject({
    phase: "viewing",
    controlPending: true,
  });
  expect(update.mock.lastCall![0].control).toBeUndefined();
  present();
  expect(update.mock.lastCall![0].control).toBe(true);
  expect(update.mock.lastCall![0].controlPending).toBeUndefined();
  view.pauseInput();
  present();
  await vi.advanceTimersByTimeAsync(5000);
  expect(player.cancelVideoFrameCallback).toHaveBeenCalledOnce();
  expect(player.requestVideoFrameCallback).toHaveBeenCalledTimes(2);
  expect(update.mock.lastCall![0].phase).toBe("viewing");
  view.close();
  expect(useLinkedActivity.getState().visits[0].control).toBe(true);
});

it("ignores a stale frame and ends a visit if the receiving video becomes muted", async () => {
  const { view, video, stream, pc } = await startViewer();
  view.firstFrame({} as MediaStream);
  expect(update).toHaveBeenLastCalledWith({ phase: "connecting", stream });
  view.firstFrame(stream);
  expect(update).toHaveBeenLastCalledWith({ phase: "viewing", stream });
  video.muted = true;
  video.onmute!();
  video.muted = false;
  view.firstFrame(stream);
  await vi.advanceTimersByTimeAsync(1);
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playbackStopped",
  });
  expect(pc.close).toHaveBeenCalledOnce();
  expect(video.stop).toHaveBeenCalledOnce();
  expect(video.onmute).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["muted", "ended"])(
  "stops sending input before a delayed %s notification",
  async (reason) => {
    const { channel, view, video, play, present } = await startViewer(
      undefined,
      true,
    );
    const key = { kind: "key", key: "k", command: false } as const;
    channel.send.mockClear();
    view.input(key);
    expect(channel.send).not.toHaveBeenCalled();
    play();
    present();
    view.input(key);
    expect(channel.send).toHaveBeenCalledOnce();
    if (reason === "muted") video.muted = true;
    else video.readyState = "ended";
    view.input(key);
    expect(channel.send).toHaveBeenCalledOnce();
    expect(channel.close).toHaveBeenCalledOnce();
    expect(update).toHaveBeenLastCalledWith({
      phase: "failed",
      videoFailure: "playbackStopped",
    });
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("rejects a first frame if the track is no longer delivering video", async () => {
  const { view, video, stream } = await startViewer();
  video.muted = true;
  view.firstFrame(stream);
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    videoFailure: "playbackStopped",
  });
  expect(vi.getTimerCount()).toBe(0);
});

function selectedPair(candidate: string) {
  return new Map<string, unknown>([
    ["transport", { type: "transport", selectedCandidatePairId: "pair" }],
    ["pair", { localCandidateId: "local", remoteCandidateId: "remote" }],
    ["local", { candidateType: "host" }],
    ["remote", { candidateType: candidate }],
  ]);
}

it("bounds completed visits, ignores stale clears and forgets visits on teardown", async () => {
  const state = useLinkedActivity.getState;
  for (let i = 0; i < 21; i++) {
    const { view, stream } = await startViewer();
    view.firstFrame(stream);
    await vi.advanceTimersByTimeAsync(2);
    view.close("ended", false, i === 0 ? "visitExpired" : "peerEnded");
    view.close();
  }
  expect(state().visits).toHaveLength(20);
  expect(state().visits.every((v) => v.outcome === "peerEnded")).toBe(true);
  expect(state().visits[0].endedAt).toBeGreaterThan(state().visits[19].endedAt);
  clearLinkedActivity("stale");
  expect(state().visits).toHaveLength(20);
  stopLinkedView();
  expect(state()).toEqual({ owner: undefined, visits: [] });
});

it.each([
  ["host", "direct"],
  ["srflx", "mapped"],
  ["prflx", "mapped"],
  ["relay", "turn"],
  ["late", undefined],
])(
  "reports a selected %s route only during playback",
  async (candidate, route) => {
    const stats = selectedPair(candidate!);
    const { view, stream } = await startViewer(stats);
    view.firstFrame(stream);
    if (candidate === "late") view.close();
    await vi.advanceTimersByTimeAsync(1);
    expect(update).toHaveBeenLastCalledWith(
      candidate === "late"
        ? { phase: "ended" }
        : {
            phase: "viewing",
            stream,
            route,
          },
    );
    view.close();
    expect(useLinkedActivity.getState().visits).toEqual([
      {
        peer: "viewer",
        host: false,
        control: false,
        startedAt: expect.any(Number),
        endedAt: expect.any(Number),
        outcome: "ended",
        route,
      },
    ]);
  },
);

it.each(["cancel", "deny"])(
  "never signals a controller request after %s during verification",
  async (mode) => {
    const authorize = vi.spyOn(linkedInput, "verifyController");
    if (mode === "deny")
      authorize.mockRejectedValueOnce(new Error("cancelled"));
    else authorize.mockResolvedValueOnce();
    const controller = new LinkedView(
      "viewer",
      "owner",
      false,
      update,
      undefined,
      true,
    );
    expect(controller.start()).toBe(true);
    expect(authorize).not.toHaveBeenCalled();
    const verified = controller.verify();
    if (mode === "cancel") controller.close();
    await verified;
    expect(authorize).toHaveBeenCalledOnce();
    expect(update).toHaveBeenLastCalledWith(
      mode === "deny"
        ? { phase: "failed", endReason: "verifyFailed" }
        : { phase: "ended" },
    );
    expect(calls.signal).not.toHaveBeenCalled();
    expect(calls.iceServers).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each(["window", "native", "picker"])(
  "explains %s refusal only on the approving host and releases capture",
  async (stage) => {
    mockConnection();
    mockInputHost();
    const release = vi.fn();
    vi.mocked(linkedInput.watch).mockResolvedValue({ generation: 42, release });
    const authorize = vi
      .spyOn(linkedInput, "authorize")
      .mockRejectedValue(new Error("private host detail"));
    const reason =
      stage === "window"
        ? "monitorRequired"
        : stage === "native"
          ? "hostControlFailed"
          : "prepareFailed";
    for (const prepared of [true, false]) {
      if (stage === "picker")
        picker.mockRejectedValueOnce(new Error("private picker detail"));
      else {
        const { source } = prepareCapture();
        if (stage === "native")
          source.getSettings = () => ({
            displaySurface: "monitor",
            width: 1920,
            height: 1080,
          });
      }
      if (prepared) {
        expect(await prepareView("owner", "viewer", true)).toBe(reason);
        expect(usePreparedView.getState().status).toBeNull();
        expect(calls.signal).not.toHaveBeenCalled();
      } else {
        const view = host();
        expect(view.start()).toBe(true);
        view.receive(
          JSON.stringify({
            id,
            type: "offer",
            sdp: "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
          }),
        );
        await view.approve(true);
        expect(update).toHaveBeenLastCalledWith({
          phase: "failed",
          endReason: reason,
        });
        expect(calls.signal).toHaveBeenCalledExactlyOnceWith(
          "viewer",
          "linked-view/1 " + JSON.stringify({ id, type: "stop" }),
        );
      }
      expect(vi.getTimerCount()).toBe(0);
    }
    expect(authorize).toHaveBeenCalledTimes(stage === "native" ? 2 : 0);
    expect(stop).toHaveBeenCalledTimes(stage === "picker" ? 0 : 2);
    expect(release).toHaveBeenCalledTimes(stage === "picker" ? 0 : 2);
  },
);
it("rejects control over an individual window before requesting native access", async () => {
  mockConnection();
  prepareCapture();
  const authorize = vi.spyOn(linkedInput, "authorize");
  expect(await prepareView("owner", "viewer", true)).toBe("monitorRequired");
  expect(authorize).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
});
it.each([
  "local stop",
  "device removal",
  "missed notification",
  "muted before notification",
])(
  "retires late native permission after %s without resurrecting the capture",
  async (reason) => {
    mockConnection();
    const { source } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    mockInputHost();
    let allow!: (value: string) => void;
    const authorize = vi.spyOn(linkedInput, "authorize").mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          allow = resolve;
        }),
    );
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    const grant = prepareView("owner", "viewer", true);
    await vi.advanceTimersByTimeAsync(1);
    expect(authorize).toHaveBeenCalledWith("owner", "viewer", 42);
    incoming("viewer");
    expect(source.clone).not.toHaveBeenCalled();
    if (reason === "local stop") revokePreparedView();
    else if (reason === "muted before notification") source.muted = true;
    else {
      vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([]);
      if (reason === "device removal") {
        rosterChanged();
        await vi.advanceTimersByTimeAsync(1);
        expect(stop).toHaveBeenCalledOnce();
      }
    }
    allow("late");
    expect(await grant).toBe(
      reason === "local stop"
        ? "cancelled"
        : reason === "missed notification" || reason === "device removal"
          ? "devicesFailed"
          : "prepareFailed",
    );
    expect(end).toHaveBeenCalledWith("late");
    expect(stop).toHaveBeenCalledOnce();
    expect(usePreparedView.getState().status).toBeNull();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each(["Macintosh", "Windows NT 10.0"])(
  "retires the original capture and its %s observer on a local interruption",
  async (userAgent) => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.stubGlobal("navigator", {
      userAgent,
      mediaDevices: { getDisplayMedia: picker },
    });
    const release = vi.fn();
    const watch = vi
      .spyOn(linkedInput, "watch")
      .mockResolvedValue({ generation: 42, release });
    mockConnection();
    prepareCapture();
    expect(await prepareView("owner", "viewer")).toBe("ready");
    watch.mock.calls[0][1]();
    expect(usePreparedView.getState().status).toBeNull();
    expect(release).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);
it("stops immediately during Mac observer installation and disposes a late registration", async () => {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  vi.stubGlobal("navigator", {
    userAgent: "Macintosh",
    mediaDevices: { getDisplayMedia: picker },
  });
  const release = vi.fn();
  let done!: () => void;
  vi.spyOn(linkedInput, "watch").mockImplementation(
    () =>
      new Promise((resolve) => {
        done = () => resolve({ generation: 42, release });
      }),
  );
  mockConnection();
  prepareCapture();
  const prepared = prepareView("owner", "viewer");
  await vi.advanceTimersByTimeAsync(1);
  revokePreparedView();
  expect(stop).toHaveBeenCalledOnce();
  done();
  expect(await prepared).toBe("cancelled");
  expect(release).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["ready", "connecting", "sharing"])(
  "retires a prepared input grant while %s and keeps video available",
  async (phase) => {
    mockConnection();
    const { source } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    mockInputHost();
    vi.spyOn(linkedInput, "authorize").mockResolvedValue("grant");
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    const deliver = vi.spyOn(linkedInput, "deliver").mockResolvedValue();
    const pc = new RTCPeerConnection();
    const later = new RTCPeerConnection();
    vi.stubGlobal("RTCPeerConnection", function () {
      return pc;
    });
    expect(await prepareView("owner", "viewer", true)).toBe("ready");
    const event = {
      from: "viewer",
      payload:
        "linked-view/1 " +
        JSON.stringify({
          id,
          type: "offer",
          sdp: "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
        }),
    };
    const offer = () => {
      prepareIncomingView(event);
      dispatchLinkedView(event);
    };
    if (phase !== "ready") offer();
    const status = () => usePreparedView.getState().status;
    if (phase === "sharing") {
      await vi.advanceTimersByTimeAsync(1);
      Object.defineProperty(pc, "connectionState", { value: "connected" });
      pc.onconnectionstatechange!({} as Event);
      expect(status()).toMatchObject({
        controlPending: true,
        activeInput: false,
      });
    }
    expect(status()).toMatchObject({ control: true, phase });
    if (phase === "connecting")
      expect(status()).toMatchObject({
        controlPending: true,
        activeInput: false,
      });
    const until = status()!.until;
    pausePreparedInput();
    pausePreparedInput();
    expect(status()?.controlPending).toBeUndefined();
    expect(status()).toMatchObject({
      control: false,
      activeInput: false,
      phase,
      until,
    });
    expect(end).toHaveBeenCalledExactlyOnceWith("grant");
    if (phase === "ready") offer();
    await vi.advanceTimersByTimeAsync(1);
    const channel = {
      label: "mesh-linked-input/1/" + id,
      ordered: true,
      readyState: "connecting",
      close: vi.fn(),
    };
    pc.ondatachannel!({ channel } as unknown as RTCDataChannelEvent);
    expect(channel.close).toHaveBeenCalledOnce();
    expect(deliver).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
    expect(calls.signal).toHaveBeenCalledWith(
      "viewer",
      expect.stringContaining('"answer"'),
    );
    frame("stop");
    expect(status()).toMatchObject({ control: false, phase: "ready", until });
    vi.stubGlobal("RTCPeerConnection", function () {
      return later;
    });
    const next = id.replace("1", "2");
    const followup = { ...event, payload: event.payload.replace(id, next) };
    prepareIncomingView(followup);
    dispatchLinkedView(followup);
    await vi.advanceTimersByTimeAsync(1);
    Object.defineProperty(later, "connectionState", { value: "connected" });
    later.onconnectionstatechange!({} as Event);
    expect(status()).toMatchObject({
      phase: "sharing",
      control: false,
      activeInput: false,
      until,
    });
    const input = {
      ...channel,
      label: "mesh-linked-input/1/" + next,
      close: vi.fn(),
    };
    later.ondatachannel!({ channel: input } as unknown as RTCDataChannelEvent);
    expect(input.close).toHaveBeenCalledOnce();
    expect(linkedInput.authorize).toHaveBeenCalledOnce();
    expect(deliver).not.toHaveBeenCalled();
    expect(stop).not.toHaveBeenCalled();
    revokePreparedView();
    expect(stop).toHaveBeenCalledOnce();
    expect(end).toHaveBeenCalledTimes(1);
  },
);

it("reclaims each prepared visit and refuses to evict replay history to make room for a 129th", async () => {
  const { close } = mockConnection();
  const { source, cloneStop } = prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  const visit = (n: number) =>
    "11111111-1111-4111-8111-" + n.toString(16).padStart(12, "0");
  for (let n = 1; n <= 128; n++) {
    incoming("viewer", visit(n));
    await vi.advanceTimersByTimeAsync(1);
    frame("stop", "viewer", visit(n));
    expect(usePreparedView.getState().status?.phase).toBe("ready");
    expect(vi.getTimerCount()).toBe(1);
  }
  expect(close).toHaveBeenCalledTimes(128);
  expect(cloneStop).toHaveBeenCalledTimes(128);
  incoming("viewer", visit(1));
  expect(stop).not.toHaveBeenCalled();
  incoming("viewer", visit(129));
  expect(source.clone).toHaveBeenCalledTimes(128);
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
  expect(picker).toHaveBeenCalledOnce();
});

it("revokes control on a stalled roster refresh and ignores its late success", async () => {
  const { close } = mockConnection();
  const pc = new RTCPeerConnection();
  vi.stubGlobal("RTCPeerConnection", function () {
    return pc;
  });
  const { source, cloneStop } = prepareCapture();
  source.getSettings = () => ({
    displaySurface: "monitor",
    width: 1920,
    height: 1080,
  });
  mockInputHost();
  vi.spyOn(linkedInput, "authorize").mockResolvedValue("token");
  const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
  expect(await prepareView("owner", "viewer", true)).toBe("ready");
  incoming("viewer");
  await vi.advanceTimersByTimeAsync(1);
  Object.defineProperty(pc, "connectionState", { value: "connected" });
  pc.onconnectionstatechange!({} as Event);
  const read = vi.mocked(chat.getDeviceSyncStatus);
  const roster = await read("owner");
  let resolve!: (value: typeof roster) => void;
  read.mockClear().mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  rosterChanged();
  rosterChanged();
  await vi.advanceTimersByTimeAsync(9999);
  expect(usePreparedView.getState().status?.phase).toBe("sharing");
  await vi.advanceTimersByTimeAsync(1);
  expect(usePreparedView.getState().status).toBeNull();
  expect(close).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(cloneStop).toHaveBeenCalledOnce();
  expect(end).toHaveBeenCalledExactlyOnceWith("token");
  resolve(roster);
  await vi.advanceTimersByTimeAsync(1);
  incoming("viewer", id.replace("1", "2"));
  expect(read).toHaveBeenCalledOnce();
  expect(source.clone).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it("keeps the original roster deadline across a coalesced follow-up", async () => {
  mockConnection();
  prepareCapture();
  expect(await prepareView("owner", "viewer")).toBe("ready");
  const read = vi.mocked(chat.getDeviceSyncStatus);
  const roster = await read("owner");
  let finish!: (value: typeof roster) => void;
  read
    .mockClear()
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          setTimeout(() => resolve(roster), 9000);
        }),
    )
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
  rosterChanged();
  rosterChanged();
  await vi.advanceTimersByTimeAsync(9000);
  expect(read).toHaveBeenCalledTimes(2);
  expect(usePreparedView.getState().status?.phase).toBe("ready");
  await vi.advanceTimersByTimeAsync(1000);
  finish(roster);
  await vi.advanceTimersByTimeAsync(1);
  expect(usePreparedView.getState().status).toBeNull();
  expect(stop).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});

it.each(["elapsed", "wall"])(
  "rejects an overdue native reply delivered before the WebView timer (%s)",
  async (clock) => {
    mockConnection();
    prepareCapture();
    expect(await prepareView("owner", "viewer")).toBe("ready");
    const read = vi.mocked(chat.getDeviceSyncStatus);
    const roster = await read("owner");
    const overdue = performance.now() + 10_001;
    read.mockImplementationOnce(async () => {
      if (clock === "wall") vi.setSystemTime(Date.now() + 10001);
      else vi.spyOn(performance, "now").mockReturnValue(overdue);
      return roster;
    });
    rosterChanged();
    await vi.advanceTimersByTimeAsync(0);
    expect(usePreparedView.getState().status).toBeNull();
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("binds Windows input approval to the original observer and revokes on lock", async () => {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  vi.stubGlobal("navigator", {
    userAgent: "Windows NT 10.0",
    mediaDevices: { getDisplayMedia: picker },
  });
  const release = vi.fn();
  const watch = vi
    .spyOn(linkedInput, "watch")
    .mockResolvedValue({ generation: 42, release });
  const authorize = vi
    .spyOn(linkedInput, "authorize")
    .mockResolvedValue("approved");
  const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
  mockConnection();
  const { source } = prepareCapture();
  source.getSettings = () => ({
    displaySurface: "monitor",
    width: 1920,
    height: 1080,
  });
  expect(await prepareView("owner", "viewer", true)).toBe("ready");
  expect(authorize).toHaveBeenCalledExactlyOnceWith("owner", "viewer", 42);
  watch.mock.calls[0][1]();
  expect(end).toHaveBeenCalledExactlyOnceWith("approved");
  expect(release).toHaveBeenCalledOnce();
  expect(stop).toHaveBeenCalledOnce();
  expect(usePreparedView.getState().status).toBeNull();
  expect(vi.getTimerCount()).toBe(0);
});

it("rejects input without a registered native display even for a monitor", async () => {
  mockConnection();
  const { source } = prepareCapture();
  source.getSettings = () => ({
    displaySurface: "monitor",
    width: 1920,
    height: 1080,
  });
  const authorize = vi.spyOn(linkedInput, "authorize");
  expect(await prepareView("owner", "viewer", true)).toBe("hostControlFailed");
  expect(authorize).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
});

it.each([0, 30, -1, "30"])(
  "checks viewer visit duration %s before applying the answer",
  async (visitMinutes) => {
    const { view, play, pc } = await startViewer();
    const offer = JSON.parse(
      vi.mocked(calls.signal).mock.calls[0][1].slice("linked-view/1 ".length),
    );
    view.receive(
      JSON.stringify({
        type: "answer",
        id: offer.id,
        sdp: "answer",
        visitMinutes,
      }),
    );
    if (visitMinutes !== 0 && visitMinutes !== 30) {
      expect(pc.setRemoteDescription).not.toHaveBeenCalled();
      expect(pc.close).toHaveBeenCalledOnce();
      return;
    }
    expect(pc.setRemoteDescription).toHaveBeenCalledOnce();
    play();
    vi.advanceTimersByTime(1799999);
    expect(pc.close).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(pc.close).toHaveBeenCalledTimes(visitMinutes === 0 ? 0 : 1);
    view.close();
  },
);

it("restores only the selected peer, captures the requested display on demand and retires it on revoke", async () => {
  mockConnection();
  mockInputHost();
  const policy = {
    available: true,
    peer: "viewer",
    count: 2,
    minutes: 30 as const,
  };
  const save = vi.spyOn(desktops, "remember").mockResolvedValue(policy);
  const read = vi
    .spyOn(desktops, "saved")
    .mockResolvedValueOnce(policy)
    .mockResolvedValue(null);
  const open = vi.spyOn(desktops, "open").mockResolvedValue({
    token: "private",
    width: 1280,
    height: 900,
    count: 2,
  });
  const frame = vi
    .spyOn(desktops, "frame")
    .mockResolvedValue(new ArrayBuffer(2));
  const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
  const next = { readyState: "live", stop: vi.fn() };
  vi.stubGlobal("document", {
    createElement: () => ({
      getContext: () => ({ drawImage: vi.fn() }),
      captureStream: () => ({ getVideoTracks: () => [next] }),
    }),
  });
  vi.stubGlobal("createImageBitmap", async () => ({ close: vi.fn() }));
  await desktopPolicy("owner", { peer: "viewer", minutes: 30 });
  expect(save).toHaveBeenCalledWith("owner", "viewer", 30);
  detachDesktop();
  await desktopPolicy("owner", "restore");
  expect(usePreparedView.getState().status?.saved).toBe(true);
  expect(picker).not.toHaveBeenCalled();
  expect(frame).not.toHaveBeenCalled();
  incoming("stranger");
  const send = (monitor: number) => {
    const ev = {
      from: "viewer",
      payload:
        "linked-view/1 " +
        JSON.stringify({ id, type: "offer", sdp: "remote", monitor }),
    };
    prepareIncomingView(ev);
    dispatchLinkedView(ev);
  };
  send(2);
  expect(open).not.toHaveBeenCalled();
  send(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(open).toHaveBeenCalledWith("owner", "viewer", 42, 1);
  expect(frame).toHaveBeenCalledOnce();
  expect(calls.signal).toHaveBeenCalledWith(
    "viewer",
    expect.stringContaining('"monitors":2'),
  );
  await desktopPolicy("owner", "forget");
  expect(read).toHaveBeenLastCalledWith("owner", true);
  expect(end).toHaveBeenCalledWith("private");
  expect(useDesktopPolicy.getState().saved).toBeUndefined();
  await vi.advanceTimersByTimeAsync(500);
  expect(frame).toHaveBeenCalledOnce();
  detachDesktop();
});
it("blocks restore until a failed revocation is retried and confirmed", async () => {
  const read = vi
    .spyOn(desktops, "saved")
    .mockRejectedValueOnce(new Error("busy"))
    .mockResolvedValueOnce({
      available: true,
      peer: "viewer",
      count: 1,
      minutes: 10,
    })
    .mockResolvedValue(null);
  const pending = desktopPolicy("owner", "forget");
  expect(useDesktopPolicy.getState().revocation).toBe("pending");
  await desktopPolicy("owner", "forget");
  await pending;
  await desktopPolicy("owner", "restore");
  expect(read).toHaveBeenCalledTimes(1);
  expect(useDesktopPolicy.getState().revocation).toBe("failed");
  await desktopPolicy("owner", "forget");
  expect(usePreparedView.getState().status).toBeNull();
  expect(useDesktopPolicy.getState().revocation).toBe("failed");
  await desktopPolicy("owner", "forget");
  expect(useDesktopPolicy.getState().revocation).toBeUndefined();
  detachDesktop();
});
it("cannot restore a retired runtime from a late keychain read", async () => {
  mockConnection();
  vi.spyOn(desktops, "saved").mockResolvedValue({
    available: true,
    peer: "viewer",
    count: 1,
    minutes: 10,
  });
  const restore = desktopPolicy("owner", "restore");
  detachDesktop();
  await restore;
  expect(usePreparedView.getState().status).toBeNull();
  expect(useDesktopPolicy.getState().saved).toBeUndefined();
});

it("keeps an unavailable stored policy revocable without admitting an offer", async () => {
  mockConnection();
  const read = vi
    .spyOn(desktops, "saved")
    .mockResolvedValueOnce({
      available: false,
      peer: "viewer",
      minutes: 10,
      count: 2,
    })
    .mockResolvedValue(null);
  const open = vi.spyOn(desktops, "open");
  await desktopPolicy("owner", "restore");
  incoming("viewer");
  expect(open).not.toHaveBeenCalled();
  expect(usePreparedView.getState().status).toBeNull();
  expect(useDesktopPolicy.getState().saved?.peer).toBe("viewer");
  await desktopPolicy("owner", "forget");
  expect(read).toHaveBeenLastCalledWith("owner", true);
  detachDesktop();
});

it.each([
  { monitors: 0 },
  { monitors: 9 },
  { monitors: 1.5 },
  { monitors: 1, visitMinutes: 3 },
])(
  "rejects invalid desktop answer metadata %j before WebRTC",
  async (metadata) => {
    const { pc, view } = await startViewer();
    const visit = JSON.parse(
      vi.mocked(calls.signal).mock.calls[0][1].slice("linked-view/1 ".length),
    ).id;
    view.receive(
      JSON.stringify({ id: visit, type: "answer", sdp: "remote", ...metadata }),
    );
    expect(pc.setRemoteDescription).not.toHaveBeenCalled();
    expect(pc.close).toHaveBeenCalledOnce();
    expect(update).toHaveBeenLastCalledWith(
      expect.objectContaining({ phase: "failed" }),
    );
  },
);
it.each([true, false])(
  "applies exactly one matching answer and handles a rejected remote description (%s)",
  async (reject) => {
    const { pc, view } = await startViewer();
    const visit = JSON.parse(
      vi.mocked(calls.signal).mock.calls[0][1].slice("linked-view/1 ".length),
    ).id;
    if (reject)
      pc.setRemoteDescription.mockRejectedValueOnce(new Error("invalid SDP"));
    const answer = {
      id: visit,
      type: "answer",
      sdp: "remote",
      monitors: 2,
      visitMinutes: 10,
    };
    view.receive(JSON.stringify({ ...answer, id: "bad" }));
    view.receive(JSON.stringify({ ...answer, sdp: "" }));
    expect(pc.setRemoteDescription).not.toHaveBeenCalled();
    view.receive(JSON.stringify(answer));
    view.receive(JSON.stringify(answer));
    await vi.advanceTimersByTimeAsync(1);
    expect(pc.setRemoteDescription).toHaveBeenCalledExactlyOnceWith({
      type: "answer",
      sdp: "remote",
    });
    expect(pc.close).toHaveBeenCalledTimes(reject ? 1 : 0);
  },
);
it("closes an extra video track and ignores audio during a linked visit", async () => {
  const { pc } = await startViewer();
  pc.ontrack!({ track: { kind: "audio" } as MediaStreamTrack });
  expect(pc.close).not.toHaveBeenCalled();
  pc.ontrack!({ track: { kind: "video" } as MediaStreamTrack });
  expect(pc.close).toHaveBeenCalledOnce();
});
it("refuses an unauthenticated controller before sending any offer", async () => {
  mockConnection();
  vi.spyOn(linkedInput, "verifyController").mockRejectedValueOnce(
    new Error("cancelled"),
  );
  const view = new LinkedView(
    "viewer",
    "owner",
    false,
    update,
    undefined,
    true,
  );
  expect(view.start()).toBe(true);
  await view.verify();
  expect(update).toHaveBeenLastCalledWith({
    phase: "failed",
    endReason: "verifyFailed",
  });
  expect(calls.signal).not.toHaveBeenCalled();
});
it("stops a capture which is muted before approval", async () => {
  const muted = { ...track, muted: true, stop: vi.fn() };
  picker.mockResolvedValueOnce({
    getTracks: () => [muted],
    getVideoTracks: () => [muted],
  });
  await expect(
    chooseDisplay("owner", vi.fn(), new AbortController().signal),
  ).rejects.toThrow();
  expect(muted.stop).toHaveBeenCalledOnce();
});

it.each(["pause", "downgrade", "close", "retire"] as const)(
  "releases attended input exactly once on %s and caps relay sharing",
  async (action) => {
    const { video } = mockConnection();
    mockInputHost();
    const { source } = prepareCapture();
    source.getSettings = () => ({
      displaySurface: "monitor",
      width: 1920,
      height: 1080,
    });
    const view = host();
    const end = vi.spyOn(linkedInput, "end").mockResolvedValue();
    vi.spyOn(linkedInput, "authorize").mockImplementation(async () => {
      if (action === "retire") view.close("ended");
      if (action === "downgrade") {
        expect(update.mock.lastCall![0]).toMatchObject({
          phase: "connecting",
          controlPending: true,
        });
        view.pauseInput();
      }
      return "attended";
    });
    expect(view.start()).toBe(true);
    view.receive(
      JSON.stringify({
        id,
        type: "offer",
        sdp: "m=application 9 UDP/DTLS/SCTP webrtc-datachannel",
      }),
    );
    await view.approve(true);
    if (action === "retire") {
      expect(video.sender.replaceTrack).not.toHaveBeenCalled();
    } else {
      const pc = vi.mocked(gatherComplete).mock.calls[0][0];
      const stats = new Map<string, object>([
        ["unselected", { type: "transport" }],
        ["missing", { type: "transport", selectedCandidatePairId: "unknown" }],
        ["active", { type: "transport", selectedCandidatePairId: "pair" }],
        ["pair", { localCandidateId: "a", remoteCandidateId: "b" }],
        ["a", { candidateType: "host" }],
        ["b", { candidateType: "relay" }],
      ]);
      Object.assign(pc, {
        connectionState: "connected",
        getStats: async () => stats,
      });
      pc.onconnectionstatechange!.call(pc, new Event("connectionstatechange"));
      await vi.advanceTimersByTimeAsync(1);
      expect(video.sender.setParameters).toHaveBeenLastCalledWith(
        expect.objectContaining({
          encodings: [{ maxBitrate: 2000000, maxFramerate: 10 }],
        }),
      );
      const channel = { label: "foreign", ordered: true, close: vi.fn() };
      pc.ondatachannel!.call(pc, { channel } as unknown as RTCDataChannelEvent);
      expect(channel.close).toHaveBeenCalledOnce();
      if (action === "downgrade") {
        expect(update.mock.lastCall![0].controlPending).toBeUndefined();
        expect(update.mock.lastCall![0].control).toBeUndefined();
        const late = {
          label: "mesh-linked-input/1/" + id,
          ordered: true,
          close: vi.fn(),
        };
        pc.ondatachannel!.call(pc, {
          channel: late,
        } as unknown as RTCDataChannelEvent);
        expect(late.close).toHaveBeenCalledOnce();
        expect(end).toHaveBeenCalledExactlyOnceWith("attended");
      }
      if (action === "pause") {
        expect(update.mock.lastCall![0]).toMatchObject({
          phase: "sharing",
          controlPending: true,
        });
        view.pauseInput();
        expect(update.mock.lastCall![0].controlPending).toBeUndefined();
        const late = { label: "input", ordered: true, close: vi.fn() };
        pc.ondatachannel!.call(pc, {
          channel: late,
        } as unknown as RTCDataChannelEvent);
        expect(late.close).toHaveBeenCalledOnce();
        expect(end).toHaveBeenCalledOnce();
      }
      Object.assign(pc, { connectionState: "closed" });
      pc.onconnectionstatechange!.call(pc, new Event("connectionstatechange"));
    }
    expect(end).toHaveBeenCalledExactlyOnceWith("attended");
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it.each([
  "audio",
  "multiple",
  "retired",
  "ended",
  "mute",
  "duringIce",
  "duringReplace",
  "duringRemote",
])(
  "does not send a late or unsupported attended answer (%s)",
  async (stage) => {
    const { video, close } = mockConnection();
    const { source } = prepareCapture();
    const view = host();
    if (stage === "audio") video.receiver.track.kind = "audio";
    if (stage === "duringIce")
      vi.mocked(calls.iceServers).mockImplementationOnce(async () => {
        view.close("ended");
        return [];
      });
    if (stage === "duringReplace")
      video.sender.replaceTrack.mockImplementationOnce(() =>
        view.close("ended"),
      );
    if (stage === "multiple" || stage === "duringRemote") {
      const Base = RTCPeerConnection;
      vi.stubGlobal(
        "RTCPeerConnection",
        class extends Base {
          constructor() {
            super();
            if (stage === "multiple")
              Object.assign(this, { getTransceivers: () => [video, video] });
            else
              Object.assign(this, {
                setRemoteDescription: async () => view.close("ended"),
              });
          }
        },
      );
    }
    if (stage === "retired" || stage === "ended" || stage === "mute")
      vi.mocked(gatherComplete).mockImplementationOnce(async () => {
        if (stage === "retired") view.close("ended");
        if (stage === "ended") source.readyState = "ended";
        if (stage === "mute")
          (source as unknown as MediaStreamTrack).onmute?.call(
            source as unknown as MediaStreamTrack,
            new Event("mute"),
          );
        return "late";
      });
    expect(view.start()).toBe(true);
    frame();
    await view.approve();
    await view.approve();
    expect(picker).toHaveBeenCalledOnce();
    expect(
      vi
        .mocked(calls.signal)
        .mock.calls.some(([, payload]) => payload.includes('"answer"')),
    ).toBe(false);
    expect(close).toHaveBeenCalledTimes(stage === "duringIce" ? 0 : 1);
    expect(stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("reports negotiation failure after verification without verifying twice", async () => {
  mockConnection();
  const verify = vi.spyOn(linkedInput, "verifyController").mockResolvedValue();
  vi.mocked(calls.iceServers).mockRejectedValueOnce(Error("offline"));
  const view = new LinkedView(
    "viewer",
    "owner",
    false,
    update,
    undefined,
    true,
  );
  expect(view.start()).toBe(true);
  await view.verify();
  await view.verify();
  expect(verify).toHaveBeenCalledOnce();
  expect(update).toHaveBeenLastCalledWith(
    expect.objectContaining({ phase: "failed" }),
  );
  expect(vi.getTimerCount()).toBe(0);
});
