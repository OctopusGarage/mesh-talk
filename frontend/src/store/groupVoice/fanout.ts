import type { VoiceRelay } from "@/lib/types";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import {
  opusDecoder,
  opusEncoder,
  publicationRate,
  listenerRate,
  silenceGate,
} from "./opus";
import { FRAME_SAMPLES } from "./audioCodecSamples";
import { openGroupAudio } from "./audioCodec";
import {
  createVoiceKey,
  createVoiceExchange,
  wrapVoiceKey,
  distributionPlan,
  importVoiceKey,
  openVoiceFrame,
  sealVoiceFrame,
} from "./distribution";
import { DISTRIBUTED_CAPACITY, type TrackControl } from "./trackPacket";

type Scope = { owner: string; group: string; meeting: string };
type Grant = { publisher: string; subscribers: Record<string, string> };
type Received = Scope & {
  handle: string;
  stream: string;
  sequence: number;
  bytes: number[];
};
type Codec = Extract<TrackControl, { op: "receive" }>["codec"];
type Publication = {
  opus: Codec;
  rate?: ReturnType<typeof publicationRate>;
  silence?: ReturnType<typeof silenceGate>;
  encoder?: ReturnType<typeof opusEncoder>;
  stream: string;
  revision: number;
  delegates: Set<string>;
  handle?: string;
  key: Awaited<ReturnType<typeof createVoiceKey>>;
  routes: Map<string, string>;
  grants: Map<string, Record<string, string>>;
  messages: Map<string, Extract<TrackControl, { op: "receive" }>>;
  born: number;
};
type Subscription = {
  opus: Codec;
  rate?: ReturnType<typeof listenerRate>;
  reporting?: boolean;
  recovered: number;
  decoder?: ReturnType<typeof opusDecoder>;
  stream: string;
  generation: number;
  handle: string;
  key: Awaited<ReturnType<typeof importVoiceKey>>;
  last: number;
  decoding: number;
  firstSequence: number;
  highSequence: number;
  frames: number;
  window: number;
};
type Send = (to: string, m: TrackControl) => Promise<void>;
const now = () => performance.now();
const expire = 6000;
// Requests and responses can each wait for a five-second office refresh,
// plus a direct dial fallback and authenticated media setup.
const remoteGrantTimeout = 20000;

