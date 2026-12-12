import { afterEach, expect, it, vi } from "vitest";
import {
  improvedGroupPath,
  measureGroupPath,
  monitorGroupVoiceQuality,
  selectRouteCandidates,
} from "./groupVoiceQuality";

const direct = "a=candidate:local 1 udp 1 192.0.2.1 9010 typ host";
const turn = "a=candidate:turn 1 udp 1 192.0.2.2 9020 typ relay";
const member = "a=candidate:meshmember0 1 udp 1 192.0.2.3 9030 typ relay";
const audio = "m=audio 9 UDP/TLS/RTP/SAVPF 111";
const stats = (received: number, lost: number, rtt: number) =>
  new Map<string, unknown>([
    [
      "audio",
      {
        type: "inbound-rtp",
        kind: "audio",
        id: "audio",
        packetsReceived: received,
        packetsLost: lost,
      },
    ],
    ["transport", { type: "transport", selectedCandidatePairId: "pair" }],
    [
      "pair",
      {
        remoteCandidateId: "r",
        localCandidateId: "l",
        currentRoundTripTime: rtt,
      },
    ],
    ["r", { address: "192.0.2.3", port: 9030, candidateType: "relay" }],
    ["l", { candidateType: "host" }],
  ]);

afterEach(() => vi.useRealTimers());

it("preserves SDP metadata while limiting the trial to its selected route", () => {
  const sdp = [audio, direct, turn, member, "a=end-of-candidates"].join("\n");
  for (const [route, candidate] of [
    ["direct", direct],
    ["turn", turn],
    ["member", member],
  ] as const)
    expect(selectRouteCandidates(sdp, route)).toBe(
      [audio, candidate, "a=end-of-candidates"].join("\r\n"),
    );
  expect(() =>
    selectRouteCandidates([audio, member].join("\n"), "turn"),
  ).toThrow("Alternate media route unavailable");
});

it("uses the selected member endpoint when the WebView rewrites its candidate foundation", async () => {
  const data = stats(100, 12, 0.3);
  const pc = {
    getStats: vi.fn().mockResolvedValue(data),
    remoteDescription: { sdp: member },
  };
  const read = () => measureGroupPath(pc as unknown as RTCPeerConnection);
  expect(await read()).toMatchObject({
    route: "member",
    received: 100,
    lost: 12,
    rtt: 0.3,
  });
  pc.remoteDescription.sdp = member.replace("9030", "9999");
  expect(await read()).toMatchObject({ route: "turn" });
  data.set("r", { foundation: "meshmember0", candidateType: "host" });
  expect(await read()).toMatchObject({ route: "member" });
  data.delete("l");
  expect(await read()).toBeNull();
  data.delete("audio");
  expect(await read()).toBeNull();
});

it("requires sustained measurements and a genuine latency improvement without more loss", () => {
  const sample = {
    stream: "audio",
    received: 100,
    lost: 0,
    rtt: 0.55,
    route: "direct" as const,
  };
  const candidate = { ...sample, route: "turn" as const };
  const healthyOld = { ...sample, received: 200 };
  const faster = { ...candidate, received: 200, rtt: 0.24 };
  expect(improvedGroupPath([sample, candidate], [healthyOld, faster])).toBe(
    true,
  );
  expect(
    improvedGroupPath(
      [sample, candidate],
      [healthyOld, { ...faster, lost: 20 }],
    ),
  ).toBe(false);
  expect(
    improvedGroupPath(
      [sample, candidate],
      [healthyOld, { ...faster, received: 15 }],
    ),
  ).toBe(false);
  expect(
    improvedGroupPath(
      [sample, candidate],
      [healthyOld, { ...faster, stream: "replacement" }],
    ),
  ).toBe(false);
  expect(improvedGroupPath([sample, null], [healthyOld, faster])).toBe(false);
});

it("treats unreported RTP counters and latency as zero", async () => {
  const data = stats(100, 12, 0.3);
  data.set("audio", { type: "inbound-rtp", kind: "audio", id: "audio" });
  data.set("pair", { remoteCandidateId: "r", localCandidateId: "l" });
  const pc = { getStats: async () => data } as unknown as RTCPeerConnection;
  expect(await measureGroupPath(pc)).toEqual({
    stream: "audio",
    received: 0,
    lost: 0,
    route: "turn",
    rtt: 0,
  });
});

it("ignores idle intervals and trials a persistently slow route with no packet loss", async () => {
  vi.useFakeTimers();
  const getStats = vi.fn(async () => stats(0, 0, 0.45));
  const trial = vi.fn();
  const stop = monitorGroupVoiceQuality(
    { getStats } as unknown as RTCPeerConnection,
    trial,
  );
  try {
    await vi.advanceTimersByTimeAsync(16_000);
    expect(trial).not.toHaveBeenCalled();
    let received = 0;
    getStats.mockImplementation(async () => stats((received += 20), 0, 0.45));
    await vi.advanceTimersByTimeAsync(12_000);
    expect(trial).toHaveBeenCalledExactlyOnceWith("turn");
  } finally {
    stop();
  }
});

it("resets the loss sequence after an unavailable stats read and ignores late samples after stop", async () => {
  vi.useFakeTimers();
  let step = 0;
  const getStats = vi.fn(async () => {
    step++;
    if (step === 4) throw Error("temporarily unavailable");
    return stats(step * 100, step * 13, 0.2);
  });
  const trial = vi.fn();
  const stop = monitorGroupVoiceQuality(
    { getStats } as unknown as RTCPeerConnection,
    trial,
  );
  await vi.advanceTimersByTimeAsync(28000);
  expect(trial).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(4000);
  expect(trial).toHaveBeenCalledExactlyOnceWith("turn");
  let finish!: (value: ReturnType<typeof stats>) => void;
  getStats.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await vi.advanceTimersByTimeAsync(4000);
  stop();
  finish(stats(999, 300, 0.7));
  await vi.advanceTimersByTimeAsync(8000);
  expect(getStats).toHaveBeenCalledTimes(9);
  expect(trial).toHaveBeenCalledTimes(1);
});
