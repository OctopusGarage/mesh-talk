import { expect, it } from "vitest";
import { TranslationQueue, eligibleText } from "./translationQueue";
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
