// @vitest-environment jsdom
import {
  act,
  createElement,
  Profiler,
  type ProfilerOnRenderCallback,
} from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { MessageFavorite } from "@/lib/api/messageFavorites";
const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  tasks: [] as Promise<unknown>[],
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@/components/ui/button", async (original) => {
  const actual = await original<typeof import("@/components/ui/button")>();
  const React = await import("react");
  return {
    ...actual,
    Button: React.forwardRef<
      HTMLButtonElement,
      React.ComponentProps<typeof actual.Button>
    >((props, ref) =>
      React.createElement(actual.Button, {
        ...props,
        ref,
        onClick: (event) => {
          const result: unknown = props.onClick?.(event);
          if (result instanceof Promise) bridge.tasks.push(result);
        },
      }),
    ),
  };
});
vi.mock("./FavoriteEditor", () => ({
  FavoriteEditor: ({ onClose }: { onClose: () => void }) =>
    createElement(
      "button",
      { onClick: onClose, "data-testid": "cancel-editor" },
      "Cancel",
    ),
}));
import * as nativeVisibility from "@/lib/nativeWindowVisibility";
import { FavoritesDialog } from "./FavoritesDialog";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { useMessageFavorites } from "@/store/messageFavorites";
import {
  notifySyncInvalidation,
  subscribeDocumentInvalidation,
} from "@/lib/syncInvalidation";
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
const favorite: MessageFavorite = {
  id: "favorite",
  source: { kind: "account", target: "bob", message_ids: ["m"] },
  source_label: "Bob",
  messages: [
    {
      id: "m",
      who: "Bob",
      sender_name: "Bob",
      text: "saved",
      wall_clock: 1,
      expires_at_ms: null,
      sticker: null,
      file: null,
    },
  ],
  metadata: { title: "Saved", description: "", notes: {} },
  saved_at_ms: 1,
  revision: 1,
  device_id: "device",
};
const response = {
  status: "found",
  reference: { kind: "account", target: "bob", message_id: "m" },
  messages: [
    { id: "m", who: "Bob", text: "saved", wall_clock: 1, from_me: false },
  ],
};
let root: Root, host: HTMLDivElement;
let commits: ReturnType<typeof vi.fn<ProfilerOnRenderCallback>>;
let transport: ReturnType<typeof deferred<typeof response>>,
  delivery: ReturnType<typeof deferred<void>>;
