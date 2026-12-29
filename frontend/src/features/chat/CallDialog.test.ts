// @vitest-environment jsdom
import { act, createElement, Profiler } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { CallButtons, CallDialog } from "./CallDialog";
import { useCalls } from "@/store/calls";
import { useCallWhiteboard } from "@/store/callWhiteboard";
import { useChat } from "@/store/chat";
import { usePresence } from "@/store/presence";
import { useSettings } from "@/store/settings";
import { useAvatars } from "@/store/avatars";
import { useAuth } from "@/store/auth";
import * as snapshot from "./attachments/whiteboardSnapshot";
import type { PeerInfo } from "@/lib/types";

vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("./DiagnosticsDialog", () => ({
  DiagnosticsDialog: ({
    initialTab,
    onOpenChange,
  }: {
    initialTab: string;
    onOpenChange: (open: boolean) => void;
  }) =>
    createElement(
      "div",
      { role: "dialog" },
      "diagnostics:" + initialTab,
      createElement(
        "button",
        { id: "back-to-failure", onClick: () => onOpenChange(false) },
        "Back",
      ),
    ),
}));

function remoteStream(video: boolean) {
  const audioTrack = {
    kind: "audio",
    stop: vi.fn(),
  } as unknown as MediaStreamTrack;
  const videoTrack = {
    kind: "video",
    stop: vi.fn(),
  } as unknown as MediaStreamTrack;
  return {
    getTracks: () => (video ? [audioTrack, videoTrack] : [audioTrack]),
    getVideoTracks: () => (video ? [videoTrack] : []),
    getAudioTracks: () => [audioTrack],
  } as unknown as MediaStream;
}

let root: Root;
let host: HTMLDivElement;
const originalStartCall = useCalls.getState().startCall;

function peer(id: string, directlyReachable?: boolean): PeerInfo {
  return {
    user_id: id,
    account_id: "bob",
    name: "Bob",
    addr: "192.168.1.2:1234",
    post_office: false,
    discovered_on_lan: false,
    directly_reachable: directlyReachable,
  };
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 1,
  });
  useSettings.setState({ callsEnabled: true });
  useChat.setState({ peers: [] });
  useAvatars.setState({ owner: "alice", local: {}, received: {} });
  usePresence.setState({ map: { bob: { online: true, last_seen_secs: 0 } } });
  useCalls.setState({
    phase: "connected",
    callId: "playback-test",
    peerId: null,
    peerName: "Bob",
    localStream: null,
    remoteStream: null,
    endedReason: null,
    error: null,
    failureKind: null,
    retryTarget: null,
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  useCalls.getState().teardown();
  useCalls.setState({ startCall: originalStartCall });
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it.each(["incoming", "outgoing", "connected"] as const)(
  "shows the account photo during the %s phase even after the device leaves the roster",
  async (phase) => {
    const photo = "data:image/png;base64,cGhvdG8=";
    useAvatars.setState({
      owner: "alice",
      local: {},
      received: { bob: photo },
    });
    useCalls.setState({ phase, peerId: "bob-laptop", peerAccountId: "bob" });
    await act(async () => root.render(createElement(CallDialog)));
    expect(document.querySelector('img[alt="Bob"]')?.getAttribute("src")).toBe(
      photo,
    );
  },
);

it("shows both standard call actions and hides them on opt-out", async () => {
  useCalls.setState({ phase: "idle" });
  await act(async () =>
    root.render(createElement(CallButtons, { accountId: "bob", name: "Bob" })),
  );
  expect(
    host.querySelector('[data-testid="conversation-call-voice"]'),
  ).toBeTruthy();
  expect(
    host.querySelector('[data-testid="conversation-call-video"]'),
  ).toBeTruthy();
  expect(host.querySelector('[aria-label="call.experimental"]')).toBeNull();
  await act(async () => useSettings.setState({ callsEnabled: false }));
  expect(host.querySelector("button")).toBeNull();
});

it("updates call buttons only when the visible online state changes", async () => {
  useCalls.setState({ phase: "idle" });
  useChat.setState({ peers: [peer("candidate", true)] });
  const onRender = vi.fn();
  await act(async () =>
    root.render(
      createElement(
        Profiler,
        { id: "call-buttons", onRender },
        createElement(CallButtons, { accountId: "bob", name: "Bob" }),
      ),
    ),
  );
  const voice = () =>
    host.querySelector<HTMLButtonElement>(
      '[data-testid="conversation-call-voice"]',
    );
  expect(voice()?.disabled).toBe(false);
  onRender.mockClear();
  for (let age = 1; age <= 3; age++)
    await act(async () =>
      usePresence.setState({
        map: { bob: { online: true, last_seen_secs: age } },
      }),
    );
  expect(onRender).not.toHaveBeenCalled();
  await act(async () => usePresence.setState({ map: {} }));
  expect(voice()?.disabled).toBe(true);
  await act(async () => useSettings.setState({ callsEnabled: false }));
  onRender.mockClear();
  await act(async () =>
    usePresence.setState({ map: { bob: { online: true, last_seen_secs: 0 } } }),
  );
  expect(onRender).not.toHaveBeenCalled();
  await act(async () => useSettings.setState({ callsEnabled: true }));
  expect(voice()?.disabled).toBe(false);
});

it("explains relay-only connectivity before starting capture or signaling", async () => {
  const startCall = vi.fn();
  useCalls.setState({ phase: "idle", startCall });
  useChat.setState({ peers: [peer("relay-device", false)] });
  await act(async () =>
    root.render(createElement(CallButtons, { accountId: "bob", name: "Bob" })),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        '[data-testid="conversation-call-voice"]',
      )!
      .click(),
  );
  expect(startCall).not.toHaveBeenCalled();
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
    "call.unavailableTitle",
  );
});

