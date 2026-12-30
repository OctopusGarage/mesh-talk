import { callPressure } from "../callPressure";

export type MediaRoute = "direct" | "turn" | "member";

interface Sample {
  stream: string;
  received: number;
  lost: number;
  route: MediaRoute;
  rtt: number;
}
function audioSample(stats: RTCStatsReport, remoteSdp?: string): Sample | null {
  let stream: RTCInboundRtpStreamStats | undefined;
  let pair: RTCIceCandidatePairStats | undefined;
  stats.forEach((row) => {
    if (row.type === "inbound-rtp" && row.kind === "audio") stream = row;
    if (row.type === "transport" && row.selectedCandidatePairId)
      pair = stats.get(row.selectedCandidatePairId);
  });
  if (!stream || !pair) return null;
  const remote = stats.get(pair.remoteCandidateId),
    local = stats.get(pair.localCandidateId);
  if (!remote || !local) return null;
  return {
    stream: stream.id,
    received: stream.packetsReceived ?? 0,
    lost: stream.packetsLost ?? 0,
    route:
      String(remote.foundation ?? "").startsWith("meshmember") ||
      remoteSdp?.split(/\r?\n/).some((line) => {
        const fields = line.split(" ");
        return (
          fields[0].startsWith("a=candidate:meshmember") &&
          fields[4] === remote.address &&
          Number(fields[5]) === remote.port
        );
      })
        ? "member"
        : remote.candidateType === "relay" || local.candidateType === "relay"
          ? "turn"
          : "direct",
    rtt: pair.currentRoundTripTime ?? 0,
  };
}

// Read once per connected leg. Only the adaptive offerer may trial a route.
export function monitorCallQuality(
  pc: RTCPeerConnection,
  owner: string,
  trial?: (route: MediaRoute) => void,
  interval = 4000,
) {
  const pressure = callPressure(owner, pc);
  let timer: ReturnType<typeof setTimeout>;
  let stopped = false;
  let previous: Sample | null = null,
    bad = 0;
  const sample = async () => {
    try {
      const stats = await pc.getStats();
      if (stopped) return;
      pressure.sample(stats);
      const current = trial
        ? audioSample(stats, pc.remoteDescription?.sdp)
        : null;
      if (
        current &&
        previous &&
        current.stream === previous.stream &&
        current.route === previous.route
      ) {
        const received = current.received - previous.received,
          lost = Math.max(0, current.lost - previous.lost);
        bad =
          received >= 20 &&
          (lost / (received + lost) >= 0.08 || current.rtt >= 0.45)
            ? bad + 1
            : 0;
        if (bad >= 3) {
          bad = 0;
          trial?.(current.route);
        }
      } else bad = 0;
      previous = current;
    } catch {
      if (stopped) return;
      pressure.sample();
      bad = 0;
      previous = null;
    }
    if (!stopped) timer = setTimeout(() => void sample(), interval);
  };
  timer = setTimeout(() => void sample(), interval);
  return () => {
    stopped = true;
    clearTimeout(timer);
    pressure.release();
  };
}

export function selectRouteCandidates(sdp: string, route: MediaRoute) {
  const lines = sdp.split(/\r?\n/);
  const selected = lines.filter((line) => {
    if (!line.startsWith("a=candidate:")) return true;
    if (line.startsWith("a=candidate:meshmember")) return route === "member";
    return route === "turn"
      ? / typ relay(?: |$)/.test(line)
      : route === "direct" && !/ typ relay(?: |$)/.test(line);
  });
  if (!selected.some((line) => line.startsWith("a=candidate:")))
    throw new Error("Alternate media route unavailable");
  return selected.join("\r\n");
}

export async function measureGroupPath(pc: RTCPeerConnection) {
  return audioSample(await pc.getStats(), pc.remoteDescription?.sdp);
}

export function improvedGroupPath(
  before: (Sample | null)[],
  after: (Sample | null)[],
) {
  function window(index: number) {
    const a = before[index],
      b = after[index];
    if (!a || !b || a.stream !== b.stream || a.route !== b.route) return null;
    const received = b.received - a.received,
      lost = Math.max(0, b.lost - a.lost);
    return received >= 20
      ? { loss: lost / (received + lost), rtt: b.rtt }
      : null;
  }
  const old = window(0),
    next = window(1);
  if (!old || !next) return false;
  return (
    (old.loss >= 0.08 &&
      next.loss < old.loss / 2 &&
      next.rtt < Math.max(0.45, old.rtt + 0.08)) ||
    (old.rtt >= 0.45 &&
      next.rtt > 0 &&
      next.rtt < old.rtt * 0.7 &&
      next.loss <= Math.max(0.02, old.loss))
  );
}
