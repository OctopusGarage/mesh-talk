import { TranslationCache } from "./translationSession";
import { expect, it } from "vitest";
import {
  TranslationQueue,
  precedingText,
  eligibleText,
} from "./translationQueue";
it("filters non-text, oversized and invalid input but keeps short and mixed messages", () => {
  for (const value of [
    "",
    "👍 123",
    "https://example.org",
    "你好\0",
    "文".repeat(4001),
  ])
    expect(eligibleText(value)).toBe(false);
  for (const value of ["好", "这个 PR 可以 merge 吗？", "文".repeat(4000)])
    expect(eligibleText(value)).toBe(true);
});
it("drops detached rows while the running session retains its slot", async () => {
  const queue = new TranslationQueue();
  const events: number[] = [];
  let release!: () => void;
  const pending = new Promise<void>((resolve) => {
    release = resolve;
  });
  const cancel = queue.add(async () => {
    events.push(1);
    await pending;
  });
  cancel();
  queue.add(async () => {
    events.push(2);
  })();
  const last = new Promise<void>((resolve) => {
    queue.add(async () => {
      events.push(3);
      resolve();
    });
  });
  expect(events).toEqual([1]);
  release();
  await last;
  expect(events).toEqual([1, 3]);
});

it("runs explicit actions ahead of the newest visible rows", async () => {
  const queue = new TranslationQueue();
  const events: string[] = [];
  let release!: () => void;
  queue.add(
    () =>
      new Promise<void>((resolve) => {
        release = resolve;
      }),
  );
  const done = new Promise<void>((resolve) => {
    for (const name of ["older", "newer", "manual"])
      queue.add(async () => {
        events.push(name);
        if (events.length === 3) resolve();
      }, name === "manual");
  });
  release();
  await done;
  expect(events).toEqual(["manual", "newer", "older"]);
});

it("bounds session translations by entry count and combined key and output size", () => {
  const cache = new TranslationCache();
  for (const status of [2, 3, 4]) cache.remember("failed", status, "");
  expect(cache.get("failed")).toBeUndefined();
  for (let i = 0; i <= 512; i++) cache.remember(String(i), 0, "ok");
  expect(cache.get("0")).toBeUndefined();
  expect(cache.get("1")?.text).toBe("ok");
  cache.remember("too big", 0, "x".repeat(1_048_576));
  expect(cache.get("1")).toBeDefined();
  cache.remember("a", 0, "x".repeat(1_048_575));
  expect(cache.get("512")).toBeUndefined();
  expect(cache.get("a")).toBeDefined();
  cache.remember("same", 1, "");
  expect(cache.get("a")).toBeUndefined();
  expect(cache.get("same")?.status).toBe(1);
});

it("keeps only the exact row revision until eviction or clear", () => {
  const cache = new TranslationCache();
  cache.remember("v1", 0, "ok", "row", "old");
  cache.remember("v2", 0, "ok", "row", "edited");
  for (let i = 0; i < 511; i++) cache.remember(String(i), 1, "");
  expect(cache.keyFor("row", "old")).toBeUndefined();
  expect(cache.keyFor("row", "edited")).toBe("v2");
  cache.remember("next", 1, "");
  expect(cache.keyFor("row", "edited")).toBeUndefined();
  cache.remember("relay", 0, "ok", "row", "edited");
  cache.clear();
  expect(cache.keyFor("row", "edited")).toBeUndefined();
});

