import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openVoiceFanout } from "./fanout";
import type { TrackControl } from "./trackPacket";

type Message<Op extends TrackControl["op"]> = Extract<TrackControl, { op: Op }>;
type Media = {
  owner: string;
  group: string;
  meeting: string;
  stream: string;
  handle: string;
  sequence: number;
  bytes: number[];
};

const f = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  audio: vi.fn(),
  createKey: vi.fn(),
  wrap: vi.fn(),
  importKey: vi.fn(),
  seal: vi.fn(),
  open: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: f.invoke }));
vi.mock("@tauri-apps/api/event", () => ({ listen: f.listen }));
vi.mock("./audioCodec", () => ({ openGroupAudio: f.audio }));
vi.mock("./distribution", async (original) => ({
  ...(await original<typeof import("./distribution")>()),
  createVoiceKey: f.createKey,
  createVoiceExchange: async () => ({ publicKey: "receiver" }),
  wrapVoiceKey: f.wrap,
  importVoiceKey: f.importKey,
  sealVoiceFrame: f.seal,
  openVoiceFrame: f.open,
}));

const scope = { owner: "owner", group: "group", meeting: "meeting" };
const self = "self";
let hosts: string[];
let status: {
  unrestricted: boolean;
  power_ok: boolean;
  forwarding: boolean;
  congested: boolean;
};
let capture: (frame: Uint8Array) => void;
let receive: (event: { payload: Media }) => void;
const unlisten = vi.fn();
const codec = { play: vi.fn(), remove: vi.fn(), close: vi.fn() };
const frame = Uint8Array.of(5, 9);
const active: Awaited<ReturnType<typeof openVoiceFanout>>[] = [];

const tick = (ms = 180) => vi.advanceTimersByTimeAsync(ms);
const calls = (op: string) =>
  f.invoke.mock.calls
    .filter(([name]) => name === "group_voice_fanout_" + op)
    .map(([, args]) => args);
const tickets = (devices: string[], prefix: string) =>
  Object.fromEntries(devices.map((id) => [id, prefix + ":" + id]));

beforeEach(() => {
  vi.resetAllMocks();
  vi.useFakeTimers({
    toFake: [
      "setTimeout",
      "clearTimeout",
      "setInterval",
      "clearInterval",
      "performance",
    ],
  });
  hosts = ["office", self];
  status = {
    unrestricted: true,
    power_ok: true,
    forwarding: false,
    congested: false,
  };
  f.audio.mockImplementation(async (_mic, callback) => {
    capture = callback;
    return codec;
  });
  f.listen.mockImplementation(async (_event, callback) => {
    receive = callback;
    return unlisten;
  });
  f.wrap.mockResolvedValue({
    senderKey: "sender",
    wrappedKey: "wrapped",
    publicKey: "public",
  });
  f.createKey.mockResolvedValue({
    key: { key: "publisher" },
    publicKey: "public",
  });
  f.importKey.mockResolvedValue("receiver");
  f.seal.mockResolvedValue(frame);
  f.open.mockResolvedValue(frame);
  f.invoke.mockImplementation(async (command, args) => {
    switch (command) {
      case "group_voice_fanout_status":
        return status;
      case "group_voice_fanout_candidates":
        return [...hosts];
      case "group_voice_fanout_open":
        return {
          publisher: "publisher:" + args.host,
          subscribers: tickets(args.subscribers, args.host),
        };
      case "group_voice_fanout_connect":
        return "handle:" + args.ticket;
      default:
        return undefined;
    }
  });
});

afterEach(() => {
  for (const call of active.splice(0)) call.close();
  vi.useRealTimers();
});

async function room() {
  const send = vi
    .fn<(id: string, packet: TrackControl) => Promise<void>>()
    .mockResolvedValue(undefined);
  const connected = vi.fn();
  const relay = vi.fn();
  const call = await openVoiceFanout(
    scope,
    self,
    {} as MediaStream,
    send,
    connected,
    relay,
  );
  active.push(call);
  function packet<Op extends TrackControl["op"]>(id: string, op: Op) {
    return send.mock.calls
      .slice()
      .reverse()
      .find(([device, m]) => device === id && m.op === op)?.[1] as
      Message<Op> | undefined;
  }
  return { call, send, connected, packet, relay };
}

