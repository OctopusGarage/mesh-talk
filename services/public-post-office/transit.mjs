import { fingerprint, unhex } from "../../packages/web-protocol/wire.js";

// Operators name both ends. This list admits partitions only. Each account
// must also have an independent, current account grant on this office.
export function directAccounts(env) {
  const keys = (env.DIRECT_ACCOUNTS ?? "").split(",");
  const reserved = (env.TRANSIT_NETWORK ?? "").split(",");
  return keys.length >= 2 && keys.length <= 8 && new Set(keys).size === keys.length &&
    keys.every(k => /^[a-f0-9]{64}$/.test(k) && !reserved.includes(k)) ? keys : [];
}

export async function directTarget(env, sender, to) {
  const accounts = directAccounts(env);
  if (!accounts.includes(sender) || typeof to !== "string" || !/^[a-f0-9]{96}$/.test(to)) return;
  const ids = await Promise.all(accounts.map(key =>
    fingerprint("mesh-talk-account-v1", unhex(key, 32))));
  const index = ids.indexOf(to.slice(0, 32));
  if (index >= 0 && ids.lastIndexOf(ids[index]) === index && accounts[index] !== sender)
    return accounts[index];
}

// A network is an operator-pinned principal, disjoint from every account.
// The proxy owns only one-use challenges and hibernating notification sockets.
// Account objects remain the sole owners of consent, custody and expiry.
export function transitNetwork(env) {
  const [id, ...members] = (env.TRANSIT_NETWORK ?? "").split(",");
  const accounts = (env.ACCOUNT_KEYS ?? "").split(",");
  if (!/^4d544e31[a-f0-9]{56}$/.test(id) || !members.length || members.length > 4 ||
      accounts.length > 8 || ![...members, ...accounts].every(k => /^[a-f0-9]{64}$/.test(k)) ||
      new Set([id, ...members, ...accounts]).size !== 1 + members.length + accounts.length)
    return;
  return { id, members, accounts };
}

export function admittedPartition(env, id) {
  return (env.ACCOUNT_KEYS ?? "").split(",").includes(id) || directAccounts(env).includes(id) ||
    (!!id && transitNetwork(env)?.id === id);
}

export function setupTransit(sql) {
  sql.exec(`
    CREATE TABLE IF NOT EXISTS transit_policy(device TEXT PRIMARY KEY,network TEXT,revision INTEGER);
    CREATE TABLE IF NOT EXISTS transit_default(id INTEGER PRIMARY KEY CHECK(id=1),network TEXT,revision INTEGER,writer TEXT);
    CREATE TABLE IF NOT EXISTS transit_routes(device TEXT,mailbox TEXT,expires INTEGER,
      PRIMARY KEY(device,mailbox));
    CREATE TABLE IF NOT EXISTS transit_mail(cursor INTEGER PRIMARY KEY,device TEXT,revision INTEGER);
    CREATE TABLE IF NOT EXISTS transit_wake(id INTEGER PRIMARY KEY CHECK(id=1),ticket TEXT);
  `);
}

export function expireTransit(sql, now) {
  sql.exec("DELETE FROM transit_routes WHERE expires<=?", now);
  sql.exec("DELETE FROM transit_mail WHERE NOT EXISTS (SELECT 1 FROM mail WHERE mail.cursor=transit_mail.cursor)");
}

// Device rows from v1 remain explicit choices. A return to inheritance keeps
// a revision fence so an old signed edit cannot become current again.
const overrides = "SELECT device FROM transit_policy WHERE network IS NOT 'inherit'";
function setDefault(sql, network, writer, challenges) {
  const revision = sql.exec(`SELECT MAX(n) + 1 AS n FROM (
    SELECT 0 n UNION ALL SELECT revision FROM transit_default
    UNION ALL SELECT revision FROM transit_policy)`).one().n;
  sql.exec("INSERT OR REPLACE INTO transit_default VALUES(1,?,?,?)",network,revision,writer);
  sql.exec(`DELETE FROM transit_routes WHERE device NOT IN (${overrides})`);
  // A request authorized before the change must never publish under wider consent.
  const independent = new Set(sql.exec(
    `${overrides} UNION SELECT device FROM account_bridges`
  ).toArray().map(row => row.device));
  challenges.invalidate(entry => !independent.has(entry.device));
}

