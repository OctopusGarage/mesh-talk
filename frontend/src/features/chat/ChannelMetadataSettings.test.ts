// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChannelInfo } from "@/lib/types";
const mocks = vi.hoisted(() => ({
  api: {
    channelMetadata: vi.fn(),
    setChannelAnnouncement: vi.fn(),
    setChannelCover: vi.fn(),
  },
  current: true,
  setChatState: vi.fn(),
  invoke: vi.fn(),
  state: {
    myAccountId: "account",
    refreshChannels: vi.fn(),
    channels: [] as ChannelInfo[],
  },
}));
vi.mock("@/lib/api", () => ({ chat: mocks.api, auth: {} }));
vi.mock("@/store/chat", () => ({
  useChat: Object.assign(
    (select: (s: typeof mocks.state) => unknown) => select(mocks.state),
    { getState: () => mocks.state, setState: mocks.setChatState },
  ),
}));
vi.mock("@/store/ownership", () => ({
  currentRuntimeAccountId: () => mocks.state.myAccountId,
  captureRuntimeOwner: () => ({ owner: "owner", current: () => mocks.current }),
}));
import { useAuth } from "@/store/auth";
import { ChannelMetadataSettings } from "./ChannelMetadataSettings";
import {
  ChannelAnnouncementStrip,
  AnnouncementPublication,
} from "./ChannelAnnouncement";
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: mocks.invoke,
}));
let host: HTMLDivElement;
let root: Root;
const empty = () => ({
  cover: null,
  announcement: null,
  announcement_history: [],
});
beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  useAuth.setState({
    user: { id: "owner", username: "me", display_name: "Me" },
    generation: 1,
  });
  mocks.current = true;
  mocks.state.channels = [];
  mocks.api.channelMetadata.mockReset().mockResolvedValue(empty());
  mocks.api.setChannelAnnouncement.mockReset().mockResolvedValue({
    ...empty(),
    announcement: {
      content: "Welcome",
      revision: "new",
      author: "account",
      authored_at: 1,
    },
  });
  mocks.api.setChannelCover.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});
const render = (channelId = "group", canManage = true) =>
  act(async () => {
    root.render(
      createElement(ChannelMetadataSettings, { channelId, canManage }),
    );
  });
const click = (name: string) =>
  act(async () => {
    const button = [...host.querySelectorAll("button")].find(
      (b) => b.textContent === name,
    );
    expect(button, name).toBeTruthy();
    button!.click();
  });
