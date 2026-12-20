import {
  bytes,
  hex,
  text,
  verify,
} from "../../packages/web-protocol/envelope.js";
import { pwaOrigins, capabilities, snapshotCredentialId, subscriptionValid } from "./mobile.mjs";

const domain = "mesh-talk-public-office-snapshot-v1\n";
const maxPayloadBytes = 20 * 1024 * 1024;
export const maxSnapshotFileBytes = 2 * maxPayloadBytes + 4096;
const accountKey = (key) =>
  typeof key === "string" && /^[a-f0-9]{64}$/.test(key);

// Keep the v1 projection stable. Challenge/rate/ceremony rows, socket tags
// and leases are admission or connection state and are deliberately absent.
const tables = {
  account_access: "id",
  account_bridges: "device",
  alerts: "device,mailbox,subscription,token,due,attempts,revision",
  bridges: "device,mailbox",
  directory: "device,mailbox,revision,data",
  grants: "device,mailbox",
  mail: "cursor,mailbox,id,wire,expires",
  paired_access: "bridge,mailbox",
  passkey: "device,credential",
  revoked: "device",
  routes: "mailbox,expires",
  settings: "disabled",
};
const maxRows = 4096;
const ephemeralTables = ["challenge", "rate", "ceremony"];
const sequence = (sql) =>
  sql.exec("SELECT seq FROM sqlite_sequence WHERE name='mail'").toArray()[0]
    ?.seq ?? 0;
const positiveInteger = (value) => Number.isSafeInteger(value) && value > 0;

export async function signOfficeMessage(key, message) {
  return hex(
    new Uint8Array(await crypto.subtle.sign("Ed25519", key, text(message))),
  );
}

export async function officeSigningKey(env) {
  const secret = env.NODE_SIGNING_PKCS8;
  if (!secret) throw Error("Post-office identity unavailable");
  return crypto.subtle.importKey(
    "pkcs8",
    bytes(secret, secret.length / 2),
    "Ed25519",
    false,
    ["sign"],
  );
}

async function requireIdentity(env, account, identity) {
  if (
    !accountKey(account) ||
    !pwaOrigins(env.PWA_ORIGIN).length ||
    !(env.ACCOUNT_KEYS ?? "").split(",").includes(account)
  )
    throw Error("Snapshot account unavailable");
  const publicKey = bytes(identity, 32);
  const key = await officeSigningKey(env);
  const proof = domain + "identity\n" + account;
  if (
    !(await verify(
      publicKey,
      bytes(await signOfficeMessage(key, proof), 64),
      text(proof),
    ))
  )
    throw Error("Snapshot office identity mismatch");
  return { key, publicKey };
}

function readTables(sql, origin) {
  let budget = maxPayloadBytes;
  const state = {};
  for (const [table, projection] of Object.entries(tables)) {
    const columns = projection.split(",");
    // Check byte volume before pulling large values out of SQLite. The exact
    // limit is checked again after JSON encoding.
    const size = columns
      .map((col) => {
        const byteLength = `length(CAST(${col} AS BLOB))`;
        return `COALESCE(${col === "wire" ? "2*" : ""}${byteLength},0)`;
      })
      .join("+");
    const stats = sql
      .exec(
        `SELECT COUNT(*) AS rows, COALESCE(SUM(${size}),0) AS size
          FROM (SELECT ${projection} FROM ${table} LIMIT ${maxRows + 1})`,
      )
      .one();
    budget -= stats.size;
    if (budget < 0 || stats.rows > maxRows)
      throw Error("Office snapshot exceeds limit");
    const selected = projection.replace(",wire,", ",lower(hex(wire)) AS wire,");
    const order = columns.filter((col) => col !== "wire").join(",");
    state[table] = sql
      .exec(`SELECT ${selected} FROM ${table} ORDER BY ${order}`)
      .toArray()
      .map((row) => columns.map((column) => row[column]));
  }
  // Single-origin snapshots carry the binding in the signed header, as
  // does the native host. Never relabel a credential after a config change.
  const origins = pwaOrigins(origin);
  for (const [rows, column] of [[state.passkey, 1], [state.alerts, 2]]) {
    for (const row of rows) {
      const data = JSON.parse(row[column]);
      if (!Object.hasOwn(data, "origin")) continue;
      if (!origins.includes(data.origin)) throw Error("Untrusted credential origin");
      if (origins.length === 1) {
        delete data.origin;
        row[column] = JSON.stringify(data);
      }
    }
  }
  return state;
}

