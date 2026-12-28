import { expect, it, vi } from "vitest";
import { startChatExpiry } from "./chatExpiry";
import {
  createContactExpiry,
  createRosterRefresh,
  createContactHistoryRefresh,
} from "./rosterRefresh";

it("coalesces busy invalidations to the latest input", async () => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  const observed: (number | undefined)[] = [];
  const refresh = createRosterRefresh<number>({
    capture: () => ({ current: () => true }),
    refresh: async (_, input) => {
      observed.push(input);
      if (observed.length === 1) await held;
    },
  });
  const pending = refresh(1);
  for (let i = 2; i <= 1000; i++) void refresh(i);
  expect(observed).toEqual([1]);
  release();
  await pending;
  expect(observed).toEqual([1, 1000]);
});

it("bounds distinct sender hints to 256 and one trailing timer, then admits fresh devices", async () => {
  vi.useFakeTimers();
  const refresh = vi.fn(async () => {});
  const hints = createContactHistoryRefresh(refresh);
  try {
    for (let i = 0; i < 256; i++) {
      hints.observe("device", String(i));
      await Promise.resolve();
    }
    expect(refresh).toHaveBeenCalledTimes(256);
    expect(vi.getTimerCount()).toBe(0);
    for (let i = 256; i < 1024; i++) hints.observe("device", String(i));
    expect(refresh).toHaveBeenCalledTimes(256);
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(2000);
    expect(refresh).toHaveBeenCalledTimes(257);
    expect(vi.getTimerCount()).toBe(0);
    hints.observe("device", "new-device");
    expect(refresh).toHaveBeenCalledTimes(258);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(refresh).toHaveBeenCalledTimes(258);
  } finally {
    hints.reset();
    vi.useRealTimers();
  }
});

it("rechecks distinct accounts immediately, including one sharing a device hint's ID", async () => {
  vi.useFakeTimers();
  const refresh = vi.fn(async () => {});
  const hints = createContactHistoryRefresh(refresh);
  try {
    hints.observe("device", "same-id");
    hints.observe("account", "same-id");
    hints.observe("account", "second-id");
    expect(refresh).toHaveBeenCalledTimes(3);
    hints.observe("account", "same-id");
    await vi.advanceTimersByTimeAsync(100);
    expect(refresh).toHaveBeenCalledTimes(3);
    await vi.advanceTimersByTimeAsync(1900);
    expect(refresh).toHaveBeenCalledTimes(4);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    hints.reset();
    vi.useRealTimers();
  }
});

it("retires deferred sender work and a held old read across reset", async () => {
  vi.useFakeTimers();
  let finish!: () => void;
  const refresh = vi
    .fn<() => Promise<void>>()
    .mockResolvedValue(undefined)
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
  const hints = createContactHistoryRefresh(refresh);
  try {
    hints.observe("device", "same-device");
    hints.observe("device", "same-device");
    expect(vi.getTimerCount()).toBe(0);
    hints.reset();
    hints.observe("device", "same-device");
    await Promise.resolve();
    hints.observe("device", "same-device");
    expect(vi.getTimerCount()).toBe(1);
    finish();
    await Promise.resolve();
    expect(vi.getTimerCount()).toBe(1);
    hints.reset();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(refresh).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    hints.reset();
    vi.useRealTimers();
  }
});

it("shares one wake across chat expiry, contact expiry and trailing sender repair", async () => {
  vi.useFakeTimers();
  const now = Date.now();
  const refresh = vi.fn(async () => {});
  const hints = createContactHistoryRefresh(refresh);
  const recheck = vi.fn();
  const contacts = createContactExpiry(recheck);
  const messages = [
    {
      id: "msg",
      fromMe: false,
      who: "peer",
      text: "temporary",
      wallClock: now,
      replyTo: null,
      expiresAtMs: now + 100,
    },
  ];
  const expire = vi.fn(() => {
    messages.length = 0;
  });
  const chat = startChatExpiry({
    get: () => ({
      messages: { peer: messages },
      intents: {},
      ledger: {},
      incomingFiles: [],
      expiryNow: now,
      searchTarget: null,
    }),
    current: () => true,
    expire,
  });
  try {
    contacts.observe([
      {
        account_id: "peer",
        names: [],
        device_count: 1,
        contact_expires_at_ms: now + 200,
      },
    ]);
    hints.observe("device", "peer");
    await Promise.resolve();
    hints.observe("device", "peer");
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(100);
    expect(expire).toHaveBeenCalledExactlyOnceWith(now + 100);
    expect(recheck).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(100);
    expect(recheck).toHaveBeenCalledOnce();
    expect(refresh).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1800);
    expect(refresh).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    chat.stop();
    contacts.stop();
    hints.reset();
    vi.useRealTimers();
  }
});

