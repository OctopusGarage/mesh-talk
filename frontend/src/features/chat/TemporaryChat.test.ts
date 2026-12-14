import { it, expect } from "vitest";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import "@/lib/i18n";
import { defaultLifetime, toTemporaryChat } from "./temporaryLifetime";
import { TemporaryNotice } from "./TemporaryChat";

it("keeps ordinary chats unchanged and defaults inactivity to 72 hours", () => {
  expect(toTemporaryChat(defaultLifetime)).toBeUndefined();
  expect(toTemporaryChat({ ...defaultLifetime, mode: "idle" })).toEqual({
    mode: "idle",
    duration_ms: 259200000,
  });
  expect(
    toTemporaryChat({ ...defaultLifetime, mode: "idle", cap: 720 }),
  ).toBeNull();
  expect(
    toTemporaryChat({ ...defaultLifetime, mode: "idle", cap: 10080 }),
  ).toEqual({
    mode: "idle",
    duration_ms: 259200000,
    max_lifetime_ms: 604800000,
  });
});
it("converts local deadlines to absolute time and rejects invalid settings", () => {
  const until = "2030-02-14T17:30";
  const at_ms = new Date(until).getTime();
  expect(
    toTemporaryChat({ ...defaultLifetime, mode: "until", until }, at_ms - 5000),
  ).toEqual({ mode: "until", at_ms });
  expect(
    toTemporaryChat({ ...defaultLifetime, mode: "until", until }, at_ms),
  ).toBeNull();
  expect(
    toTemporaryChat({
      ...defaultLifetime,
      mode: "duration",
      duration: 1,
      cap: 1,
    }),
  ).toEqual({ mode: "duration", duration_ms: 60000 });
  for (const duration of [0, 0.5, 525601, NaN])
    expect(
      toTemporaryChat({ ...defaultLifetime, mode: "duration", duration }),
    ).toBeNull();
});
it("explains inactivity and the independent maximum before joining", () => {
  const html = renderToStaticMarkup(
    createElement(TemporaryNotice, {
      info: {
        created_at_ms: 1,
        idle_ms: 259200000,
        hard_deadline_ms: 604800001,
        expires_at_ms: 259200001,
      },
    }),
  );
  expect(html).toContain("3 days without a new message");
  expect(html).toContain("Maximum lifetime");
  expect(html).toContain("creator can end");
});