// Retain the revision fence across withdrawal and subsequent re-admission.
export function withdrawTransit(sql, challenges, device = null) {
  if (sql.exec("SELECT 1 FROM transit_default WHERE network IS NOT NULL AND (? IS NULL OR writer=?)",device,device).toArray().length)
    setDefault(sql, null, null, challenges);
  sql.exec("UPDATE transit_policy SET network=NULL,revision=revision+1 WHERE network IS NOT NULL AND network!='inherit' AND (? IS NULL OR device=?)",device,device);
  sql.exec("DELETE FROM transit_routes WHERE ? IS NULL OR device=?",device,device);
}

export function transitState(sql, device, network) {
  const choice = sql.exec("SELECT network,revision FROM transit_policy WHERE device=?",device).toArray()[0];
  const account = sql.exec("SELECT network,revision FROM transit_default").toArray()[0];
  const followsAccount = !choice || choice.network === "inherit";
  const accountRevision = account?.revision ?? 0;
  const accountEnabled = account?.network === network;
  return {network,accountRevision,accountEnabled,followsAccount,
    revision: Math.max(choice?.revision ?? 0, followsAccount ? accountRevision : 0),
    enabled: followsAccount ? accountEnabled : choice.network === network};
}

export function policy(sql, b, item, network, challenges) {
  const state = transitState(sql,b.device,network);
  const scope = item.transit === 1 ? "device" : item.scope;
  if (item.enabled === undefined && item.transit === 1) return [200,state];
  if (!["device","account","follow"].includes(scope) ||
      typeof item.enabled !== "boolean" || item.network !== network) return [403,{}];
  if (item.revision !== state.revision ||
      (item.transit === 2 && item.accountRevision !== state.accountRevision)) return [409,{}];
  if (scope === "account") {
    if (item.enabled !== state.accountEnabled)
      setDefault(sql, item.enabled ? network : null, b.device, challenges);
  } else {
    const follow = scope === "follow";
    if (follow && item.enabled !== state.accountEnabled) return [409,{}];
    if (follow === state.followsAccount && item.enabled === state.enabled) return [200,state];
    if (sql.exec("SELECT COUNT(*) AS n FROM transit_policy WHERE device!=?",b.device).one().n >= 256)
      return [507,{}];
    const revision = Math.max(state.revision,state.accountRevision) + 1;
    challenges.invalidate(entry => entry.device === b.device);
    // Preserve only the current generation when the effective audience did
    // not change. Never relabel an older generation or a private deposit.
    if (item.enabled && state.enabled)
      sql.exec("UPDATE transit_mail SET revision=? WHERE device=? AND revision=?",revision,b.device,state.revision);
    else
      sql.exec("DELETE FROM transit_routes WHERE device=?",b.device);
    sql.exec("INSERT OR REPLACE INTO transit_policy VALUES(?,?,?)",
      b.device,follow ? "inherit" : item.enabled ? network : null,revision);
  }
  return [200,transitState(sql,b.device,network)];
}

// Reserve bounded shares of the 256-entry native inventory. Never accept
// a new scoped deposit when it cannot fit in the advertised projection.
export function transitCapacity(sql,b,network) {
  if (sql.exec("SELECT 1 FROM transit_routes WHERE device=? AND mailbox=?",b.device,b.mailbox).toArray().length)
    return true;
  sql.exec("DELETE FROM transit_routes WHERE expires<=?",Date.now());
  return sql.exec("SELECT COUNT(*) AS n FROM transit_routes").one().n <
    Math.floor(256 / network.accounts.length);
}

