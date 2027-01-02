import { peerConfig } from "./office-peers.mjs";
import { directAccounts, transitNetwork } from "./transit.mjs";
// Single process per private directory. Terminate HTTPS at a reverse proxy.
import { createServer } from "node:http";
import { readFileSync, mkdirSync } from "node:fs";
import { join } from "node:path";
import { WebSocketServer } from "ws";
import { accountClass, office } from "./office-core.mjs";
import { checks } from "./node-office-verifier.mjs";
import { sendNodeOfficeFrame } from "./node-socket-output.mjs";
import { acquireWriterLease } from "./node-writer-lease.mjs";
import { openOfficeStorage } from "./node-office-storage.mjs";

process.umask(0o077);
const [settings, dir, port = "8787"] = process.argv.slice(2);
const env = JSON.parse(readFileSync(settings, "utf8"));
peerConfig(env);
if (
  !checks.pwaOrigins(env.PWA_ORIGIN).length ||
  !env.NODE_SIGNING_PKCS8 ||
  !env.ADMIN_TOKEN_HASH
)
  throw Error("Incomplete office bindings");
mkdirSync(dir, { recursive: true, mode: 0o700 });
// Reserve this directory before opening any mailbox or starting its alarm.
const writerLease = acquireWriterLease(
  join(dir, ".office-writer.sqlite"),
  "post-office directory",
);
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
const network = transitNetwork(env);
if (env.TRANSIT_NETWORK && !network) throw Error("Invalid transit network");
const configured = env.ACCOUNT_KEYS ? env.ACCOUNT_KEYS.split(",") : [];
const direct = directAccounts(env);
if (env.DIRECT_ACCOUNTS && !direct.length) throw Error("Invalid direct accounts");
if (!configured.length && !direct.length) throw Error("Invalid account list");
for (const id of [...configured,...direct.filter(id => !configured.includes(id)),...(network ? [network.id] : [])]) {
  if (!/^[a-f0-9]{64}$/.test(id) || accounts.has(id))
    throw Error("Invalid account list");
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
          storage.clearAlarm();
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
  const storage = openOfficeStorage(join(dir, id + ".sqlite"), schedule);
  const account = new Account(
    {
      storage,
      localTransitReady: networkId => accounts.get(networkId)?.transitConnected(networkId) === true,
      sendSocket: sendNodeOfficeFrame,
      getTags: (s) => sockets.get(s) ?? [],
      getWebSockets: (tag) =>
        [...sockets.keys()].filter((s) => !tag || sockets.get(s).includes(tag)),
      upgrade: (tags, catchup = []) => ({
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
          for (const hint of catchup) sendNodeOfficeFrame(socket, hint);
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
    const response = await office.fetch(request, env, checks);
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
    protocols.has("mt-mail-v2") ? "mt-mail-v2" : false,
});
server.on("upgrade", async (req, socket, head) => {
  socket.on("error", () => socket.destroy());
  try {
    if (!["/v1/wake", "/v1/events", "/v1/device-events"].includes(req.url) || req.method !== "GET")
      return socket.destroy();
    const answer = await office.fetch(
      new Request("http://localhost" + req.url, { headers: req.headers }),
      env,
      checks,
    );
    if (!answer.accept) return socket.destroy();
    ws.handleUpgrade(req, socket, head, answer.accept);
  } catch {
    socket.destroy();
  }
});
server.listen(Number(port), "127.0.0.1");
