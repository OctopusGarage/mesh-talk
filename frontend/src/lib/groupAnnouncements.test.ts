// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  announcementSeen,
  dismissAnnouncement,
  loadAnnouncementSeen,
  subscribeAnnouncementSeen,
  withAnnouncementPublications,
} from "./groupAnnouncements";
import type { ChannelMetadataValue } from "./types";
const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  owner: "owner",
  account: "account",
  epoch: 0,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: native.invoke }));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => {
    const epoch = native.epoch;
    return { owner: native.owner, current: () => epoch === native.epoch };
  },
  currentRuntimeAccountId: () => native.account,
}));
afterEach(() => {
  vi.unstubAllGlobals();
  native.invoke.mockReset();
  native.epoch++;
  native.account = "account";
});
beforeEach(() => localStorage.clear());
it("dismisses an exact revision privately without hiding later updates or another account", () => {
  dismissAnnouncement("owner", "account", "group", "one");
  expect(announcementSeen("owner", "account", "group")).toBe("one");
  expect(announcementSeen("owner", "other-account", "group")).toBe("");
  dismissAnnouncement("owner", "account", "group", "two");
  expect(announcementSeen("owner", "account", "group")).toBe("two");
});
it("merges announcement events once without mutating ordinary history", () => {
  const publication: ChannelMetadataValue = {
    revision: "one",
    content: "Notice",
    author: "a",
    authored_at: 1,
  };
  const history = [
    {
      id: "text",
      fromMe: false,
      who: "b",
      text: "Hello",
      wallClock: 2,
      replyTo: null,
    },
  ];
  const result = withAnnouncementPublications(
    history,
    [publication, publication],
    "a",
  );
  expect(result.map((m) => m.id)).toEqual(["announcement:one", "text"]);
  expect(result[0].announcement).toEqual(publication);
  expect(history).toHaveLength(1);
});

it("preserves causal message order even when authored clocks go backwards", () => {
  const history = [20, 10, 10].map((wallClock, index) => ({
    id: `message-${index}`,
    fromMe: false,
    who: "b",
    text: "Text",
    wallClock,
    replyTo: null,
  }));
  const result = withAnnouncementPublications(
    history,
    [{ revision: "one", content: "Notice", author: "a", authored_at: 15 }],
    "a",
  );
  expect(result.filter((entry) => !entry.announcement)).toEqual(history);
});
it("dismisses in-session when storage can be read but writes fail", () => {
  const spy = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
    throw new Error("quota");
  });
  try {
    dismissAnnouncement("quota-owner", "quota-account", "group", "one");
    expect(announcementSeen("quota-owner", "quota-account", "group")).toBe(
      "one",
    );
  } finally {
    spy.mockRestore();
  }
});

it("retries private version import after native commit and a lost reply, then survives clearing browser data", async () => {
  vi.stubGlobal("isTauri", true);
  const key = 'mesh-talk-announcement-seen:["owner","account"]';
  localStorage.setItem(key, JSON.stringify({ group: "old" }));
  native.invoke
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("reply lost"));
  await expect(loadAnnouncementSeen("owner", "account")).rejects.toThrow(
    "reply lost",
  );
  expect(localStorage.getItem(key)).toContain("old");
  native.invoke.mockResolvedValueOnce([["group", "old"]]);
  await loadAnnouncementSeen("owner", "account");
  expect(localStorage.getItem(key)).toBeNull();
  native.invoke.mockRejectedValueOnce(new Error("disk full"));
  await expect(
    dismissAnnouncement("owner", "account", "group", "new"),
  ).rejects.toThrow("disk full");
  expect(announcementSeen("owner", "account", "group")).toBe("old");
  native.invoke.mockResolvedValueOnce([["group", "new"]]);
  await dismissAnnouncement("owner", "account", "group", "new");
  native.epoch++;
  localStorage.clear();
  expect(announcementSeen("owner", "account", "group")).toBeNull();
  native.invoke.mockResolvedValueOnce([["group", "new"]]);
  await loadAnnouncementSeen("owner", "account");
  expect(announcementSeen("owner", "account", "group")).toBe("new");
});

it("drops a retired load without cleaning the old account's browser key or exposing it in the new account", async () => {
  vi.stubGlobal("isTauri", true);
  const key = 'mesh-talk-announcement-seen:["owner","account"]';
  localStorage.setItem(key, JSON.stringify({ group: "private" }));
  let resume!: () => void;
  native.invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        resume = () => resolve([["group", "private"]]);
      }),
  );
  const read = loadAnnouncementSeen("owner", "account");
  native.epoch++;
  native.account = "new-account";
  native.invoke.mockResolvedValueOnce([]);
  await loadAnnouncementSeen("owner", "new-account");
  resume();
  await expect(read).rejects.toThrow("account changed");
  expect(localStorage.getItem(key)).toContain("private");
  expect(announcementSeen("owner", "new-account", "group")).toBe("");
});

it("surfaces invalid legacy and missing native results without cleaning the source, then retries", async () => {
  vi.stubGlobal("isTauri", true);
  const key = 'mesh-talk-announcement-seen:["owner","account"]';
  const notify = vi.fn();
  const stop = subscribeAnnouncementSeen(notify);
  try {
    await expect(loadAnnouncementSeen("other", "account")).rejects.toThrow(
      "account changed",
    );
    await expect(
      loadAnnouncementSeen("owner", "other-account"),
    ).rejects.toThrow("account changed");
    localStorage.setItem(key, "[]");
    native.invoke.mockResolvedValueOnce(null);
    await expect(loadAnnouncementSeen("owner", "account")).rejects.toThrow(
      "Invalid announcement reminder",
    );
    expect(announcementSeen("owner", "account", "group")).toBe("");
    expect(localStorage.getItem(key)).toBe("[]");
    localStorage.removeItem(key);
    native.invoke.mockResolvedValueOnce(null).mockResolvedValueOnce(null);
    await expect(loadAnnouncementSeen("owner", "account")).rejects.toThrow(
      "unavailable",
    );
    native.invoke.mockResolvedValueOnce([["group", "old"]]);
    const cleanup = vi
      .spyOn(Storage.prototype, "removeItem")
      .mockImplementationOnce(() => {
        throw Error("quota");
      });
    await loadAnnouncementSeen("owner", "account");
    cleanup.mockRestore();
    native.invoke.mockResolvedValueOnce(null);
    await expect(
      dismissAnnouncement("owner", "account", "group", "new"),
    ).rejects.toThrow("was not saved");
    expect(announcementSeen("owner", "account", "group")).toBe("old");
    expect(notify.mock.calls.length).toBeGreaterThan(1);
  } finally {
    stop();
  }
});
it("bounds outstanding dismissals while a native operation is stalled and retires queued work on logout", async () => {
  vi.stubGlobal("isTauri", true);
  let resume!: () => void;
  native.invoke.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        resume = () => resolve([]);
      }),
  );
  const admitted = Array.from({ length: 256 }, () =>
    dismissAnnouncement("owner", "account", "group", "rev"),
  );
  const settled = Promise.allSettled(admitted);
  await expect(
    dismissAnnouncement("owner", "account", "group", "another"),
  ).rejects.toThrow("Too many pending");
  await vi.waitFor(() => expect(resume).toBeTypeOf("function"));
  native.epoch++;
  resume();
  expect((await settled).every((x) => x.status === "rejected")).toBe(true);
  expect(native.invoke).toHaveBeenCalledOnce();
});
