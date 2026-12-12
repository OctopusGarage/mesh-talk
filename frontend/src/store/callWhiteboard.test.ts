import { describe, expect, it, vi } from "vitest";
import {
  createCallWhiteboard,
  parseDrawing,
  WHITEBOARD_AUTHOR_LIMIT,
  WHITEBOARD_CHANNEL,
  type WhiteboardDrawing,
} from "./callWhiteboard";

class Channel {
  label = WHITEBOARD_CHANNEL;
  ordered = true;
  readyState = "open";
  bufferedAmount = 0;
  frames: string[] = [];
  onmessage: ((event: { data: unknown }) => void) | null = null;
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  send(frame: string) {
    this.frames.push(frame);
  }
  close = vi.fn(() => {
    this.readyState = "closed";
  });
  deliver(to: Channel) {
    for (const frame of this.frames.splice(0)) to.onmessage?.({ data: frame });
  }
  inject(message: unknown) {
    this.onmessage?.({ data: JSON.stringify(message) });
  }
}
const ink: WhiteboardDrawing = {
  kind: "pen",
  points: [{ x: 16, y: 32 }],
  color: "#2468ac",
  width: 4,
};
function peers() {
  const left = createCallWhiteboard();
  const right = createCallWhiteboard();
  const a = new Channel();
  const b = new Channel();
  left.attach(a as unknown as RTCDataChannel, "caller", "bob");
  right.attach(b as unknown as RTCDataChannel, "callee", "alice");
  const flush = () => {
    a.deliver(b);
    b.deliver(a);
  };
  return {
    left,
    right,
    a,
    b,
    flush,
    alice: left.store.getState,
    bob: right.store.getState,
  };
}
function active() {
  const pair = peers();
  pair.flush();
  pair.alice().invite();
  pair.flush();
  pair.bob().accept();
  pair.flush();
  return pair;
}
describe("direct call whiteboard", () => {
  it("requires peer hello and mutual consent, supports decline and resolves simultaneous invitations", () => {
    const { alice, bob, a, b, flush } = peers();
    alice().invite();
    expect(alice().phase).toBe("unavailable");
    flush();
    alice().invite();
    flush();
    expect(bob().phase).toBe("invited");
    expect(alice().commit(ink)).toBe(false);
    b.inject({ kind: "add", board: bob().boardId, drawing: ink, order: 1 });
    expect(bob().objects).toHaveLength(0);
    bob().decline();
    flush();
    expect(alice().phase).toBe("ready");
    alice().invite();
    bob().invite();
    flush();
    expect(bob().boardId).toBe(alice().boardId);
    expect(bob().phase).toBe("invited");
    bob().accept();
    b.deliver(a);
    expect(alice().phase).toBe("active");
  });
  it("orders concurrent objects deterministically and each undo removes only its author's most recent object", () => {
    const { alice, bob, b, flush } = active();
    alice().commit(ink);
    bob().commit({ ...ink, kind: "text", text: "hello" });
    flush();
    expect(alice().objects).toEqual(bob().objects);
    expect(alice().objects).toHaveLength(2);
    b.inject({
      kind: "undo",
      board: bob().boardId,
      id: bob().objects.find((o) => o.author === "callee")?.id,
    });
    expect(bob().objects).toHaveLength(2);
    alice().undo();
    flush();
    expect(bob().objects.map((o) => o.author)).toEqual(["callee"]);
    bob().undo();
    flush();
    expect(alice().objects).toEqual([]);
  });
  it("drains in-flight edits before making an ended snapshot available, then rejects stale frames", () => {
    const { alice, bob, b, flush, left } = active();
    const original = alice().boardId;
    alice().end();
    bob().commit(ink);
    expect(alice().phase).toBe("ending");
    expect(alice().commit(ink)).toBe(false);
    flush();
    expect(alice().phase).toBe("ended");
    expect(bob().phase).toBe("ended");
    expect(alice().objects).toEqual(bob().objects);
    alice().dismiss();
    alice().invite();
    flush();
    expect(alice().phase).toBe("ready");
    bob().dismiss();
    bob().invite();
    flush();
    alice().accept();
    flush();
    expect(bob().boardId).not.toBe(original);
    b.inject({ kind: "add", board: original, drawing: ink, order: 1 });
    expect(bob().objects).toEqual([]);
    left.close(true);
    expect(alice()).toMatchObject({
      phase: "ended",
      peerAccountId: "bob",
      available: false,
    });
    left.close(false);
    expect(alice()).toMatchObject({
      phase: "unavailable",
      peerAccountId: null,
      boardId: null,
    });
  });
  it("retains the committed sketch when the peer never acknowledges the end", () => {
    vi.useFakeTimers();
    try {
      const { alice, a } = active();
      expect(alice().commit(ink)).toBe(true);
      alice().end();
      vi.advanceTimersByTime(5000);
      expect(a.close).toHaveBeenCalledOnce();
      expect(alice()).toMatchObject({
        phase: "ended",
        available: false,
        objects: [expect.anything()],
      });
    } finally {
      vi.useRealTimers();
    }
  });
  it("bounds previews, drawing payloads, retained objects, and queued output", () => {
    const { alice, bob, a, b, flush } = active();
    alice().preview(ink);
    alice().preview(ink);
    expect(a.frames).toHaveLength(1);
    flush();
    expect(bob().remotePreview).toEqual(ink);
    alice().preview(null);
    flush();
    expect(bob().remotePreview).toBeNull();
    for (const malformed of [
      null,
      { ...ink, width: NaN },
      { ...ink, points: [{ x: -1, y: 0 }] },
      { ...ink, points: Array(257).fill(ink.points[0]) },
      { ...ink, kind: "arrow" },
      { ...ink, kind: "text", text: "x".repeat(257) },
      { ...ink, color: "url(#x)" },
      { ...ink, kind: "text", text: "x" + String.fromCharCode(0) },
      { ...ink, kind: "text", text: String.fromCharCode(0xd800) },
    ])
      expect(parseDrawing(malformed)).toBeNull();
    b.onmessage?.({ data: "{".repeat(18000) });
    b.onmessage?.({ data: "{" });
    b.inject({
      kind: "add",
      board: bob().boardId,
      order: Number.MAX_SAFE_INTEGER,
      drawing: ink,
    });
    expect(bob().objects).toHaveLength(0);
    a.bufferedAmount = 140 * 1024;
    expect(alice().commit(ink)).toBe(false);
    a.bufferedAmount = 0;
    for (let n = 0; n < WHITEBOARD_AUTHOR_LIMIT; n++)
      expect(alice().commit(ink)).toBe(true);
    expect(alice().commit(ink)).toBe(false);
    expect(bob().commit(ink)).toBe(true);
    flush();
    expect(alice().objects).toEqual(bob().objects);
    expect(bob().objects).toHaveLength(WHITEBOARD_AUTHOR_LIMIT + 1);
  });
  it("discards retired callbacks and rejects unexpected or duplicate channels", () => {
    const { left, alice, a } = active();
    for (const label of ["foreign", WHITEBOARD_CHANNEL]) {
      const duplicate = new Channel();
      duplicate.label = label;
      left.attach(duplicate as unknown as RTCDataChannel, "caller", "wrong");
      expect(duplicate.close).toHaveBeenCalled();
    }
    alice().commit(ink);
    const late = a.onmessage;
    a.onclose?.();
    expect(alice()).toMatchObject({
      phase: "ended",
      peerAccountId: "bob",
      available: false,
      objects: [expect.anything()],
    });
    left.close(false);
    late?.({ data: JSON.stringify({ kind: "hello" }) });
    expect(alice()).toMatchObject({
      phase: "unavailable",
      boardId: null,
      peerAccountId: null,
      objects: [],
    });
  });

  it("waits for the channel to open and ignores its retired lifecycle callbacks", () => {
    const board = createCallWhiteboard();
    board.bindPeerAccount("unattached");
    const channel = new Channel();
    channel.readyState = "connecting";
    expect(
      board.attach(channel as unknown as RTCDataChannel, "caller", null),
    ).toBe(true);
    expect(channel.frames).toEqual([]);
    const opened = channel.onopen!;
    const closed = channel.onclose!;
    channel.readyState = "open";
    opened();
    expect(channel.frames.map((frame) => JSON.parse(frame).kind)).toEqual([
      "hello",
    ]);
    board.bindPeerAccount("bob");
    expect(board.store.getState().peerAccountId).toBe("bob");
    closed();
    opened();
    closed();
    expect(channel.frames).toHaveLength(1);
    expect(channel.close).toHaveBeenCalledOnce();
  });

  it.each([
    { label: "unknown" },
    { ordered: false },
    { maxRetransmits: 0 },
    { maxRetransmits: 65535, maxPacketLifeTime: 65535 },
    { maxPacketLifeTime: 20 },
  ])(
    "rejects incompatible channel settings %o before attachment",
    (options) => {
      const channel = new Channel();
      Object.assign(channel, options);
      const board = createCallWhiteboard();
      expect(
        board.attach(channel as unknown as RTCDataChannel, "callee", null),
      ).toBe(false);
      expect(channel.close).toHaveBeenCalledOnce();
      expect(channel.frames).toEqual([]);
    },
  );

  it("ignores unavailable actions, malformed envelopes and repeated handshakes", () => {
    const { alice, a, flush } = peers();
    alice().undo();
    alice().end();
    alice().decline();
    alice().accept();
    alice().dismiss();
    alice().preview(ink);
    a.inject({ kind: "invite", board: "premature" });
    expect(alice().phase).toBe("unavailable");
    flush();
    a.onmessage?.({ data: new Uint8Array(2) });
    for (const value of [
      null,
      3,
      { kind: "invite" },
      { kind: "invite", board: "invalid!" },
    ])
      a.inject(value);
    expect(alice().phase).toBe("ready");
    alice().invite();
    a.inject({ kind: "hello" });
    expect(alice().phase).toBe("inviting");
    alice().decline();
    expect(alice().phase).toBe("ready");
  });

  it("validates previews and throttles inbound movement while admitting clear immediately", () => {
    const now = vi.spyOn(performance, "now").mockReturnValue(100);
    try {
      const { alice, a } = active();
      const preview = (drawing: unknown) =>
        a.inject({ kind: "preview", board: alice().boardId, drawing });
      alice().undo();
      alice().preview({ ...ink, width: 0 });
      expect(a.frames).toEqual([]);
      preview(null);
      preview(ink);
      preview({ ...ink, width: 3 });
      expect(alice().remotePreview).toEqual(ink);
      preview(null);
      now.mockReturnValue(200);
      preview({ ...ink, width: 0 });
      expect(alice().remotePreview).toBeNull();
      alice().end();
      preview(ink);
      expect(alice().remotePreview).toBeNull();
      a.inject({ kind: "end-ack", board: alice().boardId });
    } finally {
      now.mockRestore();
    }
  });

  it("retains a board on a raced decline and allows dismiss after disconnect", () => {
    const { alice, a, left } = active();
    alice().commit(ink);
    a.inject({ kind: "decline", board: alice().boardId });
    expect(alice().phase).toBe("ended");
    left.close(true);
    expect(alice().objects).toHaveLength(1);
    alice().dismiss();
    expect(alice()).toMatchObject({ phase: "unavailable", objects: [] });
  });

  it.each(["congested", "disconnected", "exception"])(
    "retires an active board when ordered control fails (%s)",
    (failure) => {
      const { alice, a } = active();
      alice().commit(ink);
      if (failure === "congested") a.bufferedAmount = 150 * 1024;
      if (failure === "disconnected") a.readyState = "closed";
      if (failure === "exception")
        vi.spyOn(a, "send").mockImplementation(() => {
          throw new Error("closed");
        });
      alice().end();
      expect(alice()).toMatchObject({
        phase: "ended",
        available: false,
        connectionLost: true,
        objects: [expect.anything()],
      });
    },
  );

  it("drops out-of-order and over-quota remote additions", () => {
    const { alice, a } = active();
    const add = (order: number, drawing = ink) =>
      a.inject({ kind: "add", board: alice().boardId, order, drawing });
    add(1, { ...ink, width: 0 });
    add(0.5);
    add(0);
    for (let i = 1; i <= WHITEBOARD_AUTHOR_LIMIT + 1; i++) add(i);
    expect(alice().objects).toHaveLength(WHITEBOARD_AUTHOR_LIMIT);
    expect(alice().objects[WHITEBOARD_AUTHOR_LIMIT - 1].order).toBe(
      WHITEBOARD_AUTHOR_LIMIT,
    );
  });

  it("rejects unsupported tool kinds and strips noncanonical point metadata", () => {
    expect(parseDrawing({ ...ink, kind: "circle" })).toBeNull();
    const points = [
      { x: 0, y: 900, tag: "discard" },
      { x: 1600, y: 0 },
    ];
    expect(parseDrawing({ ...ink, kind: "arrow", points })?.points).toEqual([
      { x: 0, y: 900 },
      { x: 1600, y: 0 },
    ]);
  });
});
