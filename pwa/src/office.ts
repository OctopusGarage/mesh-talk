import { attachOfficeSession, mailRequest, officeRetryDelay, pushInbox } from "./office-request.js";
export { checkOffice, mailProof, mailRequest, officeRetryDelay, OfficeUnavailable } from "./office-request.js";

import type { Office, SigningDevice, Subscription } from "./office-request.js";

import { hex, unhex, utf8, verify } from "./wire.js";
import type { PublicDevice } from "./device.js";
import type { Permission } from "./availability.js";

// One approved office owns custody, cursors and the socket slot. Only the
// transport address can move, and only between explicitly verified origins.
export function officeEndpoints(
  verify: (office: Office) => Promise<boolean>,
  changed: (key: string) => void,
) {
  type Pair = { lan: string; remote: string; url: string; checking?: AbortController; next: number };
  const pairs = new Map<string, Pair>();
  function configure(entries: Map<string, {lan: string; remote: string}>) {
    for (const [key, pair] of pairs) {
      const next = entries.get(key);
      if (next?.lan === pair.lan && next.remote === pair.remote) continue;
      pair.checking?.abort();
      pairs.delete(key);
    }
    for (const [key, entry] of entries)
      if (!pairs.has(key)) pairs.set(key, { ...entry, url: entry.lan, next: 0 });
  }
  function resolve(office: Office) {
    const pair = pairs.get(office.key);
    return pair && (office.url === pair.lan || office.url === pair.remote) && pair.url !== office.url
      ? { ...office, url: pair.url } : office;
  }
  // Triggered by an existing foreground connection attempt. Never replay a
  // deposit, reopen a disabled office or promote an unverified identity.
  async function probe(office: Office, failed = false) {
    const pair = pairs.get(office.key);
    if (!pair || office.url !== pair.url || pair.checking || performance.now() < pair.next ||
        (!failed && pair.url === pair.lan)) return;
    pair.next = performance.now() + (failed ? 5000 : 60000);
    const controller = pair.checking = new AbortController();
    const url = pair.url === pair.lan ? pair.remote : pair.lan;
    try {
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(3500)]);
      if (await verify({ key: office.key, url, signal }) && !signal.aborted &&
          pair.checking === controller && pairs.get(office.key) === pair) {
        pair.url = url;
        changed(office.key);
      }
    } catch { /* Keep the current endpoint until a verified alternative exists. */ }
    finally { if (pair.checking === controller) pair.checking = undefined; }
  }
  function reset() {
    for (const pair of pairs.values()) {
      pair.checking?.abort();
      pair.checking = undefined;
      pair.next = 0;
    }
  }
  return { configure, resolve, probe, reset };
}

// The signed gateway projection has independent configured and live LAN budgets.
export const directoryOfficeLimit = 8 + 8;
// Three stable watches and one slot to learn about the rest of the approved pool.
const officeSlots = 3 + 1;
const sampleInterval = 30_000;

interface DesktopProof {
  device: PublicDevice;
  nonce: number[];
  signature: string;
}

type Endpoint = Office | undefined;
type Hint =
  | "push"
  | "inbox"
  | "changed"
  | "changed/1"
  | "changed/2"
  | "directory"
  | "ready"
  | "retry";
interface Route {
  desktopId?: string;
  scope: string;
  recent?: string;
  requireLiveScope?: boolean;
  watchRevision?: number;
  url: string;
  office?: Office;
  mailbox?: string;
  bias?: number;
  proof(
    signal: AbortSignal,
    live: (enabled: boolean) => void,
  ): Promise<DesktopProof | Subscription | undefined>;
}
interface Link extends Route {
  projection?: object;
  live?: boolean;
  inbox?: boolean;
  watchesDirectory?: boolean;
  watched?: ReadonlySet<string>;
  failures: number;
  ready: boolean;
  rtt: number;
  samples?: boolean;
  variation?: number;
  receipt?: number;
  peerPath?: { mailbox: string; until: number };
  forwarding?: { connected: boolean; until: number };
  federation?: { mailbox: string; confirmed: boolean; until: number };
  penalty?: number;
  timer?: number;
  backoff?: { until: number; resume: () => void };
  controller?: AbortController;
  socket?: WebSocket;
  mailboxes: string[];
  retry?: Set<string>;
}

