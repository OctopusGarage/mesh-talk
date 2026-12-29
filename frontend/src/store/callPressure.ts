import { calls } from "@/lib/api/calls";

// A device can have several WebRTC legs. Coalesce their reports and serialize
// transitions so a late "busy" IPC cannot overtake hangup.
type Reports = {
  legs: Set<symbol>;
  sending: boolean;
  last: number;
};
const reports = new Map<string, Reports>();

async function publish(owner: string, state: Reports) {
  if (state.sending) return;
  state.sending = true;
  const busy = state.legs.size > 0;
  state.last = performance.now();
  try {
    await calls.pressure(owner, busy);
  } catch {
    // Advisory only. A locked or replaced runtime can reject the report.
    // Native expiry also covers losing the WebView without a final release.
  } finally {
    state.sending = false;
    const stillBusy = state.legs.size > 0;
    if (busy !== stillBusy) void publish(owner, state);
    else if (!busy) reports.delete(owner);
  }
}

export function callPressure(owner: string) {
  const leg = Symbol();
  let previous = new Map<
    string,
    { sent: number; report: number; floor: number }
  >();
  let lastFeedback = -Infinity;
  let bad = 0;
  let good = 0;

  function release() {
    const state = reports.get(owner);
    if (state?.legs.delete(leg) && !state.legs.size) void publish(owner, state);
  }

  return {
    sample(stats?: RTCStatsReport) {
      const next: typeof previous = new Map();
      let congested = false;
      let fresh = false;
      let waiting = false;
      stats?.forEach((row) => {
        if (row.type !== "remote-inbound-rtp") return;
        const sent = stats.get(row.localId)?.packetsSent;
        const report =
          row.reportsReceived ?? row.timestamp ?? row.roundTripTimeMeasurements;
        if (!Number.isFinite(sent) || !Number.isFinite(report)) return;
        const prior = previous.get(row.id);
        if (prior && report === prior.report) {
          // Audio RTCP reports can be several polls apart. Preserve the
          // previous report boundary for the packet delta, including low FPS.
          next.set(row.id, prior);
          waiting ||= sent > prior.sent;
          return;
        }
        const rtt = row.roundTripTime;
        const floor = Math.min(
          prior?.floor ?? Infinity,
          rtt > 0 ? rtt : Infinity,
        );
        next.set(row.id, { sent, report, floor });
        // Only fresh feedback on active outgoing media indicates uplink
        // pressure. A stable long-distance RTT alone is not congestion.
        if (!prior || sent - prior.sent < 20 || report <= prior.report) return;
        fresh = true;
        if (row.fractionLost >= 0.08 || (rtt >= 0.3 && rtt - floor >= 0.15))
          congested = true;
      });
      previous = next;
      const now = performance.now();
      if (now - lastFeedback >= 10_000) {
        bad = 0;
        good = 0;
        release();
      } else if (!fresh && waiting) return;
      if (fresh) lastFeedback = now;
      bad = congested ? bad + 1 : 0;
      good = congested ? 0 : good + 1;
      if (good >= 2) release();
      if (bad < 2) return;
      const state = reports.get(owner) ?? {
        legs: new Set<symbol>(),
        sending: false,
        last: -Infinity,
      };
      reports.set(owner, state);
      const first = !state.legs.size;
      state.legs.add(leg);
      if (first || performance.now() - state.last >= 3000)
        void publish(owner, state);
    },
    release,
  };
}