function want(hosts: string[] = []): Message<"want"> {
  return { op: "want", receiverKey: "receiver", hosts };
}

function offer(from: string, generation = 1): Message<"receive"> {
  return {
    op: "receive",
    stream: from + ".stream" + generation,
    generation,
    ticket: from + ":" + generation,
    senderKey: "sender",
    wrappedKey: "wrapped",
    publicKey: "public",
  };
}

function media(
  m: Message<"receive">,
  sequence: number,
  override: Partial<Media> = {},
) {
  receive({
    payload: {
      ...scope,
      stream: m.stream,
      handle: "handle:" + m.ticket,
      sequence,
      bytes: [5, 9],
      ...override,
    },
  });
}

describe("shared group voice publication", () => {
  it("publishes one sealed frame, reuses tickets and retires keys after membership changes", async () => {
    const { call, packet } = await room();
    capture(frame);
    call.sync([self, "a", "b"]);
    expect(packet("a", "want")).toEqual(want(["office"]));
    await call.control("unknown", want());
    await call.control("a", want());
    await call.control("b", want());
    await tick();
    const first = packet("a", "receive")!;
    expect(first.generation).toBe(1);
    expect(calls("open")).toEqual([
      expect.objectContaining({
        ...scope,
        subscribers: ["a", "b"],
        host: "office",
      }),
    ]);
    capture(frame);
    await tick(0);
    expect(calls("send")).toEqual([
      {
        ...scope,
        sequence: 0,
        handle: "handle:publisher:office",
        bytes: [5, 9],
      },
    ]);
    await call.control("a", want());
    expect(packet("a", "receive")).toEqual(first);
    await call.control("a", {
      op: "want",
      receiverKey: "receiver",
      hosts: [],
      retry: true,
      degraded: true,
    });
    expect(calls("open")).toHaveLength(1);

    call.sync(["a"]);
    capture(frame);
    expect(calls("close")).toContainEqual({ ...scope, stream: first.stream });
    await tick();
    expect(packet("a", "receive")!.generation).toBe(2);
    expect(calls("open").slice(-1)[0].subscribers).toEqual(["a"]);
    expect(calls("send")).toHaveLength(1);
    call.close();
    call.close();
    expect(codec.close).toHaveBeenCalledTimes(1);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("creates a branch through its delegate and moves a degraded listener to its dormant root ticket", async () => {
    const { call, packet, send } = await room();
    send.mockImplementation(async (id, m) => {
      if (m.op !== "allocate") return;
      expect(m.upstream).toBe("office:" + id);
      await call.control(id, {
        op: "allocated",
        stream: m.stream,
        publisher: "branch-publisher",
        subscribers: tickets(m.devices, m.host),
      });
    });
    call.sync(["a", "b"]);
    await call.control("a", want(["remote"]));
    await call.control("b", want(["remote"]));
    await tick();
    const branch = packet("b", "receive")!;
    expect(branch.ticket).toBe("remote:b");
    expect(calls("connect")).toHaveLength(1);
    await call.control("b", {
      op: "want",
      receiverKey: "receiver",
      hosts: ["office", "remote"],
      retry: true,
      degraded: true,
      generation: branch.generation,
    });
    const replacement = packet("b", "receive")!;
    expect(replacement).toMatchObject({
      stream: branch.stream,
      ticket: "office:b",
      generation: branch.generation + 1,
    });
    await call.control("b", {
      op: "want",
      receiverKey: "receiver",
      hosts: ["office"],
      retry: true,
      generation: branch.generation,
    });
    expect(packet("b", "receive")).toEqual(replacement);
    call.close();
    expect(packet("a", "release")).toEqual({
      op: "release",
      stream: branch.stream,
    });
  });

  it("backs off after a local relay fails and falls back to the listener's consenting relay", async () => {
    const { call, packet, send } = await room();
    f.invoke.mockImplementationOnce(async () => {
      throw Error("offline");
    });
    send.mockImplementation(async (id, m) => {
      if (m.op === "allocate") {
        await call.control(id, {
          op: "allocated",
          stream: m.stream,
          publisher: "fallback",
          subscribers: tickets(m.devices, m.host),
        });
      }
    });
    call.sync(["a"]);
    await call.control("a", want(["remote"]));
    await tick();
    expect(packet("a", "receive")).toBeUndefined();
    await tick(600);
    expect(packet("a", "receive")).toMatchObject({ ticket: "remote:a" });
    expect(calls("connect").slice(-1)[0]).toMatchObject({
      ticket: "fallback",
      mode: "publish",
    });
  });

  it("keeps root playback when branch allocation is declined and retries after the cooling interval", async () => {
    const { call, packet, send } = await room();
    send.mockImplementation(async (id, m) => {
      if (m.op === "allocate")
        await call.control(id, { op: "unavailable", stream: m.stream });
    });
    call.sync(["a", "b"]);
    await call.control("a", want(["remote"]));
    await call.control("b", want(["remote"]));
    await tick();
    expect(packet("a", "receive")).toMatchObject({
      ticket: "office:a",
      generation: 1,
    });
    await tick(12680);
    expect(packet("a", "receive")).toMatchObject({
      ticket: "office:a",
      generation: 2,
    });
  });

  it("retires the previous handle after overlap and drops sealed work that finishes after close", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b"]);
    await call.control("a", want());
    await tick();
    const original = packet("a", "receive")!;
    await call.control("b", want());
    await tick();
    expect(packet("a", "receive")!.stream).not.toBe(original.stream);
    capture(frame);
    await tick(0);
    expect(calls("send")).toHaveLength(2);
    await tick(3000);
    expect(calls("close")).toContainEqual({
      ...scope,
      stream: original.stream,
    });
    let finish!: (bytes: Uint8Array) => void;
    f.seal.mockReturnValue(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    for (let i = 0; i < 7; i++) capture(frame);
    expect(f.seal).toHaveBeenCalledTimes(8);
    call.close();
    finish(frame);
    await tick(0);
    expect(calls("send")).toHaveLength(2);
  });
});

describe("shared group voice receive and relay lifecycle", () => {
  it("allows a replacement only after its first authenticated frame and ignores stale or foreign events", async () => {
    const { call, connected } = await room();
    call.sync(["a"]);
    const old = offer("a");
    const next = offer("a", 2);
    await call.control("a", old);
    media(old, 1, { group: "foreign" });
    media(old, 1, { handle: "wrong" });
    media(old, 1);
    await tick(0);
    expect(connected).toHaveBeenCalledExactlyOnceWith(true);
    expect(codec.play).toHaveBeenCalledExactlyOnceWith("a", 1, frame);
    await call.control("a", next);
    await call.control("a", old);
    f.open.mockRejectedValueOnce(Error("bad signature"));
    media(next, 2);
    media(old, 3);
    await tick(0);
    expect(codec.play).toHaveBeenLastCalledWith("a", 3, frame);
    expect(calls("disconnect")).toHaveLength(0);
    media(next, 4);
    await tick(0);
    expect(calls("disconnect")).toContainEqual({
      ...scope,
      handle: "handle:a:1",
    });
    media(old, 5);
    await tick(0);
    expect(codec.play).toHaveBeenLastCalledWith("a", 4, frame);
    call.sync([]);
    expect(codec.remove).toHaveBeenCalledWith("a");
    expect(connected).toHaveBeenLastCalledWith(false);
  });

  it("requests subscriber repair after sustained loss and refreshes stale routes when new candidates appear", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b"]);
    const m = offer("a");
    await call.control("a", m);
    media(m, 1);
    await tick(3200);
    media(m, 100);
    await tick(0);
    expect(packet("a", "want")).toMatchObject({
      retry: true,
      generation: 1,
      degraded: true,
    });
    await tick(7500);
    expect(packet("a", "want")).toMatchObject({ retry: true, generation: 1 });
    hosts = ["new-office"];
    await tick(12500);
    expect(packet("b", "want")).toEqual(want(["new-office"]));
  });

  it("disconnects late or superseded bindings, and retries after an import failure", async () => {
    const { call, packet } = await room();
    call.sync(["a"]);
    f.importKey.mockRejectedValueOnce(Error("invalid key"));
    await call.control("a", offer("a"));
    expect(packet("a", "want")).toMatchObject({ retry: true, generation: 1 });
    await call.control("a", offer("a", 2));
    await call.control("a", offer("a", 3));
    expect(calls("disconnect")).toContainEqual({
      ...scope,
      handle: "handle:a:2",
    });
    let complete!: (handle: string) => void;
    f.invoke.mockReturnValueOnce(
      new Promise((resolve) => {
        complete = resolve;
      }),
    );
    const late = call.control("a", offer("a", 4));
    await tick(0);
    call.close();
    complete("late");
    await late;
    expect(calls("disconnect")).toContainEqual({ ...scope, handle: "late" });
  });

  it("samples only with peers, gates automatic offers and reports only recent local sends", async () => {
    const { call, packet, relay } = await room();
    call.setSharing("auto");
    await tick(5000);
    expect(calls("status")).toHaveLength(0);
    status.unrestricted = false;
    call.sync(["a", "b"]);
    await tick(7500);
    expect(packet("a", "want")?.hosts).toEqual(["office"]);
    status.unrestricted = true;
    await tick(5000);
    expect(packet("a", "want")?.hosts).toEqual(["office"]);
    await tick(2500);
    expect(packet("a", "want")?.hosts).toEqual(["office", self]);
    expect(relay).toHaveBeenLastCalledWith(true, false);
    await call.control("a", {
      op: "allocate",
      stream: "a.local",
      host: self,
      devices: ["b"],
    });
    await call.control("a", {
      op: "allocate",
      stream: "a.remote",
      host: "office",
      devices: ["b"],
    });
    status.forwarding = true;
    await tick(2500);
    expect(relay).toHaveBeenLastCalledWith(true, true);
    status.power_ok = false;
    await tick(2500);
    expect(relay).toHaveBeenLastCalledWith(false, false);
    expect(calls("close").map((c) => c.stream)).toEqual(["a.local"]);
    expect(packet("b", "want")?.hosts).toEqual(["office"]);
    call.sync([]);
    const count = calls("status").length;
    await tick(10000);
    expect(calls("status")).toHaveLength(count);
  });

  it("keeps a working office track when a fallback member becomes available", async () => {
    const { call, packet, send } = await room();
    call.sync(["a"]);
    await call.control("a", want(["office"]));
    await tick();
    expect(calls("open")).toHaveLength(1);
    const first = packet("a", "receive")!;
    await call.control("a", want(["office", "a"]));
    await tick();
    expect(calls("open")).toHaveLength(1);
    expect(packet("a", "receive")).toEqual(first);
    expect(f.wrap).toHaveBeenCalledOnce();

    // A new listener key takes precedence even when only the fallback changes.
    send.mockClear();
    await call.control("a", { ...want(["office"]), receiverKey: "rejoined" });
    expect(packet("a", "receive")).toBeUndefined();
    await tick();
    expect(f.wrap).toHaveBeenLastCalledWith(
      expect.anything(),
      expect.any(String),
      "a",
      "rejoined",
    );
    expect(packet("a", "receive")!.stream).not.toBe(first.stream);
  });

  it("limits automatic upload reservations while allowing a speaker to replace its track", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b", "c", "d", "e", "f", "g"]);
    call.setSharing("auto");
    await tick(5000);
    const allocate = (source: string, stream: string, devices: string[]) =>
      call.control(source, { op: "allocate", host: self, devices, stream });
    await allocate("a", "a.first", ["b", "c", "d", "e", "f", "g"]);
    await allocate("a", "a.replacement", ["b", "c", "d", "e", "f", "g"]);
    expect(calls("open")).toHaveLength(2);
    await allocate("b", "b.over", ["c", "d", "e"]);
    expect(packet("b", "unavailable")).toMatchObject({ stream: "b.over" });
    await allocate("b", "b.within", ["c", "d", self]);
    expect(calls("open")).toHaveLength(3);
  });

  it("backs off on congestion, recovers slowly and fails closed on IPC errors", async () => {
    const { call, packet } = await room();
    call.sync(["a"]);
    call.setSharing("auto");
    await tick(5000);
    expect(packet("a", "want")?.hosts).toContain(self);
    status.congested = true;
    await tick(2500);
    status.congested = false;
    await tick(22500);
    expect(packet("a", "want")?.hosts).not.toContain(self);
    await tick(2500);
    expect(packet("a", "want")?.hosts).toContain(self);
    f.invoke.mockRejectedValueOnce(Error("retired"));
    await tick(2500);
    expect(packet("a", "want")?.hosts).not.toContain(self);
  });

  it("ignores pending observations after withdrawal and does not stack requests", async () => {
    const { call, packet } = await room();
    call.sync(["a"]);
    let finish!: (v: typeof status) => void;
    f.invoke.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    call.setSharing("auto");
    await tick(10000);
    expect(calls("status")).toHaveLength(1);
    call.setSharing("off");
    finish(status);
    await tick(10000);
    expect(calls("status")).toHaveLength(1);
    expect(packet("a", "want")?.hosts).not.toContain(self);
  });

  it("requires consent for a member relay and releases pending grants across withdrawal", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b"]);
    const allocation: Message<"allocate"> = {
      op: "allocate",
      stream: "a.first",
      host: self,
      devices: ["b"],
    };
    await call.control("a", allocation);
    expect(packet("a", "unavailable")).toEqual({
      op: "unavailable",
      stream: allocation.stream,
    });
    call.setSharing("always");
    expect(packet("a", "want")).toEqual(want(["office", self]));
    await call.control("a", { ...allocation, devices: ["outsider"] });
    expect(calls("open")).toHaveLength(0);
    await call.control("a", allocation);
    expect(packet("a", "allocated")).toMatchObject({
      subscribers: { b: "self:b" },
    });
    await call.control("a", allocation);
    expect(calls("open")).toHaveLength(1);
    await call.control("a", { op: "release", stream: allocation.stream });
    expect(calls("close")).toContainEqual({
      ...scope,
      stream: allocation.stream,
    });
    await call.control("a", { ...allocation, stream: "a.second" });
    let complete!: (g: object) => void;
    f.invoke.mockReturnValueOnce(
      new Promise((resolve) => {
        complete = resolve;
      }),
    );
    const late = call.control("a", { ...allocation, stream: "a.late" });
    call.setSharing("off");
    complete({ publisher: "late", subscribers: {} });
    await late;
    expect(calls("close").map((e) => e.stream)).toEqual([
      "a.first",
      "a.second",
      "a.late",
      "a.late",
    ]);
  });

  it("closes the codec when registration fails and tolerates unavailable discovery", async () => {
    f.listen.mockRejectedValueOnce(Error("listen failed"));
    await expect(room()).rejects.toThrow("listen failed");
    expect(codec.close).toHaveBeenCalledTimes(1);
    f.invoke.mockRejectedValueOnce(Error("discovery failed"));
    const { call, packet } = await room();
    call.sync(["a"]);
    expect(packet("a", "want")).toEqual(want());
    await call.control("a", want());
    await tick();
    expect(calls("open")).toHaveLength(0);
  });
});