async function input(text: string) {
  await act(async () => {
    const field = host.querySelector("textarea")!;
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(field, text);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("keeps draft editing private until preview and explicit publication", async () => {
  await render();
  await click("Write announcement");
  await input("Welcome");
  expect(mocks.api.setChannelAnnouncement).not.toHaveBeenCalled();
  await click("Preview");
  expect(host.textContent).toContain("Welcome");
  await click("Publish");
  expect(mocks.api.setChannelAnnouncement).toHaveBeenCalledWith(
    "owner",
    "account",
    "group",
    "Welcome",
    null,
  );
  expect(host.textContent).toContain("Published by Me");
});
it("updates an open member view when a new summary version arrives", async () => {
  await render("group", false);
  const metadata = {
    ...empty(),
    announcement: {
      content: "New remote notice",
      revision: "remote",
      author: "another-account",
      authored_at: 1,
    },
  };
  mocks.api.channelMetadata.mockResolvedValue(metadata);
  mocks.state.channels = [
    {
      channel_id: "group",
      name: "Group",
      owner: "someone",
      member_count: 1,
      metadata,
    },
  ];
  await render("group", false);
  expect(host.textContent).toContain("New remote notice");
});
it("members can read but cannot publish announcements or a shared cover", async () => {
  await render("group", false);
  expect(host.querySelector("textarea")).toBeNull();
  expect(host.textContent).toContain("Only the group owner");
  expect(host.textContent).not.toContain("Write announcement");
  expect(host.textContent).not.toContain("Set group photo");
});
it("distinguishes pending encrypted group content from an empty announcement", async () => {
  mocks.api.channelMetadata.mockResolvedValue({
    ...empty(),
    cover_pending: true,
    announcement_pending: true,
  });
  await render();
  expect(host.textContent).toContain("Waiting for group information");
  expect(host.textContent).not.toContain("No group announcement");
  expect(
    [...host.querySelectorAll("button")].find(
      (button) => button.textContent === "Write announcement",
    )?.disabled,
  ).toBe(true);
  expect(
    [...host.querySelectorAll("button")].find(
      (button) => button.textContent === "Set group photo",
    )?.disabled,
  ).toBe(true);
});
it("a failed publication keeps the draft and offers refresh before retry", async () => {
  mocks.api.setChannelAnnouncement.mockRejectedValueOnce(
    new Error("revision conflict"),
  );
  await render();
  await click("Write announcement");
  await input("Welcome");
  await click("Preview");
  await click("Publish");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).toContain("Welcome");
});
it.each([true, false])(
  "unlocks dismissal when publishing authority retires (success=%s)",
  async (success) => {
    let finish!: () => void;
    mocks.api.setChannelAnnouncement.mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = () =>
            success ? resolve(empty()) : reject(new Error("rejected"));
        }),
    );
    const onSaving = vi.fn();
    const onDraft = vi.fn();
    const show = (canManage: boolean) =>
      act(async () =>
        root.render(
          createElement(ChannelMetadataSettings, {
            channelId: "group",
            canManage,
            onSaving,
            onDraft,
          }),
        ),
      );
    await show(true);
    await click("Write announcement");
    await input("Unread draft");
    await click("Preview");
    await click("Publish");
    expect(onSaving).toHaveBeenLastCalledWith(true);
    await show(false);
    expect(onSaving).toHaveBeenLastCalledWith(false);
    await act(async () => finish());
    expect(onDraft).toHaveBeenLastCalledWith({
      text: "Unread draft",
      revision: null,
    });
    expect(host.querySelector("textarea")).toBeNull();
    expect(onSaving).toHaveBeenLastCalledWith(false);
  },
);
it("does not apply a completed save to a replacement group", async () => {
  let finish!: (value: unknown) => void;
  mocks.api.setChannelAnnouncement.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await render();
  await click("Write announcement");
  await input("Welcome");
  await click("Preview");
  await click("Publish");
  await render("other");
  await act(async () =>
    finish({
      ...empty(),
      announcement: { content: "Wrong group", revision: "old" },
    }),
  );
  expect(host.textContent).not.toContain("Wrong group");
});

it("keeps an incomplete history query loading and retries within its editor lifetime", async () => {
  vi.useFakeTimers();
  try {
    mocks.api.channelMetadata
      .mockResolvedValueOnce({ ...empty(), query_pending: true })
      .mockResolvedValue({
        ...empty(),
        announcement: {
          content: "Ready after indexing",
          revision: "selected",
          author: "account",
          authored_at: 1,
        },
      });
    await render();
    expect(host.textContent).not.toContain("No group announcement");
    expect(
      [...host.querySelectorAll("button")].find(
        (button) => button.textContent === "Write announcement",
      )?.disabled,
    ).toBe(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(250);
    });
    expect(host.textContent).toContain("Ready after indexing");
    expect(mocks.api.channelMetadata).toHaveBeenCalledTimes(2);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(mocks.api.channelMetadata).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});
it("retires a pending-query retry when its group is replaced", async () => {
  vi.useFakeTimers();
  try {
    mocks.api.channelMetadata.mockResolvedValueOnce({
      ...empty(),
      query_pending: true,
    });
    await render("old");
    await render("replacement");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(mocks.api.channelMetadata.mock.calls.map((call) => call[2])).toEqual(
      ["old", "replacement"],
    );
  } finally {
    vi.useRealTimers();
  }
});

it("coalesces invalidations while the original metadata request is still running", async () => {
  let finish!: (value: unknown) => void;
  mocks.api.channelMetadata
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({
      ...empty(),
      announcement: {
        content: "Current notice",
        revision: "current",
        author: "account",
        authored_at: 1,
      },
    });
  await render();
  for (let n = 0; n < 5; n++) {
    mocks.state.channels = [
      {
        channel_id: "group",
        name: "Group",
        owner: "owner",
        member_count: 1,
        metadata: {
          ...empty(),
          announcement: {
            content: "changed",
            revision: String(n),
            author: "account",
            authored_at: n,
          },
        },
      },
    ];
    await render();
  }
  expect(mocks.api.channelMetadata).toHaveBeenCalledTimes(1);
  await act(async () =>
    finish({
      ...empty(),
      announcement: {
        content: "Stale notice",
        revision: "old",
        author: "account",
        authored_at: 0,
      },
    }),
  );
  expect(mocks.api.channelMetadata).toHaveBeenCalledTimes(2);
  expect(host.textContent).toContain("Current notice");
  expect(host.textContent).not.toContain("Stale notice");
});