let open: ReturnType<typeof vi.fn<ReturnType<typeof useChat.getState>["open"]>>;
async function click(testId: string) {
  const element = document.querySelector<HTMLButtonElement>(
    `[data-testid="${testId}"]`,
  );
  expect(element).not.toBeNull();
  await act(async () => {
    element!.click();
    if (testId === "open-message-favorites")
      await import("./FavoritesContents");
  });
}
async function textClick(text: string) {
  const button = [...document.querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === text,
  );
  expect(button, text).toBeDefined();
  await act(async () => button!.click());
}
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  bridge.tasks = [];
  commits = vi.fn<ProfilerOnRenderCallback>();
  vi.setSystemTime(new Date(2026, 0, 2, 12));
  transport = deferred();
  delivery = deferred();
  bridge.invoke.mockReset();
  bridge.invoke.mockImplementation(async (command) => {
    if (command === "owner_search_context") {
      const result = await transport.promise;
      await delivery.promise;
      return result;
    }
    if (command === "owner_inspect_message_favorites")
      return { existing: favorite, saved_message_ids: ["m"] };
    if (command === "owner_list_message_favorites")
      return { items: [favorite], has_more: false };
    return null;
  });
  useSettings.getState().installLocal({});
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 3,
  });
  open = vi.fn<ReturnType<typeof useChat.getState>["open"]>(async () => {});
  useChat.setState({
    ready: true,
    runEpoch: 1,
    identityEpoch: 2,
    active: { kind: "channel", id: "team", name: "Team" },
    open,
  });
  useMessageFavorites.setState({
    items: [favorite],
    loading: false,
    error: null,
    hasMore: false,
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(
        Profiler,
        { id: "favorites", onRender: commits },
        createElement(FavoritesDialog),
      ),
    ),
  );
  await click("open-message-favorites");
  await click("favorite-item");
});
afterEach(async () => {
  await act(async () => root.unmount());
  await act(async () => {
    transport.resolve(response);
    delivery.resolve();
    await Promise.all(bridge.tasks);
    vi.runOnlyPendingTimers();
  });
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
async function startOriginal() {
  const before = bridge.tasks.length;
  await textClick("View original");
  expect(
    bridge.tasks.length,
    "the real handler must retain its complete operation promise",
  ).toBe(before + 1);
  return { pending: bridge.tasks[before] };
}
it.each(["close", "edit", "owner", "conversation", "confirm", "failed read"])(
  "awaits the actual original-navigation consumer after %s retires it",
  async (mode) => {
    const { pending } = await startOriginal();
    let settled = false;
    void pending.finally(() => {
      settled = true;
    });
    if (mode === "close") {
      await textClick("Close");
      await act(async () =>
        useChat.setState({
          active: { kind: "channel", id: "replacement", name: "Replacement" },
        }),
      );
    } else if (mode === "failed read") {
      bridge.invoke.mockRejectedValueOnce(new Error("Read interrupted"));
      await act(async () => window.dispatchEvent(new Event("focus")));
    } else if (mode === "confirm") {
      await textClick("Remove favorite");
    } else if (mode === "conversation") {
      await act(async () =>
        useChat.setState({
          active: { kind: "channel", id: "replacement", name: "Replacement" },
        }),
      );
    } else if (mode === "edit") {
      await textClick("Edit notes");
      await click("cancel-editor");
      await click("favorite-item");
    } else await act(async () => useAuth.setState({ generation: 4 }));
    await act(async () => {
      transport.resolve(response);
      await vi.advanceTimersByTimeAsync(100);
    });
    expect(open).not.toHaveBeenCalled();
    expect(settled).toBe(false);
    await act(async () => {
      delivery.resolve();
      await pending;
    });
    expect(settled).toBe(true);
    expect(open).not.toHaveBeenCalled();
    if (mode === "close") {
      expect(
        document.querySelector('[data-testid="message-favorites"]'),
      ).toBeNull();
      expect(useChat.getState().active?.id).toBe("replacement");
    } else if (mode === "failed read") {
      expect(document.body.textContent).toContain("Retry");
    } else if (mode === "confirm") {
      expect(document.body.textContent).toContain("Cancel");
    } else if (mode === "edit" || mode === "conversation") {
      expect(
        document.querySelector('[data-testid="message-favorites"]'),
      ).not.toBeNull();
      const action = [...document.querySelectorAll("button")].find(
        (button) => button.textContent?.trim() === "View original",
      );
      expect(action?.disabled).toBe(false);
    } else expect(useAuth.getState().generation).toBe(4);
  },
);
it("retains the complete original task through real navigation before closing", async () => {
  const navigation = deferred<void>();
  open.mockImplementation(() => navigation.promise);
  const { pending } = await startOriginal();
  let settled = false;
  void pending.finally(() => {
    settled = true;
  });
  await act(async () => {
    transport.resolve(response);
    delivery.resolve();
  });
  expect(open).toHaveBeenCalledOnce();
  expect(open.mock.calls[0][0]).toMatchObject({ kind: "account", id: "bob" });
  expect(open.mock.calls[0][1]).toMatchObject({
    reference: response.reference,
  });
  expect(settled).toBe(false);
  expect(
    document.querySelector('[data-testid="message-favorites"]'),
  ).not.toBeNull();
  await act(async () => {
    navigation.resolve();
    await pending;
  });
  expect(settled).toBe(true);
  expect(
    document.querySelector('[data-testid="message-favorites"]'),
  ).toBeNull();
});

async function settleFavoritesList() {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(250);
  });
  expect(useMessageFavorites.getState().loading).toBe(false);
}
const listReads = () =>
  bridge.invoke.mock.calls.filter(
    ([command]) => command === "owner_list_message_favorites",
  ).length;
it("reads on open without waiting for the search debounce or issuing a second read", async () => {
  expect(listReads()).toBe(1);
  await settleFavoritesList();
  expect(listReads()).toBe(1);
});

