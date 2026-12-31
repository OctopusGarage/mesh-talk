import {
  officeRequestText,
  verifyCustodySignature,
  digest,
  mailPageFits,
  receiptIsLive,
} from "./envelope.js";
import { ConnectionProblem, contact, identityReply } from "./http.js";
// Every operation is explicitly directed to the selected post office.
import { fingerprint, hex, unhex, utf8, verify } from "./wire.js";

// One foreground socket per selected office. Only an idle, exact-scope
// session may take a request. A lost reply never triggers an implicit resend.
const sessions = new Map();
// Admission pressure is short lived. Defer optional metadata only, never
// a delivery, its receipt, a connection repair or another device's request.
const admission = new Map();
const admissionKey = (office, body) =>
  endpoint(office) + "/" + body.account + "/" + body.device;
function challengePressure(office, body, response) {
  if (response.status !== 429) return;
  const key = admissionKey(office, body);
  const seconds = Number(response.headers?.get("Retry-After"));
  admission.delete(key);
  if (admission.size >= 16) admission.delete(admission.keys().next().value);
  admission.set(key, performance.now() +
    (seconds >= 1 && seconds <= 60 ? seconds : 5) * 1000);
}
// A verified identity can still front an unavailable mailbox. Keep this hint
// local to one pinned endpoint and one page lifetime, without a retry timer.
const unavailable = new Map();
const endpoint = (office) => office.key + "/" + new URL(office.url).origin;
export class OfficeUnavailable extends ConnectionProblem {
  constructor(origin, status = 503) {
    super(origin, status);
  }
}
export function officeRetryDelay(office) {
  if (!unavailable.size || !office?.url) return 0;
  const id = endpoint(office);
  const deadline = unavailable.get(id);
  if (deadline === undefined) return 0;
  const remaining = deadline - Date.now();
  if (remaining > 0 && remaining <= 300_000) return remaining;
  unavailable.delete(id);
  return 0;
}
function recordUnavailable(office, response) {
  if (response.status !== 503 ||
      response.headers.get("Mesh-Talk-Unavailable") !== "storage-quota") return;
  const seconds = response.headers.get("Retry-After");
  if (!/^[1-9]\d{0,2}$/.test(seconds ?? "")) return;
  const id = endpoint(office);
  unavailable.delete(id);
  if (unavailable.size >= 16) unavailable.delete(unavailable.keys().next().value);
  unavailable.set(id, Date.now() + Math.min(300, Number(seconds)) * 1000);
  throw new OfficeUnavailable(new URL(office.url).origin);
}
export const pushInbox = '{"subscribe":true,"inbox":1,"push":1}';
const phoneMetadata = (action) => action === "directory" || action === "presence";
export function attachOfficeSession(
  office, proof, socket, signal, fail, supersede = fail, wake,
) {
  signal.throwIfAborted();
  const boxes = [
    proof.mailbox,
    ...(proof.also ?? []).map((item) => item.mailbox),
  ];
  let permit,
    expiry,
    pending,
    visitId,
    sequence = 0;
  function clearPermit() {
    clearTimeout(expiry);
    permit?.signal?.removeEventListener("abort", clearPermit);
    permit = undefined;
  }
  const send = (route, action, body, listen, deadline = route.signal, operation = action) => {
    const phone = phoneMetadata(action);
    const challenge = action === "challenge" && proof.socketProof === 1;
    if (
      signal.aborted ||
      socket.readyState !== 1 ||
      (route.signal && !phone && !challenge) ||
      route.lifetimeSignal !== office.lifetimeSignal ||
      route.url !== office.url ||
      body.account !== proof.account ||
      body.device !== proof.device ||
      (!challenge && (proof.mailbox === "4d544633" + "00".repeat(28)
        ? action !== "presence-bridge" || body.packet !== '{"discover":true}'
        : !phone && action !== "read" && action !== "deposit" && action !== "live")) ||
      !boxes.includes(body.mailbox)
    )
      return;
    deadline?.throwIfAborted();
    // Foreground renewal starts a presence and an availability request
    // together. Allow just their complementary frame to wait for this reply.
    // Never queue chat, live signaling, writes, or a second renewal turn.
    const renewal = proof.socketProof === 1 && deadline &&
      (operation === "presence" || (operation === "directory" && route.availabilityOnly));
    if (pending) {
      const current = pending;
      if (!renewal || !current.renewal || current.renewal === operation ||
          current.mailbox !== body.mailbox || current.waiter) return;
      return new Promise((resolve, reject) => {
        const cancel = () => {
          current.waiter = undefined;
          reject(deadline.reason);
        };
        deadline.addEventListener("abort", cancel, { once: true });
        current.waiter = (error) => {
          deadline.removeEventListener("abort", cancel);
          if (error) return reject(error);
          try {
            const url = requestRoute(route);
            const next = sessions.get(office.key) === session &&
              send(route, action, body, listen, deadline, operation);
            if (!next) throw new ConnectionProblem(url.origin);
            resolve(next);
          } catch (cause) {
            reject(cause);
          }
        };
      });
    }
    const id = ++sequence;
    const frame = JSON.stringify({ id, action, body });
    if (utf8(frame).length > 128 * 1024) return;
    if (listen) {
      clearPermit();
      visitId = id;
    }
    return new Promise((resolve, reject) => {
      // The caller's shorter deadline also covers the socket exchange.
      const timer = setTimeout(fail, 15000);
      deadline?.addEventListener("abort", fail, { once: true });
      pending = {
        id, listen, resolve, reject, mailbox: body.mailbox,
        renewal: renewal && operation,
        finish() {
          clearTimeout(timer);
          deadline?.removeEventListener("abort", fail);
        },
      };
      try {
        socket.send(frame);
      } catch {
        fail();
      }
    });
  };
  // Bounded by eight small encrypted envelopes per foreground session.
  // No decrypted data or new cursor survives session replacement.
  const pushed = new Map();
  function take(route, account, device, mailbox, after) {
    if (signal.aborted || socket.readyState !== 1 || route.url !== office.url ||
        route.lifetimeSignal !== office.lifetimeSignal || account !== proof.account ||
        device !== proof.device || sessions.get(office.key) !== session) return;
    const key = mailbox + "/" + after;
    const item = pushed.get(key);
    if (!item) return;
    pushed.delete(key);
    if (Date.now() >= item.expires) return;
    const { id, cursor, event } = item;
    return { items: [{ id, cursor, event }], more: pushed.has(mailbox + "/" + cursor) };
  }
  // One foreground viewer per authenticated socket. No mailbox wake can
  // create a viewer, or move one across accounts, endpoints or lifetimes.
  let viewer;
  const observe = (route,account,device,mailbox,scope,create) => {
    if (proof.participantStream !== 1 || signal.aborted || socket.readyState !== 1 ||
        route.url !== office.url || route.lifetimeSignal !== office.lifetimeSignal ||
        proof.account !== account || proof.device !== device || !boxes.includes(mailbox)) return;
    const key = mailbox + "/" + scope;
    if (viewer?.key !== key) {
      const current = () => sessions.get(office.key) === session && !signal.aborted &&
        socket.readyState === 1 && viewer?.value === value;
      const value = create(current);
      viewer = {key,value};
    }
    return viewer.value;
  };
  const session = { send, supersede, take, pushed, observe };
  const previous = sessions.get(office.key);
  sessions.set(office.key, session);
  signal.addEventListener(
    "abort",
    () => {
      clearPermit();
      pushed.clear();
      viewer = undefined;
      if (sessions.get(office.key) === session) sessions.delete(office.key);
      if (pending) {
        const error = new ConnectionProblem(new URL(office.url).origin);
        pending.finish();
        pending.reject(error);
        pending.waiter?.(error);
        pending = undefined;
      }
    },
    { once: true },
  );
  // The old owner closes its socket, rejects its single pending request and
  // releases its permit. Its abort handler cannot unregister the replacement.
  previous?.supersede();
  return (data) => {
    if (signal.aborted || sessions.get(office.key) !== session) return;
    try {
      if (typeof data !== "string" || data.length > 144 * 1024) return fail();
      const { id, status, value, live, push, participants } = JSON.parse(data);
      if (participants && proof.participantStream === 1)
        return viewer?.value.update(participants);
      if (push) {
        if (proof.packet !== pushInbox || !wake || !/^[a-f0-9]{64}$/.test(push.mailbox) ||
            !Number.isSafeInteger(push.after) || push.after < 0 ||
            !Number.isSafeInteger(push.cursor) || push.cursor <= push.after ||
            !Number.isSafeInteger(push.expires) || typeof push.event !== "string" ||
            push.event.length > 32768 || push.event.length % 2 ||
            !/^[a-f0-9]{64}$/.test(push.id) || !push.event.startsWith(push.id) ||
            !/^[a-f0-9]+$/.test(push.event)) return fail();
        if (pushed.size >= 8) pushed.delete(pushed.keys().next().value);
        pushed.set(push.mailbox + "/" + push.after, push);
        return wake(push.mailbox);
      }
      if (live) {
        const current = permit;
        if (!current || Date.now() >= current.expires) return;
        const verifying = visitId;
        clearPermit();
        const active = () =>
          !signal.aborted &&
          !current.signal?.aborted &&
          socket.readyState === 1 &&
          sessions.get(office.key) === session &&
          verifying === visitId &&
          Date.now() < current.expires;
        return verifyLive(live, current, proof.device)
          .then((sealed) => {
            if (active()) current.receive(sealed);
          })
          .catch(() => {
            if (active()) fail();
          });
      }
      if (
        !pending ||
        pending.id !== id ||
        !Number.isInteger(status) ||
        status < 200 ||
        status > 599 ||
        !value ||
        typeof value !== "object"
      )
        return fail();
      const reply = Response.json(value, { status });
      if (
        pending.listen &&
        status === 200 &&
        value.listening === true &&
        !pending.listen.signal?.aborted &&
        pending.listen.expires > Date.now()
      ) {
        permit = pending.listen;
        permit.signal?.addEventListener("abort", clearPermit, { once: true });
        expiry = setTimeout(clearPermit, permit.expires - Date.now());
      }
      const completed = pending;
      pending = undefined;
      completed.finish();
      completed.resolve(reply);
      completed.waiter?.();
    } catch {
      fail();
    }
  };
}