it("coalesces roster changes during an in-flight bind and never publishes a removed member's key", async () => {
  const { call, packet } = await room();
  let finish!: (handle: string) => void;
  const bind = new Promise<string>((resolve) => {
    finish = resolve;
  });
  const native = f.invoke.getMockImplementation()!;
  f.invoke.mockImplementation((cmd, args) =>
    cmd === "group_voice_fanout_connect" && calls("connect").length === 1
      ? bind
      : native(cmd, args),
  );
  call.sync(["a", "b"]);
  await call.control("a", want());
  await tick();
  expect(calls("connect")).toHaveLength(1);
  call.sync(["b"]);
  await call.control("b", want());
  await tick();
  expect(calls("connect")).toHaveLength(1);
  finish("obsolete");
  await tick();
  expect(calls("disconnect")).toContainEqual({ ...scope, handle: "obsolete" });
  expect(packet("a", "receive")).toBeUndefined();
  expect(packet("b", "receive")).toMatchObject({ ticket: "office:b" });
});

it("retires temporary bindings when a queued frame finishes after its source leaves", async () => {
  const { call, connected } = await room();
  call.sync(["a", "b"]);
  const playing = offer("a");
  const switching = offer("b");
  await call.control("a", playing);
  await tick(250);
  media(playing, 1);
  await tick(0);
  await call.control("b", switching);
  let finish!: (bytes: Uint8Array) => void;
  f.open.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  media(switching, 2);
  call.sync(["a"]);
  expect(calls("disconnect")).toContainEqual({
    ...scope,
    handle: "handle:b:1",
  });
  finish(frame);
  await tick(0);
  expect(codec.play).toHaveBeenCalledExactlyOnceWith("a", 1, frame);
  expect(connected).toHaveBeenLastCalledWith(true);
});

