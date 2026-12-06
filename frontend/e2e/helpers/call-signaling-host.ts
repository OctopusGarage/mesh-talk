import { spawn } from "node:child_process";
import { createInterface } from "node:readline";
import { once } from "node:events";

// The Rust fixture owns device keys, discovery, federation and credential issuance.
// Stdio substitutes the desktop's IPC/event bridge at the two browser boundaries.
export function openCallSignalingHost(
  binary: string,
  sites: { listener: string; credential: string; url?: string }[],
  memberPath = false,
) {
  const child = spawn(
    binary,
    [
      memberPath
        ? "node::account_group::tests::member_voice::browser_member_media_host"
        : "postoffice::federation::indexed::tests::call_fixture::browser_turn_signaling_host",
      "--exact",
      "--ignored",
      "--nocapture",
    ],
    {
      env: {
        ...process.env,
        MESH_TEST_GROUP_IPS:
          process.env.MESH_TALK_GROUP_MEDIA_IPS ??
          "127.0.0.1,127.0.0.1,127.0.0.1",
        MESH_TEST_TURN_SITES: JSON.stringify(
          sites.map((site) => ({
            url: site.url ?? `turn:${site.listener}:3478?transport=udp`,
            secret: site.credential,
          })),
        ),
      },
      stdio: ["pipe", "pipe", "inherit"],
    },
  );
  const exited = once(child, "exit");
  // A failed spawn also closes stdout and rejects the pending read.
  void exited.catch(() => {});
  child.stdin.on("error", () => {});
  const output = createInterface({ input: child.stdout })[
    Symbol.asyncIterator
  ]();
  async function read<T>(): Promise<T> {
    for (;;) {
      const { value, done } = await output.next();
      if (done)
        throw new Error("Rust call signaling host closed before replying");
      if (value.startsWith("mesh-call ")) return JSON.parse(value.slice(10));
    }
  }
  const ids = read<string[]>();
  let pending: Promise<unknown> = ids;
  function request<T>(message: object): Promise<T> {
    const next = pending.then(() => {
      child.stdin.write(JSON.stringify(message) + "\n");
      return read<T>();
    });
    pending = next;
    return next;
  }
  return {
    ids,
    native: (site: number, op: string, args: unknown) =>
      request<unknown>({ site, op, args }),
    createGroup: () => request<string>({ op: "create_group" }),
    member: (site: number, group: string, device: string) =>
      request<string | null>({ op: "member", site, group, device }),
    ice: (site: number) => request<RTCIceServer[]>({ op: "ice", site }),
    signal: (site: number, target: string, payload: string) =>
      request<{ from: string; payload: string }>({
        op: "signal",
        site,
        target,
        payload,
      }),
    async close() {
      child.stdin.end();
      const watchdog = setTimeout(() => child.kill("SIGKILL"), 5000);
      try {
        const [code] = await exited;
        if (code !== 0)
          throw new Error(`Rust call signaling host ended with status ${code}`);
      } finally {
        clearTimeout(watchdog);
      }
    },
  };
}