for (const direct of [true, undefined, false]) {
  it(`allows ${direct === false ? "live relay" : direct ? "routed direct" : "legacy unknown"} candidates without assuming same-LAN is required`, async () => {
    const startCall = vi.fn();
    useCalls.setState({ phase: "idle", startCall });
    useChat.setState({
      peers: [
        {
          ...peer("candidate", direct),
          relay_call_available: direct === false,
        },
        peer("relay-device", false),
      ],
    });
    await act(async () =>
      root.render(
        createElement(CallButtons, { accountId: "bob", name: "Bob" }),
      ),
    );
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="conversation-call-video"]',
        )!
        .click(),
    );
    expect(startCall).toHaveBeenCalledWith(
      { name: "Bob", accountId: "bob", deviceIds: ["candidate"] },
      true,
      expect.any(Function),
    );
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  });
}

it("rechecks the latest routes when clicked", async () => {
  const startCall = vi.fn();
  useCalls.setState({ phase: "idle", startCall });
  useChat.setState({ peers: [peer("candidate", true)] });
  await act(async () =>
    root.render(createElement(CallButtons, { accountId: "bob", name: "Bob" })),
  );
  await act(async () =>
    useChat.setState({ peers: [peer("candidate", false)] }),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        '[data-testid="conversation-call-voice"]',
      )!
      .click(),
  );
  expect(startCall).not.toHaveBeenCalled();
  expect(document.querySelector('[role="dialog"]')).not.toBeNull();
});

it("disables both call actions when the contact has no discovered device", async () => {
  const startCall = vi.fn();
  useCalls.setState({ phase: "idle", startCall });
  await act(async () =>
    root.render(createElement(CallButtons, { accountId: "bob", name: "Bob" })),
  );
  for (const kind of ["voice", "video"]) {
    const button = host.querySelector<HTMLButtonElement>(
      `[data-testid="conversation-call-${kind}"]`,
    )!;
    expect(button.disabled).toBe(true);
    expect(button.title).toBe("call.capabilityHint");
    button.click();
  }
  expect(startCall).not.toHaveBeenCalled();
});

it("shows remote ringing for an outgoing call with only a device identity", async () => {
  useCalls.setState({
    phase: "outgoing",
    peerId: "bob-laptop",
    peerAccountId: null,
    remoteRinging: true,
  });
  await act(async () => root.render(createElement(CallDialog)));
  expect(host.textContent).toContain("call.ringing");
});

it.each([
  ["answeredElsewhere", "call.answeredElsewhere"],
  ["decline", "call.declined"],
  ["disabled", "call.peerCallsDisabled"],
  ["busy", "call.busy"],
] as const)(
  "explains the %s outcome without presenting it as a connection failure",
  async (endedReason, label) => {
    useCalls.setState({ phase: "idle", endedReason });
    await act(async () => root.render(createElement(CallDialog)));
    expect(host.textContent).toContain(label);
    expect(
      document.querySelector('[data-testid="call-check-connection"]'),
    ).toBeNull();
  },
);