export async function exportOfficeSnapshot(storage, env, account, identity) {
  const { key } = await requireIdentity(env, account, identity);
  const payload = storage.transactionSync(() =>
    JSON.stringify({
      version: 1,
      account,
      identity,
      origin: env.PWA_ORIGIN,
      pushKey: capabilities(env).pushKey,
      cursor: sequence(storage.sql),
      state: readTables(storage.sql, env.PWA_ORIGIN),
    }).replace(
      /[^\x00-\x7f]/g,
      (character) =>
        "\\u" + character.charCodeAt(0).toString(16).padStart(4, "0"),
    ),
  );
  // Keep the serialized RPC string within budget even with Unicode SQL data.
  if (payload.length > maxPayloadBytes)
    throw Error("Office snapshot exceeds limit");
  return { payload, signature: await signOfficeMessage(key, domain + payload) };
}

function restoreTables(sql, cursor, state) {
  if (!state || Object.keys(state).length !== Object.keys(tables).length)
    throw Error("Invalid office snapshot tables");
  for (const [table, projection] of Object.entries(tables)) {
    const rows = state[table];
    const columns = projection.split(",");
    if (!Array.isArray(rows) || rows.length > maxRows)
      throw Error("Invalid office snapshot table");
    const placeholders = columns.map(() => "?").join(",");
    for (const row of rows) {
      if (
        !Array.isArray(row) ||
        row.length !== columns.length ||
        row.some(
          (value) =>
            value !== null &&
            typeof value !== "string" &&
            !Number.isSafeInteger(value),
        )
      )
        throw Error("Invalid office snapshot row");
      if (table === "mail") {
        const [position, , , wire, expires] = row;
        if (
          !positiveInteger(position) ||
          position > cursor ||
          !positiveInteger(expires) ||
          typeof wire !== "string" ||
          wire.length % 2 ||
          wire.length > 128 * 1024
        )
          throw Error("Invalid office snapshot envelope");
        row[3] = bytes(wire, wire.length / 2).buffer;
      }
      sql.exec(
        `INSERT INTO ${table}(${projection}) VALUES(${placeholders})`,
        ...row,
      );
    }
  }
  if (sequence(sql) < cursor) {
    // SQLite advances its AUTOINCREMENT sequence on an explicit larger rowid.
    // Insert and delete within the same transaction to preserve deleted tails.
    sql.exec(
      "INSERT INTO mail(cursor,mailbox,id,wire,expires) VALUES(?,'','',X'',0)",
      cursor,
    );
    sql.exec("DELETE FROM mail WHERE cursor=?", cursor);
  }
}