export function observeOffice(office,account,device,mailbox,scope,create) {
  return sessions.get(office.key)?.observe(office,account,device,mailbox,scope,create);
}

function requestRoute(office) {
  office.lifetimeSignal?.throwIfAborted();
  const url = new URL(office.url);
  if (url.protocol !== "https:" || url.href !== url.origin + "/")
    throw Error("Enter an HTTPS origin for the post office");
  office.beforeRequest?.();
  if (officeRetryDelay(office)) throw new OfficeUnavailable(url.origin);
  return url;
}
async function request(office, action, body, phoneSocket = false) {
  const url = requestRoute(office);
  const exchange =
    phoneSocket || action === "read" || action === "deposit" || action === "presence-bridge"
      ? sessions.get(office.key)?.send(office, action, body)
      : undefined;
  const response = await (exchange ??
    contact(new URL("/v1/" + action, url), {
      method: "POST",
      cache: "no-store",
      credentials: "omit",
      redirect: "error",
      signal: office.signal || office.lifetimeSignal
        ? AbortSignal.any([
            ...(office.signal ? [office.signal] : []),
            ...(office.lifetimeSignal ? [office.lifetimeSignal] : []),
            AbortSignal.timeout(office.signal || action === "watch" ? 25000 : 15000),
          ])
        : AbortSignal.timeout(action === "watch" ? 25000 : 15000),
      referrerPolicy: "no-referrer",
      headers: {
        "Content-Type": "application/json",
        ...(action === "watch" ? { Connection: "close" } : {}),
      },
      body: JSON.stringify(body),
    }));
  if (!exchange) recordUnavailable(office, response);
  // An older office or a native office still reclaiming space can reject
  // this deposit. Do not suppress reads or turn a grant denial into failover.
  if (action === "deposit" && response.status === 507)
    throw new OfficeUnavailable(url.origin, 507);
  if (action === "challenge") challengePressure(office, body, response);
  if (action === "identity") return identityReply(response);
  return officeResult(response);
}
function officeResult(response) {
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
  const { signature, accountAccess } = await request(office, "identity", { client });
  await verifyOffice(key, client, signature);
  return accountAccess === true;
}
async function verifyOffice(key, client, signature) {
  if (
    !(await verify(
      key,
      unhex(signature, 64),
      utf8("mesh-talk-public-office-identity-v1\n" + client),
    ))
  )
    throw Error("Post-office identity changed");
}
async function socketChallenge(office, context, action) {
  const session = sessions.get(office.key);
  if (!session || office.probe || !(phoneMetadata(action) || action === "read" ||
      action === "deposit" || action === "presence-bridge")) return;
  requestRoute(office);
  const client = hex(crypto.getRandomValues(new Uint8Array(32)));
  const pending = session.send(office, "challenge", { ...context, client }, undefined, office.signal, action);
  if (!pending) return;
  // Only an unsent frame can fall back to HTTPS. A rejected or lost reply
  // ends the exchange without submitting the protected operation.
  const response = await pending;
  challengePressure(office, context, response);
  const reply = await officeResult(response);
  await verifyOffice(unhex(office.key, 32), client, reply.signature);
  return reply;
}
export async function mailProof(
  office,
  device,
  account,
  mailbox,
  action,
  value,
  capabilities,
) {
  if (office.admit) await office.admit();
  const pub = hex(
    new Uint8Array(
      await crypto.subtle.exportKey("raw", device.signing.publicKey),
    ),
  );
  const context = { device: pub, account, mailbox };
  if (admission.size && phoneMetadata(action) && !office.probe && !office.transitOnly &&
      admission.get(admissionKey(office, context)) > performance.now())
    throw new ConnectionProblem(new URL(office.url).origin, 429);
  if (device.certificate)
    context.certificate = hex(device.certificate.signature);
  if (action === "apply") context.apply = true;
  const attached = await socketChallenge(office, context, action);
  const supportsAccounts = !!attached || await checkOffice(office);
  if (office.accountOnly && !supportsAccounts) return;
  const { nonce, accountAccess, directory, direct, transit, availability, participant, participantStream, contactNotes, events, multi, inbox, inboxPush, inboxFrame, live, watch, phoneSocket, socketProof } =
    attached ?? await request(office, "challenge", context);
  if (office.accountOnly && accountAccess !== true) return;
  if (office.transitOnly && (action !== "directory" || transit !== 1 || accountAccess !== true))
    throw Error("Transit unavailable");
  if (office.notesOnly && (action !== "directory" || contactNotes !== 1 || accountAccess !== true)) return;
  if (office.availabilityOnly && office.participantOnly && participant !== 1) return;
  if (office.availabilityOnly &&
      (action !== "directory" || availability !== 1 || accountAccess !== true)) return;
  if (capabilities) {
    capabilities.phoneSocket = phoneSocket === 1 && phoneMetadata(action);
    capabilities.accountAccess = supportsAccounts && accountAccess === true;
  }
  if (action === "live" && live !== 1)
    throw Error("Live signaling unavailable");
  if (action === "events" && events !== 1) return;
  let watchFrame, watched;
  if (action === "events") {
    if (office.inbox && inbox === 1 && accountAccess === true && device.certificate)
      value = inboxPush === 1 && office.pushMail ? pushInbox : '{"subscribe":true,"inbox":1}';
    if (typeof office.inbox === "function" && inbox === 2 && accountAccess === true && device.certificate) {
      // MTF3 is constant. A single signed watch set fits the 4096-byte upgrade limit.
      const ids = await office.inbox();
      let suffixes = "";
      watched = new Set();
      for (const id of ids) {
        if (id === mailbox || !id.startsWith("4d544633")) continue;
        suffixes += String.fromCharCode(...unhex(id.slice(8), 28));
        watched.add(id);
        if (inboxFrame !== true && suffixes.length === 63 * 28) break;
        if (suffixes.length > 2048 * 28) throw Error("Inbox watch capacity exceeded");
      }
      if (suffixes.length > 63 * 28) {
        watchFrame = Uint8Array.from(suffixes, c => c.charCodeAt(0));
        value = "inbox-v2/" + hex(new Uint8Array(await crypto.subtle.digest("SHA-256", watchFrame)));
      } else value = "inbox-v1/" + btoa(suffixes).replaceAll("+", "-").replaceAll("/", "_").replace(/=+$/, "");
    }
    office.multiplex?.(multi === 1);
    office.live?.(live === 1);
  }
  if (action === "read")
    office.capability?.(
      watch === 1 ? "watch" : events === 1 ? "events" : undefined,
    );
  if (action === "directory" && directory !== 1)
    throw Error("Directory unavailable");
  unhex(nonce, 32);
  const deposit = action === "deposit";
  const presence =
    action === "live" ||
    action === "directory" ||
    action === "events" ||
    action === "mobile" ||
    action === "presence" ||
    action === "presence-bridge";
  let payload = presence
    ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", utf8(value))))
    : deposit
      ? hex(new Uint8Array(await crypto.subtle.digest("SHA-256", value)))
      : action === "read"
        ? "page-v1:" + value
        : String(value);
  if (deposit && direct === 1 && accountAccess === true && device.certificate && office.recipient) {
    const { account: target, public: peer } = office.recipient;
    const to = target + hex(new Uint8Array(peer.ed25519_pub));
    if (!/^[a-f0-9]{96}$/.test(to)) throw Error("Invalid public recipient");
    context.to = to;
    payload = "direct-v1:" + to + ":" + payload;
  }
  const signature = hex(
    new Uint8Array(
      await crypto.subtle.sign(
        "Ed25519",
        device.signing.privateKey,
        utf8(
          await officeRequestText(
            action,
            account,
            pub,
            mailbox,
            nonce,
            payload,
          ),
        ),
      ),
    ),
  );
  const proof = {
    ...context,
    nonce,
    signature,
    ...(presence
      ? { packet: value }
      : deposit
        ? { event: hex(value) }
        : { after: value }),
  };
  if (participantStream === 1 && action === "events" && accountAccess === true && device.certificate)
    Object.defineProperty(proof, "participantStream", {value:1});
  // Local notification coverage only. Never serialize it into the upgrade
  // or add it to the set of authenticated read, deposit or call scopes.
  if (watched) Object.defineProperty(proof, "watched", { value: watched });
  if (watchFrame) Object.defineProperty(proof, "watchFrame", { value: watchFrame });
  if (socketProof === 1 && (action === "events" || action === "presence-bridge"))
    Object.defineProperty(proof, "socketProof", { value: 1 });
  return proof;
}
export async function mailRequest(
  office,
  device,
  account,
  mailbox,
  action,
  value,
) {
  if (action === "read" && device.certificate && !office.probe && !office.accountOnly &&
      !office.availabilityOnly && !office.notesOnly && !office.transitOnly) {
    const session = sessions.get(office.key);
    if (session?.pushed.size) {
      const pub = hex(new Uint8Array(await crypto.subtle.exportKey("raw", device.signing.publicKey)));
      office.lifetimeSignal?.throwIfAborted();
      office.signal?.throwIfAborted();
      office.beforeRequest?.();
      const page = session.take(office, account, pub, mailbox, value);
      if (page) {
        office.capability?.("events");
        return page;
      }
    }
  }
  const capabilities = {};
  const proof = await mailProof(
    office,
    device,
    account,
    mailbox,
    action,
    value,
    capabilities,
  );
  if ((office.accountOnly || office.availabilityOnly || office.notesOnly) && !proof) return;
  const result = await request(office, action, proof, capabilities.phoneSocket);
  if (office.accountOnly && !Array.isArray(result?.items))
    throw Error("Invalid post-office page");
  if (
    action === "read" &&
    (!Array.isArray(result.items) ||
      !(await mailPageFits(result.items)) ||
      typeof result.more !== "boolean" ||
      (result.more && !result.items.length))
  ) {
    throw Error("Invalid post-office page");
  }
  if (action === "read" && capabilities.accountAccess) office.confirmAccount?.();
  if (action === "deposit") {
    if (
      result.id !== hex(value.subarray(0, 32)) ||
      !(await verifyCustodySignature(
        unhex(office.key, 32),
        unhex(result.signature, 64),
        account,
        mailbox,
        result.id,
        result.cursor,
        result.expires,
      )) ||
      !(await receiptIsLive(Date.now(), result.expires))
    )
      throw Error("Invalid post-office custody receipt");
  }
  return result;
}