it("keeps a failed call explanation until it is dismissed", async () => {
  vi.useFakeTimers();
  useCalls.setState({ phase: "idle", endedReason: "failed" });
  await act(async () => root.render(createElement(CallDialog)));
  await act(async () => vi.advanceTimersByTimeAsync(10_000));
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
    "call.connectionHint",
  );
  expect(
    document.querySelector('[data-testid="call-check-connection"]'),
  ).not.toBeNull();
});

it("opens connection diagnostics from a failed call", async () => {
  useCalls.setState({ phase: "idle", endedReason: "failed" });
  await act(async () => root.render(createElement(CallDialog)));
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>(
        '[data-testid="call-check-connection"]',
      )!
      .click(),
  );
  expect(
    document.querySelector('[data-testid="call-check-connection"]'),
  ).toBeNull();
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
    "diagnostics:help",
  );
  await act(async () => document.getElementById("back-to-failure")!.click());
  expect(useCalls.getState().endedReason).toBe("failed");
  expect(
    document.querySelector('[data-testid="call-check-connection"]'),
  ).not.toBeNull();
});

it("explains an unsupported media runtime without offering a network repair", async () => {
  useCalls.setState({
    phase: "idle",
    endedReason: "failed",
    failureKind: "runtime",
  });
  await act(async () => root.render(createElement(CallDialog)));
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
    "call.runtimeHint",
  );
  expect(
    document.querySelector('[data-testid="call-check-connection"]'),
  ).toBeNull();
});

it("retries the original call kind using fresh routes", async () => {
  const startCall = vi.fn();
  useCalls.setState({
    phase: "idle",
    endedReason: "failed",
    startCall,
    retryTarget: {
      owner: "alice",
      generation: 1,
      video: false,
      target: { accountId: "bob", name: "Bob", deviceIds: ["old-device"] },
    },
  });
  useChat.setState({
    peers: [peer("new-device", true), peer("relay-device", false)],
  });
  await act(async () => root.render(createElement(CallDialog)));
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="call-retry"]')!
      .click(),
  );
  expect(startCall).toHaveBeenCalledWith(
    { accountId: "bob", name: "Bob", deviceIds: ["new-device"] },
    false,
    expect.any(Function),
  );
});

it("does not retry through a route that has disappeared", async () => {
  const startCall = vi.fn();
  useCalls.setState({
    phase: "idle",
    endedReason: "failed",
    startCall,
    retryTarget: {
      owner: "alice",
      generation: 1,
      video: true,
      target: { accountId: "bob", name: "Bob", deviceIds: ["old-device"] },
    },
  });
  useChat.setState({ peers: [peer("old-device", false)] });
  await act(async () => root.render(createElement(CallDialog)));
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="call-retry"]')!
      .click(),
  );
  expect(startCall).not.toHaveBeenCalled();
  expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
    "call.unavailableTitle",
  );
});

it("removes retry when the authentication generation changes", async () => {
  useCalls.setState({
    phase: "idle",
    endedReason: "failed",
    retryTarget: {
      owner: "alice",
      generation: 1,
      video: false,
      target: { accountId: "bob", name: "Bob", deviceIds: ["old-device"] },
    },
  });
  await act(async () => root.render(createElement(CallDialog)));
  expect(document.querySelector('[data-testid="call-retry"]')).not.toBeNull();
  await act(async () => useAuth.setState({ generation: 2 }));
  expect(document.querySelector('[data-testid="call-retry"]')).toBeNull();
});

for (const video of [false, true]) {
  it(`plays remote ${video ? "video" : "audio-only"} without muting it`, async () => {
    const stream = remoteStream(video);
    useCalls.setState({ video, remoteStream: stream });
    await act(async () => root.render(createElement(CallDialog)));
    const player = [
      ...host.querySelectorAll<HTMLMediaElement>("audio,video"),
    ].find((element) => element.srcObject === stream);
    expect(player).toBeDefined();
    expect(player!.muted).toBe(false);
    expect(player!.play).toHaveBeenCalled();
  });
}

it("pauses and detaches remote playback when the dialog unmounts", async () => {
  const stream = remoteStream(true);
  useCalls.setState({ video: true, remoteStream: stream });
  await act(async () => root.render(createElement(CallDialog)));
  const player = host.querySelector("video")!;
  expect(player.srcObject).toBe(stream);
  await act(async () => root.render(null));
  expect(player.pause).toHaveBeenCalled();
  expect(player.srcObject).toBeNull();
});

