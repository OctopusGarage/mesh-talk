// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { ChatMessage } from "@/store/chat";

const { historyApi, dialog } = vi.hoisted(() => ({
  historyApi: {
    ownerHistory: vi.fn(async () => [
      {
        id: "message-a",
        fromMe: false,
        who: "Alice",
        text: "private history from Alice",
        wallClock: 1,
        replyTo: null,
        file: null as ChatMessage["file"] | null,
        recalled: false,
        recalledText: null,
        sticker: null,
      },
    ]),
    fetchChannelHistoryPage: vi.fn(
      async (_id: string, _cursor: string | null) => ({
        status: "page",
        applied: 0,
        cursor: "older" as string | null,
      }),
    ),
    channelHistory: vi.fn(async () => {
      throw new Error("offline");
    }),
  },
  dialog: {
    ready: true,
    now: Date.now(),
    saved: {} as Record<string, string>,
    reveal: vi.fn(),
    onOpenChange: null as null | ((open: boolean) => void),
  },
}));

vi.mock("@/lib/api", () => ({ chat: historyApi }));
vi.mock("@/store/chat", () => ({
  useChat: (
    selector: (state: { ready: boolean; expiryNow: number }) => unknown,
  ) => selector({ ready: dialog.ready, expiryNow: dialog.now }),
  convKey: (conversation: { kind: string; id: string }) =>
    `${conversation.kind}:${conversation.id}`,
  captureChatOwnership: () => ({ owner: "me", current: () => true }),
  fromHistoryItem: (item: unknown) => item,
}));
vi.mock("@/store/fileAvailability", () => ({
  useFileAvailability: Object.assign(
    (selector: (state: { statuses: Record<string, unknown> }) => unknown) =>
      selector({ statuses: {} }),
    { getState: () => ({ statuses: {} }) },
  ),
  watchFileAvailability: () => () => {},
}));
vi.mock("@/lib/savedDownloads", () => ({
  useOriginals: () => new Set(["history-file"]),
  originalLocationLabel: () => "files.originalFolder",
  withOriginal: async (
    _id: string,
    _lease: unknown,
    activate: (path: string) => Promise<void>,
    unavailable: () => void,
  ) => {
    try {
      await activate("/work/photos");
    } catch {
      unavailable();
    }
  },
  useSavedDownloads: () => dialog.saved,
  savedDownloadPath: (key: string) => dialog.saved[key],
  useSavedDownloadPath: () => undefined,
  rememberSavedDownload: () => {},
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: dialog.reveal,
}));
vi.mock("./ClearHistoryButton", () => ({
  ClearHistoryButton: ({ onCleared }: { onCleared: () => void }) =>
    createElement("button", { onClick: onCleared }, "clear history"),
}));
vi.mock("./MediaPreview", () => ({ MediaPreview: () => null }));
vi.mock(import("./ReceiveProgress"), async (importOriginal) => ({
  ...(await importOriginal()),
  ReceiveProgress: () => null,
}));
vi.mock("@/components/ui/dialog", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange: (open: boolean) => void;
    }) => {
      dialog.onOpenChange = onOpenChange;
      return createElement("div", null, children);
    },
    DialogContent: Wrap,
    DialogHeader: Wrap,
    DialogTitle: Wrap,
    DialogDescription: Wrap,
    DialogTrigger: Wrap,
  };
});
vi.mock("@/components/ui/tabs", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Tabs: Wrap,
    TabsContent: Wrap,
    TabsList: Wrap,
    TabsTrigger: Wrap,
  };
});

import { ConversationHistoryDialog } from "./ConversationHistoryDialog";

it("does not show another conversation's rows after its history load fails", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "account", id: "alice", name: "Alice" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    expect(container.textContent).toContain("private history from Alice");

    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
    expect(container.textContent).not.toContain("private history from Alice");
  } finally {
    await act(async () => root.unmount());
  }
});

it("removes an expired row from an already open history dialog", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  dialog.now = Date.now();
  const expiring = {
    id: "expiring",
    fromMe: false,
    who: "Alice",
    text: "temporary history",
    wallClock: 1,
    replyTo: null,
    file: null,
    recalled: false,
    recalledText: null,
    sticker: null,
    expiresAtMs: dialog.now + 60_000,
  };
  historyApi.ownerHistory.mockResolvedValueOnce([expiring]);
  const view = () =>
    createElement(ConversationHistoryDialog, {
      conversation: { kind: "account", id: "alice", name: "Alice" },
    });
  try {
    await act(async () => root.render(view()));
    await act(async () => dialog.onOpenChange?.(true));
    expect(container.textContent).toContain("temporary history");
    dialog.now += 60_001;
    await act(async () => root.render(view()));
    expect(container.textContent).not.toContain("temporary history");
  } finally {
    await act(async () => root.unmount());
  }
});

