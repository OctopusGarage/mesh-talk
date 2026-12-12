import { afterEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  handleGroupVoiceSignal,
  parseGroupVoice,
  startGroupVoice,
  stopGroupVoice,
  useGroupVoice,
} from "./groupVoice";
import {
  addMemberMediaCandidate,
  memberMediaAddress,
  meetingIceCredential,
} from "./groupVoiceMediaRoute";
import { useSettings } from "./settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
afterEach(() => {
  stopGroupVoice();
  useSettings.setState({ callsEnabled: false });
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("group voice signaling", () => {
  const packet = { protocol: "group-voice-1", group: "g", meeting: "m" };
  it("keeps direct calls on their existing signaling path", () => {
    expect(
      parseGroupVoice(JSON.stringify({ kind: "offer", sdp: "sdp" })),
    ).toBeNull();
  });
  it("accepts exact packet and identity limits while rejecting oversized values", () => {
    const announce = { ...packet, kind: "announce" };
    const raw = JSON.stringify(announce);
    expect(parseGroupVoice(raw.padEnd(32_768))).toEqual({
      group: "g",
      meeting: "m",
      kind: "announce",
    });
    expect(parseGroupVoice(raw.padEnd(32_769))).toBeNull();

    const maximumMeeting = "m".repeat(128);
    expect(
      parseGroupVoice(JSON.stringify({ ...announce, meeting: maximumMeeting })),
    ).toMatchObject({ meeting: maximumMeeting });
    expect(
      parseGroupVoice(
        JSON.stringify({ ...announce, meeting: maximumMeeting + "m" }),
      ),
    ).toBeNull();
  });

  it("requires a positive revision on readiness acknowledgments", () => {
    const ready = { ...packet, kind: "ready" };
    expect(
      parseGroupVoice(JSON.stringify({ ...ready, revision: 0 })),
    ).toBeNull();
    expect(
      parseGroupVoice(JSON.stringify({ ...ready, revision: 1 })),
    ).toMatchObject({ kind: "ready", revision: 1 });
  });

  it("rejects unscoped relay requests and malformed route revisions", () => {
    const invalid = [
      { kind: "route", phase: "select", connection: "leg", revision: 0 },
      { kind: "introduce", devices: "peer" },
      { kind: "assist", target: "", connection: "leg" },
      {
        kind: "mapped",
        target: "",
        connection: "leg",
        address: "192.0.2.1",
        port: 9000,
      },
      { kind: "repair", connection: "leg", revision: 0 },
    ];
    for (const data of invalid) {
      expect(
        parseGroupVoice(JSON.stringify({ ...packet, ...data })),
      ).toBeNull();
    }
  });

  it("does not contact the backend or acquire capture while disabled", async () => {
    const capture = vi.fn();
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: capture } });
    useSettings.setState({ callsEnabled: false });
    handleGroupVoiceSignal(
      {
        from: "peer",
        payload: JSON.stringify({ ...packet, kind: "announce" }),
      },
      "local",
    );
    await startGroupVoice("g", "local", "owner", ["peer"]);
    expect(capture).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("reports no reachable group members before requesting a microphone", async () => {
    const capture = vi.fn();
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: capture } });
    useSettings.setState({ callsEnabled: true });
    await startGroupVoice("g", "local", "owner", ["local"]);
    expect(capture).not.toHaveBeenCalled();
    expect(useGroupVoice.getState()).toMatchObject({
      active: null,
      error: "groupVoice.noPeers",
    });
  });

  it("requires current membership before microphone access", async () => {
    const capture = vi.fn();
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: capture } });
    useSettings.setState({ callsEnabled: true });
    vi.mocked(invoke).mockResolvedValue(null);
    await startGroupVoice("g", "local", "owner", ["peer"]);
    expect(capture).not.toHaveBeenCalled();
    expect(useGroupVoice.getState().active).toBeNull();
  });

  it("stops a late microphone result after disabling the experiment", async () => {
    const stop = vi.fn();
    let finish!: (stream: unknown) => void;
    const capture = vi.fn(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: capture } });
    useSettings.setState({ callsEnabled: true });
    vi.mocked(invoke).mockResolvedValue("account");
    const start = startGroupVoice("g", "local", "owner", ["peer"]);
    await vi.waitFor(() => expect(capture).toHaveBeenCalled());
    useSettings.setState({ callsEnabled: false });
    finish({ getTracks: () => [{ stop }] });
    await start;
    expect(stop).toHaveBeenCalledOnce();
    expect(useGroupVoice.getState().active).toBeNull();
  });

  it("waits for the current roster acknowledgement before admitting a new device", async () => {
    vi.stubGlobal("navigator", {
      mediaDevices: {
        getUserMedia: vi.fn().mockResolvedValue({
          getTracks: () => [],
          getAudioTracks: () => [],
        }),
      },
    });
    useSettings.setState({ callsEnabled: true });
    vi.mocked(invoke).mockImplementation(async (command, args) =>
      command === "group_voice_member" && args && "deviceId" in args
        ? `account:${args.deviceId}`
        : undefined,
    );
    await startGroupVoice("g", "local", "owner", ["a", "b", "c", "d"], "mesh");
    const sent = () =>
      vi
        .mocked(invoke)
        .mock.calls.flatMap(([command, args]) =>
          command === "send_call_signal" &&
          args &&
          "payload" in args &&
          "target" in args &&
          typeof args.payload === "string"
            ? [{ to: args.target, packet: parseGroupVoice(args.payload) }]
            : [],
        );
    const invite = sent()[0]?.packet;
    expect(invite).toMatchObject({ group: "g", kind: "announce" });
    const from = (device: string, kind: string, extra = {}) =>
      handleGroupVoiceSignal(
        {
          from: device,
          payload: JSON.stringify({
            protocol: "group-voice-1",
            group: "g",
            meeting: invite?.meeting,
            kind,
            ...extra,
          }),
        },
        "local",
      );
    const hasRoster = (to: string, revision: number) =>
      sent().some(
        (item) =>
          item.to === to &&
          item.packet?.kind === "roster" &&
          item.packet.revision === revision,
      );

    from("a", "join");
    await vi.waitFor(() => expect(hasRoster("a", 1)).toBe(true));
    from("b", "join");
    await vi.waitFor(() => expect(hasRoster("a", 2)).toBe(true));
    from("a", "ready", { revision: 1 });
    await Promise.resolve();
    await Promise.resolve();
    expect(hasRoster("b", 2)).toBe(false);
    from("a", "ready", { revision: 2 });
    await vi.waitFor(() => expect(hasRoster("b", 2)).toBe(true));

    from("c", "join");
    await vi.waitFor(() => expect(hasRoster("b", 3)).toBe(true));
    from("a", "ready", { revision: 3 });
    from("b", "ready", { revision: 3 });
    await vi.waitFor(() => expect(hasRoster("c", 3)).toBe(true));
    from("d", "join");
    await Promise.resolve();
    await Promise.resolve();
    expect(
      sent().some(
        (item) => item.packet?.kind === "roster" && item.packet.revision > 3,
      ),
    ).toBe(false);
  });

  it("admits only a single audio media section per negotiation", () => {
    const offer = {
      ...packet,
      kind: "offer",
      connection: "connection",
      revision: 1,
      sdp: "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\n",
    };
    expect(parseGroupVoice(JSON.stringify(offer))).toMatchObject({
      kind: "offer",
    });
    expect(
      parseGroupVoice(
        JSON.stringify({
          ...offer,
          sdp: offer.sdp + "m=video 9 UDP/TLS/RTP/SAVPF 96\r\n",
        }),
      ),
    ).toBeNull();
  });

  it("bounds roster and requires a valid SDP message", () => {
    expect(
      parseGroupVoice(
        JSON.stringify({
          ...packet,
          kind: "roster",
          revision: 1,
          devices: ["a", "b", "c", "d", "e"],
        }),
      ),
    ).toBeNull();
    expect(
      parseGroupVoice(JSON.stringify({ ...packet, kind: "offer", sdp: [] })),
    ).toBeNull();
    expect(
      parseGroupVoice(JSON.stringify({ ...packet, kind: "join" })),
    ).toMatchObject({ kind: "join" });
  });
});