it("answers failed remote grants and releases open streams when the publisher leaves", async () => {
  const { call, packet } = await room();
  call.sync(["a", "b"]);
  call.setSharing("always");
  call.setSharing("always");
  const allocation: Message<"allocate"> = {
    op: "allocate",
    stream: "a.stream",
    host: self,
    devices: ["b"],
  };
  await call.control("a", { ...allocation, stream: "b.forbidden" });
  expect(calls("open")).toHaveLength(0);
  f.invoke.mockRejectedValueOnce(Error("relay rejected"));
  await call.control("a", allocation);
  expect(packet("a", "unavailable")).toEqual({
    op: "unavailable",
    stream: allocation.stream,
  });
  await call.control("a", allocation);
  call.sync(["b"]);
  expect(calls("close")).toEqual(
    Array(2).fill({ ...scope, stream: allocation.stream }),
  );
});

it("uses the ingress delegate once and retires that lease when its provisional stream closes", async () => {
  hosts = [];
  const { call, packet, send } = await room();
  let resolve!: () => void;
  send.mockImplementation(async (id, m) => {
    if (m.op === "allocate")
      resolve = () => {
        void call.control(id, {
          op: "allocated",
          stream: m.stream,
          publisher: "root",
          subscribers: tickets(m.devices, m.host),
        });
      };
  });
  call.sync(["a", "b"]);
  await call.control("a", want(["remote"]));
  await call.control("b", want(["remote"]));
  await tick();
  expect(
    send.mock.calls.filter(([, m]) => m.op === "allocate").map(([id]) => id),
  ).toEqual(["a"]);
  resolve();
  await tick(0);
  expect(packet("b", "receive")).toMatchObject({ ticket: "remote:b" });
  await call.control("b", {
    op: "want",
    receiverKey: "receiver",
    hosts: ["remote"],
    retry: true,
    generation: 1,
  });
  await tick();
  call.close();
  expect(packet("a", "release")).toEqual({
    op: "release",
    stream: packet("a", "allocate")!.stream,
  });
});