it("requests one recent page and only fetches older on an explicit click", async () => {
  historyApi.fetchChannelHistoryPage.mockClear();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
    ]);
    const button = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Sync older messages",
    )!;
    await act(async () => button.click());
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
      ["group", "older"],
    ]);
  } finally {
    await act(async () => root.unmount());
  }
});

it("explains when an older peer cannot page channel history", async () => {
  historyApi.fetchChannelHistoryPage.mockClear();
  historyApi.fetchChannelHistoryPage.mockResolvedValueOnce({
    status: "unsupported",
    applied: 0,
    cursor: null,
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    expect(
      container.querySelector('[data-testid="history-compatibility-notice"]'),
    ).toBeTruthy();
    expect(container.textContent).toContain(
      i18n.t("history.remote_unsupported"),
    );
    expect(container.textContent).toContain(
      i18n.t("createChannel.checkForUpdate"),
    );
    const about = vi.fn();
    window.addEventListener("mesh-talk:open-about", about);
    const click = (text: string) =>
      act(async () =>
        Array.from(container.querySelectorAll("button"))
          .find((b) => b.textContent === text)!
          .click(),
      );
    try {
      await click(i18n.t("createChannel.checkForUpdate"));
      expect(about).toHaveBeenCalledOnce();
      await click(i18n.t("history.retryRemote"));
      expect(historyApi.fetchChannelHistoryPage).toHaveBeenCalledTimes(2);
    } finally {
      window.removeEventListener("mesh-talk:open-about", about);
    }
  } finally {
    await act(async () => root.unmount());
  }
});

it("does not retry preparing automatically or refresh after closing", async () => {
  historyApi.fetchChannelHistoryPage.mockClear();
  historyApi.fetchChannelHistoryPage.mockResolvedValueOnce({
    status: "preparing",
    applied: 0,
    cursor: null,
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    expect(historyApi.fetchChannelHistoryPage).toHaveBeenCalledTimes(1);
    let finish!: (page: {
      status: string;
      applied: number;
      cursor: string | null;
    }) => void;
    historyApi.fetchChannelHistoryPage.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    const retry = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Retry history request",
    )!;
    await act(async () => retry.click());
    expect(retry.disabled).toBe(true);
    expect(container.textContent).toContain("Loading");
    dialog.ready = false;
    try {
      await act(async () =>
        root.render(
          createElement(ConversationHistoryDialog, {
            conversation: { kind: "channel", id: "group", name: "Group" },
          }),
        ),
      );
      expect(retry.disabled).toBe(true);
      expect(container.textContent).toContain("History requests will resume");
    } finally {
      dialog.ready = true;
    }
    await act(async () => dialog.onOpenChange?.(false));
    const reads = historyApi.channelHistory.mock.calls.length;
    await act(async () =>
      finish({ status: "page", applied: 1, cursor: "older" }),
    );
    expect(historyApi.channelHistory.mock.calls.length).toBe(reads);
    expect(historyApi.fetchChannelHistoryPage).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
  }
});

it("resumes only the interrupted page and never auto-advances a settled cursor", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const view = async (ready: boolean) => {
    dialog.ready = ready;
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
  };
  historyApi.fetchChannelHistoryPage.mockClear();
  historyApi.fetchChannelHistoryPage
    .mockResolvedValueOnce({ status: "page", applied: 1, cursor: "next" })
    .mockRejectedValueOnce(new Error("offline"));
  try {
    await view(true);
    await act(async () => dialog.onOpenChange?.(true));
    await view(false);
    expect(container.textContent).toContain("Local history will refresh");
    expect(container.textContent).not.toContain("History requests will resume");
    await view(true);
    expect(historyApi.fetchChannelHistoryPage).toHaveBeenCalledTimes(1);
    const older = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Sync older messages",
    )!;
    await act(async () => older.click());
    await view(false);
    await view(true);
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
      ["group", "next"],
      ["group", "next"],
    ]);
  } finally {
    dialog.ready = true;
    await act(async () => root.unmount());
  }
});
it("offers a fresh recent retry after navigating beyond a blocked gap", async () => {
  historyApi.fetchChannelHistoryPage.mockClear();
  historyApi.fetchChannelHistoryPage
    .mockResolvedValueOnce({
      status: "blocked",
      applied: 0,
      cursor: "older-gap",
    })
    .mockResolvedValueOnce({ status: "page", applied: 1, cursor: null })
    .mockResolvedValueOnce({ status: "page", applied: 1, cursor: null });
  const container = document.createElement("div");
  const root = createRoot(container);
  const click = async (label: string) =>
    act(async () =>
      Array.from(container.querySelectorAll("button"))
        .find((b) => b.textContent === label)!
        .click(),
    );
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "channel", id: "group", name: "Group" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
    ]);
    await click("Sync older messages");
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
      ["group", "older-gap"],
    ]);
    expect(container.textContent).toContain("Retry recent messages");
    await click("Retry recent messages");
    expect(historyApi.fetchChannelHistoryPage.mock.calls).toEqual([
      ["group", null],
      ["group", "older-gap"],
      ["group", null],
    ]);
    expect(container.textContent).not.toContain("Retry recent messages");
  } finally {
    await act(async () => root.unmount());
  }
});