export async function openVoiceFanout(
  scope: Scope,
  self: string,
  mic: MediaStream,
  send: Send,
  connected: (value: boolean) => void,
  relayChanged: (eligible: boolean, forwarding: boolean) => void = () => {},
  allowOpus = true,
) {
  let closed = false,
    share = false,
    version = 0,
    revision = 0,
    working = false,
    rebuildQueued = false,
    inFlight = 0;
  let hosts: string[] = [];
  let captureSequence = 0;
  let retiring: Publication | undefined;
  let releaseTimer: ReturnType<typeof setTimeout> | undefined;
  let publication: Publication | undefined, building: Publication | undefined;
  let roster = new Set<string>(),
    failureCount = 0;
  let receiver: Awaited<ReturnType<typeof createVoiceExchange>> | undefined =
    await createVoiceExchange();
  const demand = new Map<
    string,
    Pick<
      Extract<TrackControl, { op: "want" }>,
      "hosts" | "receiverKey" | "opus" | "adaptive"
    >
  >();
  const pending = new Map<string, (g: Grant | null) => void>();
  const hosted = new Map<string, string>();
  // Budget possible outgoing copies, including dormant grants. A speaker
  // may briefly have two generations during make-before-break repair.
  const localTracks = new Map<string, number>();
  function withinUploadBudget(speaker: string, copies: number) {
    const peaks = new Map<string, number>([[speaker, copies]]);
    for (const [stream, count] of localTracks) {
      const owner = hosted.get(stream)!;
      peaks.set(owner, Math.max(peaks.get(owner) ?? 0, count));
    }
    return (
      [...peaks.values()].reduce((a, b) => a + b, 0) <= DISTRIBUTED_CAPACITY
    );
  }
  let policy: VoiceRelay = "off";
  let policyEpoch = 0;
  let sampling = false;
  let lastSample = -Infinity;
  let recoverAfter = 0;
  let eligibleSince: number | undefined;
  let pressure = 0;
  function congestion() {
    eligibleSince = undefined;
    recoverAfter = now() + 20000;
    if (policy === "auto" && share) offerLocal(false);
  }
  function offerLocal(enabled: boolean) {
    if (share === enabled) return;
    share = enabled;
    if (!enabled) {
      for (const stream of localTracks.keys()) {
        hosted.delete(stream);
        void release(stream);
      }
      localTracks.clear();
    }
    relayChanged(share, false);
    for (const device of roster) want(device);
  }
  // Use the room's existing health clock. Only the native relay knows whether
  // a datagram actually left for a different listener.
  function sampleRelay() {
    if (closed || !roster.size || policy === "off") return;
    const automatic = policy === "auto";
    if (sampling) {
      if (now() - lastSample > 5000) {
        if (automatic) offerLocal(false);
        relayChanged(share, false);
      }
      return;
    }
    if (!automatic && !localTracks.size) {
      relayChanged(share, false);
      return;
    }
    const epoch = policyEpoch;
    sampling = true;
    lastSample = now();
    void native<{
      unrestricted: boolean;
      power_ok: boolean;
      forwarding: boolean;
      congested: boolean;
    }>("status", { automatic })
      .then((status) => {
        if (closed || epoch !== policyEpoch || !roster.size) return;
        const fresh = now() - lastSample < 5000;
        if (automatic) {
          if (status?.congested) congestion();
          const ok =
            fresh &&
            status?.unrestricted === true &&
            status.power_ok === true &&
            hosts.includes(self) &&
            now() >= recoverAfter;
          if (!ok) eligibleSince = undefined;
          else eligibleSince ??= now();
          offerLocal(
            eligibleSince !== undefined && now() - eligibleSince >= 5000,
          );
        }
        relayChanged(
          share,
          fresh && share && localTracks.size > 0 && status?.forwarding === true,
        );
      })
      .catch(() => {
        if (closed || epoch !== policyEpoch) return;
        eligibleSince = undefined;
        if (automatic) offerLocal(false);
        relayChanged(share, false);
      })
      .finally(() => {
        sampling = false;
      });
  }
  const allocating = new Set<string>();
  const subscriptions = new Map<string, Subscription>();
  const trials = new Map<string, Subscription>();
  const lastRepair = new Map<string, number>();
  const latest = new Map<string, number>();
  const lastWant = new Map<string, number>();
  const avoided = new Map<string, number>();
  const listenerFailures = new Map<
    string,
    { host: string; until: number; retryBranch?: boolean }
  >();
  let timer: ReturnType<typeof setTimeout> | undefined;
  const native = <T>(op: string, extra: Record<string, unknown> = {}) =>
    invoke<T>("group_voice_fanout_" + op, { ...scope, ...extra });
  const disconnect = (handle: string) =>
    native("disconnect", { handle }).catch(() => {});
  const release = (stream: string) =>
    native("close", { stream }).catch(() => {});
  const offered = () => hosts.filter((h) => h !== self || share);
  const live = (v: number) => !closed && version === v;
  let probed = now(),
    probing = false;
  // Keep the original scope byte-for-byte for old listeners. An Opus
  // selection is bound to both the key grant and sealed audio.
  const scopeOf = (stream: string, opus: Codec) =>
    JSON.stringify([
      scope.group,
      scope.meeting,
      stream,
      ...(opus ? [opus] : []),
    ]);
  let encoderFailed = false;
  const pcmuOnly = new Set<string>();

  function transmit(p: Publication | undefined, frame: Uint8Array, n: number) {
    if (!p?.handle || closed || (publication !== p && retiring !== p)) return;

    if (n >= 0xffffffff) {
      dropPublication();
      schedule();
      return;
    }
    if (inFlight >= 6) {
      if (++pressure >= 3) congestion();
      return;
    }
    inFlight++;
    void sealVoiceFrame(p.key.key, scopeOf(p.stream, p.opus), n, frame)
      .then((bytes) => {
        if (!closed && (publication === p || retiring === p))
          return native("send", {
            handle: p.handle,
            sequence: n,
            bytes: Array.from(bytes),
          });
      })
      .catch(() => {})
      .finally(() => {
        inFlight--;
      });
  }
  function updateCapture() {
    if (codec.opus)
      codec.setRawCapture(
        !encoderFailed && !!(publication?.opus || retiring?.opus),
      );
  }
  function encode(
    p: Publication,
    n: number,
    pcmu: Uint8Array,
    raw?: Float32Array<ArrayBuffer>,
  ) {
    if (!p.opus) return transmit(p, pcmu, n);
    if (encoderFailed || !raw) return;
    const fallback = () => {
      if (closed || publication !== p || encoderFailed) return;
      encoderFailed = true;
      version++;
      updateCapture();
      schedule(0);
    };
    try {
      p.encoder ??= opusEncoder(
        (seq, data) => transmit(p, data, seq),
        fallback,
      );
      p.encoder.encode(n, raw, p.rate?.select(p.messages.keys(), now()));
    } catch {
      fallback();
    }
  }
  const [microphone] = mic.getAudioTracks();
  const codec = await openGroupAudio(
    mic,
    (frame, raw) => {
      if (!publication) return;
      // Do not reveal pauses in speech through default packet timing. Reduce
      // traffic only after an explicit mute, never while the microphone is live.
      if (
        raw &&
        !retiring &&
        publication.silence?.(raw, microphone?.enabled === false)
      )
        return;
      const n = captureSequence++;
      encode(publication, n, frame, raw);
      if (retiring) encode(retiring, n, frame, raw);
    },
    allowOpus,
  );
  function retire(sub: Subscription) {
    sub.decoder?.close();
    void disconnect(sub.handle);
  }
  function fallbackReceiver(source: string, sub: Subscription) {
    if (
      closed ||
      (trials.get(source) !== sub && subscriptions.get(source) !== sub)
    )
      return;
    if (trials.get(source) === sub) trials.delete(source);
    else {
      subscriptions.delete(source);
      codec.remove(source);
    }
    retire(sub);
    pcmuOnly.add(source);
    want(source, true);
  }
  function forget(source: string) {
    const trial = trials.get(source);
    if (trial) {
      trials.delete(source);
      retire(trial);
    }
    const sub = subscriptions.get(source);
    if (sub) {
      subscriptions.delete(source);
      retire(sub);
      codec.remove(source);
    }
    connected(
      [...subscriptions.values()].some(
        (s) => s.last > 0 && now() - s.last < expire,
      ),
    );
  }
  // Do not evict a working route until the replacement actually decodes.
  function play(
    source: string,
    sub: Subscription,
    sequence: number,
    decoded: Uint8Array | Float32Array,
  ) {
    if (closed) return;
    if (trials.get(source) === sub) {
      const old = subscriptions.get(source);
      trials.delete(source);
      subscriptions.set(source, sub);
      if (old) retire(old);
    }
    if (subscriptions.get(source) !== sub) return;
    if (sub.frames === 0) {
      sub.firstSequence = sequence;
      sub.window = now();
    }
    sub.highSequence = Math.max(sub.highSequence, sequence);
    sub.frames++;
    if (now() - sub.window >= 3000) {
      const expected = sub.highSequence - sub.firstSequence + 1;
      const received = sub.frames - sub.recovered;
      sub.recovered = 0;
      const lossy = expected > 60 && received / expected < 0.88;
      if (sub.rate && !sub.reporting) {
        const rate = sub.rate(received, expected, now());
        if (rate) {
          sub.reporting = true;
          void send(source, {
            op: "quality",
            stream: sub.stream,
            generation: sub.generation,
            sequence: sub.highSequence,
            rate,
          })
            .catch(() => {})
            .finally(() => {
              sub.reporting = false;
            });
        }
      }
      if (lossy) congestion();
      if (lossy && now() - (lastRepair.get(source) ?? -Infinity) > 15000) {
        lastRepair.set(source, now());
        want(source, true, true);
      }
      sub.frames = 0;
    }
    const first = !sub.last;
    sub.last = now();
    codec.play(source, sequence, decoded);
    if (first) connected(true);
  }
  let unlisten;
  try {
    unlisten = await listen<Received>(
      "group-voice-fanout-media",
      ({ payload: e }) => {
        if (
          closed ||
          e.owner !== scope.owner ||
          e.group !== scope.group ||
          e.meeting !== scope.meeting
        )
          return;
        const source = e.stream.split(".")[0],
          sub =
            trials.get(source)?.handle === e.handle
              ? trials.get(source)
              : subscriptions.get(source);
        if (
          !sub ||
          sub.stream !== e.stream ||
          sub.handle !== e.handle ||
          sub.decoding >= 4
        )
          return;
        sub.decoding++;
        void openVoiceFrame(
          sub.key,
          scopeOf(e.stream, sub.opus),
          e.sequence,
          new Uint8Array(e.bytes),
        )
          .then((bytes) => {
            if (
              closed ||
              (trials.get(source) !== sub && subscriptions.get(source) !== sub)
            )
              return;
            const frame = new Uint8Array(bytes);
            if (!sub.opus) {
              if (frame.length === FRAME_SAMPLES)
                play(source, sub, e.sequence, frame);
              return;
            }
            const fail = () => fallbackReceiver(source, sub);
            try {
              sub.decoder ??= opusDecoder(
                (seq, pcm) => play(source, sub, seq, pcm),
                fail,
                sub.rate
                  ? () => {
                      sub.recovered++;
                    }
                  : undefined,
              );
              sub.decoder.decode(e.sequence, frame);
            } catch {
              fail();
            }
          })
          .catch(() => {})
          .finally(() => {
            sub.decoding--;
          });
      },
    );
    hosts = await native<string[]>("candidates").catch(() => []);
  } catch (error) {
    unlisten?.();
    codec.close();
    throw error;
  }

  const cleanupPublication = (p: Publication) => {
    p.encoder?.close();
    if (p.handle) void disconnect(p.handle);
    for (const d of p.delegates) {
      if (d === self) void release(p.stream);
      else void send(d, { op: "release", stream: p.stream }).catch(() => {});
    }
  };
  function dropRetiring() {
    clearTimeout(releaseTimer);
    if (retiring) cleanupPublication(retiring);
    retiring = undefined;
    updateCapture();
  }
  function dropPublication() {
    dropRetiring();
    if (publication) cleanupPublication(publication);
    publication = undefined;
    updateCapture();
  }
  function schedule(delay = 180) {
    if (closed) return;
    clearTimeout(timer);
    timer = setTimeout(() => {
      timer = undefined;
      void rebuild();
    }, delay);
  }
  async function grant(
    delegate: string,
    p: Publication,
    host: string,
    devices: string[],
    upstream?: string,
  ): Promise<Grant> {
    p.delegates.add(delegate);
    if (delegate === self) {
      if (
        !offered().includes(host) &&
        !(host === self && !upstream && hosts.includes(self))
      )
        throw Error("Relay unavailable");
      return native<Grant>("open", {
        stream: p.stream,
        host,
        publisherDevice: self,
        subscribers: devices,
        upstream,
      });
    }
    return new Promise((resolve, reject) => {
      const id = p.stream + delegate;
      const finish = (g: Grant | null) => {
        clearTimeout(deadline);
        pending.delete(id);
        if (g) resolve(g);
        else reject(Error("Relay unavailable"));
      };
      const deadline = setTimeout(() => finish(null), remoteGrantTimeout);
      pending.set(id, finish);
      void send(delegate, {
        op: "allocate",
        stream: p.stream,
        host,
        devices,
        upstream,
      }).catch(() => finish(null));
    });
  }
  async function rebuild() {
    if (closed || !demand.size) return;
    if (working) {
      rebuildQueued = true;
      return;
    }
    dropRetiring();
    working = true;
    const v = version;
    let p: Publication | undefined, attempted: string | undefined;
    try {
      const stream = self + "." + crypto.randomUUID();
      const key = await createVoiceKey();
      if (!live(v)) return;
      // One bounded batch per publication. A malformed point must not prevent
      // other listeners from receiving their grants, or trigger relay failover.
      const requests = [...demand.values()];
      const opus: Codec =
        codec.opus && !encoderFailed && requests.every((r) => r.opus)
          ? requests.every((r) => r.adaptive)
            ? "opus-adaptive"
            : "opus"
          : undefined;
      const prepared = await Promise.all(
        [...demand].map(async ([device, request]) => {
          try {
            const wrapped = await wrapVoiceKey(
              key,
              scopeOf(stream, opus),
              device,
              request.receiverKey,
            );
            return {
              device,
              wrapped,
              failedHost: listenerFailures.get(device)?.host,
              hosts: request.hosts.filter((x) => (avoided.get(x) ?? 0) < now()),
            };
          } catch {
            if (demand.get(device) === request) demand.delete(device);
            return null;
          }
        }),
      );
      if (!live(v)) return;
      const listeners = prepared.filter((l) => l !== null);
      if (!listeners.length) return;
      const siteEntrances = offered()
        .filter((h) => h !== self)
        .map((host) => ({ host, delegate: self }));
      const advertised = listeners.flatMap((l) =>
        l.hosts.map((host) => ({ host, delegate: l.device })),
      );
      // A microphone can publish directly to its own listeners even when its
      // owner has not consented to carrying anyone else's audio.
      const own = hosts.includes(self) ? [{ host: self, delegate: self }] : [];
      const ingress = [
        ...siteEntrances,
        ...advertised.filter((h) => h.host !== h.delegate),
        ...advertised.filter((h) => h.host === h.delegate),
        ...own,
      ].find((i) => (avoided.get(i.host) ?? 0) < now());
      if (!ingress) throw Error("No consenting media relay");
      attempted = ingress.host;
      const plan = distributionPlan(ingress.host, listeners);
      // The root delegate already owns this stream. Do not assign it a second relay.
      for (const b of [...plan.branches])
        if (b.delegate === ingress.delegate) {
          plan.direct.push(...b.devices);
          plan.branches.splice(plan.branches.indexOf(b), 1);
        }
      p = {
        opus,
        ...(opus === "opus-adaptive"
          ? { rate: publicationRate(), silence: silenceGate() }
          : {}),
        stream,
        revision: 0,
        delegates: new Set(),
        key,
        routes: new Map(
          listeners.map((l) => [
            l.device,
            plan.branches.find((b) => b.devices.includes(l.device))?.host ??
              ingress.host,
          ]),
        ),
        messages: new Map(),
        grants: new Map(),
        born: now(),
      };
      if (!live(v)) return;
      building = p;
      // A dormant root ticket permits direct fallback without uploading a second
      // copy. Only subscribers that authenticate a UDP binding receive packets.
      const root = await grant(
        ingress.delegate,
        p,
        ingress.host,
        listeners.map((l) => l.device),
      );
      if (!live(v)) return;
      const tickets = { ...root.subscribers };
      const direct = { ...root.subscribers };
      p.grants.set(ingress.host, direct);
      for (const b of plan.branches) {
        try {
          const leaf = await grant(
            b.delegate,
            p,
            b.host,
            listeners.map((l) => l.device),
            root.subscribers[b.delegate],
          );
          p.grants.set(b.host, leaf.subscribers);
          // The delegate's root ticket is already bound by the branch.
          delete direct[b.delegate];
          for (const d of b.devices) tickets[d] = leaf.subscribers[d];
        } catch {
          for (const device of b.devices) {
            p.routes.set(device, ingress.host);
            listenerFailures.set(device, {
              host: b.host,
              retryBranch: true,
              until: now() + 12000,
            });
          }
        }
        if (!live(v)) return;
      }
      attempted = ingress.host;
      p.handle = await native<string>("connect", {
        stream: p.stream,
        ticket: root.publisher,
        mode: "publish",
      });
      if (!live(v)) return;
      // Start the new generation before announcing it. On removal the old key was
      // already retired synchronously by sync(), before any further capture.
      const old = publication;
      p.revision = ++revision;
      publication = p;
      building = undefined;
      dropRetiring();
      if (old) {
        retiring = old;
        releaseTimer = setTimeout(dropRetiring, 3000);
      }
      updateCapture();
      for (const { device, wrapped } of listeners) {
        const message = {
          op: "receive" as const,
          ...(p.opus ? { codec: p.opus } : {}),
          stream: p.stream,
          generation: p.revision,
          ticket: tickets[device],
          ...wrapped,
        };
        p.messages.set(device, message);
      }
      await Promise.allSettled([...p.messages].map(([id, m]) => send(id, m)));
      failureCount = 0;
    } catch {
      if (live(v)) {
        if (attempted) avoided.set(attempted, now() + 12000);
        failureCount++;
        schedule(Math.min(6000, 600 * failureCount));
      }
    } finally {
      if (p && p !== publication) cleanupPublication(p);
      building = undefined;
      working = false;
      if (rebuildQueued && !timer) schedule();
      rebuildQueued = false;
    }
  }
  function want(to: string, retry = false, degraded = false) {
    if (!receiver) return;
    lastWant.set(to, now());
    void send(to, {
      op: "want",
      ...(codec.opus && !pcmuOnly.has(to)
        ? { opus: true, adaptive: true }
        : {}),
      receiverKey: receiver.publicKey,
      hosts: offered(),
      ...(retry
        ? {
            retry: true,
            generation: latest.get(to),
            ...(degraded ? { degraded: true } : {}),
          }
        : {}),
    }).catch(() => {});
  }
  async function control(from: string, m: TrackControl) {
    if (closed || !roster.has(from) || from === self) return;
    if (m.op === "want") {
      const previous = demand.get(from);
      const request = {
        hosts: m.hosts,
        receiverKey: m.receiverKey,
        opus: m.opus,
        adaptive: m.adaptive,
      };
      if (
        previous &&
        (previous.receiverKey !== m.receiverKey ||
          previous.opus !== m.opus ||
          previous.adaptive !== m.adaptive)
      ) {
        // A key or codec change invalidates pending wraps and cached grants.
        version++;
        publication?.messages.delete(from);
        demand.set(from, request);
        schedule();
        return;
      }
      const cached = publication?.messages.get(from);
      if (m.retry && publication && cached) {
        if (m.generation !== undefined && m.generation < cached.generation) {
          await send(from, cached);
          return;
        }
        const currentHost = publication.routes.get(from);
        const failure = listenerFailures.get(from);
        const nextHost = m.hosts.find(
          (h) =>
            h !== currentHost &&
            !(failure?.host === h && failure.until > now()) &&
            publication!.grants.get(h)?.[from],
        );
        if (nextHost) {
          const message = {
            ...cached,
            generation: ++revision,
            ticket: publication.grants.get(nextHost)![from],
          };
          if (currentHost)
            listenerFailures.set(from, {
              host: currentHost,
              until: now() + 15000,
            });
          publication.routes.set(from, nextHost);
          publication.messages.set(from, message);
          demand.set(from, request);
          await send(from, message);
          return;
        }
        // A still-playing receiver may report loss without having a better
        // binding. Keep the other listeners and the current upload running.
        if (m.degraded) return;
        if (currentHost)
          listenerFailures.set(from, {
            host: currentHost,
            until: now() + 12000,
          });
      }
      // Don't rebuild a working office publication when only an unused
      // fallback member changes availability.
      if (
        !m.retry &&
        cached &&
        previous &&
        publication &&
        !building &&
        !publication.grants.has(from) &&
        [...publication.grants.keys()].some(
          (h) => h !== self && !roster.has(h),
        ) &&
        JSON.stringify(previous.hosts.filter((h) => h !== from)) ===
          JSON.stringify(m.hosts.filter((h) => h !== from))
      ) {
        demand.set(from, request);
        await send(from, cached);
        return;
      }
      if (
        !m.retry &&
        cached &&
        JSON.stringify(previous?.hosts) === JSON.stringify(m.hosts)
      ) {
        await send(from, cached);
        return;
      }
      if (
        JSON.stringify(previous?.hosts) !== JSON.stringify(m.hosts) ||
        m.retry
      ) {
        demand.set(from, request);
        schedule();
      }
      return;
    }
    if (m.op === "quality") {
      const grant = publication?.messages.get(from);
      if (
        grant &&
        grant.stream === m.stream &&
        grant.generation === m.generation &&
        m.sequence < captureSequence
      )
        publication?.rate?.report(from, m.sequence, m.rate, now());
      return;
    }
    const id = m.stream + from;
    if (m.op === "allocated" || m.op === "unavailable") {
      pending.get(id)?.(m.op === "allocated" ? m : null);
      return;
    }
    if (!m.stream.startsWith(from + ".")) return;
    if (m.op === "release") {
      if (hosted.get(m.stream) === from) {
        hosted.delete(m.stream);
        localTracks.delete(m.stream);
        await release(m.stream);
      }
      return;
    }
    if (m.op === "allocate") {
      const copies = m.devices.filter((d) => d !== self).length;
      if (
        (m.host === self &&
          policy === "auto" &&
          !withinUploadBudget(from, copies)) ||
        !offered().includes(m.host) ||
        !m.devices.every((d) => d === self || roster.has(d)) ||
        allocating.has(from) ||
        hosted.has(m.stream) ||
        [...hosted.values()].filter((d) => d === from).length >= 2
      ) {
        await send(from, { op: "unavailable", stream: m.stream });
        return;
      }
      allocating.add(from);
      hosted.set(m.stream, from);
      if (m.host === self) localTracks.set(m.stream, copies);
      try {
        const g = await native<Grant>("open", {
          stream: m.stream,
          host: m.host,
          publisherDevice: from,
          subscribers: m.devices,
          upstream: m.upstream,
        });
        if (closed || !roster.has(from) || !hosted.has(m.stream)) {
          await release(m.stream);
          return;
        }
        await send(from, { op: "allocated", stream: m.stream, ...g });
      } catch {
        hosted.delete(m.stream);
        localTracks.delete(m.stream);
        await release(m.stream);
        await send(from, { op: "unavailable", stream: m.stream }).catch(
          () => {},
        );
      } finally {
        allocating.delete(from);
      }
      return;
    }
    if (
      !receiver ||
      m.op !== "receive" ||
      m.generation <= (latest.get(from) ?? 0)
    )
      return;
    latest.set(from, m.generation);
    if (m.codec && (!codec.opus || pcmuOnly.has(from))) {
      if (!pcmuOnly.has(from)) {
        pcmuOnly.add(from);
        want(from, true);
      }
      return;
    }
    try {
      const key = await importVoiceKey(
        receiver,
        scopeOf(m.stream, m.codec),
        self,
        m,
      );
      if (closed || latest.get(from) !== m.generation) return;
      const handle = await native<string>("connect", {
        stream: m.stream,
        ticket: m.ticket,
        mode: "subscribe",
      });
      if (closed || !roster.has(from) || latest.get(from) !== m.generation) {
        await disconnect(handle);
        return;
      }
      const trial = trials.get(from);
      if (trial) retire(trial);
      trials.set(from, {
        opus: m.codec,
        rate: m.codec === "opus-adaptive" ? listenerRate() : undefined,
        recovered: 0,
        firstSequence: 0,
        highSequence: 0,
        frames: 0,
        window: 0,
        stream: m.stream,
        generation: m.generation,
        key,
        handle,
        last: 0,
        decoding: 0,
      });
      lastWant.set(from, now());
    } catch {
      if (!closed && roster.has(from) && latest.get(from) === m.generation)
        want(from, true);
    }
  }
  function sync(devices: Iterable<string>) {
    const next = new Set([...devices].filter((d) => d !== self));
    let removed = false;
    for (const d of roster)
      if (!next.has(d)) {
        demand.delete(d);
        pcmuOnly.delete(d);
        listenerFailures.delete(d);
        latest.delete(d);
        lastRepair.delete(d);
        lastWant.delete(d);
        forget(d);
        removed = true;
        for (const [s, owner] of hosted)
          if (owner === d) {
            hosted.delete(s);
            localTracks.delete(s);
            void release(s);
          }
      }
    if (removed) {
      version++;
      dropPublication();
      schedule();
    }
    const added = [...next].filter((d) => !roster.has(d));
    roster = next;
    if (next.size && !monitor) {
      monitor = setInterval(checkHealth, 2500);
      sampleRelay();
    }
    if (!next.size) {
      policyEpoch++;
      eligibleSince = undefined;
      if (policy === "auto") offerLocal(false);
      relayChanged(share, false);
      clearInterval(monitor);
      monitor = undefined;
    }
    for (const d of added) want(d);
  }
  let monitor: ReturnType<typeof setInterval> | undefined;
  function checkHealth() {
    if (!roster.size) return;
    pressure = 0;
    if (
      [...subscriptions.values()].some(
        (s) => s.last > 0 && now() - s.last > expire,
      )
    )
      congestion();
    sampleRelay();
    if (
      !probing &&
      now() - probed > 20000 &&
      (failureCount || [...roster].some((d) => !subscriptions.has(d)))
    ) {
      probing = true;
      probed = now();
      void native<string[]>("candidates")
        .then((next) => {
          if (closed || JSON.stringify(hosts) === JSON.stringify(next)) return;
          hosts = next;
          for (const d of roster) want(d);
          schedule();
        })
        .catch(() => {})
        .finally(() => {
          probing = false;
        });
    }
    for (const d of roster) {
      const s = subscriptions.get(d);
      if (now() - Math.max(s?.last ?? 0, lastWant.get(d) ?? 0) > expire)
        want(d, !!s || latest.has(d));
    }
    let recovered = false;
    for (const [id, failure] of listenerFailures) {
      if (now() >= failure.until) {
        listenerFailures.delete(id);
        if (failure.retryBranch) recovered = true;
      }
    }
    for (const [host, until] of avoided)
      if (now() >= until) {
        avoided.delete(host);
        recovered = true;
      }
    if (recovered && publication && !working) schedule();
    if (publication && now() - publication.born > 20 * 60 * 1000) schedule();
    connected(
      [...subscriptions.values()].some(
        (s) => s.last > 0 && now() - s.last < expire,
      ),
    );
  }
  return {
    sync,
    control,
    setSharing(next: VoiceRelay) {
      if (policy === next || closed) return;
      policyEpoch++;
      policy = next;
      eligibleSince = undefined;
      offerLocal(policy === "always");
      sampleRelay();
    },
    close() {
      if (closed) return;
      closed = true;
      receiver = undefined;
      demand.clear();
      version++;
      clearTimeout(timer);
      clearInterval(monitor);
      unlisten();
      dropPublication();
      codec.close();
      for (const finish of [...pending.values()]) finish(null);
      if (building) cleanupPublication(building);
      for (const s of subscriptions.values()) retire(s);
      subscriptions.clear();
      for (const s of trials.values()) retire(s);
      trials.clear();
      for (const s of hosted.keys()) void release(s);
      hosted.clear();
      // Late setup completions retire their own unique stream/handle. A bulk
      // close here could race with rejoining the same meeting.
    },
  };
}