function watchChatExpiry(...deadlines: number[]) {
  const start = Date.now();
  const messages = deadlines.map((delay, index) => ({
    id: String(index),
    fromMe: false,
    who: "peer",
    text: "temporary",
    wallClock: start,
    replyTo: null,
    expiresAtMs: start + delay,
  }));
  const scan = vi.fn(() => ({ peer: messages }));
  const expire = vi.fn((at: number) => {
    while (messages.length && messages[0].expiresAtMs <= at) messages.shift();
  });
  const chat = startChatExpiry({
    get: () => ({
      get messages() {
        return scan();
      },
      intents: {},
      ledger: {},
      incomingFiles: [],
      expiryNow: start,
      searchTarget: null,
    }),
    current: () => true,
    expire,
  });
  return { ...chat, start, scan, expire };
}

it("checks the clock without rescanning unchanged chat rows until expiry", async () => {
  vi.useFakeTimers();
  const chat = watchChatExpiry(610_000, 620_000);
  try {
    expect(chat.scan).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(600_000);
    expect(chat.scan).toHaveBeenCalledOnce();
    expect(chat.expire).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(1);

    chat.refresh();
    expect(chat.scan).toHaveBeenCalledTimes(2);
    vi.setSystemTime(chat.start - 60_000);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(chat.expire).toHaveBeenCalledExactlyOnceWith(chat.start + 610_000);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(chat.expire).toHaveBeenLastCalledWith(chat.start + 620_000);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    chat.stop();
    vi.useRealTimers();
  }
});

it("keeps the original clock check when a publication has the same deadline", async () => {
  vi.useFakeTimers();
  const chat = watchChatExpiry(720_000);
  try {
    await vi.advanceTimersByTimeAsync(240_000);
    chat.schedule();
    vi.setSystemTime(chat.start + 660_000);
    await vi.advanceTimersByTimeAsync(60_000);
    expect(chat.expire).toHaveBeenCalledExactlyOnceWith(chat.start + 720_000);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    chat.stop();
    vi.useRealTimers();
  }
});

it("advances the wake after a clock jump and stops further checks on retirement", async () => {
  vi.useFakeTimers();
  const chat = watchChatExpiry(720_000, 1_200_000);
  try {
    vi.setSystemTime(chat.start + 719_000);
    chat.refresh();
    await vi.advanceTimersByTimeAsync(1_000);
    expect(chat.expire).toHaveBeenCalledExactlyOnceWith(chat.start + 720_000);
    expect(vi.getTimerCount()).toBe(1);
    chat.stop();
    chat.scan.mockClear();
    chat.schedule();
    chat.refresh();
    await vi.advanceTimersByTimeAsync(600_000);
    expect(chat.scan).not.toHaveBeenCalled();
    expect(chat.expire).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    chat.stop();
    vi.useRealTimers();
  }
});

it("uses the shared deadline for empty temporary chats, reschedules activity and returns to idle", async () => {
  vi.useFakeTimers();
  const now = Date.now();
  const info = {
    created_at_ms: now,
    idle_ms: 60000,
    hard_deadline_ms: null,
    expires_at_ms: now + 60000,
  };
  const channels = [
    {
      channel_id: "temp",
      name: "Temp",
      owner: "alice",
      member_count: 2,
      temporary: info,
    },
  ];
  const expire = vi.fn(() => {
    channels.length = 0;
  });
  const chat = startChatExpiry({
    get: () => ({
      channels,
      messages: {},
      intents: {},
      ledger: {},
      incomingFiles: [],
      expiryNow: now,
      searchTarget: null,
    }),
    current: () => true,
    expire,
  });
  try {
    expect(vi.getTimerCount()).toBe(1);
    await vi.advanceTimersByTimeAsync(30000);
    info.expires_at_ms += 30000;
    chat.schedule();
    await vi.advanceTimersByTimeAsync(30000);
    expect(expire).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(30000);
    expect(expire).toHaveBeenCalledExactlyOnceWith(now + 90000);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    chat.stop();
    vi.useRealTimers();
  }
});
