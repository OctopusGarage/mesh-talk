import {
  verifyRegistrationResponse,
  verifyAuthenticationResponse,
} from "@simplewebauthn/server";
import {
  decodeCredentialPublicKey,
  convertCOSEtoPKCS,
  isoBase64URL,
  isoCBOR,
} from "@simplewebauthn/server/helpers";
import { buildPushPayload } from "@block65/webcrypto-web-push";

const first = (sql, q, ...args) => sql.exec(q, ...args).toArray()[0];
export function setup(sql) {
  sql.exec(`CREATE TABLE IF NOT EXISTS passkey(device TEXT PRIMARY KEY,credential TEXT);
 CREATE TABLE IF NOT EXISTS ceremony(device TEXT PRIMARY KEY,mailbox TEXT,op TEXT,challenge TEXT,expires INTEGER);
 CREATE TABLE IF NOT EXISTS alerts(device TEXT, mailbox TEXT, subscription TEXT, token TEXT, due INTEGER, attempts INTEGER, revision TEXT, PRIMARY KEY(device,mailbox));
 CREATE INDEX IF NOT EXISTS alerts_due ON alerts(due);
 CREATE INDEX IF NOT EXISTS alerts_mailbox ON alerts(mailbox);`);
}
export function clear(sql, device) {
  for (const table of ["alerts", "passkey", "ceremony"]) {
    if (device) sql.exec("DELETE FROM " + table + " WHERE device=?", device);
    else sql.exec("DELETE FROM " + table);
  }
}
export function capabilities(env) {
  return {
    version: 1,
    passkeys: true,
    pushKey:
      (env.VAPID_PRIVATE_KEY && env.VAPID_SUBJECT && env.VAPID_PUBLIC_KEY) ||
      null,
  };
}
// Validate the current PWA ES256 registration before restoring any SQL rows.
export async function snapshotCredentialId(encoded, origins) {
  if (typeof encoded !== "string" || encoded.length > 8192)
    throw Error("Invalid office credential size");
  const c = JSON.parse(encoded);
  if (
    !c ||
    Object.keys(c).length !== 7 ||
    !origins.includes(c.origin) ||
    typeof c.id !== "string" ||
    !/^[A-Za-z0-9_-]{2,1364}$/.test(c.id) ||
    isoBase64URL.fromBuffer(isoBase64URL.toBuffer(c.id)) !== c.id ||
    c.userVerified !== true ||
    typeof c.backupEligible !== "boolean" ||
    typeof c.backupState !== "boolean" ||
    (c.backupState && !c.backupEligible) ||
    !Number.isInteger(c.counter) ||
    c.counter < 0 ||
    c.counter > 0xffffffff ||
    !Array.isArray(c.publicKey) ||
    c.publicKey.length > 1024 ||
    c.publicKey.some((n) => !Number.isInteger(n) || n < 0 || n > 255)
  )
    throw Error("Invalid office credential");
  const bytes = Uint8Array.from(c.publicKey);
  const key = decodeCredentialPublicKey(bytes);
  if (
    key.get(1) !== 2 ||
    key.get(3) !== -7 ||
    key.get(-1) !== 1 ||
    ![-2, -3].every(
      (n) => key.get(n) instanceof Uint8Array && key.get(n).length === 32,
    ) ||
    isoCBOR.encode(key).length !== bytes.length
  )
    throw Error("Invalid office public key");
  await crypto.subtle.importKey(
    "raw",
    convertCOSEtoPKCS(bytes),
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["verify"],
  );
  return c.id;
}

export async function subscriptionValid(s) {
  try {
    const u = new URL(s.endpoint);
    if (!(
      typeof s.endpoint === "string" &&
      typeof s.keys.p256dh === "string" &&
      typeof s.keys.auth === "string" &&
      new TextEncoder().encode(s.endpoint).length <= 2048 &&
      u.protocol === "https:" &&
      !u.port &&
      !u.username &&
      !u.password &&
      !u.href.includes("#") &&
      [
        "fcm.googleapis.com",
        "updates.push.services.mozilla.com",
        "web.push.apple.com",
      ].includes(u.hostname) &&
      /^B[\w-]{86}$/.test(s.keys.p256dh) &&
      /^[\w-]{22}$/.test(s.keys.auth)
    )) return false;
    const point = isoBase64URL.toBuffer(s.keys.p256dh);
    const auth = isoBase64URL.toBuffer(s.keys.auth);
    if (isoBase64URL.fromBuffer(point) !== s.keys.p256dh ||
        isoBase64URL.fromBuffer(auth) !== s.keys.auth) return false;
    await crypto.subtle.importKey(
      "raw", point, { name: "ECDH", namedCurve: "P-256" }, false, [],
    );
    return true;
  } catch {
    return false;
  }
}
const random = () => crypto.randomUUID();
const tokenId = (id) => typeof id === "string" && /^[a-f0-9]{32}$/.test(id);