export async function importOfficeSnapshot(
  storage,
  env,
  account,
  identity,
  snapshot,
  checks,
) {
  const { publicKey } = await requireIdentity(env, account, identity);
  const { payload, signature } = snapshot ?? {};
  if (
    typeof payload !== "string" ||
    payload.length > maxPayloadBytes ||
    /[^\x00-\x7f]/.test(payload) ||
    !(await verify(publicKey, bytes(signature, 64), text(domain + payload)))
  )
    throw Error("Invalid office snapshot signature or size");
  const record = JSON.parse(payload);
  if (
    record.version !== 1 ||
    record.account !== account ||
    record.identity !== identity ||
    record.origin !== env.PWA_ORIGIN ||
    record.pushKey !== capabilities(env).pushKey ||
    !Number.isSafeInteger(record.cursor) ||
    record.cursor < 0 ||
    record.cursor === Number.MAX_SAFE_INTEGER
  )
    throw Error("Office snapshot does not match destination configuration");
  const routes = record.state?.routes;
  const bridges = record.state?.account_bridges;
  if (
    !Array.isArray(bridges) ||
    bridges.length > 4 ||
    bridges.some((row) => !Array.isArray(row) || !accountKey(row[0])) ||
    !Array.isArray(routes) ||
    routes.length > checks.accountRouteLimit ||
    routes.some((row) =>
      !Array.isArray(row) ||
      !accountKey(row[0]) ||
      !row[0].startsWith("4d544633") ||
      row[0] === "4d544633" + "00".repeat(28) ||
      !positiveInteger(row[1]))
  )
    throw Error("Invalid office account routes");
  const origins = pwaOrigins(env.PWA_ORIGIN);
  const { passkey, revoked, settings } = record.state;
  if (!Array.isArray(passkey) || passkey.length > checks.mobileRecordLimit ||
      !Array.isArray(revoked) || revoked.length > maxRows ||
      !Array.isArray(settings) || (passkey.length && settings.length))
    throw Error("Invalid office credential state");
  const denied = new Set(revoked.map((row) => row[0]));
  const { alerts, account_access, account_bridges, grants, paired_access } = record.state;
  if (!Array.isArray(alerts) || alerts.length > checks.mobileRecordLimit ||
      (alerts.length && !record.pushKey))
    throw Error("Invalid office subscription count or provider");
  if (alerts.length) {
    const flag = (rows) => {
      if (!Array.isArray(rows) || rows.length > 1 ||
          (rows.length && rows[0]?.[0] !== 1))
        throw Error("Invalid office authority");
      return rows.length === 1;
    };
    const scopes = (rows) => {
      if (!Array.isArray(rows) || rows.length > maxRows)
        throw Error("Invalid office grants");
      return new Set(rows.map(([device, box]) => {
        if (!accountKey(device) || !accountKey(box)) throw Error("Invalid office grant");
        return device + box;
      }));
    };
    const granted = scopes(grants);
    const scoped = scopes(record.state.bridges);
    const paired = new Set();
    for (const pair of scopes(paired_access)) {
      if (!scoped.has(pair)) throw Error("Missing paired bridge");
      paired.add(pair.slice(64));
    }
    for (const pair of scoped)
      if (!granted.has(pair)) throw Error("Missing bridge grant");
    for (const [device, box, subscription, token, due, attempts, revision] of alerts) {
      const push = JSON.parse(subscription);
      const writer = checks.publicWriter(
        account_bridges.some(([key]) => key === device),
        scoped.has(device + box), flag(account_access),
      );
      if (!accountKey(device) || !accountKey(box) || !box.startsWith("4d544633") ||
          !checks.restoreAlertAllowed(flag(settings), denied.has(device), writer,
            granted.has(device + box), paired.has(box)) ||
          typeof subscription !== "string" || !push || (Object.hasOwn(push, "origin") && !origins.includes(push.origin)) ||
          !(await subscriptionValid(push)) ||
          typeof token !== "string" || !/^[a-f0-9]{32}$/.test(token) ||
          (due !== null && !positiveInteger(due)) ||
          !Number.isInteger(attempts) || attempts < -1 || attempts > (due === null ? 5 : 4) ||
          typeof revision !== "string" || !revision || text(revision).length > 64)
        throw Error("Invalid office subscription");
    }
  }
  const ids = new Set();
  for (const row of passkey) {
    if (!Array.isArray(row) || !accountKey(row[0]) || denied.has(row[0]))
      throw Error("Invalid office credential owner");
    const id = await snapshotCredentialId(row[1], origins);
    if (ids.has(id)) throw Error("Duplicate office credential");
    ids.add(id);
  }
  const directory = record.state?.directory;
  if (!Array.isArray(directory) || directory.length > checks.directoryMaxRows)
    throw Error("Invalid office directory size");
  for (const row of directory) {
    if (
      !Array.isArray(row) ||
      !accountKey(row[0]) ||
      !accountKey(row[1]) ||
      !row[1].startsWith("4d544633") ||
      !positiveInteger(row[2]) ||
      typeof row[3] !== "string" ||
      text(row[3]).length > checks.directoryMaxBytes
    )
      throw Error("Invalid office directory entry");
  }
  storage.transactionSync(() => {
    const { sql } = storage;
    if (
      sequence(sql) ||
      [...Object.keys(tables), ...ephemeralTables].some(
        (table) => sql.exec(`SELECT 1 FROM ${table} LIMIT 1`).toArray().length,
      )
    )
      throw Error("Office snapshot destination already contains account state");
    restoreTables(sql, record.cursor, record.state);
  });
}