it("refreshes an old publication even when no more listeners have joined", async () => {
  const { call, packet } = await room();
  call.sync(["a"]);
  await call.control("a", want());
  await tick();
  const initial = packet("a", "receive");
  await tick(20 * 60 * 1000 + 3000);
  expect(packet("a", "receive")).toMatchObject({ generation: 2 });
  expect(packet("a", "receive")!.stream).not.toBe(initial!.stream);
});

it("releases a root allocated after key setup was invalidated by closing", async () => {
  const { call, packet, send } = await room();
  hosts = [];
  let respond!: () => void;
  send.mockImplementation(async (id, m) => {
    if (m.op === "allocate")
      respond = () => {
        void call.control(id, { op: "unavailable", stream: m.stream });
      };
  });
  // Drop the local candidates before the publisher plans a route.
  call.sync(["a"]);
  await tick(22500);
  await call.control("a", want(["remote"]));
  await tick();
  const remote = packet("a", "allocate")!;
  expect(remote).toMatchObject({ host: "remote" });
  call.close();
  respond();
  await tick(0);
  expect(packet("a", "release")).toEqual({
    op: "release",
    stream: remote.stream,
  });
  expect(packet("a", "receive")).toBeUndefined();
});

it("backs off after a failed remote allocation signal and does not keep a failed route forever", async () => {
  hosts = [];
  const { call, packet, send } = await room();
  send.mockImplementation(async (id, m) => {
    if (m.op === "allocate") {
      if (m.host === "first") throw Error("no route to delegate");
      await call.control(id, {
        op: "allocated",
        stream: m.stream,
        publisher: "backup",
        subscribers: tickets(m.devices, m.host),
      });
    }
  });
  call.sync(["a"]);
  await call.control("a", want(["first", "second"]));
  await tick(780);
  expect(packet("a", "receive")).toMatchObject({ ticket: "second:a" });
  await tick(12000);
  expect(
    send.mock.calls.filter(([, m]) => m.op === "allocate" && m.host === "first")
      .length,
  ).toBeGreaterThan(1);
  expect(calls("connect").slice(-1)[0]).toMatchObject({ ticket: "backup" });
});