it("does not commit one-second renders for settled non-expiring favorites contents", async () => {
  await settleFavoritesList();
  expect(document.body.textContent).toContain("saved");
  commits.mockClear();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(5_000);
  });
  expect(commits).not.toHaveBeenCalled();
});
it("does not reload a settled favorites list before sparse repair", async () => {
  await settleFavoritesList();
  const before = listReads();
  await act(async () => {
    await vi.advanceTimersByTimeAsync(60_000);
  });
  expect(listReads()).toBe(before);
});
it("ignores known sync-status invalidations but retains document and legacy refresh", async () => {
  await settleFavoritesList();
  const before = listReads();
  await act(async () =>
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "sync_status",
    }),
  );
  expect(listReads()).toBe(before);
  await act(async () =>
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    }),
  );
  expect(listReads()).toBe(before + 1);
  await act(async () =>
    notifySyncInvalidation({ owner: "alice", kind: "state" }),
  );
  expect(listReads()).toBe(before + 2);
});
it("refreshes mounted favorites on foreground activation", async () => {
  await settleFavoritesList();
  const before = listReads();
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(listReads()).toBe(before + 1);
});
it("recovers an initial query whose debounce elapsed while hidden", async () => {
  const state = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  try {
    const before = listReads();
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      await vi.advanceTimersByTimeAsync(300);
    });
    expect(listReads()).toBe(before);
    state.mockReturnValue("visible");
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(listReads()).toBe(before + 1);
  } finally {
    state.mockRestore();
  }
});
it.each(["hidden", "minimized"])(
  "parks list invalidations while %s and drops them on close",
  async (mode) => {
    await settleFavoritesList();
    const visibility = vi.spyOn(document, "visibilityState", "get");
    const minimized = vi.spyOn(nativeVisibility, "isNativeWindowMinimized");
    const park = async (value: boolean) => {
      visibility.mockReturnValue(
        mode === "hidden" && value ? "hidden" : "visible",
      );
      minimized.mockReturnValue(mode === "minimized" && value);
      await act(async () =>
        document.dispatchEvent(new Event("visibilitychange")),
      );
    };
    const invalidate = () =>
      act(async () =>
        notifySyncInvalidation({
          owner: "alice",
          kind: "state",
          scope: "documents",
        }),
      );
    try {
      const before = listReads();
      await park(true);
      for (let i = 0; i < 3; i++) await invalidate();
      expect(listReads()).toBe(before);
      await park(false);
      expect(listReads()).toBe(before + 1);
      await park(true);
      await invalidate();
      await textClick("Close");
      await park(false);
      expect(listReads()).toBe(before + 1);
    } finally {
      minimized.mockRestore();
      visibility.mockRestore();
    }
  },
);
it("refreshes once for a local removal and still notifies other document readers", async () => {
  await settleFavoritesList();
  const before = listReads();
  const observer = vi.fn();
  const stop = subscribeDocumentInvalidation("alice", observer);
  try {
    await act(async () => useMessageFavorites.getState().remove(favorite));
    expect(
      bridge.invoke.mock.calls.filter(
        ([cmd]) => cmd === "owner_remove_message_favorite",
      ),
    ).toHaveLength(1);
    expect(observer).toHaveBeenCalledOnce();
    expect(listReads()).toBe(before + 1);
  } finally {
    stop();
  }
});

it("retains an independent document change during a local mutation's refresh", async () => {
  await settleFavoritesList();
  const held = deferred<{ items: MessageFavorite[]; has_more: boolean }>();
  const previous = bridge.invoke.getMockImplementation()!;
  let reads = 0;
  bridge.invoke.mockImplementation((command, ...args) => {
    if (command === "owner_list_message_favorites") {
      reads++;
      return reads === 1
        ? held.promise
        : Promise.resolve({
            items: [{ ...favorite, revision: 3 }],
            has_more: false,
          });
    }
    return previous(command, ...args);
  });
  let removal!: Promise<void>;
  await act(async () => {
    removal = useMessageFavorites.getState().remove(favorite);
  });
  await act(async () =>
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    }),
  );
  expect(reads).toBe(1);
  await act(async () => {
    held.resolve({ items: [], has_more: false });
    await removal;
  });
  expect(reads).toBe(2);
  expect(useMessageFavorites.getState().items[0]?.revision).toBe(3);
});
it("coalesces a document arrival during a held list read into one non-overlapping follow-up", async () => {
  await settleFavoritesList();
  const held = deferred<{ items: MessageFavorite[]; has_more: boolean }>();
  const previous = bridge.invoke.getMockImplementation()!;
  let reads = 0;
  bridge.invoke.mockImplementation((command, ...args) => {
    if (command === "owner_list_message_favorites") {
      reads++;
      return reads === 1
        ? held.promise
        : Promise.resolve({
            items: [{ ...favorite, revision: 2 }],
            has_more: false,
          });
    }
    return previous(command, ...args);
  });
  await act(async () =>
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    }),
  );
  expect(reads).toBe(1);
  await act(async () => {
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    });
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    });
  });
  expect(reads).toBe(1);
  await act(async () => held.resolve({ items: [favorite], has_more: false }));
  expect(reads).toBe(2);
  expect(useMessageFavorites.getState().items[0]?.revision).toBe(2);
});