// Renewal captures this map as its authorization generation. A name,
// avatar or ordering change must not discard a verified in-flight reply.
export function presencePermissions(
  current: ReadonlyMap<string, Permission | undefined>,
  contacts: readonly { account: string; availability?: Permission }[],
) {
  const next = new Map(contacts.map(peer => [peer.account, peer.availability]));
  if (next.size !== current.size) return next;
  for (const [id, grant] of next) {
    const prior = current.get(id);
    if (
      !current.has(id) ||
      prior?.generation !== grant?.generation ||
      prior?.through !== grant?.through ||
      prior?.tag !== grant?.tag ||
      prior?.proof !== grant?.proof
    ) return next;
  }
  return current;
}

// Keep the shared person presentation window separate from proof validity.
// Only a verified public announcement can contribute routed tolerance.
// Derive the deadline from the original lease, never from replay time.
export class OnlineObservations {
  private readonly rows = new Map<string, { fresh: number; routed: number }>();
  clear() {
    this.rows.clear();
  }
  forgetMissing(accounts: ReadonlyMap<string, unknown>) {
    for (const account of this.rows.keys())
      if (!accounts.has(account)) this.rows.delete(account);
  }
  observe(account: string, until: number, routed = false, now = Date.now()) {
    if (!Number.isFinite(until) || until <= now || until > now + 16000) return;
    const row = this.rows.get(account) ?? { fresh: 0, routed: 0 };
    const grace = routed ? until - 15000 + 120000 : 0;
    if (until <= row.fresh && grace <= row.routed) return;
    row.fresh = Math.max(row.fresh, until);
    row.routed = Math.max(row.routed, grace);
    // A repeatedly renewed contact must not be evicted as the oldest
    // entry when scrolling a full page of presence interests.
    this.rows.delete(account);
    if (this.rows.size >= 65)
      this.rows.delete(this.rows.keys().next().value!);
    this.rows.set(account, row);
  }
  get(account: string, now = Date.now()) {
    const row = this.rows.get(account);
    if (row && row.fresh > now) return { until: row.fresh, slow: false };
    if (row && row.routed > now) return { until: row.routed, slow: true };
    this.rows.delete(account);
  }
  nextChange(now: number) {
    let next = Infinity;
    for (const id of this.rows.keys()) {
      const state = this.get(id, now);
      if (state) next = Math.min(next, state.until);
    }
    return next;
  }
}

// A desktop chat keeps offices on account presence just like the list.
// A conversation using an office still needs its private introduction.
export function leasePeer<T>(
  peer: T,
  source: T | undefined,
  nodes: readonly Office[],
  chat?: { via?: Office; inRoster: boolean },
) {
  if (chat && (chat.via || !chat.inRoster)) return peer;
  return source && nodes.length && nodes.every(o => o.participantOnly) ? source : peer;
}

// Network time counts toward the foreground interval. Never overlap turns
// or burst to catch up after a stall.
export function leaseDelay(elapsedMs: number) {
  return Math.max(1000, 7000 - elapsedMs);
}

// Apply verified improvements before a slower office finishes. Keep ownership
// of the whole turn until all requests settle, including failed requests.
export async function observeOfficeLeases(
  requests: Promise<number | boolean | undefined>[],
  guard: () => void,
  onPresence: (until: number) => void,
) {
  let latest = 0;
  await Promise.allSettled(
    requests.map(async (request) => {
      const until = await request;
      if (typeof until === "number" && until > latest && until > Date.now()) {
        guard();
        latest = until;
        onPresence(until);
      }
    }),
  );
}