it("isolates invalid listener points and replaces cached wraps on rejoin", async () => {
  const { call, packet, send } = await room();
  call.sync(["a", "b"]);
  const request = (receiverKey: string): Message<"want"> => ({
    op: "want",
    hosts: [],
    receiverKey,
  });
  f.wrap.mockRejectedValueOnce(Error("invalid point"));
  await call.control("a", request("bad"));
  await call.control("b", request("first"));
  await tick();
  expect(packet("a", "receive")).toBeUndefined();
  expect(calls("open")[0].subscribers).toEqual(["b"]);
  const first = packet("b", "receive")!;
  expect(first).not.toHaveProperty("secret");
  await call.control("b", request("first"));
  expect(f.wrap).toHaveBeenCalledTimes(2);
  send.mockClear();
  await call.control("b", request("second"));
  expect(packet("b", "receive")).toBeUndefined();
  await tick();
  expect(f.wrap).toHaveBeenLastCalledWith(
    expect.anything(),
    expect.any(String),
    "b",
    "second",
  );
  expect(packet("b", "receive")!.stream).not.toBe(first.stream);
  await call.control("a", request("valid"));
  await tick();
  expect(packet("a", "receive")).toBeDefined();
});

it("discards a late wrap before allocating any stream after removal", async () => {
  const { call, packet } = await room();
  let finish!: () => void;
  f.wrap.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = () => resolve({ wrappedKey: "stale" });
    }),
  );
  call.sync(["a"]);
  await call.control("a", want());
  await tick();
  expect(f.wrap).toHaveBeenCalledOnce();
  call.sync([]);
  finish();
  await tick();
  expect(calls("open")).toEqual([]);
  expect(packet("a", "receive")).toBeUndefined();
});

