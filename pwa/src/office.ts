import { attachOfficeSession, mailRequest } from "./office-request.js";
export { checkOffice, mailProof, mailRequest } from "./office-request.js";

import type { Office, SigningDevice, Subscription } from "./office-request.js";

import type { PublicDevice } from "./device.js";

interface DesktopProof {
  device: PublicDevice;
  nonce: number[];
  signature: string;
}

type Endpoint = Office | undefined;
type Hint =
  "changed" | "changed/1" | "changed/2" | "directory" | "ready" | "retry";
interface Route {
  desktopId?: string;
  scope: string;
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
  live?: boolean;
  failures: number;
  ready: boolean;
  rtt: number;
  samples?: boolean;
  penalty?: number;
  timer?: number;
  controller?: AbortController;
  socket?: WebSocket;
  mailboxes: string[];
  retry?: Set<string>;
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
  changed: (office: Endpoint, hint: Hint, mailbox?: string) => void,
  status: (office: Endpoint, ready: boolean, rtt?: number) => void,
) {
  const links = new Map<string, Link>();
  const key = (office: Endpoint, desktopId?: string) =>
    office?.key ?? "desktop/" + (desktopId ?? "");
  let selected: Link | undefined;
  const waiting = new Map<string, Route>();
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
  function publish(link: Link) {
    const current = link.office ? link : desktop();
    status(
      link.office,
      !!current?.ready,
      current?.samples ? current.rtt : undefined,
    );
  }
  function stop(link: Link) {
    clearTimeout(link.timer);
    link.controller?.abort();
    if (link.socket) {
      link.socket.onclose = link.socket.onerror = link.socket.onmessage = null;
      link.socket.close();
    }
    link.socket = undefined;
    link.ready = false;
    link.live = false;
    link.retry?.clear();
  }
  function reset() {
    for (const link of links.values()) stop(link);
    links.clear();
    waiting.clear();
    selected = undefined;
  }
  function connect(link: Link) {
    stop(link);
    const controller = (link.controller = new AbortController());
    const current = () =>
      !controller.signal.aborted &&
      links.get(key(link.office, link.desktopId)) === link;
    const started = performance.now();
    const timeoutMs = 10000;
    function fail() {
      if (!current()) return;
      stop(link);
      link.timer = setTimeout(
        () => {
          const id = key(link.office, link.desktopId);
          if (links.get(id) !== link) return;
          const next = !link.office && waiting.entries().next().value;
          if (!next) return connect(link);
          // Rotate only a failed slot. Healthy computers and offices stay live.
          const [nextId, route] = next;
          waiting.delete(nextId);
          links.delete(id);
          waiting.set(id, {
            scope: link.scope,
            url: link.url,
            desktopId: link.desktopId,
            proof: link.proof,
          });
          start(nextId, route, link.failures);
        },
        Math.min(60000, 1000 * 2 ** Math.min(6, link.failures++)) +
          Math.random() * 500,
      );
      publish(link);
    }
    function supersede() {
      if (!current()) return;
      // Replacement is intentional. A reconnect would evict the new owner.
      links.delete(key(link.office, link.desktopId));
      stop(link);
      publish(link);
    }
    async function listen() {
      const proof = await link.proof(controller.signal, (enabled) => {
        if (current()) link.live = enabled;
      });
      if (!current()) return;
      if (performance.now() - started >= timeoutMs) return fail();
      if (!proof) {
        clearTimeout(link.timer);
        return;
      }
      const subscription = "mailbox" in proof ? proof : undefined;
      if (!!link.office !== !!subscription) return fail();
      link.mailboxes = subscription
        ? [
            subscription.mailbox,
            ...(subscription.also ?? []).map((item) => item.mailbox),
          ]
        : [];
      const url = new URL("/v1/events", link.url);
      if (url.protocol !== "https:") throw Error("HTTPS required");
      url.protocol = "wss:";
      const protocol = link.office ? "mt-mail-v2" : "mt-wake-v1";
      const socket = (link.socket = new WebSocket(url, [
        protocol,
        btoa(JSON.stringify(proof))
          .replaceAll("+", "-")
          .replaceAll("/", "_")
          .replace(/=+$/, ""),
      ]));
      socket.onclose = socket.onerror = fail;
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
          return changed(link.office, data, mailbox);
        }
        if (data !== (link.ready ? "pong" : "heartbeat-v1")) return fail();
        if (!link.ready && link.office && subscription) {
          reply = attachOfficeSession(
            link.office,
            subscription,
            socket,
            controller.signal,
            fail,
            supersede,
          );
          if (!current()) return;
        }
        if (link.ready && ping === undefined) return fail();
        const elapsed = now - (ping ?? started);
        link.ready = true;
        link.failures = 0;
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
          link.timer = setTimeout(fail, timeoutMs);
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
        if (data === "heartbeat-v1") {
          changed(link.office, "ready", subscription?.mailbox);
          for (const extra of subscription?.also ?? []) {
            if (!current()) return;
            changed(link.office, "ready", extra.mailbox);
          }
        }
      };
    }
    link.timer = setTimeout(fail, timeoutMs);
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
  function sync(routes: readonly Route[]) {
    const candidates = new Map<string, Route>();
    const desired = new Map<string, Route>();
    for (const route of routes) {
      const id = key(route.office, route.desktopId);
      if (route.office) {
        if (desired.size < 6 && !desired.has(id)) desired.set(id, route);
      } else if (candidates.size < 64 && !candidates.has(id))
        candidates.set(id, route);
    }
    // Keep active slots across chat changes and preserve the retry order.
    let slots = 4;
    const order = new Set([
      ...links.keys(),
      ...waiting.keys(),
      ...candidates.keys(),
    ]);
    waiting.clear();
    for (const id of order) {
      const route = candidates.get(id);
      if (route) (slots-- > 0 ? desired : waiting).set(id, route);
    }
    for (const [id, link] of links) {
      const route = desired.get(id);
      if (
        route &&
        route.scope === link.scope &&
        route.url === link.url &&
        (route.mailbox === link.mailbox ||
          (route.mailbox !== undefined &&
            link.mailboxes.includes(route.mailbox)))
      ) {
        link.proof = route.proof;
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
  function cost(office: Endpoint) {
    const link = routeFor(office);
    if (!link?.ready) return link?.failures ? 10000 : 5000;
    return Math.min(3000, link.rtt) + (link.penalty ?? 0) + (link.bias ?? 0);
  }
  function result(
    office: Endpoint,
    ok: boolean,
    observed = desktop()?.desktopId,
  ) {
    const link = office
      ? links.get(key(office))
      : links.get(key(undefined, observed));
    if (link)
      link.penalty = ok
        ? (link.penalty ?? 0) / 2
        : Math.min(3000, (link.penalty ?? 0) + 750);
  }
  function rank<T extends Office>(routes: readonly T[]) {
    return [...routes].sort((a, b) => cost(a) - cost(b));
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
  function report() {
    for (const link of links.values())
      if (link.ready && (link.office || link === desktop())) publish(link);
  }
  // Reuse the heartbeat deadline for failed HTTPS reads on live standbys.
  function retryRead(office: Office, mailbox: string) {
    const link = routeFor(office);
    if (link?.ready && link.mailboxes.includes(mailbox))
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
    desktopStates,
    sync,
    reset,
    ready,
    rank,
    cost,
    result,
    report,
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