it("does not resurrect expired detail after wall rollback and document refresh", async () => {
  await act(async () => root.unmount());
  vi.setSystemTime(10_000);
  const expiring: MessageFavorite = {
    ...favorite,
    messages: [
      {
        ...favorite.messages[0],
        text: "short-lived saved body",
        expires_at_ms: 10_500,
      },
    ],
  };
  bridge.invoke.mockImplementation(async (command) =>
    command === "owner_list_message_favorites"
      ? { items: [expiring], has_more: false }
      : null,
  );
  useMessageFavorites.setState({ items: [expiring], loading: false });
  root = createRoot(host);
  await act(async () => root.render(createElement(FavoritesDialog)));
  await click("open-message-favorites");
  await click("favorite-item");
  expect(document.body.textContent).toContain("short-lived saved body");
  await act(async () => {
    await vi.advanceTimersByTimeAsync(500);
  });
  expect(document.body.textContent).not.toContain("short-lived saved body");
  vi.setSystemTime(8_000);
  const before = listReads();
  await act(async () => {
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    });
  });
  expect(listReads()).toBeGreaterThan(before);
  expect(document.body.textContent).not.toContain("short-lived saved body");
});

it("keeps the query on Back and searches by filename when managing a stored copy", async () => {
  const invoke = bridge.invoke.getMockImplementation()!;
  const name = "📎".repeat(201) + ".png";
  bridge.invoke.mockImplementation(async (command, ...args) => {
    if (command === "owner_favorite_storage")
      return {
        path: "/private",
        online: true,
        offset: 0,
        total: 1,
        retained: 1,
        bytes: 10,
        files: [
          {
            file_conv: "retained",
            name,
            size: 10,
            retained: true,
            observed_replicas: 0,
          },
        ],
      };
    return invoke(command, ...args);
  });
  await textClick("Back");
  const search = () =>
    document.querySelector<HTMLInputElement>(
      '[data-testid="favorites-search"]',
    )!;
  await act(async () => {
    const input = search();
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "original");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await textClick("Favorite storage");
  await act(async () => {
    await import("./FavoriteStoragePanel");
  });
  await textClick("Back");
  expect(search().value).toBe("original");
  await textClick("Favorite storage");
  await textClick("Search by filename");
  expect(search().value).toBe("📎".repeat(200));
});

it("only requests attachment status for the visible detail page", async () => {
  const messages = Array.from({ length: 21 }, (_, index) => ({
    ...favorite.messages[0],
    id: "m" + index,
    file: {
      name: "page-" + index + ".png",
      file_conv: "file-" + index,
      size: 100,
      media: true,
      mime: "image/png",
    },
  }));
  const item = {
    ...favorite,
    messages,
    source: { ...favorite.source, message_ids: messages.map((m) => m.id) },
  };
  await textClick("Back");
  await act(async () => {
    useMessageFavorites.setState({ items: [item] });
  });
  const requested = () =>
    bridge.invoke.mock.calls
      .filter(([cmd]) => cmd === "owner_favorite_file_status")
      .map(([, args]) => args.fileConv);
  await click("favorite-item");
  expect(requested()).toHaveLength(20);
  expect(requested()).not.toContain("file-20");
  await textClick("2");
  expect(requested().slice(20)).toEqual(["file-20"]);
  expect(document.querySelector('[aria-current="page"]')?.textContent).toBe(
    "2",
  );
  await act(async () => {
    useMessageFavorites.setState({
      items: [
        {
          ...item,
          revision: item.revision + 1,
          messages: messages.map((message, index) =>
            index === 0
              ? {
                  ...message,
                  file: null,
                  text: "First message after refresh",
                }
              : message,
          ),
        },
      ],
    });
  });
  expect(document.querySelector('[aria-current="page"]')).toBeNull();
  expect(document.body.textContent).toContain("First message after refresh");
});

it("requires confirmation, then retains the favorite when removal fails and allows retry", async () => {
  await settleFavoritesList();
  const confirm = async () => {
    const buttons = [...document.querySelectorAll("button")].filter(
      (b) => b.textContent?.trim() === "Remove favorite",
    );
    await act(async () => buttons[buttons.length - 1]!.click());
  };
  await textClick("Remove favorite");
  await textClick("Cancel");
  expect(
    bridge.invoke.mock.calls.some(
      ([name]) => name === "owner_remove_message_favorite",
    ),
  ).toBe(false);
  await textClick("Remove favorite");
  bridge.invoke.mockRejectedValueOnce(new Error("cannot remove"));
  await confirm();
  expect(document.body.textContent).toContain("cannot remove");
  expect(document.activeElement?.textContent).toBe("Cancel");
  await confirm();
  expect(document.body.textContent).not.toContain("View original");
});

it("keeps detail open when inspection fails or the source disappears", async () => {
  await settleFavoritesList();
  bridge.invoke.mockRejectedValueOnce(new Error("cannot inspect"));
  await textClick("Edit notes");
  expect(document.body.textContent).toContain("cannot inspect");
  bridge.invoke.mockResolvedValueOnce({ existing: null });
  await textClick("Retry");
  expect(document.body.textContent).toContain(
    "Message content is no longer available",
  );
  expect(document.querySelector('[data-testid="cancel-editor"]')).toBeNull();
});

it.each(["missing", "error"])(
  "does not navigate to an unavailable original (%s)",
  async (mode) => {
    if (mode === "error")
      bridge.invoke.mockRejectedValueOnce(new Error("unavailable"));
    const { pending } = await startOriginal();
    await act(async () => {
      transport.resolve({ ...response, messages: [] });
      delivery.resolve();
      await pending;
    });
    expect(open).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("View original");
  },
);

it("shows matching annotations and requests the next page with the same query", async () => {
  await settleFavoritesList();
  await textClick("Back");
  const input = document.querySelector<HTMLInputElement>(
    '[data-testid="favorites-search"]',
  )!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "note");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  bridge.invoke.mockResolvedValueOnce({
    items: [
      {
        ...favorite,
        metadata: { ...favorite.metadata, notes: { m: "Note for Bob" } },
      },
    ],
    has_more: true,
  });
  await settleFavoritesList();
  expect(document.body.textContent).toContain("Note for Bob");
  const before = listReads();
  await textClick("Load more");
  expect(listReads()).toBe(before + 1);
  expect(input.value).toBe("note");
});