it("reveals a saved history attachment and reports a file manager failure in the dialog", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const [item] = await historyApi.ownerHistory();
  historyApi.ownerHistory.mockResolvedValueOnce([
    {
      ...item,
      file: {
        fileConv: "history-file",
        name: "document.txt",
        size: 10,
        media: false,
        mime: "text/plain",
      },
    },
  ]);
  dialog.saved = { "history-file": "/Downloads/document.txt" };
  dialog.reveal.mockRejectedValueOnce(new Error("File manager unavailable"));
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "account", id: "alice", name: "Alice" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    const button = [...container.querySelectorAll("button")].find(
      (item) => item.textContent === i18n.t("files.reveal"),
    )!;
    await act(async () => button.click());
    expect(dialog.reveal).toHaveBeenCalledExactlyOnceWith(
      "/Downloads/document.txt",
    );
    expect(container.textContent).toContain("File manager unavailable");
    expect(
      container.querySelector(
        '[data-testid="history-file-item"] [role="alert"]',
      ),
    ).toBeTruthy();
    await act(async () => button.click());
    expect(dialog.reveal).toHaveBeenCalledTimes(2);
    expect(container.textContent).not.toContain("File manager unavailable");
  } finally {
    await act(async () => root.unmount());
    dialog.saved = {};
    dialog.reveal.mockReset();
  }
});

it("reveals a sent folder from history without a saved download or available replica", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  const [item] = await historyApi.ownerHistory();
  historyApi.ownerHistory.mockResolvedValueOnce([
    {
      ...item,
      fromMe: true,
      file: {
        fileConv: "history-file",
        name: "photos.tar",
        size: 10,
        media: false,
        mime: "application/x-mesh-talk-directory-tar",
      },
    },
  ]);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "account", id: "alice", name: "Alice" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    const button = [...container.querySelectorAll("button")].find(
      (item) => item.textContent === i18n.t("files.originalFolder"),
    )!;
    expect(button.disabled).toBe(false);
    await act(async () => button.click());
    expect(dialog.reveal).toHaveBeenCalledWith("/work/photos");
    dialog.reveal.mockRejectedValueOnce(new Error("moved"));
    await act(async () => button.click());
    expect(container.textContent).toContain(
      i18n.t("files.originalUnavailable"),
    );
  } finally {
    await act(async () => root.unmount());
  }
});
it("retries a failed local read, filters links and removes cleared history", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const [item] = await historyApi.ownerHistory();
  historyApi.ownerHistory
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce([{ ...item, text: "https://example.org/read" }]);
  try {
    await act(async () =>
      root.render(
        createElement(ConversationHistoryDialog, {
          conversation: { kind: "account", id: "alice", name: "Alice" },
        }),
      ),
    );
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
    const link = () => host.querySelector("[data-testid=history-link-item]");
    expect(link()).toBeTruthy();
    const input = host.querySelector("input")!;
    const search = (value: string) =>
      act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    await search("not found");
    expect(link()).toBeNull();
    await search("example");
    expect(link()).toBeTruthy();
    await act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === "clear history")!
        .click(),
    );
    expect(link()).toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});
