import { contact, identityReply } from "./connection.js";
// Every operation is explicitly directed to the selected post office.
import { hex, unhex, utf8, verify } from "./wire.js";

async function request(office, action, body) {
  const url = new URL(office.url);
  if (url.protocol !== "https:" || url.href !== url.origin + "/")
    throw Error("Enter an HTTPS origin for the post office");
  office.beforeRequest?.();
  const response = await contact(new URL("/v1/" + action, url), {
    method: "POST",
    cache: "no-store",
    credentials: "omit",
    redirect: "error",
    signal: office.signal
      ? AbortSignal.any([office.signal, AbortSignal.timeout(25000)])
      : AbortSignal.timeout(action === "watch" ? 25000 : 15000),
    referrerPolicy: "no-referrer",
    headers: {
      "Content-Type": "application/json",
      ...(action === "watch" ? { Connection: "close" } : {}),
    },
    body: JSON.stringify(body),
  });
  if (action === "identity") return identityReply(response);
  if (!response.ok)
    throw Object.assign(
      Error(
        response.status === 507
          ? "Post-office quota reached"
          : "Post office declined the request (" + response.status + ")",
      ),
      { status: response.status },
    );
  return response.json();
}
export async function checkOffice(office) {
  const key = unhex(office.key, 32);
  const client = hex(crypto.getRandomValues(new Uint8Array(32)));
  const { signature, accountAccess } = await request(office, "identity", {
    client,
  });
  if (
    !(await verify(
      key,
      unhex(signature, 64),
      utf8("mesh-talk-public-office-identity-v1\n" + client),
    ))
  )
    throw Error("Post-office identity changed");
  return accountAccess === true;
}
export async function mailProof(
  office,
  device,
  account,
  mailbox,
  action,
  value,
  readPage = false,
) {
  if (office.admit) await office.admit();
  const supportsAccounts = await checkOffice(office);
  if (office.accountOnly && !supportsAccounts) return;
  const pub = hex(
    new Uint8Array(
      await crypto.subtle.exportKey("raw", device.signing.publicKey),
    ),
  );
  const context = { device: pub, account, mailbox };
  if (device.certificate)
    context.certificate = hex(device.certificate.signature);
  if (action === "apply") context.apply = true;
  const {
    nonce,
    accountAccess,
    directory,
    readPage: supported,
    events,
    multi,
    watch,
  } = await request(office, "challenge", context);
  if (office.accountOnly && accountAccess !== true) return;
  if (action === "events" && events !== 1) return;
  if (action === "events") office.multiplex?.(multi === 1);
  if (action === "read")
    office.capability?.(
      watch === 1 ? "watch" : events === 1 ? "events" : undefined,
    );
  if (action === "directory" && directory !== 1)
    throw Error("Directory unavailable");
  const batch = action === "read" && readPage && supported === 1;
  unhex(nonce, 32);
  const deposit = action === "deposit";
  const presence =
    action === "directory" ||
    action === "events" ||
    action === "mobile" ||
    action === "presence" ||
    action === "presence-bridge";
  const payload = presence
    ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(value))))
    : deposit
      ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", value)))
      : batch
        ? "page-v1:" + value
        : String(value);
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8(
          [
            "mesh-talk-public-office-v1",
            action,
            account,
            pub,
            mailbox,
            nonce,
            payload,
          ].join("\n"),
        ),
      ),
    ),
  );
  return {
    ...context,
    nonce,
    signature,
    ...(presence
      ? { packet: value }
      : deposit
        ? { event: hex(value) }
        : batch
          ? { after: value, batch: true }
          : { after: value }),
  };
}
export async function mailRequest(
  office,
  device,
  account,
  mailbox,
  action,
  value,
  readPage = false,
) {
  const proof = await mailProof(
    office,
    device,
    account,
    mailbox,
    action,
    value,
    readPage,
  );
  if (office.accountOnly && !proof) return;
  const result = await request(office, action, proof);
  if (office.accountOnly && !Array.isArray(result?.items))
    throw Error("Invalid post-office page");
  if (action === "read" && readPage) {
    if (
      !Array.isArray(result.items) ||
      result.items.length > (proof.batch ? 8 : 1) ||
      (proof.batch &&
        (typeof result.more !== "boolean" ||
          (result.more && !result.items.length)))
    ) {
      throw Error("Invalid post-office page");
    }
    if (!proof.batch)
      return { items: result.items, more: result.items.length > 0 };
  }
  if (action === "deposit") {
    if (
      result.id !== hex(value.subarray(0, 32)) ||
      !Number.isSafeInteger(result.cursor) ||
      result.cursor <= 0 ||
      !Number.isSafeInteger(result.expires) ||
      result.expires <= Date.now() ||
      !(await verify(
        unhex(office.key, 32),
        unhex(result.signature, 64),
        utf8(
          [
            "mesh-talk-public-office-custody-v1",
            account,
            mailbox,
            result.id,
            result.cursor,
            result.expires,
          ].join("\n"),
        ),
      ))
    )
      throw Error("Invalid post-office custody receipt");
  }
  return result;
}