it("opens saved posts separately and returns to the message list", async () => {
  await settleFavoritesList();
  await textClick("Back");
  bridge.invoke.mockResolvedValueOnce([[], false]);
  await textClick("Saved posts");
  expect(bridge.invoke).toHaveBeenCalledWith(
    "nearby_favorites",
    expect.objectContaining({ offset: 0 }),
  );
  await textClick("Back to posts");
  expect(
    document.querySelector('[data-testid="favorites-search"]'),
  ).not.toBeNull();
});

it.each([
  ["remove", false],
  ["inspect", false],
  ["remove", true],
  ["inspect", true],
] as const)(
  "discards a late %s response after leaving detail (success %s)",
  async (mode, success) => {
    await settleFavoritesList();
    const pending = deferred<void>();
    if (mode === "remove") await textClick("Remove favorite");
    bridge.invoke.mockImplementationOnce(async () => {
      await pending.promise;
      if (success) return { existing: favorite };
      throw new Error("stale failure");
    });
    if (mode === "remove") {
      const choices = [...document.querySelectorAll("button")].filter(
        (b) => b.textContent?.trim() === "Remove favorite",
      );
      await act(async () => choices[choices.length - 1].click());
    } else await textClick("Edit notes");
    await textClick("Back");
    await act(async () => pending.resolve());
    expect(document.body.textContent).not.toContain("stale failure");
    expect(
      document.querySelector('[data-testid="favorites-search"]'),
    ).not.toBeNull();
  },
);

