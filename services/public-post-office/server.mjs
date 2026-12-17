// Single process per private directory. Terminate HTTPS at a reverse proxy.
import { createServer } from "node:http";
import { DatabaseSync } from "node:sqlite";
import { readFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { WebSocketServer } from "ws";
import office, { accountClass } from "./office-core.mjs";
import { officeVerifier } from "./office-wasm.mjs";
import { sendNodeOfficeFrame } from "./node-socket-output.mjs";

process.umask(0o077);
const [settings, dir, port = "8787"] = process.argv.slice(2);
const env = JSON.parse(readFileSync(settings, "utf8"));
if (
  !env.PWA_ORIGIN?.startsWith("https://") ||
  !env.NODE_SIGNING_PKCS8 ||
  !env.ADMIN_TOKEN_HASH
)
  throw Error("Incomplete office bindings");
const verifier = process.env.MESH_TALK_OFFICE_VERIFIER ?? "js";
if (verifier !== "js" && verifier !== "wasm")
  throw Error("Unknown office verifier");
let checks;
if (verifier === "wasm") {
  const base = new URL(
    "../../packages/web-protocol/generated/",
    import.meta.url,
  );
  checks = officeVerifier(
    await import(new URL("mesh_talk_protocol.js", base).href),
    readFileSync(new URL("mesh_talk_protocol_bg.wasm", base)),
  );
}
mkdirSync(dir, { recursive: true, mode: 0o700 });
// Reserve this directory for the lifetime of the process, before opening
// any mailbox or starting its alarm. The transaction contains no user data.
const writerLease = new DatabaseSync(join(dir, ".office-writer.sqlite"));
try {
  writerLease.exec("BEGIN IMMEDIATE");
} catch {
  writerLease.close();
  throw Error("Could not acquire the post-office directory writer lock");
}
process.once("exit", () => writerLease.close());

const Account = accountClass(
  class {
    constructor(ctx) {
      this.ctx = ctx;
    }
  },
  checks,
);
const accounts = new Map();
for (const id of env.ACCOUNT_KEYS.split(",")) {
  if (!/^[a-f0-9]{64}$/.test(id) || accounts.has(id))
    throw Error("Invalid account list");
  const db = new DatabaseSync(join(dir, id + ".sqlite"));
  db.exec(
    "PRAGMA journal_mode=WAL;PRAGMA synchronous=FULL;CREATE TABLE IF NOT EXISTS alarm(due INTEGER)",
  );
  const sockets = new Map();
  let timer,
    running = false;
  const schedule = () => {
    clearTimeout(timer);
    const when = storage.getAlarm();
    if (when === null || running) return;
    timer = setTimeout(
      async () => {
        running = true;
        try {
          db.exec("DELETE FROM alarm");
          await account.alarm();
        } catch {
          storage.setAlarm(Date.now() + 10000);
        } finally {
          running = false;
          schedule();
        }
      },
      Math.max(1, when - Date.now()),
    );
  };
  const storage = {
    sql: {
      exec(q, ...args) {
        if (!args.length && q.includes(";")) return db.exec(q);
        const rows = db.prepare(q).all(...args);
        return Object.assign(rows, {
          toArray: () => rows,
          one: () => {
            if (rows.length !== 1) throw Error("Expected one row");
            return rows[0];
          },
        });
      },
    },
    transactionSync(fn) {
      db.exec("BEGIN IMMEDIATE");
      try {
        const value = fn();
        db.exec("COMMIT");
        return value;
      } catch (error) {
        db.exec("ROLLBACK");
        throw error;
      }
    },
    getAlarm: () => db.prepare("SELECT due FROM alarm").get()?.due ?? null,
    setAlarm(due) {
      storage.transactionSync(() => {
        db.exec("DELETE FROM alarm");
        db.prepare("INSERT INTO alarm VALUES(?)").run(due);
      });
      schedule();
    },
  };
  const account = new Account(
    {
      storage,
      sendSocket: sendNodeOfficeFrame,
      getTags: (s) => sockets.get(s) ?? [],
      getWebSockets: (tag) =>
        [...sockets.keys()].filter((s) => !tag || sockets.get(s).includes(tag)),
      upgrade: (tags) => ({
        accept(socket) {
          sockets.set(socket, tags);
          socket.on("close", () => sockets.delete(socket));
          socket.on("error", () => socket.terminate());
          socket.on("message", (data, binary) => {
            if (socket.readyState !== 1) return;
            const message = binary ? data : data.toString();
            if (message === "ping") sendNodeOfficeFrame(socket, "pong");
            else
              account
                .webSocketMessage(socket, message)
                .catch(() => socket.terminate());
          });
          sendNodeOfficeFrame(socket, "heartbeat-v1");
        },
      }),
    },
    env,
  );
  accounts.set(id, account);
  storage.setAlarm(Date.now() + 100);
}
env.MAIL = { getByName: (id) => accounts.get(id) };
export const server = createServer(async (req, res) => {
  try {
    if (!["OPTIONS", "POST"].includes(req.method)) {
      res.writeHead(405).end();
      return;
    }
    const request = new Request("http://localhost" + req.url, {
      headers: req.headers,
      method: req.method,
      ...(req.method === "POST" ? { body: req, duplex: "half" } : {}),
    });
    const response = await office.fetch(request, env);
    res.writeHead(response.status, Object.fromEntries(response.headers));
    res.end(Buffer.from(await response.arrayBuffer()));
  } catch {
    res.writeHead(500).end();
  }
});
const ws = new WebSocketServer({
  noServer: true,
  maxPayload: 128 * 1024,
  perMessageDeflate: false,
  handleProtocols: (protocols) =>
    protocols.has("mt-mail-v2") ? "mt-mail-v2" : "mt-wake-v1",
});
server.on("upgrade", async (req, socket, head) => {
  socket.on("error", () => socket.destroy());
  try {
    if (!["/v1/wake", "/v1/events"].includes(req.url) || req.method !== "GET")
      return socket.destroy();
    const answer = await office.fetch(
      new Request("http://localhost" + req.url, { headers: req.headers }),
      env,
    );
    if (!answer.accept) return socket.destroy();
    ws.handleUpgrade(req, socket, head, answer.accept);
  } catch {
    socket.destroy();
  }
});
server.listen(Number(port), "127.0.0.1");