describe("member media candidates", () => {
  it("accepts native IP socket addresses without resolving names or abbreviated IPv4", () => {
    for (const address of ["192.0.2.17", "2001:db8::1", "::ffff:192.0.2.1"])
      expect(memberMediaAddress(address, 65535)).toEqual({
        address,
        port: 65535,
      });
    for (const address of [
      "bad.cafe",
      "deadbeef",
      "127.1",
      "010.0.0.1",
      "256.0.0.1",
      ":::",
      "fe80::1%en0",
      "1.2.3.4\r\na=candidate:x",
    ])
      expect(memberMediaAddress(address, 1)).toBeNull();
    for (const port of [0, -1, 65536, 2.5, "9"])
      expect(memberMediaAddress("192.0.2.1", port)).toBeNull();
  });
  it("preserves the endpoint fingerprint and places each candidate inside the audio section", () => {
    const audio =
      "m=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=fingerprint:sha-256 11:22\r\n";
    const v4 = addMemberMediaCandidate(
      audio + "a=end-of-candidates\r\n",
      { address: "192.0.2.1", port: 42 },
      0,
    );
    expect(v4).toBe(
      audio +
        "a=candidate:meshmember0 1 udp 65535 192.0.2.1 42 typ relay raddr 0.0.0.0 rport 0\r\na=end-of-candidates\r\n",
    );
    expect(
      addMemberMediaCandidate(audio, { address: "2001:db8::1", port: 43 }, 1),
    ).toBe(
      audio +
        "a=candidate:meshmember1 1 udp 65279 2001:db8::1 43 typ relay raddr :: rport 0\r\n",
    );
  });
  it("requires both ICE credentials with their protocol lengths", () => {
    const password = "a".repeat(22);
    const lines = (user: string, pass: string) =>
      `a=ice-ufrag:${user}\r\na=ice-pwd:${pass}\r\n`;
    expect(meetingIceCredential(lines("Ab+/", password))).toEqual({
      username: "Ab+/",
      password,
    });
    expect(meetingIceCredential(lines("abc", password))).toBeNull();
    expect(meetingIceCredential(lines("Ab+/", password.slice(1)))).toBeNull();
  });
});