// A notification has no delivery authority. Only replies() advances a cursor.
export function officeListener(
  changed: (
    office: Endpoint,
    hint: Hint,
    mailbox?: string,
    tail?: number,
  ) => void,
  status: (office: Endpoint, ready: boolean, rtt?: number, failure?: unknown) => void,
  fresh?: (projection: object, expires: number) => void,
) {
  const links = new Map<string, Link>();
  const key = (office: Endpoint, desktopId?: string) =>
    office?.key ?? "desktop/" + (desktopId ?? "");
  let selected: Link | undefined;
  const waiting = new Map<string, Route>();
  const standby = new Map<string, Route>();
  const unsupported = new Map<string, Route>();
  let preferred: string | undefined;
  let nextNetworkProbe = 0;
  let nextSample = 0;
  let queuedSample = false;
  let nextHttpRead = 0;
  // Only reconsider a standby on a successful foreground heartbeat. No idle
  // scan timer, and no eviction of a live call, active sender or pending repair.
  function sampleStandby() {
    const now = performance.now();
    if (!standby.size || now < nextSample) return;
    if ([...links.values()].some(link => link.office && (!link.ready || !link.samples))) return;
    const next = [...standby].find(([, route]) => !officeRetryDelay(route.office));
    if (!next) return;
    const candidates = [...links].filter(([, link]) =>
      link.office && link.office.key !== preferred && !link.requireLiveScope &&
      link.ready && link.samples && !link.retry?.size);
    if (!candidates.length) return;
    const [id, prior] = candidates.sort((a, b) => compare(a[1].office!, b[1].office!)).at(-1)!;
    const [nextId, route] = next;
    nextSample = now + sampleInterval;
    const { scope, recent, requireLiveScope, watchRevision, url, office, mailbox, bias, proof } = prior;
    standby.delete(nextId);
    standby.set(id, { scope, recent, requireLiveScope, watchRevision, url, office, mailbox, bias, proof });
    links.delete(id);
    stop(prior);
    start(nextId, route);
    publish(prior);
  }
  function desktop() {
    let best = selected?.ready ? selected : undefined;
    const score = (link: Link) => link.rtt + (link.penalty ?? 0);
    for (const link of links.values()) {
      if (link.office || !link.ready) continue;
      if (!best || score(link) + (best === selected ? 75 : 0) < score(best))
        best = link;
    }
    selected = best;
    return best;
  }
  function routeFor(office: Endpoint) {
    return office
      ? links.get(key(office))
      : (desktop() ?? links.get(key(undefined)));
  }
  function publish(link: Link, failure?: unknown) {
    const current = link.office ? link : desktop();
    status(
      link.office,
      !!current?.ready,
      current?.samples ? current.rtt : undefined,
      failure,
    );
  }
  function stop(link: Link) {
    clearTimeout(link.timer);
    link.backoff = undefined;
    link.controller?.abort();
    if (link.socket) {
      link.socket.onclose = link.socket.onerror = link.socket.onmessage = null;
      link.socket.close();
    }
    link.socket = undefined;
    link.projection = undefined;
    link.ready = false;
    link.federation = link.peerPath = link.forwarding = undefined;
    link.live = false;
    link.retry?.clear();
  }
  function disconnectOffice(id: string) {
    standby.delete(id);
    unsupported.delete(id);
    for (const [route, link] of links) {
      if (link.office?.key !== id) continue;
      stop(link);
      links.delete(route);
    }
  }
  function reset() {
    for (const link of links.values()) stop(link);
    links.clear();
    waiting.clear();
    standby.clear();
    unsupported.clear();
    preferred = undefined;
    selected = undefined;
    nextNetworkProbe = 0;
    nextSample = nextHttpRead = 0;
  }
  // iOS can move from Wi-Fi to cellular without ever going offline. Give
  // sleeping routes one early turn when the last live path disappears.
  function networkChanged() {
    const now = performance.now();
    if (now < nextNetworkProbe) return;
    for (const link of [...links.values()]) {
      const wait = link.backoff;
      if (!wait || wait.until <= now + 1000 || officeRetryDelay(link.office))
        continue;
      nextNetworkProbe = now + 10000;
      clearTimeout(link.timer);
      link.backoff = undefined;
      wait.resume();
    }
  }
  function connect(link: Link) {
    stop(link);
    // Keep the issued proof distinct from the next desired subscription.
    const { recent, watchRevision } = link;
    const controller = (link.controller = new AbortController());
    const current = () =>
      !controller.signal.aborted &&
      links.get(key(link.office, link.desktopId)) === link;
    const started = performance.now();
    const timeoutMs = 10000;
    function rotate(retry: boolean) {
      const id = key(link.office, link.desktopId);
      if (links.get(id) !== link) return;
      const queue = link.office ? standby : waiting;
      const next = queue.entries().next().value;
      if (!next && retry) return connect(link);
      links.delete(id);
      const { scope, recent, requireLiveScope, url, desktopId, office, mailbox, bias, proof } = link;
      (retry ? queue : unsupported).set(id, {
        scope,
        recent,
        requireLiveScope,
        watchRevision: link.watchRevision,
        url,
        desktopId,
        office,
        mailbox,
        bias,
        proof,
      });
      if (!next) return;
      const [nextId, route] = next;
      queue.delete(nextId);
      start(nextId, route, link.failures);
    }
    function fail(reason?: unknown) {
      if (!current()) return;
      const dropped = link.ready;
      stop(link);
      if (dropped && ![...links.values()].some(other => other.ready))
        networkChanged();
      // Do not park a scarce socket slot while an approved standby can take it.
      const pause = officeRetryDelay(link.office);
      const waitingForSlot = pause && [...standby.values()].some(r => !officeRetryDelay(r.office));
      const delay = waitingForSlot ? 0 :
        (pause || Math.min(60000, 1000 * 2 ** Math.min(6, link.failures++))) +
          Math.random() * 500;
      const resume = () => rotate(true);
      if (!pause && link.failures > 1)
        link.backoff = { until: performance.now() + delay, resume };
      link.timer = setTimeout(resume, delay);
      publish(link, reason);
    }
    function supersede() {
      if (!current()) return;
      // Replacement is intentional. A reconnect would evict the new owner.
      links.delete(key(link.office, link.desktopId));
      stop(link);
      publish(link);
    }
    async function listen() {
      if (officeRetryDelay(link.office)) return fail();
      const proof = await link.proof(controller.signal, (enabled) => {
        if (current()) link.live = enabled;
      });
      if (!current()) return;
      if (performance.now() - started >= timeoutMs) return fail("disconnected");
      if (!proof) {
        // An HTTPS-only host does not own a socket or a reconnect timer.
        stop(link);
        rotate(false);
        publish(link);
        return;
      }
      const subscription = "mailbox" in proof ? proof : undefined;
      if (!!link.office !== !!subscription) return fail();
      link.watchesDirectory =
        !!subscription?.watchFrame ||
        !!subscription?.packet?.startsWith("inbox-v1/");
      link.watched = subscription?.watched;
      link.inbox =
        link.watchesDirectory ||
        subscription?.packet === pushInbox ||
        subscription?.packet === '{"subscribe":true,"inbox":1}';
      link.mailboxes = subscription
        ? [
            subscription.mailbox,
            ...(subscription.also ?? []).map((item) => item.mailbox),
          ]
        : [];
      const url = new URL("/v1/events", link.url);
      if (url.protocol !== "https:") throw Error("HTTPS required");
      url.protocol = "wss:";
      if (!subscription && fresh) url.search = "fresh=1";
      const protocol = link.office ? "mt-mail-v2" : "mt-wake-v1";
      const socket = (link.socket = new WebSocket(url, [
        protocol,
        btoa(JSON.stringify(proof))
          .replaceAll("+", "-")
          .replaceAll("/", "_")
          .replace(/=+$/, ""),
      ]));
      const frame = subscription?.watchFrame;
      if (frame)
        socket.onopen = () => {
          if (current()) socket.send(frame);
        };
      socket.onclose = socket.onerror = () => fail("disconnected");
      // A suspended socket or a late verification must never renew a
      // replacement directory. Bound work to one pending verification.
      let verifying = false;
      const pulse = async (data: string) => {
        const token = link.projection;
        if (!token || !link.desktopId || !fresh || verifying || link !== desktop()) return;
        const match = /^fresh\/(\d{10})\/([0-9a-f]{128})$/.exec(data);
        if (!match || !Array.isArray(proof.nonce)) return fail();
        verifying = true;
        try {
          const text = "mesh-talk-phone-fresh-v1\n" + hex(proof.nonce) + "\n" + match[1];
          if (!(await verify(unhex(link.desktopId,32),unhex(match[2],64),utf8(text)))) return fail();
          const expires = Number(match[1]) * 1000;
          const now = Date.now();
          if (current() && token === link.projection && link === desktop() && expires > now)
            fresh(token, Math.min(expires, now + 10000));
        } finally {
          verifying = false;
        }
      };
      let ping: number | undefined;
      let reply: ReturnType<typeof attachOfficeSession> | undefined;
      socket.onmessage = ({ data }) => {
        if (!current()) return;
        // A message can run before an overdue timeout after suspension.
        const now = performance.now();
        if (
          socket.protocol !== protocol ||
          (!link.ready && now - started >= timeoutMs) ||
          (ping !== undefined && now - ping >= timeoutMs)
        )
          return fail();
        if (
          link.ready &&
          link.inbox &&
          typeof data === "string" &&
          /^inbox\/[a-f0-9]{64}(?:\/[1-9][0-9]{0,15})?$/.test(data)
        )
          return changed(
            link.office,
            "inbox",
            data.slice(6, 70),
            data.length > 70 ? Number(data.slice(71)) : undefined,
          );
        if (link.ready && !link.office && typeof data === "string" && data.startsWith("fresh/")) {
          void pulse(data).catch(fail);
          return;
        }
        if (reply && typeof data === "string" && data.startsWith("{"))
          return reply(data);
        if (
          link.ready &&
          (data === "changed" ||
            data === "directory" ||
            data === "changed/1" ||
            data === "changed/2")
        ) {
          const index = data === "changed/1" ? 1 : data === "changed/2" ? 2 : 0;
          const mailbox = index
            ? subscription?.also?.[index - 1]?.mailbox
            : subscription?.mailbox;
          if (index && !mailbox) return fail();
          if (!link.office && data === "directory") link.projection = {};
          return changed(link.office, data, mailbox);
        }
        if (data !== (link.ready ? "pong" : "heartbeat-v1")) return fail();
        if (!link.ready && link.office && subscription) {
          if (!covers(link, link, recent, watchRevision)) return connect(link);
          reply = attachOfficeSession(
            link.office,
            subscription,
            socket,
            controller.signal,
            fail,
            supersede,
            (mailbox) => {
              if (current()) changed(link.office, "push", mailbox);
            },
          );
          if (!current()) return;
        }
        if (link.ready && ping === undefined) return fail();
        const elapsed = now - (ping ?? started);
        if (!link.ready && !link.office) link.projection = {};
        link.ready = true;
        link.failures = 0;
        if (ping !== undefined && link.samples)
          link.variation = (link.variation ?? 0) * 0.75 + Math.abs(elapsed - link.rtt) * 0.25;
        link.rtt =
          ping === undefined
            ? elapsed
            : link.samples
              ? link.rtt * 0.75 + elapsed * 0.25
              : elapsed;
        if (ping !== undefined) link.samples = true;
        ping = undefined;
        publish(link);
        if (!current()) return;
        clearTimeout(link.timer);
        link.timer = setTimeout(() => {
          if (!current() || socket.readyState !== 1) return fail();
          ping = performance.now();
          link.timer = setTimeout(() => fail("disconnected"), timeoutMs);
          socket.send("ping");
        }, 30000);
        if (data === "pong" && link.retry?.size) {
          const retry = [...link.retry];
          link.retry.clear();
          for (const box of retry) {
            if (!current()) return;
            changed(link.office, "retry", box);
          }
        }
        if (data === "pong" && link.office && standby.size && !queuedSample && performance.now() >= nextSample) {
          // Let the current socket finish dispatching hints before releasing its slot.
          queuedSample = true;
          queueMicrotask(() => { queuedSample = false; if (current()) sampleStandby(); });
        }
        if (data === "heartbeat-v1") {
          changed(link.office, "ready", subscription?.mailbox);
          for (const extra of subscription?.also ?? []) {
            if (!current()) return;
            changed(link.office, "ready", extra.mailbox);
          }
        }
      };
    }
    link.timer = setTimeout(() => fail("disconnected"), timeoutMs);
    void listen().catch(fail);
  }
  function start(id: string, route: Route, failures = 0) {
    const link: Link = {
      ...route,
      failures,
      rtt: 0,
      ready: false,
      mailboxes: [],
    };
    links.set(id, link);
    connect(link);
  }
  function covers(link: Link, route: Route, recent?: string, revision?: number) {
    if (!link.inbox && route.recent !== recent) return false;
    if (link.watchesDirectory && route.watchRevision !== revision) return false;
    const box = route.mailbox;
    if (!box) return box === link.mailbox;
    // Inbox coverage authorizes wakeups only. Calls need the exact proof.
    return link.mailboxes.includes(box) ||
      !!(link.inbox && !route.requireLiveScope &&
        (!link.watchesDirectory || link.watched?.has(box)));
  }
  function sync(routes: readonly Route[], active?: Office) {
    const computers = new Map<string, Route>();
    const offices = new Map<string, Route>();
    const desired = new Map<string, Route>();
    for (const route of routes) {
      const id = key(route.office, route.desktopId);
      const pool = route.office ? offices : computers;
      if (
        (route.office || pool.size < 64) &&
        !pool.has(id)
      )
        pool.set(id, route);
    }
    for (const [id, prior] of unsupported) {
      const pool = prior.office ? offices : computers;
      const route = pool.get(id);
      if (
        route &&
        route.url === prior.url &&
        route.scope === prior.scope &&
        route.mailbox === prior.mailbox
      )
        pool.delete(id);
      else unsupported.delete(id);
    }
    // Refresh waiting proofs on every scope change without reviving a
    // failed slot at the expense of its working replacement.
    function fill(
      pool: Map<string, Route>,
      queue: Map<string, Route>,
      slots: number,
      promote?: string,
    ) {
      const order = new Set([
        ...(promote ? [promote] : []),
        ...links.keys(),
        ...queue.keys(),
        ...pool.keys(),
      ]);
      queue.clear();
      for (const id of order) {
        const route = pool.get(id);
        if (route) (slots-- > 0 ? desired : queue).set(id, route);
      }
    }
    fill(
      offices,
      standby,
      officeSlots,
      preferred !== active?.key ? active?.key : undefined,
    );
    preferred = active?.key;
    fill(computers, waiting, 4);
    for (const [id, link] of links) {
      const route = desired.get(id);
      // Navigation updates the next proof without cancelling a pending
      // handshake or its retry timer. Check actual coverage at heartbeat.
      if (route && route.scope === link.scope && route.url === link.url &&
          (!link.ready || covers(link, route, link.recent, link.watchRevision))) {
        link.watchRevision = route.watchRevision;
        link.recent = route.recent;
        link.requireLiveScope = route.requireLiveScope;
        link.proof = route.proof;
        if (link.mailbox !== route.mailbox) link.federation = link.peerPath = undefined;
        link.mailbox = route.mailbox;
        continue;
      }
      stop(link);
      links.delete(id);
    }
    for (const [id, route] of desired) if (!links.has(id)) start(id, route);
  }
  function ready(office: Endpoint) {
    return !!routeFor(office)?.ready;
  }
  // A route hint only influences selection among already authorized offices.
  // A verified peer belongs to one mailbox. A transit watch covers the device.
  function routeHint(office: Office, mailbox: string, forwarding?: boolean, peerUntil?: number, peerRouteMs?: number) {
    const link = routeFor(office);
    if (!link?.ready || link.url !== office.url) return;
    if (typeof forwarding === "boolean")
      link.forwarding = { connected: forwarding, until: performance.now() + 15000 };
    if (peerRouteMs === 0 && (!mailbox || link.mailbox === mailbox)) link.federation = undefined;
    if (peerRouteMs && link.mailbox === mailbox && Number.isSafeInteger(peerRouteMs) &&
        Math.abs(peerRouteMs) <= 15000)
      link.federation = {mailbox, confirmed:peerRouteMs > 0, until:performance.now() + Math.abs(peerRouteMs)};
    if (peerUntil && link.mailbox === mailbox)
      link.peerPath = { mailbox, until: peerUntil };
  }
  function reach(link: Link, usePeer = true) {
    if (usePeer && link.peerPath && link.peerPath.mailbox === link.mailbox && link.peerPath.until > Date.now())
      return 3;
    // Peer custody suggests a path, never recipient presence or delivery.
    // A peer failure cannot disqualify an independent live LAN connector.
    const now = performance.now();
    const route = usePeer && link.federation?.mailbox === link.mailbox ? link.federation : undefined;
    const recent = route && route.until > now;
    if (recent && route.confirmed) return 2;
    if (link.forwarding && link.forwarding.until > now)
      return link.forwarding.connected ? 1 : -1;
    return recent ? -1 : 0;
  }
  function better(office: Office, current: Endpoint) {
    const next = routeFor(office);
    if (!next?.ready || officeRetryDelay(office)) return false;
    const prior = routeFor(current);
    if (reach(next) < 0 && prior?.ready && !officeRetryDelay(current)) return false;
    if (current && prior?.ready && !officeRetryDelay(current)) {
      const change = reach(next) - reach(prior);
      if (change) return change > 0;
    }
    return cost(office) + 75 < cost(current);
  }
  function cost(office: Endpoint) {
    if (officeRetryDelay(office)) return Infinity;
    const link = routeFor(office);
    if (!link?.ready) return link?.failures ? 10000 : 5000;
    const measured = link.receipt === undefined ? link.rtt : link.rtt * 0.75 + link.receipt * 0.25;
    return Math.min(3000, measured + (link.variation ?? 0)) + (link.penalty ?? 0) + (link.bias ?? 0);
  }
  function result(
    office: Endpoint,
    ok: boolean,
    observed = desktop()?.desktopId,
    receiptMs?: number,
  ) {
    const link = office
      ? links.get(key(office))
      : links.get(key(undefined, observed));
    if (link && ok && receiptMs !== undefined)
      link.receipt = link.receipt === undefined ? receiptMs : link.receipt * 0.75 + receiptMs * 0.25;
    if (link)
      link.penalty = ok
        ? (link.penalty ?? 0) / 2
        : Math.min(3000, (link.penalty ?? 0) + 750);
  }
  function tier(office: Office, usePeer: boolean) {
    if (officeRetryDelay(office)) return -3;
    const link = routeFor(office);
    return link?.ready ? reach(link, usePeer) : -2;
  }
  function compare(a: Office, b: Office, usePeer = true) {
    return tier(b, usePeer) - tier(a, usePeer) || cost(a) - cost(b);
  }
  function rank<T extends Office>(routes: readonly T[], usePeer = true) {
    return [...routes].sort((a, b) => compare(a, b, usePeer));
  }
  function desktopStates() {
    const best = desktop();
    return [...links.values()]
      .filter((link) => !link.office)
      .map((link) => ({
        url: link.url,
        ready: link.ready,
        selected: link === best,
        rtt: link.samples ? link.rtt : undefined,
      }));
  }
  // Borrow the existing foreground check, including when no office supports
  // WebSockets. A later sync can revoke a queued read before it runs.
  function httpOnly(office: Office) {
    return unsupported.get(office.key)?.url === office.url;
  }
  function nextHttpStandby(current: Endpoint) {
    const now = performance.now();
    if (now < nextHttpRead) return;
    for (const [id, route] of unsupported) {
      if (!route.office || id === current?.key || officeRetryDelay(route.office)) continue;
      unsupported.delete(id);
      unsupported.set(id, route);
      nextHttpRead = now + sampleInterval;
      return route.office;
    }
  }
  function report() {
    for (const link of links.values())
      if (link.ready && (link.office || link === desktop())) publish(link);
  }
  // Reuse the heartbeat deadline for failed HTTPS reads on live standbys.
  function retryRead(office: Office, mailbox: string) {
    const link = routeFor(office);
    if (
      link?.ready &&
      (link.mailboxes.includes(mailbox) ||
        (link.inbox && (link.retry?.size ?? 0) < 2048))
    )
      (link.retry ??= new Set()).add(mailbox);
  }
  function callSession(office: Office, mailbox: string) {
    const link = routeFor(office);
    if (
      link?.ready &&
      link.live &&
      link.url === office.url &&
      link.mailboxes.includes(mailbox)
    )
      return link.controller?.signal;
  }
  return {
    desktopId: () => desktop()?.desktopId,
    projection: () => desktop()?.projection,
    desktopStates,
    disconnectOffice,
    sync,
    reset,
    ready,
    routeHint,
    better,
    rank,
    cost,
    result,
    report,
    httpOnly,
    nextHttpStandby,
    networkChanged,
    retryRead,
    callSession,
  };
}