// One fresh rendezvous per sealed frame. The call owner supplies a unique
// shared visit ID and remains responsible for decryption and endpoint consent.
export async function liveRequest(
  office,
  device,
  account,
  mailbox,
  peer,
  visit,
  operation,
  signal,
  role,
) {
  signal?.throwIfAborted();
  const session = sessions.get(office.key);
  if (!session) throw Error("No live office session");
  unhex(peer, 32);
  unhex(visit, 32);
  // Reserve one second for clock skew inside the office and peer 20 s limit.
  const expires = Date.now() + 19000;
  const turn = operation === "turn";
  const listen = typeof operation === "function";
  if (role !== undefined && (!listen || !["offer", "answer"].includes(role)))
    throw Error("Invalid live role");
  if (
    !listen && !turn &&
    (!(operation instanceof Uint8Array) ||
      !operation.length ||
      operation.length > 48 * 1024)
  )
    throw Error("Invalid sealed frame");
  const packet = JSON.stringify({
    peer,
    visit,
    expires,
    ...(turn ? { turn: true } : listen ? { listen: role ?? true } : { sealed: hex(operation) }),
  });
  const proof = await mailProof(
    signal
      ? {
          ...office,
          signal: office.signal ? AbortSignal.any([office.signal, signal]) : signal,
        }
      : office,
    device,
    account,
    mailbox,
    "live",
    packet,
  );
  signal?.throwIfAborted();
  if (!proof || sessions.get(office.key) !== session || Date.now() >= expires)
    throw Error("Live office session changed");
  const response = await session.send(
    office,
    "live",
    proof,
    listen
      ? { account, mailbox, peer, visit, expires, receive: operation, signal }
      : undefined,
    signal,
  );
  signal?.throwIfAborted();
  if (!response?.ok) throw Error("Live office route unavailable");
  const value = await response.json();
  signal?.throwIfAborted();
  if (sessions.get(office.key) !== session || Date.now() >= expires)
    throw Error("Live office session changed");
  if (turn) {
    const { servers, signature } = value;
    if (typeof servers !== "string" || utf8(servers).length > 8192 ||
        !(await verify(unhex(office.key, 32), unhex(signature, 64),
          utf8(["mesh-talk-live-turn-v1", proof.nonce, visit, servers].join("\n")))))
      throw Error("Invalid relay issuer");
    const id = await fingerprint("mesh-talk-id-v1", unhex(proof.device, 32));
    const list = JSON.parse(servers);
    const entry = list?.[0];
    const expiry = Number(entry?.username?.split(":")[0]);
    signal?.throwIfAborted();
    if (sessions.get(office.key) !== session || Date.now() >= expires ||
        !Array.isArray(list) || !Number.isSafeInteger(expiry) ||
        expiry * 1000 <= Date.now() || expiry * 1000 > Date.now() + 3660000 ||
        entry.username !== expiry + ":" + id ||
        typeof entry.credential !== "string" || !/^[a-zA-Z0-9+/]{27}=$/.test(entry.credential) ||
        !Array.isArray(entry.urls) || !entry.urls.length || entry.urls.length > 4 ||
        !entry.urls.every((url) => typeof url === "string" && url.length <= 512 &&
          /^turns?:[^/@#?\s]+(?:\?transport=(?:udp|tcp))?$/.test(url)))
      throw Error("Invalid relay configuration");
    return JSON.stringify({ urls: entry.urls, username: entry.username, credential: entry.credential });
  }
  if ((listen ? value.listening : value.forwarded) !== true)
    throw Error("Invalid live reply");
  if (role === "answer") {
    const invitation = await verifyLive(
      value.invitation,
      { account, mailbox, peer },
      proof.device,
      true,
    );
    signal?.throwIfAborted();
    if (sessions.get(office.key) !== session || Date.now() >= expires)
      throw Error("Live office session changed");
    return invitation;
  }
}

async function verifyLive(body, permit, recipient, invitation = false) {
  const { account, device, mailbox, packet, signature, nonce } = body;
  if (
    account !== permit.account ||
    device !== permit.peer ||
    mailbox !== permit.mailbox ||
    typeof packet !== "string" ||
    packet.length > 97 * 1024 ||
    !/^[a-f0-9]{64}$/.test(nonce)
  )
    throw Error("Invalid live route");
  const frame = JSON.parse(packet);
  const { peer, visit, expires, sealed } = frame;
  if (
    peer !== recipient ||
    Object.keys(frame).length !== 4 ||
    (invitation
      ? frame.listen !== "offer" || typeof visit !== "string" || !/^[a-f0-9]{64}$/.test(visit)
      : visit !== permit.visit) ||
    !Number.isSafeInteger(expires) ||
    expires <= Date.now() ||
    expires > Date.now() + 20000 ||
    (!invitation && (
      typeof sealed !== "string" ||
      !sealed.length ||
      sealed.length > 96 * 1024 ||
      sealed.length % 2
    ))
  )
    throw Error("Invalid live payload");
  const input = await officeRequestText(
    "live",
    account,
    device,
    mailbox,
    nonce,
    hex(await digest(utf8(packet))),
  );
  if (
    !(await verify(unhex(device, 32), unhex(signature, 64), utf8(input))) ||
    expires <= Date.now()
  )
    throw Error("Invalid live proof");
  return invitation ? visit : unhex(sealed, sealed.length / 2);
}