// A notification has no delivery authority. Only replies() advances a cursor.
export function officeListener(changed, status) {
  const links = new Map();
  const key = (office) => office?.key ?? "desktop";
  function stop(link) {
    clearTimeout(link.timer);
    link.controller?.abort();
    if (link.socket) {
      link.socket.onclose = link.socket.onerror = link.socket.onmessage = null;
      link.socket.close();
    }
    link.socket = undefined;
    link.ready = false;
    link.retry?.clear();
  }
  function reset() {
    for (const link of links.values()) stop(link);
    links.clear();
  }
  function connect(link) {
    stop(link);
    const controller = (link.controller = new AbortController());
    const current = () =>
      !controller.signal.aborted && links.get(key(link.office)) === link;
    const started = performance.now();
    function fail() {
      if (!current()) return;
      stop(link);
      status(link.office, false);
      link.timer = setTimeout(
        () => connect(link),
        Math.min(60000, 1000 * 2 ** Math.min(6, link.failures++)) +
          Math.random() * 500,
      );
    }
    async function listen() {
      const proof = await link.proof(controller.signal);
      if (!current()) return;
      if (!proof) {
        clearTimeout(link.timer);
        return;
      }
      link.mailboxes = [
        proof.mailbox,
        ...(proof.also ?? []).map((item) => item.mailbox),
      ];
      const url = new URL("/v1/events", link.url);
      if (url.protocol !== "https:") throw Error("HTTPS required");
      url.protocol = "wss:";
      const socket = (link.socket = new WebSocket(url, [
        "mt-wake-v1",
        btoa(JSON.stringify(proof))
          .replaceAll("+", "-")
          .replaceAll("/", "_")
          .replace(/=+$/, ""),
      ]));
      socket.onclose = socket.onerror = fail;
      let ping;
      socket.onmessage = ({ data }) => {
        if (!current()) return;
        if (
          link.ready &&
          (data === "changed" ||
            data === "directory" ||
            data === "changed/1" ||
            data === "changed/2")
        ) {
          const index = data === "changed/1" ? 1 : data === "changed/2" ? 2 : 0;
          const mailbox = index
            ? proof.also?.[index - 1]?.mailbox
            : proof.mailbox;
          if (index && !mailbox) return fail();
          return changed(link.office, data, mailbox);
        }
        if (data !== (link.ready ? "pong" : "heartbeat-v1")) return fail();
        const elapsed = performance.now() - (ping ?? started);
        link.ready = true;
        link.failures = 0;
        link.rtt =
          ping === undefined
            ? elapsed
            : link.samples
              ? link.rtt * 0.75 + elapsed * 0.25
              : elapsed;
        if (ping !== undefined) link.samples = true;
        status(link.office, true, ping === undefined ? undefined : link.rtt);
        clearTimeout(link.timer);
        link.timer = setTimeout(() => {
          if (!current() || socket.readyState !== 1) return fail();
          ping = performance.now();
          link.timer = setTimeout(fail, 10000);
          socket.send("ping");
        }, 30000);
        if (data === "pong" && link.retry?.size) {
          const retry = [...link.retry];
          link.retry.clear();
          for (const box of retry) changed(link.office, "retry", box);
        }
        if (data === "heartbeat-v1") {
          changed(link.office, "ready", proof.mailbox);
          for (const extra of proof.also ?? [])
            changed(link.office, "ready", extra.mailbox);
        }
      };
    }
    link.timer = setTimeout(fail, 10000);
    void listen().catch(fail);
  }
  function sync(routes) {
    const desired = new Map(routes.slice(0, 6).map((r) => [key(r.office), r]));
    for (const [id, link] of links) {
      const route = desired.get(id);
      if (
        route?.scope === link.scope &&
        route.url === link.url &&
        (route.mailbox === link.mailbox ||
          link.mailboxes?.includes(route.mailbox))
      ) {
        link.proof = route.proof;
        link.mailbox = route.mailbox;
        continue;
      }
      stop(link);
      links.delete(id);
    }
    for (const [id, route] of desired) {
      if (links.has(id)) continue;
      const link = { ...route, failures: 0 };
      links.set(id, link);
      connect(link);
    }
  }
  function ready(office) {
    return !!links.get(key(office))?.ready;
  }
  function cost(office) {
    const link = links.get(key(office));
    if (!link?.ready) return link?.failures ? 10000 : 5000;
    return Math.min(3000, link.rtt) + (link.penalty ?? 0) + (link.bias ?? 0);
  }
  function result(office, ok) {
    const link = links.get(key(office));
    if (link)
      link.penalty = ok
        ? (link.penalty ?? 0) / 2
        : Math.min(3000, (link.penalty ?? 0) + 750);
  }
  function rank(routes) {
    return [...routes].sort((a, b) => cost(a) - cost(b));
  }
  function report() {
    for (const link of links.values())
      if (link.ready)
        status(link.office, true, link.samples ? link.rtt : undefined);
  }
  // Reuse the heartbeat deadline for failed HTTPS reads on live standbys.
  function retryRead(office, mailbox) {
    const link = links.get(key(office));
    if (link?.ready && link.mailboxes.includes(mailbox))
      (link.retry ??= new Set()).add(mailbox);
  }
  return { sync, reset, ready, rank, cost, result, report, retryRead };
}

// A proxy may pass HTTPS but reject upgrades. Keep one cancellable long poll.
export function legacyListener(changed) {
  let current;
  function reset() {
    current?.abort();
    current = undefined;
  }
  function start(office, device, account, mailbox, kind, after) {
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
        await new Promise((resolve) => setTimeout(resolve, 1000));
      }
    })()
      .catch(() => {})
      .finally(() => {
        if (current === controller) current = undefined;
      });
  }
  return { start, reset };
}