it("keeps the old listener out of a new publication with real WebCrypto", async () => {
  vi.useRealTimers();
  const crypto =
    await vi.importActual<typeof import("./distribution")>("./distribution");
  f.createKey.mockImplementation(crypto.createVoiceKey);
  f.wrap.mockImplementation(crypto.wrapVoiceKey);
  f.seal.mockImplementation(crypto.sealVoiceFrame);
  const a = await crypto.createVoiceExchange(),
    b = await crypto.createVoiceExchange();
  const { call, packet } = await room();
  call.sync(["a", "b"]);
  for (const [id, key] of [
    ["a", a],
    ["b", b],
  ] as const)
    await call.control(id, {
      op: "want",
      hosts: [],
      receiverKey: key.publicKey,
    });
  await vi.waitFor(() => expect(packet("b", "receive")).toBeDefined());
  const before = packet("b", "receive")!;
  const context = (stream: string) =>
    JSON.stringify([scope.group, scope.meeting, stream]);
  const old = await crypto.importVoiceKey(
    b,
    context(before.stream),
    "b",
    before,
  );
  call.sync(["a"]);
  capture(frame);
  await vi.waitFor(() => expect(packet("a", "receive")!.generation).toBe(2));
  expect(calls("send")).toHaveLength(0);
  const after = packet("a", "receive")!;
  const current = await crypto.importVoiceKey(
    a,
    context(after.stream),
    "a",
    after,
  );
  await expect(
    crypto.importVoiceKey(b, context(after.stream), "a", after),
  ).rejects.toThrow();
  capture(frame);
  await vi.waitFor(() => expect(calls("send")).toHaveLength(1));
  const { sequence, bytes } = calls("send")[0];
  const open = (aes: CryptoKey) =>
    crypto.openVoiceFrame(
      { ...current, aes },
      context(after.stream),
      sequence,
      Uint8Array.from(bytes),
    );
  await expect(open(old.aes)).rejects.toThrow();
  expect(new Uint8Array(await open(current.aes))).toEqual(frame);
});