it("selects only eligible preceding direct messages in chronological order", () => {
  const base = {
    fromMe: false,
    id: "ok",
    who: "Alice",
    text: "ok",
    wallClock: 0,
    replyTo: null,
  };
  const rows = [
    { ...base, text: "outside" },
    base,
    ...[
      { protection: "click" as const },
      { protection: "authenticate" as const },
      { id: "hidden" },
      { pending: true },
      { failed: true },
      { recalled: true },
      { expiresAtMs: 100 },
      { sticker: "s" },
      { id: null },
      { text: "https://example.org" },
    ].map((change) => ({ ...base, ...change })),
    { ...base, fromMe: true, text: "yes" },
    { ...base, text: "target" },
    { ...base, text: "future" },
  ];
  expect(
    precedingText(rows, rows.length - 2, 12, (id) => id === "hidden"),
  ).toEqual([
    { outgoing: false, text: "ok" },
    { outgoing: true, text: "yes" },
  ]);
  const long = Array.from({ length: 20 }, (_, i) => ({
    ...base,
    text: String.fromCodePoint(0x20000 + i).repeat(501),
  }));
  const lines = precedingText([...long, base], 20, 20, () => false);
  expect(lines).toHaveLength(6);
  expect(lines[0].text).toBe(String.fromCodePoint(0x20000 + 14).repeat(500));
});

const minute = 60_000;
function chatLine(id: string, time: number, replyTo: string | null = null) {
  return {
    id,
    text: id,
    wallClock: time * minute,
    fromMe: false,
    who: "Alice",
    replyTo,
  };
}

it("uses just the replied-to text across a pause and never widens the allowed window", () => {
  const rows = [
    { ...chatLine("deploy?", 0), fromMe: true },
    chatLine("lunch?", 90),
    chatLine("yes", 91, "deploy?"),
  ];
  expect(precedingText(rows, 2, 3, () => false)).toEqual([
    { outgoing: true, text: "deploy?" },
  ]);
  expect(precedingText(rows, 2, 1, () => false)).toEqual([]);
  expect(precedingText(rows, 2, 3, () => true)).toEqual([]);
  expect(
    precedingText(
      [{ ...rows[0], recalled: true }, ...rows.slice(1)],
      2,
      3,
      () => false,
    ),
  ).toEqual([]);
});

it.each(["direct", "group"])(
  "slides the %s history window across long pauses without backfilling",
  (kind) => {
    const rows = [0, 1, 2, 3, 131, 1440, 2880].map((time, i) => ({
      ...chatLine("line" + i, time),
      fromMe: i === 4,
    }));
    const select = (index: number, limit = 5) =>
      precedingText(
        rows,
        index,
        limit,
        () => false,
        kind === "group" ? (device) => device : undefined,
      );
    expect(rows.map((_, i) => select(i).length)).toEqual([0, 1, 2, 3, 4, 5, 5]);
    expect(select(4).map((line) => line.text)).toEqual([
      "line0",
      "line1",
      "line2",
      "line3",
    ]);
    expect(select(6, 3).map((line) => line.text)).toEqual([
      "line3",
      "line4",
      "line5",
    ]);
    Object.assign(rows[4], { protection: "click" });
    Object.assign(rows[5], { expiresAtMs: 999999999 });
    expect(select(6, 3).map((line) => line.text)).toEqual(["line3"]);
    expect(select(4)).toEqual([]);
    expect(select(5)).toEqual([]);
  },
);

it("uses request-local group speakers across linked devices without exposing identifiers", () => {
  const rows = ["a-phone", "b", "c", "self", "b", "hidden", "a-desktop"].map(
    (who, i) => ({ ...chatLine("line" + i, i), who, fromMe: who === "self" }),
  );
  const account = (device: string) =>
    device.startsWith("a-") ? "account-a" : device;
  const select = (index: number) =>
    precedingText(rows, index, 10, (id) => id === "line5", account);
  expect(select(6)).toEqual([
    { outgoing: false, text: "line0", speaker: 1 },
    { outgoing: false, text: "line1", speaker: 2 },
    { outgoing: false, text: "line2", speaker: 3 },
    { outgoing: true, text: "line3", speaker: 0 },
    { outgoing: false, text: "line4", speaker: 2 },
  ]);
  expect(select(3).map((x) => x.speaker)).toEqual([4, 3, 2]);
  rows[6].replyTo = "line1";
  expect(select(6)).toEqual([{ outgoing: false, text: "line1", speaker: 2 }]);
  rows[6].replyTo = "line5";
  expect(select(6)).toEqual([]);
});
