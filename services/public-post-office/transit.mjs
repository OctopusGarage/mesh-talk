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
  return (env.ACCOUNT_KEYS ?? "").split(",").includes(id) ||
    (!!id && transitNetwork(env)?.id === id);
}

export function setupTransit(sql) {
  sql.exec(`
    CREATE TABLE IF NOT EXISTS transit_policy(device TEXT PRIMARY KEY,network TEXT,revision INTEGER);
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

// Retain the revision fence across withdrawal and subsequent re-admission.
export function withdrawTransit(sql, device = null) {
  sql.exec("UPDATE transit_policy SET network=NULL,revision=revision+1 WHERE network IS NOT NULL AND (? IS NULL OR device=?)",device,device);
  sql.exec("DELETE FROM transit_routes WHERE ? IS NULL OR device=?",device,device);
}

export function policy(sql, b, item, network) {
  const prior = sql.exec("SELECT network,revision FROM transit_policy WHERE device=?",b.device).toArray()[0];
  const state = {network, revision: prior?.revision ?? 0, enabled: prior?.network === network};
  if (item.enabled === undefined) return [200,state];
  if (typeof item.enabled !== "boolean" || item.network !== network) return [403,{}];
  if (item.revision !== state.revision) return [409,{}];
  if (item.enabled === state.enabled) return [200,state];
  if (!prior && sql.exec("SELECT COUNT(*) AS n FROM transit_policy").one().n >= 256) return [507,{}];
  sql.exec("DELETE FROM transit_routes WHERE device=?",b.device);
  sql.exec("DELETE FROM challenge WHERE device=?",b.device);
  sql.exec("INSERT OR REPLACE INTO transit_policy VALUES(?,?,?)",
    b.device,item.enabled ? network : null,state.revision+1);
  return [200,{...state,revision:state.revision+1,enabled:item.enabled}];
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
  const consent = sql.exec("SELECT revision FROM transit_policy WHERE device=? AND network=?",b.device,network.id).toArray()[0];
  if (!consent) return false;
  const prior = sql.exec("SELECT expires FROM transit_routes WHERE device=? AND mailbox=?",b.device,b.mailbox).toArray()[0];
  if (!cursor && prior && prior.expires > expires - 3600000) return false;
  if (!cursor && !prior && !transitCapacity(sql,b,network)) return false;
  sql.exec("INSERT OR REPLACE INTO transit_routes VALUES(?,?,?)",b.device,b.mailbox,expires);
  if (cursor) sql.exec("INSERT INTO transit_mail VALUES(?,?,?)",cursor,b.device,consent.revision);
  return !!cursor || !prior || prior.expires <= Date.now();
}

const active = ` FROM transit_routes r JOIN transit_policy p USING(device)
  WHERE p.network=? AND r.expires>? AND EXISTS(SELECT 1 FROM account_access)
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
  return sql.exec(`SELECT m.cursor,m.id,m.wire FROM mail m
    JOIN transit_mail t ON t.cursor=m.cursor JOIN transit_policy p ON p.device=t.device AND p.revision=t.revision
    JOIN transit_routes r ON r.device=p.device AND r.mailbox=m.mailbox
    WHERE m.mailbox=? AND m.cursor>? AND p.network=? AND r.expires>?
    AND NOT EXISTS(SELECT 1 FROM revoked WHERE device=p.device)
    AND NOT EXISTS(SELECT 1 FROM account_bridges WHERE device=p.device)
    AND NOT EXISTS(SELECT 1 FROM grants g WHERE g.device=p.device AND g.mailbox=m.mailbox)
    AND NOT EXISTS(SELECT 1 FROM bridges g WHERE g.device=p.device AND g.mailbox=m.mailbox)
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