describe("shared upload pressure in eight-device calls", () => {
  const hints = () =>
    f.invoke.mock.calls
      .filter(([name]) => name === "report_call_pressure")
      .map(([, args]) => args.uploadKib);
  it("accepts only current listener generations and releases on removal or close", async () => {
    const { call, packet } = await room();
    const listeners = ["a", "b", "c", "d", "e", "f", "g"];
    call.sync([self, ...listeners]);
    for (const id of listeners) await call.control(id, want());
    await tick();
    const degraded = (
      id: string,
      generation = packet(id, "receive")!.generation,
    ) =>
      call.control(id, { ...want(), retry: true, degraded: true, generation });
    await degraded("stranger", 1);
    await degraded("a", 0);
    await degraded("a", 1000);
    expect(hints()).toEqual([]);
    await degraded("a");
    await tick(3100);
    for (const id of listeners) await degraded(id);
    expect(hints()).toEqual([128, 64]);
    expect(calls("open")).toHaveLength(1);
    call.sync([self, "a"]);
    await tick();
    expect(hints().pop()).toBeUndefined();
    await degraded("a");
    call.close();
    await tick(20000);
    expect(hints().slice(-2)).toEqual([128, undefined]);
  });

  it("uses temporary local congestion only while forwarding a track", async () => {
    const { call } = await room();
    call.sync(["a", "b"]);
    call.setSharing("auto");
    await tick(5000);
    await call.control("a", {
      op: "allocate",
      host: self,
      stream: "a.local",
      devices: ["b"],
    });
    status.congested = true;
    await tick(2500);
    expect(hints()).toEqual([64]);
    expect(calls("close").map((c) => c.stream)).toContain("a.local");
    await tick(10000);
    expect(hints()).toEqual([64, undefined]);
    call.close();
  });

  it("does not renew pressure on replay, and responds to a saturated local capture queue", async () => {
    const { call, packet } = await room();
    call.sync([self, "a"]);
    await call.control("a", want());
    await tick();
    const degraded = {
      ...want(),
      retry: true as const,
      degraded: true as const,
      generation: packet("a", "receive")!.generation,
    };
    await call.control("a", degraded);
    await tick(6000);
    await call.control("a", degraded);
    await tick(4100);
    expect(hints().pop()).toBeUndefined();
    expect(hints()).toContain(128);
    for (let i = 0; i < 10; i++) capture(frame);
    await tick(0);
    expect(hints().pop()).toEqual(64);
    await tick(7500);
    expect(hints().pop()).toBeUndefined();
  });
});
