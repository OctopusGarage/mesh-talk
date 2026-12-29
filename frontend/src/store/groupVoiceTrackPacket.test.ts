import { expect, it } from "vitest";
import { parseGroupVoice } from "./groupVoicePacket";
import { parseTrackControl } from "./groupVoiceTrackPacket";

const alice = "a".repeat(32);
const bob = "b".repeat(32);
const stream = alice + ".cd10b510-9275-4dc3-87fe-ea0698016b00";
const receiverKey = "04" + "c".repeat(128);
const receive = {
  op: "receive",
  stream,
  generation: 1,
  ticket: "subscriber",
  senderKey: receiverKey,
  wrappedKey: "a".repeat(80),
  publicKey: "04" + "b".repeat(128),
};

it("accepts current distribution controls and ignores stale retry metadata on ordinary demand", () => {
  for (const packet of [
    {
      op: "want",
      receiverKey,
      hosts: [alice],
      retry: true,
      degraded: true,
      generation: 3,
    },
    {
      op: "allocate",
      stream,
      host: bob,
      devices: [alice, bob],
      upstream: "upstream",
    },
    {
      op: "allocated",
      stream,
      publisher: "publisher",
      subscribers: { [bob]: "subscriber" },
    },
    { op: "unavailable", stream },
    { op: "release", stream },
    receive,
  ])
    expect(parseTrackControl(packet)).toEqual(packet);
  expect(
    parseTrackControl({
      op: "want",
      receiverKey,
      hosts: [],
      degraded: true,
      generation: 1,
    }),
  ).toEqual({ op: "want", receiverKey, hosts: [] });
});

it.each([
  null,
  3,
  { op: "want", receiverKey, hosts: [alice, alice] },
  { op: "want", receiverKey, hosts: ["not a device"] },
  { op: "allocate", stream, host: bob, devices: [] },
  { op: "allocate", stream, host: bob, devices: [alice], upstream: "" },
  { op: "allocated", stream, publisher: "ticket", subscribers: [] },
  {
    op: "allocated",
    stream,
    publisher: "ticket",
    subscribers: { [bob]: "x".repeat(2049) },
  },
  { op: "release", stream: alice + ".not-a-uuid" },
  { ...receive, generation: 0 },
  { op: "want", hosts: [] },
  { op: "want", receiverKey: "bad", hosts: [] },
  { ...receive, secret: "a".repeat(64) },
  { ...receive, wrappedKey: "a".repeat(64) },
  { ...receive, senderKey: "bad" },
  { ...receive, publicKey: "03" + receive.publicKey.slice(2) },
  { op: "unknown", stream },
])("rejects malformed distributed controls (%j)", (packet) => {
  expect(parseTrackControl(packet)).toBeNull();
});

it("keeps track controls exclusive to the distributed protocol and validates its packet limit", () => {
  const track = {
    protocol: "group-voice-3",
    group: "g",
    meeting: "m",
    kind: "track",
    control: receive,
  };
  expect(
    parseGroupVoice(JSON.stringify({ ...track, protocol: "group-voice-2" })),
  ).toBeNull();
  expect(parseGroupVoice(JSON.stringify(track))).toMatchObject({
    extended: true,
    control: receive,
  });
  expect(
    parseGroupVoice(JSON.stringify({ ...track, protocol: "group-voice-1" })),
  ).toBeNull();
  expect(
    parseGroupVoice(JSON.stringify({ ...track, kind: "offer" })),
  ).toBeNull();
  expect(parseGroupVoice(JSON.stringify(track).padEnd(65537))).toBeNull();
});

it("accepts explicit Opus capabilities and rejects ambiguous selections", () => {
  const request = { op: "want", receiverKey, hosts: [alice] };
  expect(parseTrackControl({ ...request, opus: true })).toEqual({
    ...request,
    opus: true,
  });
  expect(parseTrackControl({ ...request, opus: "true" })).toEqual(request);
  expect(parseTrackControl({ ...receive, codec: "opus" })).toEqual({
    ...receive,
    codec: "opus",
  });
  expect(parseTrackControl({ ...receive, codec: "other" })).toBeNull();
});

it("negotiates adaptive Opus separately and bounds listener feedback", () => {
  const want = { op: "want", receiverKey, hosts: [] };
  expect(parseTrackControl({ ...want, adaptive: true })).toEqual(want);
  const capable = { ...want, opus: true, adaptive: true };
  expect(parseTrackControl(capable)).toEqual(capable);
  const selected = { ...receive, codec: "opus-adaptive" };
  expect(parseTrackControl(selected)).toEqual(selected);
  const report = {
    op: "quality",
    generation: 1,
    stream,
    sequence: 100,
    rate: 16,
  };
  expect(parseTrackControl(report)).toEqual(report);
  for (const invalid of [
    { generation: 0 },
    { sequence: -1 },
    { sequence: 2 ** 32 },
    { rate: 99 },
    { rate: "16" },
  ])
    expect(parseTrackControl({ ...report, ...invalid })).toBeNull();
});