it("preserves playback when a video stream is replaced by audio-only fallback", async () => {
  const video = remoteStream(true);
  const audio = remoteStream(false);
  useCalls.setState({ video: true, remoteStream: video });
  await act(async () => root.render(createElement(CallDialog)));
  const previousPlayer = host.querySelector("video")!;
  await act(async () => useCalls.setState({ remoteStream: audio }));
  const player = [
    ...host.querySelectorAll<HTMLMediaElement>("audio,video"),
  ].find((element) => element.srcObject === audio);
  expect(player).toBeDefined();
  expect(previousPlayer.srcObject).not.toBe(video);
});

it("preserves the unmuted remote player while opening, collapsing and ending a whiteboard", async () => {
  const stream = remoteStream(false);
  useCalls.setState({ remoteStream: stream, video: false });
  vi.mocked(HTMLMediaElement.prototype.play).mockRejectedValueOnce(
    new Error("denied"),
  );
  useCallWhiteboard.setState({ boardId: "playback-board", phase: "active" });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    const player = host.querySelector("video")!;
    expect(player.srcObject).toBe(stream);
    const click = async (label: string) => {
      const button = Array.from(host.querySelectorAll("button")).find(
        (el) => el.textContent === label,
      );
      expect(button).toBeTruthy();
      await act(async () => button!.click());
    };
    expect(
      host.querySelector('[data-testid="whiteboard-canvas"]'),
    ).not.toBeNull();
    const resume = host.querySelector('[role="alert"] button');
    expect(resume).toBeTruthy();
    expect(resume?.closest(".hidden,[hidden]")).toBeNull();
    await click("call.resumePlayback");
    expect(player.srcObject).toBe(stream);
    expect(host.querySelector('[role="alert"] button')).toBeNull();
    const textTool = host.querySelector<HTMLButtonElement>(
      '[aria-label="whiteboard.text"]',
    )!;
    await act(async () => textTool.click());
    const input = host.querySelector<HTMLInputElement>(
      '[aria-label="whiteboard.textInput"]',
    )!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "private label");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    const canvas = host.querySelector('[data-testid="whiteboard-canvas"]')!;
    await click("whiteboard.collapse");
    expect(canvas.closest("[hidden]")).not.toBeNull();
    expect(document.activeElement?.getAttribute("data-board-action")).toBe(
      "reopen",
    );
    await click("whiteboard.reopen");
    expect(host.querySelector('[data-testid="whiteboard-canvas"]')).toBe(
      canvas,
    );
    expect(canvas.closest("[hidden]")).toBeNull();
    expect(document.activeElement?.getAttribute("data-board-action")).toBe(
      "collapse",
    );
    expect(
      host.querySelector<HTMLInputElement>(
        '[aria-label="whiteboard.textInput"]',
      )?.value,
    ).toBe("private label");
    await act(async () => useCallWhiteboard.setState({ phase: "ending" }));
    await act(async () => useCallWhiteboard.setState({ phase: "ended" }));
    expect(host.querySelector<HTMLInputElement>("input[readonly]")?.value).toBe(
      "private label",
    );
    expect(useCallWhiteboard.getState().objects).toHaveLength(0);
    expect(host.querySelector("video")).toBe(player);
    expect(player.muted).toBe(false);
    expect(player.srcObject).toBe(stream);
    expect(host.querySelector('[data-testid="call-hangup"]')).not.toBeNull();
    await act(async () =>
      useCalls.setState({ phase: "idle", remoteStream: null }),
    );
    expect(host.textContent).toContain("whiteboard.ended");
    expect(host.querySelector('[data-testid="call-hangup"]')).toBeNull();
  } finally {
    await act(async () =>
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true),
    );
  }
});