// Capture eligibility only at the first custody commit. Reuse of a historic
// event, a newer permission or a different device cannot promote old rows.
export function publishTransit(sql, b, network, expires, cursor) {
  const consent = transitState(sql,b.device,network.id);
  if (!consent.enabled) return false;
  const prior = sql.exec("SELECT expires FROM transit_routes WHERE device=? AND mailbox=?",b.device,b.mailbox).toArray()[0];
  if (!cursor && prior && prior.expires > expires - 3600000) return false;
  if (!cursor && !prior && !transitCapacity(sql,b,network)) return false;
  sql.exec("INSERT OR REPLACE INTO transit_routes VALUES(?,?,?)",b.device,b.mailbox,expires);
  if (cursor) sql.exec("INSERT INTO transit_mail VALUES(?,?,?)",cursor,b.device,consent.revision);
  return !!cursor || !prior || prior.expires <= Date.now();
}

const follows = "(p.device IS NULL OR p.network='inherit')";
const active = ` FROM transit_routes r LEFT JOIN transit_policy p USING(device)
  LEFT JOIN transit_default a ON a.id=1
  WHERE (CASE WHEN ${follows} THEN a.network ELSE p.network END)=? AND r.expires>? AND EXISTS(SELECT 1 FROM account_access)
  AND NOT EXISTS(SELECT 1 FROM revoked WHERE device=r.device)
  AND NOT EXISTS(SELECT 1 FROM account_bridges WHERE device=r.device)
  AND NOT EXISTS(SELECT 1 FROM grants g WHERE g.device=r.device AND g.mailbox=r.mailbox)
  AND NOT EXISTS(SELECT 1 FROM bridges g WHERE g.device=r.device AND g.mailbox=r.mailbox)`;

export function transitRoutes(sql,network,mailbox) {
  const query = "SELECT DISTINCT r.mailbox" + active;
  return (mailbox
    ? sql.exec(query+" AND r.mailbox=?",network,Date.now(),mailbox)
    : sql.exec(query,network,Date.now())).toArray().map(row => row.mailbox);
}

export function transitRows(sql,network,b,limit) {
  return sql.exec(`SELECT m.cursor,m.id,m.wire,m.expires FROM mail m
    JOIN transit_mail t ON t.cursor=m.cursor
    WHERE m.mailbox=? AND m.cursor>? AND EXISTS(SELECT 1 ${active}
      AND r.device=t.device AND r.mailbox=m.mailbox
      AND t.revision=CASE WHEN ${follows} THEN MAX(IFNULL(p.revision,0),a.revision) ELSE p.revision END)
    ORDER BY m.cursor LIMIT ?`,b.mailbox,b.after,network,Date.now(),limit);
}

// Re-resolve ownership on every operation. An ambiguous opaque ID is never
// used to select a tenant. No partition IDs or denial records leave this RPC.
export async function routeTransit(env,network,action,b) {
  const inventory = action === "presence-bridge";
  if (inventory && b.packet === '{"subscribe":true}') return [200,{}];
  const owners = new Map();
  const pages = await Promise.all(network.accounts.map(account =>
    env.MAIL.getByName(account).transitInventory(network.id,inventory ? null : b.mailbox)));
  for (const [index,page] of pages.entries()) {
    for (const mailbox of page) owners.set(mailbox,owners.has(mailbox) ? null : network.accounts[index]);
  }
  if (inventory) {
    const mailboxes = [...owners.keys()].filter(id => owners.get(id)).sort();
    if (mailboxes.length > 256) return [507,{}];
    return [200,{network:network.id,mailboxes,denied:[]}];
  }
  const owner = owners.get(b.mailbox);
  if (!owner) return [403,{}];
  return env.MAIL.getByName(owner).handle(action,b,false,null,network.id);
}