it("reports a failed native dismissal and lets opening a publication acknowledge the current revision", async () => {
  vi.stubGlobal("isTauri", true);
  const value = {
    content: "Current notice",
    author: "another-account",
    revision: "second",
    authored_at: 2,
  };
  mocks.state.channels = [
    {
      channel_id: "group",
      name: "Group",
      owner: "someone",
      member_count: 1,
      metadata: { ...empty(), announcement: value },
    },
  ];
  const transport = mocks.invoke
    .mockRejectedValueOnce(new Error("could not read"))
    .mockResolvedValueOnce([])
    .mockRejectedValueOnce(new Error("disk full"))
    .mockResolvedValueOnce([["group", "second"]]);
  try {
    await act(async () =>
      root.render(
        createElement(
          "div",
          null,
          createElement(ChannelAnnouncementStrip, { channelId: "group" }),
          createElement(AnnouncementPublication, {
            channelId: "group",
            value: { ...value, revision: "first" },
          }),
        ),
      ),
    );
    const remind = () =>
      host.querySelector('[data-testid="group-announcement-reminder"]');
    expect(remind()).toBeTruthy();
    await act(async () => remind()!.querySelectorAll("button")[1].click());
    expect(mocks.setChatState).toHaveBeenCalledWith({
      error: expect.stringContaining("disk full"),
    });
    expect(remind()).toBeTruthy();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="announcement-publication"] button',
        )!
        .click(),
    );
    expect(transport).toHaveBeenLastCalledWith(
      "local_announcement_reminders",
      expect.objectContaining({
        request: { kind: "dismiss", channel: "group", revision: "second" },
      }),
    );
    expect(remind()).toBeNull();
  } finally {
    transport.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("retains unpublished text on cancel within the same authorized group", async () => {
  await render();
  await click("Write announcement");
  await input("Unpublished");
  await click("Preview");
  await click("Cancel");
  await click("Discard changes");
  expect(document.activeElement?.textContent).toBe("Cancel");
  await click("Cancel");
  await click("Resume announcement draft");
  expect(host.querySelector("textarea")?.value).toBe("Unpublished");
  expect(mocks.api.setChannelAnnouncement).not.toHaveBeenCalled();
});

it("removes only the confirmed cover revision", async () => {
  mocks.api.channelMetadata.mockResolvedValueOnce({
    ...empty(),
    cover: { content: "data:image/png;base64,AAAA", revision: "photo" },
  });
  mocks.api.setChannelCover.mockResolvedValueOnce(empty());
  await render();
  await click("Remove group photo");
  await click("Cancel");
  expect(mocks.api.setChannelCover).not.toHaveBeenCalled();
  await click("Remove group photo");
  await click("Remove");
  expect(mocks.api.setChannelCover).toHaveBeenCalledWith(
    "owner",
    "account",
    "group",
    null,
    "photo",
  );
  expect(host.textContent).not.toContain("Remove group photo");
});

it("reviews a stale draft against the latest publication before discarding it", async () => {
  const onDraft = vi.fn();
  mocks.api.channelMetadata.mockResolvedValueOnce({
    ...empty(),
    announcement: {
      content: "Newer",
      revision: "recent",
      author: "account",
      authored_at: 1,
    },
  });
  await act(async () =>
    root.render(
      createElement(ChannelMetadataSettings, {
        channelId: "group",
        canManage: true,
        initialDraft: { text: "Mine", revision: "old" },
        onDraft,
      }),
    ),
  );
  await click("Resume announcement draft");
  await click("Review my draft against this version");
  expect(onDraft).toHaveBeenLastCalledWith({
    text: "Mine",
    revision: "recent",
  });
  expect(host.querySelector("textarea")?.value).toBe("Mine");
  await click("Cancel");
  await click("Discard changes");
  await click("Discard changes");
  expect(onDraft).toHaveBeenLastCalledWith();
  await click("Delete announcement");
  await click("Cancel");
  expect(document.activeElement?.textContent).toBe("Delete announcement");
  expect(host.textContent).toContain("Newer");
  expect(mocks.api.setChannelAnnouncement).not.toHaveBeenCalled();
});