it("saves the previous sketch from an incoming call, allows retry, and restores it on decline", async () => {
  const ready = useChat.getState().ready;
  useChat.setState({ ready: true });
  useCalls.setState({ phase: "idle" });
  useCallWhiteboard.setState({
    phase: "ended",
    boardId: "previous-board",
    peerAccountId: "previous-peer",
    objects: [
      {
        id: "caller-1",
        order: 1,
        author: "caller",
        kind: "text",
        points: [{ x: 5, y: 5 }],
        text: "Original sketch",
        color: "#123456",
        width: 5,
      },
    ],
  });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    const board = host.querySelector<HTMLElement>(
      'section[aria-label="whiteboard.title"]',
    )!;
    expect(board.textContent).toContain("Original sketch");
    await act(async () =>
      useCalls.setState({
        phase: "incoming",
        callId: "new-call",
        peerName: "New caller",
      }),
    );
    expect(board.hidden).toBe(true);
    const savePrevious = () =>
      Array.from(host.querySelectorAll("button")).find(
        (b) => b.textContent === "whiteboard.savePrevious",
      )!;
    const incomingAccept = host.querySelector<HTMLButtonElement>(
      '[data-testid="call-accept"]',
    )!;
    const png = new Blob(["sketch"], { type: "image/png" });
    vi.spyOn(snapshot, "renderWhiteboardSnapshot").mockResolvedValue(png);
    const save = vi
      .spyOn(snapshot, "saveWhiteboardSnapshot")
      .mockRejectedValueOnce(new Error("disk full"));
    await act(async () => savePrevious().click());
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "whiteboard.saveError",
    );
    let finish!: (path: string) => void;
    save.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    await act(async () => savePrevious().click());
    expect(incomingAccept.disabled).toBe(true);
    expect(
      host.querySelector<HTMLButtonElement>('[data-testid="call-decline"]')!
        .disabled,
    ).toBe(false);
    await act(async () => finish("/Downloads/sketch.png"));
    expect(savePrevious()).toBeUndefined();
    expect(incomingAccept.disabled).toBe(false);
    expect(save).toHaveBeenCalledWith(png, expect.any(Function));
    const caller = Array.from(host.querySelectorAll("p")).find(
      (p) => p.textContent === "New caller",
    );
    expect(caller).toBeDefined();
    expect(caller!.closest(".hidden")).toBeNull();
    expect(host.querySelector('[data-testid="call-accept"]')).not.toBeNull();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="call-decline"]')!
        .click(),
    );
    expect(board.isConnected).toBe(true);
    expect(board.hidden).toBe(false);
    expect(board.textContent).toContain("Original sketch");
    expect(useCallWhiteboard.getState().peerAccountId).toBe("previous-peer");
  } finally {
    useChat.setState({ ready });
    await act(async () =>
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true),
    );
  }
});