it("refuses an expired message in the original context", async () => {
  const { pending } = await startOriginal();
  const expired = { ...response.messages[0], expires_at_ms: Date.now() - 1 };
  await act(async () => {
    transport.resolve({ ...response, messages: [expired] });
    delivery.resolve();
    await pending;
  });
  expect(open).not.toHaveBeenCalled();
});
it("keeps the open favorite when newer results push it onto the next page", async () => {
  const before = listReads();
  bridge.invoke
    .mockResolvedValueOnce({
      items: Array.from({ length: 20 }, (_, n) => ({
        ...favorite,
        id: "new-" + n,
      })),
      has_more: true,
    })
    .mockResolvedValueOnce({ items: [favorite], has_more: false });
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(listReads()).toBe(before + 2);
  expect(document.body.textContent).toContain("View original");
  expect(useMessageFavorites.getState().items[20]?.id).toBe(favorite.id);
});
it("retries a timed out favorite without waiting for the older read", async () => {
  const held = deferred<{ items: MessageFavorite[]; has_more: boolean }>();
  bridge.invoke.mockReturnValueOnce(held.promise);
  await act(async () => window.dispatchEvent(new Event("focus")));
  await act(async () => {
    await vi.advanceTimersByTimeAsync(10001);
  });
  await textClick("Retry");
  expect(document.body.textContent).toContain("View original");
  await act(async () => held.resolve({ items: [], has_more: false }));
  expect(document.body.textContent).toContain("View original");
});
it("keeps the copy failure visible on Back, dismisses it, and reports interrupted transfers separately", async () => {
  await settleFavoritesList();
  await textClick("Back");
  const file = {
    name: "manual.pdf",
    file_conv: "manual",
    size: 22,
    media: false,
    mime: "application/pdf",
  };
  const item = { ...favorite, messages: [{ ...favorite.messages[0], file }] };
  const base = bridge.invoke.getMockImplementation()!;
  bridge.invoke.mockImplementation(async (cmd, ...args) => {
    if (cmd === "owner_favorite_file_status") return "card_only";
    if (cmd === "owner_retain_favorite_file") {
      if (args[0].importLocal) throw Error("wrong local file");
      return "card_only";
    }
    if (cmd === "owner_list_message_favorites")
      return { items: [item], has_more: false };
    return base(cmd, ...args);
  });
  await act(async () => useMessageFavorites.setState({ items: [item] }));
  await click("favorite-item");
  await textClick("Choose matching file");
  expect(document.body.textContent).toContain("manual.pdf · wrong local file");
  await textClick("Back");
  expect(document.body.textContent).toContain("wrong local file");
  await textClick("Dismiss");
  expect(document.body.textContent).not.toContain("wrong local file");
  await click("favorite-item");
  await textClick("Keep offline");
  expect(document.querySelector('[role="status"]')?.textContent).toContain(
    "manual.pdf",
  );
  await textClick("Dismiss");
  expect(document.body.textContent).not.toContain("Dismiss");
});
it("cancels removal with Escape and refocuses the trigger", async () => {
  await settleFavoritesList();
  await textClick("Remove favorite");
  await act(async () => {
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement?.textContent).toBe("Remove favorite");
  expect(
    bridge.invoke.mock.calls.every(
      ([cmd]) => cmd !== "owner_remove_message_favorite",
    ),
  ).toBe(true);
});
it("clears a workspace search on Escape and restores list focus through a background refresh", async () => {
  const { Dialog } = await import("@/components/ui/dialog");
  const { WorkspaceProvider } = await import("../WorkspacePanel");
  const { default: Contents } = await import("./FavoritesContents");
  const onClose = vi.fn();
  await act(async () =>
    root.render(
      createElement(
        Dialog,
        { open: true },
        createElement(
          WorkspaceProvider,
          { value: true },
          createElement(Contents, { onClose }),
        ),
      ),
    ),
  );
  await settleFavoritesList();
  const row = document.querySelector<HTMLButtonElement>(
    '[data-testid="favorite-item"]',
  )!;
  const list = row.closest<HTMLElement>("[aria-busy]")!;
  list.scrollTop = 23;
  list.dispatchEvent(new Event("scroll"));
  row.focus();
  await act(async () => useMessageFavorites.setState({ loading: true }));
  expect(document.activeElement).toBe(list);
  await act(async () => useMessageFavorites.setState({ loading: false }));
  expect(document.activeElement).toBe(
    document.querySelector('[data-testid="favorite-item"]'),
  );
  const search = document.querySelector<HTMLInputElement>(
    '[data-testid="favorites-search"]',
  )!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(search, "notes");
    search.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await settleFavoritesList();
  await act(async () => {
    search.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(search.value).toBe("");
  expect(search.isConnected).toBe(true);
});
it.each(["back", "more"])(
  "limits overflow recovery to one automatic page before %s",
  async (mode) => {
    await settleFavoritesList();
    const other = { ...favorite, id: "new" };
    const initial = listReads();
    bridge.invoke.mockResolvedValueOnce({
      items: [{ ...other, id: "next" }],
      has_more: true,
    });
    await act(async () =>
      useMessageFavorites.setState({ items: [other], hasMore: true }),
    );
    expect(listReads()).toBe(initial + 1);
    if (mode === "back") {
      await textClick("Back");
      expect(
        document.querySelector('[data-testid="favorites-search"]'),
      ).toBeTruthy();
    } else {
      await textClick("Load more");
      expect(listReads()).toBe(initial + 2);
      expect(
        document.querySelector('[data-testid="favorites-search"]'),
      ).toBeNull();
    }
  },
);
it("returns to search after a failed detail refresh without removing the saved entry", async () => {
  await settleFavoritesList();
  const pane = document.querySelector<HTMLElement>("[data-expiry-clock]")!;
  Object.defineProperty(pane, "clientHeight", { value: 150 });
  pane.scrollTop = 42;
  pane.dispatchEvent(new Event("scroll"));
  await act(async () => useMessageFavorites.setState({ error: "unavailable" }));
  expect(document.body.textContent).toContain("unavailable");
  await textClick("Back");
  expect(
    document.querySelector('[data-testid="favorites-search"]'),
  ).toBeTruthy();
  expect(useMessageFavorites.getState().items).toContain(favorite);
});

it("keeps the favorite open when another navigation supersedes the original while loading", async () => {
  const navigation = deferred<void>();
  open.mockImplementation(() => navigation.promise);
  const { pending } = await startOriginal();
  await act(async () => {
    transport.resolve(response);
    delivery.resolve();
  });
  expect(open).toHaveBeenCalledOnce();
  await act(async () => {
    useChat.setState((s) => ({ activeRequest: s.activeRequest + 1 }));
    navigation.resolve();
    await pending;
  });
  expect(document.body.textContent).toContain(
    i18n.t("search.navigationCancelled"),
  );
  expect(
    document.querySelector('[data-testid="message-favorites"]'),
  ).toBeTruthy();
});

it("restores detail controls after a refresh and leaves a removed item when the list is exhausted", async () => {
  await settleFavoritesList();
  const region = document.querySelector<HTMLElement>(
    '[data-testid="message-favorites"]',
  )!;
  region.setAttribute("data-active-workspace", "true");
  region.tabIndex = -1;
  const pane = document.querySelector<HTMLElement>("[data-expiry-clock]")!;
  Object.defineProperties(pane, {
    clientHeight: { value: 140 },
    scrollHeight: { value: 500 },
  });
  pane.scrollTop = 77;
  pane.dispatchEvent(new Event("scroll"));
  const edit = document.querySelector<HTMLButtonElement>(
    '[data-workspace-row^="edit:"]',
  )!;
  edit.focus();
  await act(async () => useMessageFavorites.setState({ loading: true }));
  expect(document.activeElement).toBe(region);
  pane.scrollTop = 0;
  await act(async () => useMessageFavorites.setState({ loading: false }));
  expect(pane.scrollTop).toBe(77);
  expect(document.activeElement).toBe(
    document.querySelector('[data-workspace-row^="back:"]'),
  );
  await textClick("Remove favorite");
  await act(async () => useMessageFavorites.setState({ loading: true }));
  region.focus();
  await act(async () => useMessageFavorites.setState({ loading: false }));
  expect(document.activeElement?.textContent).toBe(i18n.t("common.cancel"));
  await act(async () =>
    useMessageFavorites.setState({ items: [], hasMore: false }),
  );
  expect(
    document.querySelector('[data-testid="favorites-search"]'),
  ).toBeTruthy();
  expect(document.querySelector("[data-expiry-clock]")).toBeNull();
});

it("leaves the saved list closed when the runtime goes offline before the shortcut is used", async () => {
  await act(async () => root.render(null));
  await act(async () => useChat.setState({ ready: false }));
  await act(async () => root.render(createElement(FavoritesDialog)));
  const before = listReads();
  await click("open-message-favorites");
  expect(
    document.querySelector('[data-testid="message-favorites"]'),
  ).toBeNull();
  expect(listReads()).toBe(before);
});
