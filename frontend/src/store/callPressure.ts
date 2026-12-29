import { calls } from "@/lib/api/calls";
import { videoBudget } from "./videoBudget";

// The slowest affected leg protects the shared uplink. A stalled stats
// read must not keep its old limit alive via another leg's refresh.
type Reports = {
  legs: Map<symbol, { kib: number; at: number }>;
  sending: boolean;
  last: number;
};
const reports = new Map<string, Reports>();
const expiry = 10_000;

function target(state: Reports) {
  let kib: number | undefined;
  for (const [leg, value] of state.legs) {
    if (performance.now() - value.at >= expiry) state.legs.delete(leg);
    else kib = Math.min(kib ?? Infinity, value.kib);
  }
  return kib;
}

async function publish(owner: string, state: Reports) {
  if (state.sending) return;
  state.sending = true;
  const kib = target(state);
  state.last = performance.now();
  try {
    await calls.pressure(owner, kib);
  } catch {
    // A locked or replaced runtime can reject the hint. Native expiry
    // covers a WebView lost before it could release its last observation.
  } finally {
    state.sending = false;
    if (kib !== target(state)) void publish(owner, state);
    else if (kib === undefined) reports.delete(owner);
  }
}

export function uploadHint(owner: string) {
  const leg = Symbol();
  return (kib?: number) => {
    let state = reports.get(owner);
    if (kib === undefined) {
      if (state?.legs.delete(leg)) void publish(owner, state);
      return;
    }
    if (!state) {
      state = { legs: new Map(), sending: false, last: -Infinity };
      reports.set(owner, state);
    }
    const first = !state.legs.size;
    state.legs.set(leg, { kib, at: performance.now() });
    if (first || performance.now() - state.last >= 3000)
      void publish(owner, state);
  };
}

function availableBitrate(stats: RTCStatsReport) {
  let available = Infinity;
  stats.forEach((row) => {
    if (row.type !== "transport" || !row.selectedCandidatePairId) return;
    const pair = stats.get(row.selectedCandidatePairId);
    const rate = pair?.availableOutgoingBitrate;
    if (Number.isFinite(rate) && rate >= 0)
      available = Math.min(available, rate);
  });
  return available;
}

// Voice reports can be several video reports apart. Keep hysteresis per
// outbound stream so a healthy camera cannot clear ongoing audio loss.
interface StreamHealth {
  sent: number;
  report: number;
  at: number;
  floor: number;
  bad: number;
  good: number;
  limited: boolean;
  severe: boolean;
  missing?: boolean;
}

export function callPressure(owner: string, pc?: RTCPeerConnection) {
  const hint = uploadHint(owner);
  const video = videoBudget(pc);
  let rate: number | undefined;
  let lastCeiling = 0;
  let previous = new Map<string, StreamHealth>();

  function release() {
    rate = undefined;
    hint();
    video();
  }

  return {
    sample(stats?: RTCStatsReport) {
      const now = performance.now();
      const next = new Map<string, StreamHealth>();
      let refresh = false;
      stats?.forEach((row) => {
        if (row.type !== "remote-inbound-rtp") return;
        const sent = stats.get(row.localId)?.packetsSent;
        const report =
          row.reportsReceived ?? row.timestamp ?? row.roundTripTimeMeasurements;
        if (!Number.isFinite(sent) || !Number.isFinite(report)) return;
        const prior = previous.get(row.id);
        const recent =
          prior &&
          now - prior.at < expiry &&
          sent >= prior.sent &&
          report >= prior.report;
        if (recent && report === prior.report) {
          next.set(row.id, prior);
          return;
        }
        const rtt = row.roundTripTime;
        const floor = Math.min(
          recent ? prior.floor : Infinity,
          rtt > 0 ? rtt : Infinity,
        );
        const active = recent && sent - prior.sent >= 20;
        const congested =
          active &&
          (row.fractionLost >= 0.08 || (rtt >= 0.3 && rtt - floor >= 0.15));
        const bad = congested ? prior.bad + 1 : 0;
        const good = congested ? 0 : (recent ? prior.good : 0) + 1;
        const limited = bad >= 2 || !!(recent && prior.limited && good < 2);
        const severe = congested
          ? row.fractionLost >= 0.2 || rtt - floor >= 0.4
          : !!prior?.severe;
        next.set(row.id, {
          sent,
          report,
          at: now,
          floor,
          bad,
          good,
          limited,
          severe,
        });
        if (limited && congested) refresh = true;
      });
      for (const [id, prior] of previous) {
        if (
          !next.has(id) &&
          prior.limited &&
          !prior.missing &&
          now - prior.at < expiry
        )
          next.set(id, { ...prior, missing: true });
      }
      previous = next;
      const affected = [...next.values()].filter((s) => s.limited);
      if (!affected.length) {
        if (rate !== undefined) release();
        return;
      }
      if (!stats || !refresh) return;
      const severe = affected.some((s) => s.severe);
      // ICE estimates describe the media path. Leave headroom for other
      // traffic and reserve voice before sharing the rest with video/files.
      const available = availableBitrate(stats);
      const hasVideo = pc
        ?.getSenders?.()
        .some((s) => s.track?.kind === "video" && s.track.enabled !== false);
      const cap = Math.max(
        96000,
        Math.min(severe ? 160000 : 600000, Math.floor(available * 0.3)),
      );
      const spare = available * 0.75 - 128000 - (hasVideo ? cap : 0);
      const estimate = Number.isFinite(spare) ? Math.floor(spare / 8192) : 192;
      const ceiling = Math.max(48, Math.min(severe ? 96 : 512, estimate));
      // Repeated loss can reveal contention invisible to a media-only estimate.
      rate =
        rate === undefined
          ? ceiling
          : ceiling > lastCeiling * 1.25
            ? Math.min(ceiling, rate + 32)
            : Math.max(48, Math.min(ceiling, Math.floor(rate * 0.75)));
      lastCeiling = ceiling;
      hint(rate);
      video(cap);
    },
    release,
  };
}