// A proxy may pass HTTPS but reject upgrades. Keep one cancellable long poll.
export function longPollListener(changed: () => void) {
  let current: AbortController | undefined;
  function reset() {
    current?.abort();
    current = undefined;
  }
  function start(
    office: Office,
    device: SigningDevice,
    account: string,
    mailbox: string,
    kind: "events" | "watch" | undefined,
    after: number,
  ) {
    if (kind !== "watch" || current) return;
    const controller = (current = new AbortController());
    const route = { ...office, signal: controller.signal };
    void (async () => {
      while (!controller.signal.aborted) {
        const page = await mailRequest(
          route,
          device,
          account,
          mailbox,
          "watch",
          after,
        );
        if (controller.signal.aborted) return;
        if (!Array.isArray(page.items)) break;
        if (page.items.length) {
          changed();
          break;
        }
        await new Promise<void>((resolve) => setTimeout(resolve, 1000));
      }
    })()
      .catch(() => {})
      .finally(() => {
        if (current === controller) current = undefined;
      });
  }
  return { start, reset };
}

// One ordinary drain and one reserved live drain. A committed envelope can
// overtake a slow history read for a different chat, never its own writer.
export function inboxQueue<T>(
  owner: (item: T) => string,
  read: (key: string, item: T) => Promise<void>,
) {
  const pending = new Map<string, T>();
  const urgent = new Set<string>();
  const active = new Set<string>();
  function drain() {
    while (active.size < 2) {
      let selected: string | undefined;
      const keys = active.size ? urgent : pending.keys();
      for (const key of keys) {
        const item = pending.get(key);
        if (item && !active.has(owner(item))) {
          selected = key;
          break;
        }
      }
      if (selected === undefined) return;
      const item = pending.get(selected)!;
      const id = owner(item);
      pending.delete(selected);
      urgent.delete(selected);
      active.add(id);
      void read(selected, item).finally(() => {
        active.delete(id);
        drain();
      });
    }
  }
  return {
    get: (key: string) => pending.get(key),
    set(key: string, value: T, live = false) {
      pending.set(key, value);
      if (live) urgent.add(key);
      drain();
    },
    clear() {
      pending.clear();
      urgent.clear();
    },
  };
}