async function pressControl(id: string) {
  const button = host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`);
  expect(button).toBeTruthy();
  await act(async () => button!.click());
}

it("expands the existing remote player, controls its preview, and restores the previous layout", async () => {
  useCalls.setState({
    video: true,
    hasVideo: true,
    camOn: true,
    localStream: remoteStream(true),
    remoteStream: remoteStream(true),
  });
  await act(async () => root.render(createElement(CallDialog)));
  const remote = host.querySelector("video");
  const preview = () =>
    host.querySelector("video[muted]") ||
    Array.from(host.querySelectorAll("video")).find((v) => v.muted);
  expect(preview()).toBeTruthy();
  await pressControl("call-expand");
  expect(preview()).toBeFalsy();
  const fitToggle = [...host.querySelectorAll("button")].find(
    (button) => button.textContent === "call.actualSize",
  )!;
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight" }));
  });
  expect(
    host
      .querySelector('[data-testid="call-expand"]')
      ?.getAttribute("aria-pressed"),
  ).toBe("true");
  await act(async () => fitToggle.click());
  expect(host.querySelector('[role="region"]')?.getAttribute("tabindex")).toBe(
    "0",
  );
  await act(async () => fitToggle.click());
  expect(host.querySelector('[role="region"]')).toBeNull();
  const toggle = host.querySelector<HTMLButtonElement>(
    '[aria-label="call.showPreview"]',
  )!;
  await act(async () => toggle.click());
  expect(preview()).toBeTruthy();
  await act(async () => {
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  expect(
    host
      .querySelector('[data-testid="call-expand"]')
      ?.getAttribute("aria-pressed"),
  ).toBe("false");
  expect(host.querySelector("video")).toBe(remote);
  const hide = host.querySelector<HTMLButtonElement>(
    '[aria-label="call.hidePreview"]',
  )!;
  await act(async () => hide.click());
  expect(preview()).toBeFalsy();
  await pressControl("call-expand");
  await pressControl("call-expand");
  expect(preview()).toBeFalsy();
  await pressControl("call-expand");
  await act(async () => useCalls.setState({ callId: "another-call" }));
  expect(
    host
      .querySelector('[data-testid="call-expand"]')
      ?.getAttribute("aria-pressed"),
  ).toBe("false");
  expect(preview()).toBeTruthy();
});

it("explains the video call requirement in a voice call and keeps picker dismissal neutral", async () => {
  useCalls.setState({ video: false, windowShareError: null });
  await act(async () => root.render(createElement(CallDialog)));
  expect(host.textContent).toContain("call.shareVideoHint");
  await act(async () =>
    useCalls.setState({ video: true, windowShareError: "shareNotStarted" }),
  );
  expect(host.textContent).not.toContain("call.shareVideoHint");
  expect(host.querySelector('[role="status"]')?.textContent).toBe(
    "call.shareNotStarted",
  );
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it("explains Mac capture permissions when the system picker does not open", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  useCalls.setState({ video: true, windowShareError: "shareNotStarted" });
  await act(async () => root.render(createElement(CallDialog)));
  expect(host.querySelector('[role="status"]')?.textContent).toBe(
    "call.shareNotStartedMac",
  );
});

it("keeps microphone, camera, and window sharing controls usable on an open board", async () => {
  const startWindowShare = vi.fn();
  const stopWindowShare = vi.fn();
  const toggleMic = vi.fn();
  const toggleCam = vi.fn();
  const hangup = vi.fn();
  const controls = {
    startWindowShare,
    stopWindowShare,
    toggleMic,
    toggleCam,
    hangup,
  };
  const original = useCalls.getState();
  const mediaDevices = Object.getOwnPropertyDescriptor(
    navigator,
    "mediaDevices",
  );
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: vi.fn() },
  });
  useCalls.setState({
    ...controls,
    video: true,
    micOn: true,
    camOn: true,
    hasVideo: true,
    windowShareAvailable: true,
    localStream: remoteStream(true),
  });
  useCallWhiteboard.setState({ boardId: "active-board", phase: "active" });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    await pressControl("call-toggle-mic");
    await pressControl("call-toggle-cam");
    await act(async () => useCalls.setState({ micOn: false, camOn: false }));
    expect(host.querySelector('[aria-label="call.unmute"]')).not.toBeNull();
    expect(host.querySelector('[aria-label="call.cameraOn"]')).not.toBeNull();
    expect(toggleMic).toHaveBeenCalledOnce();
    expect(toggleCam).toHaveBeenCalledOnce();
    const share = host.querySelector<HTMLButtonElement>(
      '[data-testid="call-window-share"]',
    )!;
    share.focus();
    await act(async () => useCalls.setState({ windowShareBusy: true }));
    await pressControl("call-window-share");
    expect(startWindowShare).not.toHaveBeenCalled();
    share.blur();
    await act(async () => useCalls.setState({ windowShareBusy: false }));
    await pressControl("call-window-share");
    expect(startWindowShare).toHaveBeenCalledOnce();
    await act(async () =>
      useCalls.setState({ sharedWindow: remoteStream(true) }),
    );
    expect(host.textContent).toContain("call.stopWindowShare");
    expect(host.querySelector('[data-testid="call-toggle-cam"]')).toBeNull();
    await pressControl("call-window-share");
    expect(stopWindowShare).toHaveBeenCalledOnce();
    await act(async () =>
      useCalls.setState({
        sharedWindow: null,
        windowShareError: "restoreFailed",
      }),
    );
    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "call.restoreFailed",
    );
    host
      .querySelector<HTMLButtonElement>('[data-testid="call-window-share"]')!
      .focus();
    await act(async () => useCalls.setState({ windowShareAvailable: false }));
    expect(host.querySelector('[data-testid="call-window-share"]')).toBeNull();
    expect(
      document.activeElement === host.querySelector('[role="dialog"]'),
    ).toBe(true);
    await pressControl("call-hangup");
    expect(hangup).toHaveBeenCalledOnce();
  } finally {
    await act(async () => {
      useCalls.setState(original);
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true);
    });
    if (mediaDevices)
      Object.defineProperty(navigator, "mediaDevices", mediaDevices);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});

it("blocks answering but allows declining while the previous sketch is still finalizing", async () => {
  const original = useCalls.getState();
  useCalls.setState({ phase: "incoming" });
  useCallWhiteboard.setState({
    boardId: "closing-board",
    phase: "ending",
    objects: [
      {
        id: "caller-1",
        order: 1,
        author: "caller",
        kind: "text",
        points: [{ x: 5, y: 5 }],
        text: "Unsaved",
        color: "#123456",
        width: 5,
      },
    ],
  });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    expect(
      host.querySelector<HTMLButtonElement>('[data-testid="call-accept"]')
        ?.disabled,
    ).toBe(true);
    expect(
      host.querySelector<HTMLButtonElement>('[data-testid="call-decline"]')
        ?.disabled,
    ).toBe(false);
  } finally {
    await act(async () => {
      useCalls.setState(original);
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true);
    });
  }
});
it("can accept an incoming call while the previous board is finalizing", async () => {
  const original = useCalls.getState();
  const accept = vi.fn();
  useCalls.setState({ phase: "incoming", accept });
  useCallWhiteboard.setState({ boardId: "closing-board", phase: "ending" });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    expect(host.querySelector("section")?.hidden).toBe(true);
    await pressControl("call-accept");
    expect(accept).toHaveBeenCalledOnce();
    await act(async () => useCalls.setState({ phase: "outgoing" }));
    expect(host.textContent).toContain("call.cancel");
    expect(host.querySelector('[data-testid="call-toggle-mic"]')).toBeNull();
  } finally {
    await act(async () => {
      useCalls.setState(original);
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true);
    });
  }
});

it("unmounts call controls as soon as a call ends in a hidden webview", async () => {
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
  await act(async () => root.render(createElement(CallDialog)));
  const hangup = '[data-testid="call-hangup"]';
  expect(host.querySelector(hangup)).not.toBeNull();
  await act(async () => useCalls.getState().teardown());
  expect(host.querySelector(hangup)).toBeNull();
});

it.each([
  [true, "denied", true],
  [true, "granted", false],
  [true, "unknown", false],
  [false, "denied", false],
] as const)(
  "shows camera recovery only for denied video fallback (%s, %s)",
  async (video, camera, show) => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockImplementation(async (cmd: string) =>
      cmd === "device_permissions" ? { camera } : undefined,
    );
    useCalls.setState({
      video,
      hasVideo: false,
      localStream: remoteStream(false),
      windowShareError: null,
    });
    await act(async () => root.render(createElement(CallDialog)));
    expect(!!host.querySelector('[aria-label*="permissions.camera"]')).toBe(
      show,
    );
    vi.mocked(invoke).mockResolvedValue(undefined);
  },
);

it("focuses the call without activating an action and returns to its opener", async () => {
  const trigger = document.createElement("button");
  document.body.append(trigger);
  try {
    trigger.focus();
    await act(async () => root.render(createElement(CallDialog)));
    expect(document.activeElement).toBe(host.querySelector('[role="dialog"]'));
    await act(async () => useCalls.setState({ phase: "idle" }));
    await vi.waitFor(() => expect(document.activeElement).toBe(trigger));
  } finally {
    trigger.remove();
  }
});

it("offers a user gesture when autoplay is denied and clears it after playback", async () => {
  vi.mocked(HTMLMediaElement.prototype.play).mockRejectedValueOnce(
    new Error("denied"),
  );
  useCalls.setState({ remoteStream: remoteStream(false) });
  await act(async () => root.render(createElement(CallDialog)));
  const button = host.querySelector<HTMLButtonElement>(
    '[role="alert"] button',
  )!;
  expect(button.textContent).toBe("call.resumePlayback");
  await act(async () => button.click());
  expect(host.querySelector('[role="alert"] button')).toBeNull();
});

it("releases captured pointers on Escape without committing a whiteboard mark or text", async () => {
  const preview = vi.fn(),
    commit = vi.fn(() => true);
  useCallWhiteboard.setState({
    boardId: "escape",
    phase: "active",
    preview,
    commit,
  });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    const surface = host.querySelector<SVGElement>(
      '[data-testid="whiteboard-canvas"]',
    )!.parentElement!;
    vi.spyOn(surface, "getBoundingClientRect").mockReturnValue(
      new DOMRect(0, 0, 640, 360),
    );
    surface.setPointerCapture = vi.fn();
    surface.hasPointerCapture = () => true;
    surface.releasePointerCapture = vi.fn();
    const pointer = async (type: string, id: number) =>
      act(async () => {
        const e = new MouseEvent(type, {
          button: 0,
          bubbles: true,
          clientX: 32,
          clientY: 32,
        });
        Object.defineProperty(e, "pointerId", { value: id });
        surface.dispatchEvent(e);
      });
    for (const id of [1, 2]) {
      if (id === 2) {
        await act(async () =>
          host
            .querySelector<HTMLButtonElement>('[aria-label="whiteboard.text"]')!
            .click(),
        );
        const field = host.querySelector<HTMLInputElement>(
          '[aria-label="whiteboard.textInput"]',
        )!;
        await act(async () => {
          Object.getOwnPropertyDescriptor(
            HTMLInputElement.prototype,
            "value",
          )!.set!.call(field, "label");
          field.dispatchEvent(new Event("input", { bubbles: true }));
        });
      }
      await pointer("pointerdown", id);
      expect(surface.setPointerCapture).toHaveBeenCalledWith(id);
      await act(async () => {
        surface.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            cancelable: true,
            bubbles: true,
          }),
        );
      });
      expect(surface.releasePointerCapture).toHaveBeenCalledWith(id);
      await pointer("pointerup", id);
      expect(commit).not.toHaveBeenCalled();
    }
    expect(preview).toHaveBeenLastCalledWith(null);
  } finally {
    await act(async () =>
      useCallWhiteboard.setState(useCallWhiteboard.getInitialState(), true),
    );
  }
});

it.each(["resolve", "reject"])(
  "ignores playback %s from a detached stream and recovers on playing",
  async (mode) => {
    let settle!: () => void;
    vi.mocked(HTMLMediaElement.prototype.play)
      .mockImplementationOnce(
        () =>
          new Promise<void>((resolve, reject) => {
            settle = () =>
              mode === "resolve" ? resolve() : reject(new Error("stale"));
          }),
      )
      .mockRejectedValueOnce(new Error("denied"));
    useCalls.setState({ remoteStream: remoteStream(false) });
    await act(async () => root.render(createElement(CallDialog)));
    await act(async () =>
      useCalls.setState({ remoteStream: remoteStream(true) }),
    );
    await act(async () => settle());
    expect(host.textContent).toContain("call.resumePlayback");
    await act(async () => {
      host.querySelector("video")!.dispatchEvent(new Event("playing"));
    });
    expect(host.textContent).not.toContain("call.resumePlayback");
  },
);

it("promotes compatibility errors and clears stale route warnings when the call target changes", async () => {
  const old = useChat.getState().setError;
  const setError = vi.fn();
  useChat.setState({ setError, peers: [] });
  const error = "account invitation verification timed out";
  const retryTarget = {
    owner: "alice",
    generation: 1,
    video: true,
    target: { accountId: "bob", name: "Bob", deviceIds: ["old"] },
  };
  useCalls.setState({
    phase: "idle",
    endedReason: "failed",
    error,
    retryTarget,
  });
  try {
    await act(async () => root.render(createElement(CallDialog)));
    expect(setError).toHaveBeenCalledWith(error);
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="call-retry"]')!
        .click(),
    );
    expect(document.body.textContent).toContain("call.unavailableTitle");
    await act(async () =>
      useCalls.setState({ retryTarget: { ...retryTarget, video: false } }),
    );
    expect(document.body.textContent).not.toContain("call.unavailableTitle");
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === "common.close")!
        .click(),
    );
    expect(useCalls.getState().endedReason).toBeNull();
  } finally {
    useChat.setState({ setError: old });
  }
});

it("disables compact calls offline and offers both kinds on reconnection", async () => {
  const startCall = vi.fn();
  useCalls.setState({ phase: "idle", startCall });
  useChat.setState({ peers: [peer("candidate", true)] });
  usePresence.setState({ map: {} });
  await act(async () =>
    root.render(createElement(CallButtons, { accountId: "bob", name: "Bob" })),
  );
  const trigger = host.querySelector<HTMLButtonElement>(
    '[aria-label="call.voice / call.video"]',
  )!;
  expect(trigger.title).toBe("call.offlineHint");
  expect(trigger.disabled).toBe(true);
  await act(async () =>
    usePresence.setState({ map: { bob: { online: true, last_seen_secs: 0 } } }),
  );
  await act(async () => trigger.click());
  const actions = Array.from(
    document.querySelectorAll('[role="dialog"] button'),
  );
  expect(actions.map((b) => b.textContent)).toEqual([
    "call.voice",
    "call.video",
  ]);
  await act(async () => (actions[1] as HTMLButtonElement).click());
  expect(startCall).toHaveBeenCalledWith(
    expect.objectContaining({ accountId: "bob" }),
    true,
    expect.any(Function),
  );
});
