// Isolate WebRTC media from the local HTTPS/WSS signaling fixture. Only the
// relay listener is routable from either LAN. No published Docker ports.
import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { randomUUID } from "node:crypto";
import { connect } from "node:net";
import { createInterface } from "node:readline";
import { fileURLToPath } from "node:url";
import {
  address,
  docker,
  installGateway,
} from "../../frontend/e2e/helpers/turn-network.ts";

// Carry TLS bytes for just the fixture port over docker exec. Never accept a
// destination from the container. Browser traffic cannot use this pipe for ICE.
function officePipe(client, port) {
  const program = `
    const sockets = new Map();
    let next = 0;
    const send = (id, data) => process.stdout.write(JSON.stringify([id, data]) + "\\n");
    require("node:net").createServer(socket => {
      const id = ++next;
      sockets.set(id, socket);
      socket.on("data", data => send(id, data.toString("base64")));
      socket.on("error", () => socket.destroy());
      socket.on("close", () => { sockets.delete(id); send(id, null); });
    }).listen(Number(process.argv[1]), "127.0.0.1", () => send(0, "ready"));
    require("node:readline").createInterface({input: process.stdin}).on("line", line => {
      const [id, data] = JSON.parse(line);
      const socket = sockets.get(id);
      if (data === null) socket?.destroy();
      else socket?.write(Buffer.from(data, "base64"));
    }).on("close", () => process.exit());
  `;
  const child = spawn(
    "docker",
    ["exec", "-i", client, "node", "-e", program, String(port)],
    { stdio: ["pipe", "pipe", "inherit"] },
  );
  const sockets = new Map();
  const send = (id, data) => {
    if (child.stdin.writable)
      child.stdin.write(JSON.stringify([id, data]) + "\n");
  };
  child.stdin.on("error", () => child.kill());
  const ready = Promise.withResolvers();
  const timeout = setTimeout(
    () => ready.reject(Error("Office pipe timeout")),
    15000,
  );
  child.on("error", ready.reject);
  child.once("close", () => {
    ready.reject(Error("Office pipe closed"));
    for (const socket of sockets.values()) socket.destroy();
  });
  createInterface({ input: child.stdout }).on("line", (line) => {
    const [id, data] = JSON.parse(line);
    if (id === 0) return ready.resolve();
    if (data === null) return sockets.get(id)?.destroy();
    if (!sockets.has(id)) {
      const socket = connect(port, "127.0.0.1");
      sockets.set(id, socket);
      socket.on("data", (bytes) => send(id, bytes.toString("base64")));
      socket.on("error", () => socket.destroy());
      socket.on("close", () => {
        sockets.delete(id);
        send(id, null);
      });
    }
    sockets.get(id).write(Buffer.from(data, "base64"));
  });
  return { child, ready: ready.promise.finally(() => clearTimeout(timeout)) };
}

export function dualNat(image) {
  const name = "mt-pwa-" + randomUUID().slice(0, 12);
  const networks = [],
    containers = [],
    clients = [],
    counters = [],
    pipes = [];
  const relay = name + "-turn";
  function network(id) {
    const key = name + "-" + id;
    docker("network", "create", "--internal", key);
    networks.push(key);
    return key;
  }
  function create(id, net, source) {
    docker(
      "create",
      "--pull=never",
      "--name",
      id,
      "--network",
      net,
      "--shm-size",
      "256m",
      "--entrypoint",
      "sleep",
      source,
      "infinity",
    );
    containers.push(id);
    docker("start", id);
  }
  let listener,
    paused = false;
  return {
    async open(port) {
      const transit = network("transit");
      create(
        relay,
        transit,
        process.env.MESH_TALK_TEST_TURN_IMAGE ?? "coturn/coturn:4.6.3",
      );
      listener = address(relay, transit);
      for (const id of ["a", "b"]) {
        const client = name + "-browser-" + id;
        const lan = network(id);
        create(
          client,
          lan,
          process.env.MESH_TALK_TEST_BROWSER_IMAGE ??
            "mcr.microsoft.com/playwright:v1.49.1-jammy",
        );
        counters.push(
          installGateway(
            image,
            client,
            lan,
            transit,
            listener,
            "udp",
            containers,
          ),
        );
        clients.push(client);
        const pipe = officePipe(client, port);
        pipes.push(pipe.child);
        await pipe.ready;
      }
    },
    launch(index) {
      return {
        executablePath: fileURLToPath(
          new URL(
            "../../frontend/e2e/helpers/docker-chromium.sh",
            import.meta.url,
          ),
        ),
        env: { ...process.env, MESH_TALK_TEST_BROWSER: clients[index] },
      };
    },
    start(secret) {
      docker(
        "exec",
        "-d",
        relay,
        "turnserver",
        "-n",
        "--no-cli",
        "--no-tls",
        "--no-tcp",
        "--no-tcp-relay",
        "--no-multicast-peers",
        "--fingerprint",
        "--realm=media.test",
        "--use-auth-secret",
        "--static-auth-secret=" + secret,
        "--listening-ip=" + listener,
        "--relay-ip=" + listener,
        "--denied-peer-ip=0.0.0.0-255.255.255.255",
        "--allowed-peer-ip=" + listener,
        "--relay-threads=1",
        "--log-file=stdout",
      );
      return "turn:" + listener + ":3478?transport=udp";
    },
    check(active) {
      const samples = counters.map((read) => read());
      assert.equal(new Set(samples.map((site) => site.outside)).size, 2);
      for (const site of samples) {
        assert.notEqual(site.inside, site.outside);
        for (const count of [site.translatedFlows, site.returnPackets])
          assert.ok(active ? count > 0 : count === 0);
      }
      console.log("PWA NAT counters", JSON.stringify(samples));
    },
    block(value) {
      docker(value ? "pause" : "unpause", relay);
      paused = value;
    },
    close() {
      for (const pipe of pipes) pipe.stdin.end();
      try {
        if (paused) this.block(false);
      } finally {
        try {
          if (containers.length) docker("rm", "-f", ...containers);
        } finally {
          if (networks.length) docker("network", "rm", ...networks);
        }
      }
    },
  };
}