// One device revision plus an exact list of opted-in mailboxes. The control
// row exists even when every chat is muted and only accepts explicit tests.
function inboxTargets(p, box) {
  if (!Array.isArray(p.targets) || p.targets.length > 96) return false;
  const boxes = new Set([box, "4d544633" + "00".repeat(28)]);
  const tokens = new Set([p.token]);
  for (const target of p.targets) {
    if (!Array.isArray(target) || target.length !== 2) return false;
    const [id, token] = target;
    if (typeof id !== "string" || !/^4d544633[a-f0-9]{56}$/.test(id) ||
        !tokenId(token) || boxes.has(id) || tokens.has(token)) return false;
    boxes.add(id);
    tokens.add(token);
  }
  return true;
}
function deviceRows(sql, device) {
  return sql.exec("SELECT mailbox,subscription,token FROM alerts WHERE device=?", device)
    .toArray().map(row => ({...row, push: JSON.parse(row.subscription)}));
}
function inboxState(rows) {
  return {
    version: 1,
    revision: rows.find(r => r.push.inbox === "control")?.token ?? null,
    count: rows.filter(r => r.push.inbox === "chat").length,
    legacy: rows.some(r => !r.push.inbox),
  };
}
export async function mobile(ctx, env, b, p, allowed, checks, requestOrigin, accountPhone = () => false) {
  const origins = checks.pwaOrigins(env.PWA_ORIGIN);
  const origin = requestOrigin ?? (origins.length === 1 ? origins[0] : null);
  if (!origins.includes(origin)) return [403, {}];
  const sql = ctx.storage.sql,
    device = b.device,
    box = b.mailbox;
  let purpose = p.op;
  let subscription;
  const token = p.token;
  const saved = () =>
    first(sql, "SELECT credential FROM passkey WHERE device=?", device)
      ?.credential;
  const existing = saved();
  const ownsAlert = () => {
    const row = first(sql,
      "SELECT subscription FROM alerts WHERE device=? AND mailbox=?", device, box);
    return !row || JSON.parse(row.subscription)?.origin === origin;
  };
  if (!ownsAlert()) return [403, {}];
  if (existing !== undefined && JSON.parse(existing)?.origin !== origin)
    return [403, {}];
  const inbox = Object.hasOwn(p, "inbox");
  const rows = () => deviceRows(sql, device);
  const authorizeGroup = (current) =>
    allowed() && accountPhone() && current.every(r => r.push.origin === origin);
  if (inbox) {
    if (p.inbox !== 1 || !["status", "subscribe", "unsubscribe", "test"].includes(p.op))
      return [400, {}];
    if (!authorizeGroup(rows())) return [403, {}];
    if (p.op !== "status" &&
        (p.previous !== null && !tokenId(p.previous))) return [400, {}];
    if (p.op === "subscribe" && (!inboxTargets(p, box) || p.previous === token))
      return [400, {}];
  }
  const conflict = (current) => inbox
    ? inboxState(current).revision !== p.previous
    : current.some(r => r.push.inbox);
  const features = capabilities(env);
  const info = () => ({
    ...features,
    ...(inbox ? {inbox: inboxState(rows())} : {}),
    id: existing ? JSON.parse(existing).id : null,
    enabled: !!features.pushKey && !!first(
      sql,
      "SELECT 1 FROM alerts WHERE device=? AND mailbox=?",
      device,
      box,
    ),
  });
  const step = checks.mobileStep(
    p.op, !!existing, !!features.pushKey, Object.hasOwn(p, "response"),
  );
  switch (step) {
    case "Status": return [200, info()];
    case "Conflict": return [409, {}];
    case "Unavailable": return [404, {}];
    case "Forbidden": return [403, {}];
    case "Apply":
    case "Challenge":
    case "Verify": break;
    default: return [400, {}];
  }
  if (p.op === "unsubscribe") {
    if (conflict(rows())) return [409, {}];
    if (inbox) sql.exec("DELETE FROM alerts WHERE device=?", device);
    else sql.exec("DELETE FROM alerts WHERE device=? AND mailbox=?", device, box);
    return [200, { ok: true }];
  }
  if (p.op === "subscribe") {
    // Bind and persist only the fields accepted by the native push registration.
    const endpoint = p.subscription?.endpoint;
    const { auth, p256dh } = p.subscription?.keys ?? {};
    subscription = { endpoint, keys: { auth, p256dh } };
    if (!tokenId(token) ||
        !(await subscriptionValid(subscription)))
      return [400, {}];
    purpose = JSON.stringify([p.op, token, endpoint, auth, p256dh]);
    if (!allowed() || !ownsAlert() || saved() !== existing || first(sql, "SELECT 1 FROM settings"))
      return [403, {}];
  }
  if (inbox) purpose = JSON.stringify([purpose, 1, p.previous, p.targets]);
  purpose = JSON.stringify([origin, purpose]);
  let key;
  if (step !== "Apply") {
    if (step === "Challenge") {
      const now = Date.now();
      sql.exec("DELETE FROM ceremony WHERE expires<=?", now);
      const active = first(sql, "SELECT COUNT(*) AS n FROM ceremony").n;
      const replacing = !!first(sql, "SELECT 1 FROM ceremony WHERE device=?", device);
      if (!checks.ceremonyAllows(active, replacing)) return [429, {}];
      const challenge = btoa(
        String.fromCharCode(...crypto.getRandomValues(new Uint8Array(32))),
      )
        .replaceAll("+", "-")
        .replaceAll("/", "_")
        .replaceAll("=", "");
      sql.exec(
        "INSERT OR REPLACE INTO ceremony VALUES(?,?,?,?,?)",
        device,
        box,
        purpose,
        challenge,
        now + checks.ceremonyLifetimeMs,
      );
      return [200, { ...info(), challenge }];
    }
    const row = first(
      sql,
      "DELETE FROM ceremony WHERE device=? AND mailbox=? AND op=? AND expires>? RETURNING challenge",
      device,
      box,
      purpose,
      Date.now(),
    );
    if (!row) return [403, {}];
    const options = {
      response: p.response,
      expectedChallenge: row.challenge,
      expectedOrigin: origin,
      expectedRPID: new URL(origin).hostname,
      requireUserVerification: true,
    };
    try {
      if (!existing) {
        const r = await verifyRegistrationResponse(options);
        if (!r.verified) return [403, {}];
        const c = r.registrationInfo.credential;
        key = JSON.stringify({
          origin,
          id: c.id,
          publicKey: Array.from(c.publicKey),
          counter: c.counter,
          userVerified: r.registrationInfo.userVerified,
          backupEligible:
            r.registrationInfo.credentialDeviceType === "multiDevice",
          backupState: r.registrationInfo.credentialBackedUp,
        });
      } else {
        const c = JSON.parse(existing);
        const r = await verifyAuthenticationResponse({
          ...options,
          credential: { ...c, publicKey: Uint8Array.from(c.publicKey) },
        });
        if (!r.verified) return [403, {}];
        key = JSON.stringify({
          ...c,
          origin,
          counter: r.authenticationInfo.newCounter,
          backupEligible:
            r.authenticationInfo.credentialDeviceType === "multiDevice",
          backupState: r.authenticationInfo.credentialBackedUp,
        });
      }
    } catch {
      return [403, {}];
    }
  }
  if (p.op === "test") await arm(ctx, Date.now() + 1000);
  return ctx.storage.transactionSync(() => {
    if (
      !allowed() ||
      !ownsAlert() ||
      saved() !== existing ||
      first(sql, "SELECT 1 FROM settings")
    )
      return [403, {}];
    if (p.op === "subscribe" || (inbox && p.op === "test")) {
      const current = rows();
      if (inbox && !authorizeGroup(current)) return [403, {}];
      if (conflict(current)) return [409, {}];
      if (inbox && p.op === "test" && !current.some(r =>
          r.mailbox === box && r.push.inbox === "control")) return [404, {}];
      if (inbox && p.op === "subscribe") {
        const count = first(sql, "SELECT COUNT(*) AS n FROM alerts").n;
        if (count - current.length + 1 + p.targets.length > checks.mobileRecordLimit)
          return [507, {}];
        const bridges = new Set(sql.exec("SELECT mailbox FROM bridges WHERE device=?", device)
          .toArray().map(r => r.mailbox));
        if (p.targets.some(([id]) => bridges.has(id))) return [403, {}];
        const wanted = new Map(p.targets);
        wanted.set(box, token);
        for (const row of current) {
          // Keep pending work and its retry deadline for unchanged chats.
          if (row.push.inbox === "chat" && row.mailbox !== box &&
              row.token === wanted.get(row.mailbox) &&
              row.push.endpoint === subscription.endpoint &&
              row.push.keys.auth === subscription.keys.auth &&
              row.push.keys.p256dh === subscription.keys.p256dh) {
            wanted.delete(row.mailbox);
          } else {
            sql.exec("DELETE FROM alerts WHERE device=? AND mailbox=?", device, row.mailbox);
          }
        }
        for (const [id, target] of wanted) {
          sql.exec("INSERT INTO alerts VALUES(?,?,?,?,NULL,0,?)", device, id,
            JSON.stringify({...subscription, origin, inbox: id === box ? "control" : "chat"}),
            target, random());
        }
      }
    }
    if (p.op === "remove")
      sql.exec("DELETE FROM passkey WHERE device=?", device);
    else if (key) {
      if (!existing && first(sql, "SELECT COUNT(*) AS n FROM passkey").n >= checks.mobileRecordLimit)
        return [507, {}];
      sql.exec("INSERT OR REPLACE INTO passkey VALUES(?,?)", device, key);
    }
    if (p.op === "subscribe" && !inbox) {
      if (
        !info().enabled &&
        first(sql, "SELECT COUNT(*) AS n FROM alerts").n >= checks.mobileRecordLimit
      )
        return [507, {}];
      sql.exec(
        "INSERT OR REPLACE INTO alerts VALUES(?,?,?,?,NULL,0,?)",
        device,
        box,
        JSON.stringify({ ...subscription, origin }),
        token,
        random(),
      );
    }
    if (p.op === "test") {
      if (!info().enabled) return [404, {}];
      sql.exec(
        "UPDATE alerts SET due=?,attempts=-1,revision=? WHERE device=? AND mailbox=? AND due IS NULL",
        Date.now(),
        random(),
        device,
        box,
      );
    }
    return [200, { ok: true }];
  });
}
export async function arm(ctx, due) {
  const alarm = await ctx.storage.getAlarm();
  if (alarm === null || alarm > due) await ctx.storage.setAlarm(due);
}
export function enqueue(sql, b) {
  if (
    !first(
      sql,
      "SELECT 1 FROM bridges WHERE device=? AND mailbox=?",
      b.device,
      b.mailbox,
    )
  )
    return;
  sql.exec(
    "UPDATE alerts SET due=COALESCE(due,?),revision=?,attempts=0 WHERE mailbox=? AND device<>? AND COALESCE(json_extract(subscription,'$.inbox'),'')<>'control'",
    Date.now() + 1500,
    random(),
    b.mailbox,
    b.device,
  );
}
// Only newly committed, recipient-side custody qualifies. Legacy subscriptions
// keep their scoped-bridge semantics. Never infer readership from a push.
export function enqueueInbox(sql, b, recipient) {
  sql.exec(
    `UPDATE alerts SET due=COALESCE(due,?),revision=?,attempts=0
     WHERE mailbox=? AND device<>? AND (? IS NULL OR device=?)
     AND json_extract(subscription,'$.inbox')='chat'`,
    Date.now() + 1500, random(), b.mailbox, b.device, recipient ?? null, recipient ?? null,
  );
}
export async function drain(ctx, env, checks) {
  const sql = ctx.storage.sql;
  const rows = sql
    .exec("SELECT * FROM alerts WHERE due<=? ORDER BY due LIMIT 4", Date.now())
    .toArray();
  await Promise.all(
    rows.map(async (r) => {
      let status = 0;
      try {
        const { origin, endpoint, keys } = JSON.parse(r.subscription);
        const s = {endpoint, keys};
        if (!checks.pwaOrigins(env.PWA_ORIGIN).includes(origin)) {
          sql.exec("DELETE FROM alerts WHERE device=? AND mailbox=? AND revision=?",
            r.device, r.mailbox, r.revision);
          return;
        }
        const payload = await buildPushPayload(
          {
            data: JSON.stringify({ token: r.token }),
            options: { ttl: 300 },
          },
          s,
          {
            subject: env.VAPID_SUBJECT,
            privateKey: env.VAPID_PRIVATE_KEY,
            publicKey: env.VAPID_PUBLIC_KEY,
          },
        );
        if (
          !first(
            sql,
            "SELECT 1 FROM alerts WHERE revision=? AND device=?",
            r.revision,
            r.device,
          )
        )
          return;
        const res = await fetch(s.endpoint, {
          ...payload,
          // The pinned Workers runtime rejects "error" before dispatch. A
          // manual 3xx is a failed attempt and never forwards VAPID headers.
          redirect: "manual",
          signal: AbortSignal.timeout(8000),
        });
        status = res.status;
        await res.body?.cancel();
      } catch {}
      const match = [r.device, r.mailbox, r.revision];
      // A pending test uses -1 to survive read cancellation until its first send.
      const attempts = Math.max(0, r.attempts);
      const delay = checks.alertRetryMs(status, attempts);
      if (delay === undefined)
        sql.exec(
          "DELETE FROM alerts WHERE device=? AND mailbox=? AND revision=?",
          ...match,
        );
      else
        sql.exec(
          "UPDATE alerts SET due=?,attempts=? WHERE device=? AND mailbox=? AND revision=? AND due IS NOT NULL",
          delay ? Date.now() + delay : null,
          attempts + 1,
          ...match,
        );
    }),
  );
}
