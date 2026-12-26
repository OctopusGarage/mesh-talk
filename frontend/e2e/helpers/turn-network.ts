import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";

export const docker = (...args: string[]) =>
  execFileSync("docker", args, { encoding: "utf8", timeout: 60_000 }).trim();

export const address = (container: string, network: string) =>
  docker(
    "inspect",
    "-f",
    `{{(index .NetworkSettings.Networks "${network}").IPAddress}}`,
    container,
  );

// A browser has only its own LAN interface. Give it a route to one TURN
// listener through a test gateway. Neither browser gets NET_ADMIN.
export function installGateway(
  image: string,
  client: string,
  lan: string,
  transit: string,
  listener: string,
  protocol: string,
  containers: string[],
) {
  const gateway = client + "-gateway";
  docker(
    "create",
    "--pull=never",
    "--name",
    gateway,
    "--network",
    lan,
    "--cap-add=NET_ADMIN",
    "--sysctl",
    "net.ipv4.ip_forward=1",
    "--entrypoint",
    "sleep",
    image,
    "infinity",
  );
  containers.push(gateway);
  docker("start", gateway);
  docker("network", "connect", transit, gateway);
  const inside = address(client, lan);
  const outside = address(gateway, transit);
  const rule = (...args: string[]) =>
    docker("exec", gateway, "iptables", ...args);
  const outbound = [
    "-s",
    inside,
    "-d",
    listener,
    "-p",
    protocol,
    "--dport",
    "3478",
  ];
  rule("-P", "FORWARD", "DROP");
  rule("-A", "FORWARD", ...outbound, "-j", "ACCEPT");
  rule(
    "-A",
    "FORWARD",
    "-s",
    listener,
    "-d",
    inside,
    "-p",
    protocol,
    "--sport",
    "3478",
    "-m",
    "conntrack",
    "--ctstate",
    "ESTABLISHED",
    "-j",
    "ACCEPT",
  );
  rule(
    "-t",
    "nat",
    "-A",
    "POSTROUTING",
    ...outbound,
    "-j",
    "SNAT",
    "--to-source",
    outside,
  );
  // Internal Docker bridges can drop off-subnet destinations before the
  // gateway sees them, even with a /32 route. Keep that first hop on the
  // LAN and restore the TURN destination before the FORWARD/SNAT checks.
  const local = address(gateway, lan);
  rule(
    "-t",
    "nat",
    "-A",
    "PREROUTING",
    "-s",
    inside,
    "-d",
    local,
    "-p",
    protocol,
    "--dport",
    "3478",
    "-j",
    "DNAT",
    "--to-destination",
    listener,
  );
  docker(
    "run",
    "--rm",
    "--pull=never",
    "--network",
    "container:" + client,
    "--cap-add=NET_ADMIN",
    "--entrypoint",
    "sh",
    image,
    "-ec",
    'ip route add "$1/32" via "$2"\n' +
      'iptables -t nat -A OUTPUT -d "$1" -p "$3" --dport 3478 -j DNAT --to-destination "$2"',
    "turn-route",
    listener,
    local,
    protocol,
  );
  // Docker may prepend its own DNS rules. Match the actual test flow
  // rather than assuming stable positions in either chain.
  function packets(
    table: string,
    chain: string,
    target: string,
    src: string,
    dst: string,
  ) {
    const rows = rule("-t", table, "-nvxL", chain)
      .split("\n")
      .map((line) => line.trim().split(/\s+/))
      .filter(
        (fields) =>
          fields[2] === target && fields[7] === src && fields[8] === dst,
      );
    assert.equal(rows.length, 1);
    if (target === "SNAT") assert.ok(rows[0].includes("to:" + outside));
    assert.match(rows[0][0], /^\d+$/);
    return Number(rows[0][0]);
  }
  return () => ({
    inside,
    outside,
    listener,
    protocol,
    translatedFlows: packets("nat", "POSTROUTING", "SNAT", inside, listener),
    returnPackets: packets("filter", "FORWARD", "ACCEPT", listener, inside),
  });
}
