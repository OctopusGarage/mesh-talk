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
let capture: (frame: Uint8Array, raw?: Float32Array<ArrayBuffer>) => void;
let receive: (event: { payload: Media }) => void;
const unlisten = vi.fn();
const codec = { play: vi.fn(), remove: vi.fn(), close: vi.fn() };
const frame = Uint8Array.of(5, 9);
const pcmuFrame = new Uint8Array(160);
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
  f.open.mockResolvedValue(pcmuFrame);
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

async function room(track = { enabled: true }) {
  const send = vi
    .fn<(id: string, packet: TrackControl) => Promise<void>>()
    .mockResolvedValue(undefined);
  const connected = vi.fn();
  const relay = vi.fn();
  const call = await openVoiceFanout(
    scope,
    self,
    { getAudioTracks: () => [track] } as MediaStream,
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
    expect(codec.play).toHaveBeenCalledExactlyOnceWith("a", 1, pcmuFrame);
    await call.control("a", next);
    await call.control("a", old);
    f.open.mockRejectedValueOnce(Error("bad signature"));
    media(next, 2);
    media(old, 3);
    await tick(0);
    expect(codec.play).toHaveBeenLastCalledWith("a", 3, pcmuFrame);
    expect(calls("disconnect")).toHaveLength(0);
    media(next, 4);
    await tick(0);
    expect(calls("disconnect")).toContainEqual({
      ...scope,
      handle: "handle:a:1",
    });
    media(old, 5);
    await tick(0);
    expect(codec.play).toHaveBeenLastCalledWith("a", 4, pcmuFrame);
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
  expect(codec.play).toHaveBeenCalledExactlyOnceWith("a", 1, pcmuFrame);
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

describe("distributed Opus negotiation", () => {
  const capable = { ...want(), opus: true as const };
  beforeEach(() => {
    Object.assign(codec, { opus: true, setRawCapture: vi.fn() });
  });
  afterEach(() => {
    Reflect.deleteProperty(codec, "opus");
    Reflect.deleteProperty(codec, "setRawCapture");
  });

  it("binds adaptive selection to the publication and keeps fixed Opus for older trials", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b"]);
    expect(packet("a", "want")).toMatchObject({ opus: true, adaptive: true });
    await call.control("a", { ...capable, adaptive: true });
    await tick();
    const first = packet("a", "receive")!;
    expect(first.codec).toBe("opus-adaptive");
    expect(f.wrap.mock.calls[0][1]).toBe(
      JSON.stringify([
        scope.group,
        scope.meeting,
        first.stream,
        "opus-adaptive",
      ]),
    );
    await call.control("b", capable);
    await tick();
    expect(packet("a", "receive")!.codec).toBe("opus");
    await call.control("b", { ...capable, adaptive: true });
    await tick();
    expect(packet("a", "receive")!.codec).toBe("opus-adaptive");
  });

  it("ignores ungranted and stale rate requests and suppresses silence before sequence assignment", async () => {
    const configure = vi.fn();
    const pcm = new Float32Array(960);
    vi.stubGlobal(
      "AudioData",
      class {
        constructor(public data: AudioDataInit) {}
        close() {}
      },
    );
    vi.stubGlobal(
      "AudioEncoder",
      class {
        size = 60;
        constructor(private init: AudioEncoderInit) {}
        configure(config: AudioEncoderConfig) {
          configure(config.bitrate);
          this.size = config.bitrate! / 400;
        }
        encode({ data }: { data: AudioDataInit }) {
          this.init.output({
            timestamp: data.timestamp,
            duration: 20000,
            byteLength: this.size,
            copyTo: vi.fn(),
          } as unknown as EncodedAudioChunk);
        }
        close() {}
      },
    );
    try {
      const track = { enabled: false };
      const { call, packet } = await room(track);
      call.sync(["a", "b"]);
      await call.control("a", { ...capable, adaptive: true });
      await tick();
      const { stream, generation } = packet("a", "receive")!;
      const quality = {
        op: "quality",
        stream,
        generation,
        sequence: 0,
        rate: 16,
      } as const;
      for (let i = 0; i < 34; i++) {
        capture(frame, pcm);
        await tick(0);
      }
      expect(calls("send")).toHaveLength(15);
      await call.control("b", quality);
      await call.control("a", { ...quality, stream: "wrong" });
      await call.control("a", { ...quality, generation: generation + 1 });
      await call.control("a", { ...quality, sequence: 99 });
      capture(frame, pcm);
      expect(configure.mock.calls).toEqual([[24000]]);
      await call.control("a", quality);
      capture(frame, pcm.fill(0.1));
      await tick(0);
      expect(configure.mock.calls).toEqual([[24000], [16000]]);
      expect(calls("send").slice(-1)[0].sequence).toBe(16);
      track.enabled = true;
      for (let i = 0; i < 34; i++) {
        capture(frame, pcm.fill(0));
        await tick(0);
      }
      expect(calls("send").slice(-1)[0].sequence).toBe(50);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("retires the Opus encoder and republishes PCMU after configuration fails", async () => {
    vi.stubGlobal(
      "AudioEncoder",
      class {
        configure() {
          throw Error("no hardware encoder");
        }
        close() {}
      },
    );
    try {
      const { call, packet } = await room();
      call.sync(["a"]);
      await call.control("a", capable);
      await tick();
      const first = packet("a", "receive")!;
      expect(first.codec).toBe("opus");
      expect(f.wrap.mock.calls[0][1]).toBe(
        JSON.stringify([scope.group, scope.meeting, first.stream, "opus"]),
      );
      capture(frame, new Float32Array(960));
      await tick(1);
      const next = packet("a", "receive")!;
      expect(next.codec).toBeUndefined();
      expect(next.generation).toBeGreaterThan(first.generation);
      capture(frame);
      await tick(0);
      expect(f.seal).toHaveBeenCalledExactlyOnceWith(
        { key: "publisher" },
        JSON.stringify([scope.group, scope.meeting, next.stream]),
        1,
        frame,
      );
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("does not forward stale encoder output across roster removal", async () => {
    let encoder!: AudioEncoderInit;
    const close = vi.fn();
    vi.stubGlobal(
      "AudioEncoder",
      class {
        constructor(init: AudioEncoderInit) {
          encoder = init;
        }
        configure() {}
        encode() {}
        close = close;
      },
    );
    vi.stubGlobal(
      "AudioData",
      class {
        close() {}
      },
    );
    try {
      const { call, packet } = await room();
      call.sync(["a"]);
      await call.control("a", capable);
      await tick();
      const stream = packet("a", "receive")!.stream;
      const chunk = (timestamp: number) =>
        encoder.output({
          timestamp,
          duration: 20000,
          byteLength: 60,
          copyTo: vi.fn(),
        } as unknown as EncodedAudioChunk);
      capture(frame, new Float32Array(960));
      chunk(0);
      await tick(0);
      expect(f.seal).toHaveBeenCalledWith(
        { key: "publisher" },
        JSON.stringify([scope.group, scope.meeting, stream, "opus"]),
        0,
        new Uint8Array(60),
      );
      capture(frame, new Float32Array(960));
      call.sync([]);
      chunk(20000);
      await tick(0);
      expect(close).toHaveBeenCalledOnce();
      expect(calls("send")).toHaveLength(1);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("decodes only authenticated packets and releases playback on decoder failure", async () => {
    let decoder!: AudioDecoderInit;
    const decode = vi.fn(),
      close = vi.fn();
    vi.stubGlobal(
      "AudioDecoder",
      class {
        constructor(init: AudioDecoderInit) {
          decoder = init;
        }
        configure() {}
        decode = decode;
        close = close;
      },
    );
    vi.stubGlobal("EncodedAudioChunk", class {});
    try {
      const { call, packet, connected } = await room();
      call.sync(["a"]);
      const initial = { ...offer("a"), codec: "opus" as const };
      await call.control("a", initial);
      f.open
        .mockRejectedValueOnce(Error("authentication"))
        .mockResolvedValue(new Uint8Array(60));
      media(initial, 0);
      await tick(0);
      expect(decode).not.toHaveBeenCalled();
      media(initial, 1);
      await tick(0);
      expect(connected).not.toHaveBeenCalledWith(true);
      decoder.output({
        timestamp: 20000,
        numberOfChannels: 1,
        numberOfFrames: 960,
        sampleRate: 48000,
        copyTo: vi.fn(),
        close: vi.fn(),
      } as unknown as AudioData);
      expect(codec.play).toHaveBeenCalledWith("a", 1, new Float32Array(960));
      expect(connected).toHaveBeenCalledWith(true);
      decoder.error(new DOMException());
      expect(codec.remove).toHaveBeenCalledWith("a");
      expect(packet("a", "want")).not.toHaveProperty("opus");
      expect(close).toHaveBeenCalledOnce();
      const current = calls("connect").length;
      await call.control("a", { ...offer("a", 2), codec: "opus" });
      expect(calls("connect")).toHaveLength(current);
      await call.control("a", offer("a", 3));
      expect(calls("connect")).toHaveLength(current + 1);
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("uses one codec per publication, rotates on downgrade and restores after a legacy listener leaves", async () => {
    const { call, packet } = await room();
    call.sync(["a", "b"]);
    expect(packet("a", "want")).toMatchObject({ opus: true });
    await call.control("a", capable);
    await tick();
    const opus = packet("a", "receive")!;
    expect(opus).toMatchObject({ codec: "opus" });
    await call.control("b", want());
    await tick();
    expect(packet("a", "receive")).not.toHaveProperty("codec");
    expect(packet("b", "receive")?.stream).toBe(packet("a", "receive")?.stream);
    expect(packet("a", "receive")?.stream).not.toBe(opus.stream);
    call.sync(["a"]);
    await tick();
    const restored = packet("a", "receive")!;
    expect(restored).toMatchObject({ codec: "opus" });
    await call.control("a", {
      ...want(),
      retry: true,
      generation: restored.generation,
    });
    await tick();
    expect(packet("a", "receive")).not.toHaveProperty("codec");
    expect(packet("a", "receive")?.stream).not.toBe(restored.stream);
  });

  it("does not replace playing audio with an invalid Opus trial and withdraws the capability", async () => {
    const { call, packet } = await room();
    call.sync(["a"]);
    const old = offer("a"),
      next = { ...offer("a", 2), codec: "opus" as const };
    await call.control("a", old);
    media(old, 1);
    await tick(0);
    await call.control("a", next);
    media(next, 2);
    await tick(0);
    expect(packet("a", "want")).toMatchObject({ retry: true, generation: 2 });
    expect(packet("a", "want")).not.toHaveProperty("opus");
    expect(calls("disconnect")).toContainEqual({
      ...scope,
      handle: "handle:a:2",
    });
    media(old, 3);
    await tick(0);
    expect(codec.play).toHaveBeenCalledTimes(2);
    expect(codec.play).toHaveBeenLastCalledWith("a", 3, pcmuFrame);
  });
});

it("requests a legacy grant once when Opus is unavailable and ignores malformed PCMU", async () => {
  const { call, packet, send, connected } = await room();
  call.sync(["a"]);
  await call.control("a", { ...offer("a"), codec: "opus" });
  expect(packet("a", "want")).toMatchObject({ retry: true, generation: 1 });
  expect(packet("a", "want")).not.toHaveProperty("opus");
  await call.control("a", { ...offer("a", 2), codec: "opus" });
  expect(send).toHaveBeenCalledTimes(2);
  expect(calls("connect")).toHaveLength(0);
  const replacement = offer("a", 3);
  await call.control("a", replacement);
  f.open.mockResolvedValueOnce(new Uint8Array(60));
  media(replacement, 0);
  await tick(0);
  expect(connected).not.toHaveBeenCalledWith(true);
  expect(codec.play).not.toHaveBeenCalled();
  media(replacement, 1);
  await tick(0);
  expect(connected).toHaveBeenCalledWith(true);
});

it("requests PCMU after the WebView loses decoder support during a call", async () => {
  f.audio.mockResolvedValueOnce({
    ...codec,
    opus: true,
    setRawCapture: vi.fn(),
  });
  vi.stubGlobal("AudioDecoder", undefined);
  try {
    const { call, packet } = await room();
    call.sync(["a"]);
    const initial = { ...offer("a"), codec: "opus" as const };
    await call.control("a", initial);
    f.open.mockResolvedValueOnce(new Uint8Array(60));
    media(initial, 1);
    await tick(0);
    expect(packet("a", "want")).toMatchObject({ retry: true, generation: 1 });
    expect(packet("a", "want")).not.toHaveProperty("opus");
    expect(codec.play).not.toHaveBeenCalled();
  } finally {
    vi.unstubAllGlobals();
  }
});
