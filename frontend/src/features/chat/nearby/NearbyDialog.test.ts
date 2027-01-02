// @vitest-environment jsdom
import { act, Activity, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import i18n from "@/lib/i18n";
import type { NearbyBoard } from "@/lib/api/nearby";
import { useChat } from "@/store/chat";
import { useContactPolicy } from "@/store/contactPolicy";
import { usePrivacy } from "@/store/privacy";
import { useState } from "react";
import type { ForumDraft } from "./ForumEditor";
import { ForumShortcut, ForumPage } from "./NearbyDialog";
function NearbyDialog({ ready }: { ready: boolean }) {
  const [parked, setParked] = useState<ForumDraft | null>(null);
  const [open, setOpen] = useState(false);
  if (!ready && open) setOpen(false);
  return open && ready
    ? createElement(ForumPage, {
        parked,
        setParked,
        onClose: () => setOpen(false),
      })
    : createElement(ForumShortcut, { ready, onOpen: () => setOpen(true) });
}

const session = vi.hoisted(() => ({ current: true }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
  Channel: class {
    onmessage?: (device: string | null) => void;
  },
}));
vi.mock(import("@/store/ownership"), async (importOriginal) => ({
  ...(await importOriginal()),
  captureRuntimeOwner: () => ({
    owner: "owner",
    generation: 1,
    run: 1,
    current: () => session.current,
  }),
}));

const post = {
  id: "post",
  device: "author-device",
  author: "Author",
  revision: 2,
  preview: "Latest preview",
  owned: false,
  cached: true,
  updated: 0,
};
let board: NearbyBoard;
let root: Root;
let host: HTMLElement;
let read: () => Promise<{ body: string; revision: number }>;
const button = (label: string) => {
  const buttons = [...document.querySelectorAll("button")];
  const match =
    buttons.find((b) => b.textContent === label) ??
    buttons.find(
      (b) =>
        b.getAttribute("aria-label") === label ||
        b.textContent?.includes(label),
    );
  expect(match, label).toBeDefined();
  return match!;
};
const changeMembership = () =>
  act(async () => {
    const contacts = useContactPolicy.getState().contacts;
    useContactPolicy.setState({
      contacts: contacts.other
        ? {}
        : { other: { account_id: "other", name: "Other" } },
    });
  });
const flushForum = () =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(250);
  });
const click = (label: string) =>
  act(async () => {
    button(label).click();
    if (label === "Forum") await import("./NearbyContents");
  });
beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  await i18n.changeLanguage("en");
  session.current = true;
  useChat.setState({ peers: [] });
  usePrivacy.getState().reset();
  useContactPolicy.getState().reset();
  board = {
    discussions: true,
    more: false,
    sharing: false,
    peers: [],
    posts: [post],
  };
  read = async () => ({ body: "Last verified copy", revision: 1 });
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd, args) => {
      if (cmd === "nearby_board") {
        if ((args as { offset: number }).offset > 0)
          return {
            ...board,
            more: false,
            posts: [{ ...post, id: "earlier", preview: "Earlier post" }],
          };
        return board;
      }
      if (cmd === "nearby_favorite") return { post, saved_revision: null };
      if (cmd === "nearby_read") return read();
      if (cmd === "nearby_write") {
        const { body } = args as { body: string | null };
        board = {
          ...board,
          posts: body ? [{ ...post, owned: true, preview: body }] : [],
        };
      }
      if (cmd === "nearby_scope")
        board = { ...board, scope: (args as { scope: "lan" }).scope };
      if (cmd === "nearby_share")
        board = { ...board, sharing: (args as { enabled: boolean }).enabled };
    });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () =>
    root.render(createElement(NearbyDialog, { ready: true })),
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
});

it("opens only on demand, shows cached fallback status, closes the matching view", async () => {
  expect(invoke).not.toHaveBeenCalled();
  expect(button("Forum").getAttribute("aria-description")).toBe("Experimental");
  await act(async () => {
    button("Forum").focus();
    await import("./NearbyContents");
  });
  expect(invoke).not.toHaveBeenCalled();
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  await click("Forum");
  const stage = i18n.t("earlyAccess.experimental");
  expect(host.querySelector("button")?.textContent).not.toContain(stage);
  expect(
    document.querySelector('main h2 svg[data-stage="experimental"]'),
  ).not.toBeNull();
  const dialog = document.querySelector("main");
  expect(dialog).not.toBeNull();
  expect(dialog?.querySelector("h2")?.textContent).not.toContain(stage);
  const call = vi.mocked(invoke).mock.calls[0];
  expect(call).toEqual([
    "nearby_board",
    { owner: "owner", view: expect.any(String), open: true, offset: 0 },
  ]);
  await click("Available offline");
  expect(document.body.textContent).toContain("Last verified copy");
  expect(document.body.textContent).toContain("previously saved revision");
  expect(button("Save post").disabled).toBe(true);
  expect(invoke).toHaveBeenCalledWith("nearby_board", {
    ...call[1],
    open: false,
  });
  await act(async () => root.render(null));
  expect(invoke).toHaveBeenCalledWith("nearby_close", {
    owner: "owner",
    view: (call[1] as { view: string }).view,
  });
});

it("publishes locally while sharing is paused, and explicitly enables sharing", async () => {
  await click("Forum");
  expect(document.body.textContent).toContain("private offline copies");
  await click("Write a post");
  const input = document.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, "offline post");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  vi.mocked(invoke).mockRejectedValueOnce(new Error("Lost confirmation"));
  await click("Publish");
  const lost = vi
    .mocked(invoke)
    .mock.calls.find(([cmd]) => cmd === "nearby_write");
  expect(document.querySelector("textarea")?.value).toBe("offline post");
  await click("Publish");
  const retried = vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "nearby_write")[1];
  expect(retried).toEqual(lost);
  expect(invoke).toHaveBeenCalledWith("nearby_write", {
    owner: "owner",
    id: expect.stringMatching(/^[0-9a-f]{32}$/),
    revision: 0,
    body: "offline post",
  });
  expect(document.body.textContent).toContain("offline post");
  const sharing = document.querySelector("select")!;
  expect(sharing.value).toBe("off");
  await act(async () => {
    sharing.value = "lan";
    sharing.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(sharing.value).toBe("lan");
});

it("keeps unqualified desktop builds off discussion commands and creation controls", async () => {
  board = {
    ...board,
    discussions: false,
    posts: [{ ...post, author_key: "4".repeat(64) }],
  };
  await click("Forum");
  await click("Write a post");
  expect(host.textContent).not.toContain(i18n.t("discussion.allow"));
  expect(host.textContent).not.toContain(i18n.t("discussion.manage"));
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(
        ([cmd]) => cmd === "nearby_discussion" || cmd === "nearby_relays",
      ),
  ).toBe(false);
});

it("opens discussion only on explicit publication without authorizing post redistribution", async () => {
  await click("Forum");
  await click("Write a post");
  await setText(document.querySelector("textarea")!, "public topic");
  const permission = [
    ...document.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
  ].find((row) =>
    row.closest("label")?.textContent?.includes(i18n.t("discussion.allow")),
  )!;
  expect(permission.checked).toBe(false);
  await act(async () => permission.click());
  const scope = () =>
    [...document.querySelectorAll("select")].find((field) =>
      field.closest("label")?.textContent?.includes(i18n.t("discussion.scope")),
    );
  expect(scope()?.value).toBe("lan");
  await act(async () => {
    const field = scope()!;
    field.value = "all_eligible";
    field.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(scope()?.value).toBe("all_eligible");
  await act(async () => permission.click());
  expect(scope()).toBeUndefined();
  await act(async () => permission.click());
  expect(scope()?.value).toBe("lan");
  await click("Publish");
  expect(invoke).toHaveBeenCalledWith("nearby_write", {
    id: expect.any(String),
    owner: "owner",
    view: expect.any(String),
    body: "public topic",
    revision: 0,
    discussion: "lan",
  });
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: expect.objectContaining({ kind: "carry" }),
    }),
  );
});

it("watches discussion changes only for the open post and never probes on a private read", async () => {
  const key = "5".repeat(64);
  board = { ...board, scope: "off", posts: [{ ...post, author_key: key }] };
  let closed = false;
  const original = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "nearby_discussion")
      return closed ? { status: "closed" } : { status: "absent" };
    return original(cmd, args);
  });
  await click("Forum");
  const watch = vi
    .mocked(invoke)
    .mock.calls.find(([name]) => name === "nearby_watch")![1] as {
    view: string;
    discussion: { onmessage: () => void };
  };
  const reads = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([name]) => name === "nearby_discussion");
  expect(reads()).toHaveLength(0);
  await click("Available offline");
  expect(reads()).toEqual([
    [
      "nearby_discussion",
      {
        owner: "owner",
        view: watch.view,
        id: post.id,
        authorKey: key,
        action: { kind: "read", after: null },
      },
    ],
  ]);
  expect(host.textContent).toContain(i18n.t("discussion.disclosure"));
  closed = true;
  await act(async () => watch.discussion.onmessage());
  expect(host.textContent).toContain(i18n.t("discussion.closed"));
  expect(reads()).toHaveLength(2);
  await act(async () => root.render(null));
  await act(async () => watch.discussion.onmessage());
  expect(reads()).toHaveLength(2);
});

it("retires an in-flight body when the same local user's runtime changes", async () => {
  let resolve!: (value: { body: string; revision: number }) => void;
  read = () =>
    new Promise((done) => {
      resolve = done;
    });
  await click("Forum");
  await click("Latest preview");
  session.current = false;
  await act(async () => resolve({ body: "retired body", revision: 2 }));
  expect(document.body.textContent).not.toContain("retired body");
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_board"),
  ).toHaveLength(1);
});

it("retains an open article displaced by newer posts using only adjacent local summaries", async () => {
  await click("Forum");
  await click("Latest preview");
  expect(document.body.textContent).toContain("Last verified copy");
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board") {
      const { offset } = args as { offset: number };
      return Promise.resolve(
        offset === 128
          ? board
          : {
              ...board,
              more: true,
              posts: [{ ...post, id: "newer", preview: "Newer article" }],
            },
      );
    }
    return base(cmd, args, opt);
  });
  await click("Refresh");
  expect(invoke).toHaveBeenCalledWith(
    "nearby_board",
    expect.objectContaining({ offset: 128, open: false }),
  );
  expect(document.body.textContent).toContain("Last verified copy");
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_read"),
  ).toHaveLength(1);
});
it("pages through the local index while every author is offline", async () => {
  board.more = true;
  await click("Forum");
  await click("Next page");
  expect(document.body.textContent).toContain("Earlier post");
  expect(document.body.textContent).not.toContain("Latest preview");
  await click("Previous page");
  expect(document.body.textContent).toContain("Latest preview");
  expect(invoke).not.toHaveBeenCalledWith("nearby_refresh", expect.anything());
});

it("keeps the saved revision as an edit precondition and requires confirmation to withdraw", async () => {
  board.posts = [{ ...post, owned: true }];
  read = async () => ({ body: "My text", revision: 2 });
  await click("Forum");
  await click("Latest preview");
  await click("Edit");
  const input = document.querySelector("textarea")!;
  expect(input.value).toBe("My text");
  vi.mocked(invoke).mockRejectedValueOnce(new Error("Author storage is full"));
  await click("Save");
  expect(document.body.textContent).not.toContain("Review concurrent edits");
  expect(document.querySelector("textarea")?.value).toBe("My text");
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "storage is full",
  );
  await click("Save");
  expect(invoke).toHaveBeenCalledWith("nearby_write", {
    owner: "owner",
    id: "post",
    revision: 2,
    body: "My text",
  });
  await click("My text");
  await click("Withdraw");
  await click("Cancel");
  expect(document.body.textContent).toContain("My text");
  await click("Withdraw");
  expect(document.activeElement).toBe(button("Cancel"));
  await escapeFrom(button("Cancel"));
  expect(document.activeElement).toBe(button("Withdraw"));
  await click("Withdraw");
  await click("Confirm withdrawal");
  expect(invoke).toHaveBeenCalledWith("nearby_write", {
    owner: "owner",
    id: "post",
    revision: 2,
    body: null,
  });
  expect(document.body.textContent).toContain("Waiting for a reachable device");
});

it("advances an author's cursor without another body request", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_refresh")
      return Promise.resolve({
        next: (args as { before: number | null }).before === null ? 31 : null,
      });
    return base(cmd, args, opt);
  });
  board.peers = [post.device];
  await click("Forum");
  const history = button("Older posts from Author").closest("details")!;
  history.open = true;
  await escapeFrom(button("Older posts from Author"));
  expect(history.open).toBe(false);
  expect(document.activeElement).toBe(history.querySelector("summary"));
  history.open = true;
  await click("Older posts from Author");
  expect(invoke).toHaveBeenCalledWith("nearby_refresh", {
    owner: "owner",
    view: expect.any(String),
    device: post.device,
    before: 31,
  });
  expect(document.body.textContent).not.toContain("Older posts");
  await click("Refresh");
  expect(document.body.textContent).toContain("Older posts from Author");
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it("navigates beyond a fully filtered intermediate page", async () => {
  board.more = true;
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board" && (args as { offset: number }).offset === 128)
      return Promise.resolve({ ...board, posts: [], more: true });
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Next page");
  await click("Next page");
  expect(document.body.textContent).toContain("Earlier post");
});

it("rechecks changes in peer routes and hides a selected post when its author becomes ineligible", async () => {
  const peer = {
    user_id: post.device,
    name: "Author",
    account_id: post.author,
    addr: "127.0.0.1:1000",
    post_office: false,
    discovered_on_lan: true,
  };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  board.peers = [peer.user_id];
  const refreshes = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_refresh");
  vi.useFakeTimers();
  await act(async () => useChat.setState({ peers: [peer] }));
  await flushForum();
  expect(refreshes()).toHaveLength(1);
  await act(async () =>
    useChat.setState({ peers: [{ ...peer, name: "Renamed" }] }),
  );
  expect(refreshes()).toHaveLength(1);
  await act(async () =>
    useChat.setState({ peers: [{ ...peer, addr: "127.0.0.1:2000" }] }),
  );
  await flushForum();
  expect(refreshes()).toHaveLength(2);
  const callsBeforeUnrelatedChanges = vi.mocked(invoke).mock.calls.length;
  await act(async () => {
    useChat.setState({ peers: useChat.getState().peers });
    useContactPolicy.setState({ loading: true });
    usePrivacy.setState({ loading: true });
  });
  expect(vi.mocked(invoke).mock.calls).toHaveLength(
    callsBeforeUnrelatedChanges,
  );
  await click("Latest preview");
  expect(document.body.textContent).toContain("Last verified copy");
  await click("Back to posts");
  await click("Latest preview");
  // A displaced selection gets a bounded visibility check, never a second body fetch.
  const before = vi.mocked(invoke).getMockImplementation()!;
  const lookup = vi.fn();
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    const query = (args as { query?: { post?: string; author?: string } })
      ?.query;
    if (cmd === "nearby_board" && query?.post) {
      lookup(query);
      return Promise.resolve({
        ...board,
        posts: board.peers.length ? [post] : [],
      });
    }
    return before(cmd, args, opt);
  });
  const reads = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_read")
      .length;
  const previousReads = reads();
  board = { ...board, posts: [], more: true };
  await changeMembership();
  expect(lookup).toHaveBeenCalledWith(
    expect.objectContaining({ post: post.id, author: post.author }),
  );
  expect(document.body.textContent).toContain("Last verified copy");
  expect(reads()).toBe(previousReads);
  board = { ...board, posts: [], peers: [], more: false };
  await changeMembership();
  expect(document.body.textContent).not.toContain("Last verified copy");
  expect(document.body.textContent).toContain("Waiting for a reachable device");
  board = { ...board, posts: [post], peers: [peer.user_id] };
  await act(async () =>
    usePrivacy.setState({
      snapshot: {
        owner: "owner",
        version: 1,
        invisible: false,
        allowed_accounts: [],
      },
    }),
  );
  expect(document.body.textContent).toContain("Latest preview");
  expect(refreshes()).toHaveLength(3);
});

it("opens a fresh view after a failed initial snapshot and resets an exhausted local page", async () => {
  vi.mocked(invoke).mockRejectedValueOnce(new Error("Snapshot unavailable"));
  await click("Forum");
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "Snapshot unavailable",
  );
  board.more = true;
  await click("Refresh");
  expect(document.body.textContent).toContain("Latest preview");
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board" && (args as { offset: number }).offset > 0)
      return Promise.resolve({ ...board, posts: [], more: false });
    return base(cmd, args, opt);
  });
  await click("Next page");
  expect(document.body.textContent).toContain("Latest preview");
  expect(document.body.textContent).not.toContain("Previous page");
  expect(vi.mocked(invoke).mock.lastCall).toEqual([
    "nearby_board",
    expect.objectContaining({ open: false, offset: 0 }),
  ]);
});

it("drops a late initial board after close without contacting any of its peers", async () => {
  let complete!: (value: NearbyBoard) => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise<NearbyBoard>((resolve) => {
      complete = resolve;
    }),
  );
  await click("Forum");
  await act(async () => root.render(null));
  await act(async () => complete({ ...board, peers: [post.device] }));
  expect(invoke).not.toHaveBeenCalledWith("nearby_refresh", expect.anything());
  expect(document.querySelector("[role=dialog]")).toBeNull();
});

it("keeps an empty draft local and cancels it without a write", async () => {
  await click("Forum");
  await click("Write a post");
  expect(button("Publish").disabled).toBe(true);
  await act(async () => {
    document
      .querySelector("form")!
      .dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
  });
  await click("Cancel");
  expect(invoke).not.toHaveBeenCalledWith("nearby_write", expect.anything());
  expect(document.body.textContent).toContain("Latest preview");
});

it("requires a new open after the runtime becomes ready again", async () => {
  await click("Forum");
  await act(async () =>
    root.render(createElement(NearbyDialog, { ready: false })),
  );
  expect(document.querySelector("[role=dialog]")).toBeNull();
  vi.mocked(invoke).mockClear();
  const trigger = button("Forum");
  expect(trigger.getAttribute("aria-disabled")).toBe("true");
  await act(async () => trigger.focus());
  expect(document.activeElement).toBe(trigger);
  await click("Forum");
  expect(document.querySelector("[role=dialog]")).toBeNull();
  await act(async () =>
    root.render(createElement(NearbyDialog, { ready: true })),
  );
  expect(invoke).not.toHaveBeenCalled();
  await click("Forum");
  expect(document.body.textContent).toContain("Latest preview");
});

it("retains an edit when the post leaves the current page", async () => {
  read = async () => ({ body: "Last verified copy", revision: 2 });
  board.posts = [{ ...post, owned: true }];
  await click("Forum");
  await click("Latest preview");
  await click("Edit");
  board = {
    ...board,
    posts: [
      {
        ...post,
        id: "different-post",
        device: "other-device",
        preview: "Another post",
      },
    ],
  };
  await changeMembership();
  expect(document.querySelector("textarea")?.value).toContain(
    "Last verified copy",
  );
  await click("Cancel");
  await click("Another post");
  expect(document.querySelector("textarea")).toBeNull();
  expect(document.body.textContent).toContain("Last verified copy");
});

it("keeps the verified reader open when a sibling serves the same account post", async () => {
  await click("Forum");
  await click("Latest preview");
  board = { ...board, posts: [{ ...post, device: "sibling-device" }] };
  await changeMembership();
  expect(document.querySelector("textarea")).toBeNull();
  expect(document.body.textContent).toContain("Last verified copy");
  expect(button("Back to posts")).toBeDefined();
});

it("retains the signed saved copy across a browsing cache clear and removes it explicitly", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let saved = true;
  let concurrentChange = true;
  const item = {
    post,
    withdrawn: true,
    saved_revision: 1,
    saved_digest: "reviewed-digest",
    body: "Private offline copy",
    images: [],
  };
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_cache_bytes") return Promise.resolve(1024);
    if (cmd === "nearby_clear_cache") {
      board = { ...board, posts: [] };
      return Promise.resolve();
    }
    if (cmd === "nearby_favorites")
      return Promise.resolve([saved ? [item] : [], false]);
    if (cmd === "nearby_favorite") return Promise.resolve({ ...item });
    if (cmd === "nearby_remove_bookmark") {
      expect(args).toMatchObject({ expectedCopy: [1, "reviewed-digest"] });
      if (concurrentChange) {
        concurrentChange = false;
        Object.assign(item, { note: "Newer note" });
        return Promise.resolve(false);
      }
      if ((args as { expectedNote: string }).expectedNote !== "Newer note")
        return Promise.resolve(false);
      saved = false;
      return Promise.resolve(true);
    }
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Clear browsing cache");
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_clear_cache",
    expect.anything(),
  );
  await click("Clear browsing cache and keep saved posts?");
  await click("Saved posts");
  await click("Latest preview");
  expect(document.body.textContent).toContain("Private offline copy");
  expect(document.body.textContent).toContain("Withdrawn by author");
  await click("Remove from saved posts");
  await click("Remove");
  expect(document.body.textContent).toContain(i18n.t("nearby.savedChanged"));
  await click("Remove from saved posts");
  await click("Remove");
  expect(document.body.textContent).toContain("No saved posts yet.");
});

const unavailable = {
  kind: "authorization",
  message:
    "authorization: Nearby author is unavailable or this connection is ineligible",
};

it("keeps discovery quiet, reports manual misses and recovers on refresh", async () => {
  board.peers = ["offline", post.device];
  let offline = true;
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd !== "nearby_refresh") return base(cmd, args, opt);
    if (offline && (args as { device: string }).device === "offline")
      return Promise.reject(unavailable);
    return Promise.resolve({ next: null });
  });
  await click("Forum");
  expect(invoke).toHaveBeenCalledWith(
    "nearby_refresh",
    expect.objectContaining({ device: post.device }),
  );
  const partial = "Some sources couldn’t be refreshed";
  expect(document.body.textContent).not.toContain(partial);
  expect(document.querySelector('[role="alert"]')).toBeNull();
  await click("Refresh");
  expect(document.body.textContent).toContain(partial);
  expect(document.querySelector('[role="alert"]')).toBeNull();
  offline = false;
  await click("Refresh");
  expect(document.body.textContent).not.toContain(partial);
  await click(post.preview);
  expect(document.body.textContent).toContain("Last verified copy");
});

it.each([
  unavailable,
  { kind: "invalid-input", message: "invalid input: Post body unavailable" },
])("offers retry on the affected row for $kind", async (failure) => {
  board.posts = [{ ...post, cached: false }];
  read = async () => {
    throw failure;
  };
  await click("Forum");
  await click(post.preview);
  expect(document.querySelector('[role="alert"]')).toBeNull();
  expect(button("Retry").closest("li")?.textContent).toContain(post.preview);
  expect(invoke).not.toHaveBeenCalledWith("nearby_personal", expect.anything());
  read = async () => ({ body: "Recovered post", revision: 2 });
  await click("Retry");
  expect(document.body.textContent).toContain("Recovered post");
  expect(document.body.textContent).not.toContain("temporarily unavailable");
});

it("suppresses unavailable prefetches but reports unexpected read errors", async () => {
  board.peers = [post.device];
  board.posts = [{ ...post, cached: false }];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  read = async () => {
    throw unavailable;
  };
  await click("Forum");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  expect(invoke).toHaveBeenCalledWith("nearby_read", expect.anything());
  expect(document.querySelector('[role="alert"]')).toBeNull();
  expect(document.body.textContent).not.toContain("temporarily unavailable");
  read = async () => {
    throw new Error("Database error");
  };
  await click(post.preview);
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "Database error",
  );
});

async function setText(
  field: HTMLTextAreaElement | HTMLInputElement,
  value: string,
) {
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      Object.getPrototypeOf(field),
      "value",
    )!.set!.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("resolves the displayed conflicting heads with the reviewed body and permits retry on rejection", async () => {
  board.posts = [{ ...post, owned: true }];
  const image = "b".repeat(64);
  const body =
    "\u001emesh-forum-markdown/1\n" +
    image +
    " 3\n\n![art](mesh-image:" +
    image +
    ")";
  const heads = [
    { head: "first", body: "first body", markdown: false },
    { head: "second", body, markdown: true },
  ];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_conflicts") return Promise.resolve(heads);
    if (cmd === "nearby_conflict_images") return Promise.resolve(["YWJj"]);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click(post.preview);
  await click("Review concurrent edits");
  const select = document.querySelector("select")!;
  await act(async () => {
    select.value = "1";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(document.querySelector('img[alt="art"]')?.getAttribute("src")).toBe(
    "data:image/jpeg;base64,YWJj",
  );
  await click("Use this version");
  const field = document.querySelector("textarea")!;
  expect(field.value).toContain(image);
  await setText(field, "");
  expect(button("Save merged version").disabled).toBe(true);
  await setText(field, "![new](mesh-image:" + "f".repeat(64) + ")");
  expect(button("Save merged version").disabled).toBe(true);
  expect(document.body.textContent).toContain(i18n.t("workspace.mergeImage"));
  await setText(field, "Merged text");
  await click("Review concurrent edits");
  expect(field.value).toBe("Merged text");
  await click("Use this version");
  await click("Cancel");
  expect(field.value).toBe("Merged text");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  vi.mocked(invoke).mockRejectedValueOnce(Error("heads changed"));
  await click("Save merged version");
  expect(document.body.textContent).toContain("heads changed");
  expect(button("Save merged version").disabled).toBe(true);
  await click(i18n.t("nearby.refresh"));
  expect(field.value).toBe("Merged text");
  await click("Save merged version");
  expect(invoke).toHaveBeenCalledWith("nearby_resolve", {
    owner: "owner",
    id: post.id,
    heads: ["first", "second"],
    body: "Merged text",
    markdown: false,
  });
  expect(document.querySelector("textarea")).toBeNull();
});

it("keeps a private note editable after a failed save and returns to the previous saved page when the last item is removed", async () => {
  board.posts = [{ ...post, cached: false }];
  let removed = false;
  const item = {
    post,
    withdrawn: false,
    saved_revision: 2,
    body: "Offline body",
    note: "draft",
  };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites") {
      const { offset } = args as { offset: number };
      return Promise.resolve(
        offset
          ? [removed ? [] : [item], false]
          : [[{ ...item, saved_revision: null }], true],
      );
    }
    if (cmd === "nearby_favorite") return Promise.resolve(item);
    if (cmd === "nearby_remove_bookmark") removed = true;
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Save post");
  expect(invoke).toHaveBeenCalledWith("nearby_bookmark", {
    owner: "owner",
    device: post.device,
    id: post.id,
  });
  await click("Saved posts");
  expect(document.body.textContent).toContain("Waiting for offline content");
  await click("Next page");
  await click("Latest preview");
  await setText(document.querySelector("textarea")!, "private update");
  vi.mocked(invoke).mockRejectedValueOnce(Error("storage busy"));
  const save = () =>
    act(async () =>
      [...document.querySelectorAll("button")]
        .find((b) => b.textContent === "Save")!
        .click(),
    );
  await save();
  expect(document.body.textContent).toContain("storage busy");
  await save();
  expect(invoke).toHaveBeenCalledWith("nearby_set_saved_note", {
    owner: "owner",
    author: post.author,
    id: post.id,
    note: "private update",
    expected: "draft",
  });
  await click("Remove from saved posts");
  await click("Remove");
  expect(document.body.textContent).toContain("Waiting for offline content");
  expect(document.body.textContent).not.toContain("Previous page");
  await click("Back to posts");
  read = async () => ({ body: "Latest body", revision: post.revision });
  await click(post.preview);
  await click("Save post");
  expect(document.body.textContent).toContain("Post added to saved posts");
});

it("rechecks conflicting versions after failure and reports when another device has already resolved them", async () => {
  board.posts = [{ ...post, owned: true }];
  await click("Forum");
  await click(post.preview);
  vi.mocked(invoke).mockRejectedValueOnce(Error("conflicts unavailable"));
  await click("Review concurrent edits");
  expect(document.body.textContent).toContain("conflicts unavailable");
  vi.mocked(invoke).mockResolvedValueOnce([]);
  await click("Review concurrent edits");
  expect(document.body.textContent).toContain("No conflicting versions");
  expect(document.querySelector("textarea")).toBeNull();
});

it("recovers from a saved listing failure and keeps the list available on a rejected detail read", async () => {
  await click("Forum");
  vi.mocked(invoke).mockRejectedValueOnce(Error("unavailable catalog"));
  await click("Saved posts");
  expect(document.body.textContent).toContain("unavailable catalog");
  await click("Back to posts");
  const stale = {
    post,
    withdrawn: false,
    saved_revision: 1,
    body: "offline",
    current: false,
  };
  vi.mocked(invoke).mockResolvedValueOnce([[stale], false]);
  await click("Saved posts");
  expect(document.body.textContent).toContain("previously saved revision");
  vi.mocked(invoke).mockRejectedValueOnce(Error("read failed"));
  await click(post.preview);
  expect(document.body.textContent).toContain("read failed");
  vi.mocked(invoke).mockResolvedValueOnce(stale);
  await click(post.preview);
  expect(document.body.textContent).toContain("offline");
  await click("Saved posts");
  expect(button(post.preview)).toBeDefined();
});

it("refreshes only an invalidated device, refreshes all on a global change and ignores retired subscriptions", async () => {
  const peers = ["device-a", "device-b"];
  board = { ...board, peers, scope: "all_eligible" };
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  const watch = vi
    .mocked(invoke)
    .mock.calls.find(([cmd]) => cmd === "nearby_watch")!;
  const { updates } = watch[1] as {
    updates: { onmessage: (device: string | null) => void };
  };
  const refreshed = () =>
    vi
      .mocked(invoke)
      .mock.calls.filter(([cmd]) => cmd === "nearby_refresh")
      .map(([, args]) => (args as { device: string }).device);
  expect(refreshed()).toEqual(peers);
  vi.useFakeTimers();
  const boards = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_board")
      .length;
  const initial = boards();
  await act(async () => {
    for (let i = 0; i < 100; i++) {
      useContactPolicy.setState({ contacts: {} });
      updates.onmessage(peers[0]);
    }
    await vi.advanceTimersByTimeAsync(249);
  });
  expect(boards()).toBe(initial);
  await flushForum();
  expect(boards()).toBe(initial + 2);
  expect(refreshed()).toEqual([...peers, peers[0]]);
  await act(async () => {
    updates.onmessage(null);
    updates.onmessage(peers[1]);
  });
  await flushForum();
  expect(refreshed()).toEqual([...peers, peers[0], ...peers]);
  updates.onmessage(peers[0]);
  await act(async () => root.render(null));
  const count = vi.mocked(invoke).mock.calls.length;
  updates.onmessage(peers[0]);
  await flushForum();
  expect(invoke).toHaveBeenCalledTimes(count);
});

it("previews cache size and clears only after confirmation", async () => {
  await click("Forum");
  vi.mocked(invoke).mockResolvedValueOnce(128);
  await click("Clear browsing cache");
  expect(document.body.textContent).toContain("128");
  await click("Cancel");
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_clear_cache",
    expect.anything(),
  );
  vi.mocked(invoke).mockResolvedValueOnce(128);
  await click("Clear browsing cache");
  await click("Clear browsing cache and keep saved posts?");
  expect(invoke).toHaveBeenCalledWith("nearby_clear_cache", { owner: "owner" });
  expect(document.body.textContent).not.toContain("128");
});

it("allows retry after a bookmark fails", async () => {
  read = async () => ({ body: "Latest body", revision: post.revision });
  await click("Forum");
  await click("Available offline");
  vi.mocked(invoke).mockRejectedValueOnce(new Error("save failed"));
  await click("Save post");
  expect(document.body.textContent).toContain("save failed");
  await click("Save post");
  expect(document.body.textContent).toContain("Post added to saved posts");
});

it("bookmarks an uncached post from the index without reading it first", async () => {
  board.posts = [{ ...post, cached: false }];
  await click("Forum");
  await click("Save post");
  expect(document.body.textContent).toContain("Post added to saved posts");
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it.each(["savedGone", "receiptFailed"])(
  "distinguishes bookmark receipt %s from an offline copy",
  async (key) => {
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
      cmd !== "nearby_favorite"
        ? base(cmd, args, opt)
        : key === "savedGone"
          ? Promise.resolve(null)
          : Promise.reject(new Error("read failed")),
    );
    await click("Forum");
    await click("Save post");
    expect(document.body.textContent).toContain(i18n.t("nearby." + key));
    expect(document.body.textContent).not.toContain(
      i18n.t("nearby.savedComplete"),
    );
  },
);

it("ignores a delayed offline receipt after the board changes", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_favorite"
      ? pending.then(() => ({
          post,
          saved_revision: post.revision,
          body: "Old copy",
        }))
      : base(cmd, args, opt),
  );
  await click("Forum");
  await click("Save post");
  board = { ...board, posts: [] };
  await changeMembership();
  await act(async () => finish());
  expect(document.body.textContent).not.toContain(
    i18n.t("nearby.savedComplete"),
  );
});

it("reports a failed subscription without losing cached entries", async () => {
  board.scope = "lan";
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_watch"
      ? Promise.reject(new Error("watch unavailable"))
      : base(cmd, args, opt),
  );
  await click("Forum");
  expect(document.body.textContent).toContain("watch unavailable");
  expect(document.body.textContent).toContain("Latest preview");
});

it("ignores a read failure after account retirement", async () => {
  read = async () => {
    session.current = false;
    throw new Error("stale read");
  };
  await click("Forum");
  await click("Available offline");
  expect(document.body.textContent).not.toContain("stale read");
  const before = vi.mocked(invoke).mock.calls.length;
  await click("Available offline");
  expect(invoke).toHaveBeenCalledTimes(before);
});

it.each(["My name", ""])(
  "shows the current name on an owned post (%s)",
  async (display_name) => {
    const { useAuth } = await import("@/store/auth");
    const previous = useAuth.getState().user;
    try {
      useAuth.setState({
        user: { id: "owner", username: "mylogin", display_name },
      });
      board.posts = [{ ...post, owned: true }];
      await click("Forum");
      expect(document.body.textContent).toContain(display_name || "mylogin");
    } finally {
      useAuth.setState({ user: previous });
    }
  },
);

it("keeps Moments separate, read-only for visitors and scoped to the open view", async () => {
  const { MomentsDialog } = await import("./MomentsDialog");
  await act(async () =>
    root.render(createElement(MomentsDialog, { ready: true })),
  );
  expect(invoke).not.toHaveBeenCalled();
  expect(button("Moments").getAttribute("aria-description")).toBe(
    "Experimental",
  );
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "moment_feed")
      return {
        audience: "snapshot",
        readers: 1,
        more: false,
        peers: ["peer"],
        posts: [{ ...post, stamp: 1, text: "Private photo", images: [] }],
      };
    if (cmd === "moment_refresh") throw new Error("offline");
  });
  await act(async () => {
    button("Moments").click();
    await import("./MomentsContents");
  });
  expect(document.body.textContent).toContain("Private photo");
  expect(
    document.querySelector('button[aria-label="Delete moment"]'),
  ).toBeNull();
  await click("My moments");
  expect(invoke).toHaveBeenCalledWith(
    "moment_feed",
    expect.objectContaining({ author: "me" }),
  );
  await click("New moment");
  expect(document.body.textContent).toContain("Verified devices · 1");
  await setText(document.querySelector("textarea")!, "hello");
  await click("Publish");
  expect(invoke).toHaveBeenCalledWith(
    "moment_write",
    expect.objectContaining({
      owner: "owner",
      view: expect.any(String),
      body: { text: "hello", images: [] },
    }),
  );
  expect(invoke).not.toHaveBeenCalledWith("nearby_write", expect.anything());
});

it("reports local read, partial refresh and recovery separately and scopes a kept draft to the runtime", async () => {
  const { MomentsDialog } = await import("./MomentsDialog");
  const render = async (key: string, ready = true) =>
    act(async () => root.render(createElement(MomentsDialog, { key, ready })));
  await render("first");
  let failRead = true,
    partial = true;
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "moment_feed") {
      if (failRead) throw new Error("unavailable");
      return {
        audience: "snapshot",
        readers: 0,
        more: false,
        peers: ["a", "b"],
        posts: [],
      };
    }
    if (
      cmd === "moment_refresh" &&
      partial &&
      (args as { device: string }).device === "b"
    )
      throw new Error("unreachable");
    if (cmd === "moment_refresh") return [false, false];
  });
  await act(async () => {
    button("Moments").click();
    await import("./MomentsContents");
  });
  expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
  failRead = false;
  await click("Retry");
  expect(document.body.textContent).toContain(i18n.t("moments.partial"));
  partial = false;
  await click("Refresh");
  expect(document.body.textContent).toContain(i18n.t("moments.updated"));
  let finish!: (value: unknown) => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await click("Refresh");
  expect(button("Refresh").disabled).toBe(true);
  expect(document.body.textContent).toContain(i18n.t("moments.refreshing"));
  expect(document.body.textContent).not.toContain(i18n.t("moments.updated"));
  await act(async () =>
    finish({
      audience: "snapshot",
      readers: 0,
      more: false,
      peers: [],
      posts: [],
    }),
  );
  expect(button("Refresh").disabled).toBe(false);
  expect(document.body.textContent).toContain(i18n.t("moments.noPeers"));
  await click("New moment");
  expect(document.body.textContent).toContain(i18n.t("moments.private"));
  await setText(document.querySelector("textarea")!, "Private draft");
  await click("Keep draft");
  await render("first", false);
  await render("first");
  await click("Moments");
  await click("Resume draft");
  expect(document.querySelector("textarea")?.value).toBe("Private draft");
  await render("second");
  await click("Moments");
  await click("New moment");
  expect(document.querySelector("textarea")?.value).toBe("");
});

async function openMomentsPage(posts: object[]) {
  const { MomentsDialog } = await import("./MomentsDialog");
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "moment_write")
      return (args as { remove?: string }).remove ? "deleted" : "published";
    if (cmd !== "moment_feed") return;
    const { offset } = args as { offset: number };
    return {
      audience: "snapshot",
      readers: 1,
      peers: [],
      posts: offset ? [] : posts,
      more: offset === 0 && posts.length === 8,
    };
  });
  await act(async () =>
    root.render(createElement(MomentsDialog, { ready: true })),
  );
  await act(async () => {
    button("Moments").click();
    await import("./MomentsContents");
  });
}

async function reopenMoments() {
  const { MomentsDialog } = await import("./MomentsDialog");
  for (const ready of [false, true]) {
    await act(async () => root.render(createElement(MomentsDialog, { ready })));
  }
  await click("Moments");
}

it("identifies an interrupted photo after the standalone editor unmounts", async () => {
  await openMomentsPage([]);
  await click("New moment");
  const media = await import("./forumContent");
  await setText(document.querySelector("textarea")!, "Keep my photo");
  let finish!: () => void;
  const prepare = vi.spyOn(media, "prepareForumImage").mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = () => resolve({ data: "YQ==", bytes: 1, digest: "a" });
      }),
  );
  try {
    const input =
      document.querySelector<HTMLInputElement>('input[type="file"]')!;
    Object.defineProperty(input, "files", {
      value: [new File(["x"], "lake.jpg")],
    });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await reopenMoments();
    await act(async () => finish());
    await click("Resume draft");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "lake.jpg",
    );
    expect(button("Publish").disabled).toBe(true);
    await click(i18n.t("common.dismiss"));
    expect(document.body.textContent).not.toContain("lake.jpg");
    expect(button("Publish").disabled).toBe(false);
  } finally {
    prepare.mockRestore();
  }
});

it.each(["success", "failure"])(
  "reconciles late delete %s with the reopened standalone feed",
  async (outcome) => {
    const posts = [
      {
        ...post,
        owned: true,
        id: "own",
        stamp: 1,
        images: [],
        text: "My post",
      },
    ];
    await openMomentsPage(posts);
    await click("Delete moment");
    let finish!: () => void;
    vi.mocked(invoke).mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = () => {
            if (outcome === "failure") reject(new Error("offline"));
            else {
              posts.pop();
              resolve("deleted");
            }
          };
        }),
    );
    await act(async () => {
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === "Delete moment")!
        .click();
    });
    await reopenMoments();
    expect(document.querySelector("article")).toBeTruthy();
    await act(async () => finish());
    if (outcome === "failure")
      expect(document.querySelector("article")?.textContent).toContain(
        i18n.t("moments.deleteFailed"),
      );
    else {
      expect(document.querySelector("article")).toBeNull();
      expect(document.body.textContent).toContain(i18n.t("moments.deleted"));
    }
  },
);

it("keeps only the chosen photo after an invalid image, removal and Escape", async () => {
  await openMomentsPage([]);
  await click("New moment");
  const media = await import("./forumContent");
  const prepare = vi
    .spyOn(media, "prepareForumImage")
    .mockRejectedValueOnce(new Error("invalid"))
    .mockResolvedValueOnce({ data: "YQ==", bytes: 1, digest: "a" })
    .mockResolvedValueOnce({ data: "Yg==", bytes: 1, digest: "b" });
  try {
    const input =
      document.querySelector<HTMLInputElement>('input[type="file"]')!;
    const choose = async () => {
      await click(i18n.t("nearby.addImage"));
      Object.defineProperty(input, "files", {
        configurable: true,
        value: [new File(["x"], "test.jpg")],
      });
      await act(async () => {
        input.dispatchEvent(new Event("change", { bubbles: true }));
      });
    };
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(prepare).not.toHaveBeenCalled();
    await choose();
    expect(document.body.textContent).toContain(i18n.t("nearby.imageError"));
    await choose();
    await choose();
    expect(button(i18n.t("nearby.addImage")).disabled).toBe(true);
    await click(
      i18n.t("common.remove") + " · " + i18n.t("moments.photo", { number: 1 }),
    );
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(invoke).not.toHaveBeenCalledWith("moment_write", expect.anything());
    await click("Resume draft");
    await click("Publish");
    expect(invoke).toHaveBeenCalledWith(
      "moment_write",
      expect.objectContaining({ body: { text: "", images: ["Yg=="] } }),
    );
  } finally {
    prepare.mockRestore();
  }
});

it("pages through Moments, previews a photo and retries a confirmed deletion", async () => {
  await openMomentsPage(
    Array.from({ length: 8 }, (_, i) => ({
      ...post,
      id: String(i),
      owned: true,
      stamp: 1,
      text: "Photo " + i,
      images: ["YQ=="],
    })),
  );
  await click(i18n.t("nearby.next"));
  expect(invoke).toHaveBeenCalledWith(
    "moment_feed",
    expect.objectContaining({ offset: 8 }),
  );
  // The last page disappeared between reads. Recover the previous page automatically.
  expect(invoke).toHaveBeenLastCalledWith(
    "moment_feed",
    expect.objectContaining({ offset: 0 }),
  );
  expect(document.body.textContent).toContain("Photo 0");
  const image = document.querySelector<HTMLImageElement>("article img[alt]")!;
  await act(async () => image.closest("button")!.click());
  const preview = document.querySelectorAll('[role="dialog"]');
  expect(preview).toHaveLength(2);
  expect(preview[1].querySelector("img")?.src).toBe(image.src);
  await act(async () => {
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await click("Delete moment");
  await click("Cancel");
  expect(invoke).not.toHaveBeenCalledWith("moment_write", expect.anything());
  await click("Delete moment");
  vi.mocked(invoke).mockRejectedValueOnce(new Error("offline"));
  const confirm = async () =>
    act(async () => {
      const buttons = [
        ...document.querySelectorAll<HTMLButtonElement>("button"),
      ];
      buttons.find((b) => b.textContent === "Delete moment")!.click();
    });
  await confirm();
  expect(document.body.textContent).toContain(i18n.t("moments.deleteFailed"));
  await confirm();
  expect(invoke).toHaveBeenCalledWith(
    "moment_write",
    expect.objectContaining({ owner: "owner", body: null, remove: "0" }),
  );
  expect(document.body.textContent).toContain(i18n.t("moments.deleted"));
});

it("does not read or publish Moments without an active owner", async () => {
  const ownership = await import("@/store/ownership");
  const lease = ownership.captureRuntimeOwner();
  const capture = vi
    .spyOn(ownership, "captureRuntimeOwner")
    .mockReturnValue({ ...lease, owner: null });
  try {
    await openMomentsPage([]);
    expect(invoke).not.toHaveBeenCalled();
    await click("New moment");
    expect(button("New moment").disabled).toBe(true);
    expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
    await click("Refresh");
    expect(button("Refresh").disabled).toBe(false);
    expect(invoke).not.toHaveBeenCalled();
    capture.mockReturnValue(lease);
    await click("Retry");
    expect(button("New moment").disabled).toBe(false);
    expect(document.body.textContent).not.toContain(
      i18n.t("common.loadFailed"),
    );
  } finally {
    capture.mockRestore();
  }
});

it.each(["initial", "failed", "refresh", "reread", "write"])(
  "retires an outstanding Moments %s when the view closes",
  async (stage) => {
    const { MomentsDialog } = await import("./MomentsDialog");
    let finish!: () => void;
    const feed = {
      posts: [],
      peers: ["peer"],
      audience: "snapshot",
      readers: 1,
      more: false,
    };
    const pending = new Promise((resolve, reject) => {
      finish = () =>
        stage === "failed" ? reject(new Error("retired")) : resolve(feed);
    });
    let reads = 0;
    vi.mocked(invoke).mockImplementation(async (cmd) => {
      if (cmd === "moment_feed") {
        reads++;
        if (
          stage === "initial" ||
          stage === "failed" ||
          (stage === "reread" && reads === 2)
        )
          return pending;
        return feed;
      }
      if (
        (stage === "refresh" && cmd === "moment_refresh") ||
        (stage === "write" && cmd === "moment_write")
      )
        return pending;
      if (cmd === "moment_refresh") return [true, false];
    });
    await act(async () =>
      root.render(createElement(MomentsDialog, { ready: true })),
    );
    await act(async () => {
      button("Moments").click();
      await import("./MomentsContents");
    });
    if (stage === "write") {
      await click("New moment");
      await setText(document.querySelector("textarea")!, "Still pending");
      await click("Publish");
      expect(invoke).toHaveBeenCalledWith("moment_write", expect.anything());
    }
    expect(reads).toBe(stage === "reread" || stage === "write" ? 2 : 1);
    await act(async () =>
      root.render(createElement(MomentsDialog, { ready: false })),
    );
    expect(invoke).toHaveBeenCalledWith(
      "nearby_close",
      expect.objectContaining({ owner: "owner" }),
    );
    const before = vi.mocked(invoke).mock.calls.length;
    await act(async () => finish());
    expect(invoke).toHaveBeenCalledTimes(before);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  },
);

it("expands a long Moment and switches between the author and own feeds", async () => {
  const { useAuth } = await import("@/store/auth");
  const previous = useAuth.getState().user;
  try {
    useAuth.setState({
      user: { id: "owner", username: "writer", display_name: "" },
    });
    const entry = {
      ...post,
      stamp: 1,
      images: [],
      text: "🌱".repeat(320) + "tail",
    };
    await openMomentsPage([
      entry,
      { ...entry, id: "own", owned: true, text: "My story" },
    ]);
    expect(document.body.textContent).toContain("writer");
    expect(document.body.textContent).not.toContain("tail");
    await click(i18n.t("moments.more"));
    expect(document.body.textContent).toContain("tail");
    await click(i18n.t("moments.less"));
    expect(document.body.textContent).not.toContain("tail");
    for (const [i, author] of ["Author", "me"].entries()) {
      const authors = document.querySelectorAll<HTMLButtonElement>(
        "article button[title]",
      );
      await act(async () => authors[i].click());
      expect(invoke).toHaveBeenCalledWith(
        "moment_feed",
        expect.objectContaining({ author }),
      );
      await click(i18n.t("common.back"));
      const calls = vi.mocked(invoke).mock.calls;
      expect(calls[calls.length - 1][1]).toMatchObject({
        author: null,
      });
    }
  } finally {
    useAuth.setState({ user: previous });
  }
});

it("acknowledges a prior publication without claiming a new audience", async () => {
  await openMomentsPage([]);
  await click("New moment");
  await setText(document.querySelector("textarea")!, "Repeat request");
  vi.mocked(invoke).mockResolvedValueOnce("alreadyPublished");
  await click("Publish");
  expect(document.body.textContent).toContain(
    i18n.t("moments.alreadyPublished"),
  );
  expect(document.querySelector("textarea")).toBeNull();
});

it("prevents duplicate submission and preserves a failed publication for retry", async () => {
  await openMomentsPage([]);
  await click("New moment");
  await setText(document.querySelector("textarea")!, "Retry me");
  let fail!: () => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise((_, reject) => {
      fail = () => reject(new Error("write failed"));
    }),
  );
  await click("Publish");
  await act(async () => {
    document.querySelector("form")!.requestSubmit();
    document.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "moment_write"),
  ).toHaveLength(1);
  await act(async () => fail());
  expect(document.body.textContent).toContain(i18n.t("moments.publishFailed"));
  expect(document.querySelector("textarea")?.value).toBe("Retry me");
  vi.mocked(invoke).mockResolvedValueOnce("unknown");
  await click("Publish");
  expect(document.querySelector("textarea")?.value).toBe("Retry me");
  expect(document.body.textContent).toContain(i18n.t("moments.publishFailed"));
  await click("Publish");
  expect(document.body.textContent).toContain(i18n.t("moments.published"));
  expect(document.querySelector("textarea")).toBeNull();
});

it("searches across filtered local pages without acquiring a body", async () => {
  board.more = true;
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board" && (args as { offset: number }).offset === 128)
      return Promise.resolve({ ...board, posts: [] });
    return base(cmd, args, opt);
  });
  await click("Forum");
  expect(document.querySelector("[role=dialog]")).toBeNull();
  const search = document.querySelector<HTMLInputElement>(
    'input[type="search"]',
  )!;
  await setText(search, "EARLIER");
  await act(async () => {
    search.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Enter", bubbles: true }),
    );
  });
  expect(button("Earlier post")).toBeDefined();
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

const show = (mode: "visible" | "hidden") =>
  act(async () => {
    root.render(
      createElement(Activity, {
        mode,
        children: createElement(NearbyDialog, { ready: true }),
      }),
    );
  });
it("restores reader scroll after rechecking the selected post", async () => {
  await show("visible");
  await click("Forum");
  await click("Latest preview");
  const reader = () =>
    button("Back to posts").closest<HTMLElement>('[tabindex="-1"]')!;
  reader().scrollTop = 246;
  reader().dispatchEvent(new Event("scroll"));
  await show("hidden");
  await show("visible");
  expect(reader().scrollTop).toBe(246);
  await click("Back to posts");
  await click("Latest preview");
  expect(reader().scrollTop).toBe(0);
  await show("hidden");
  await show("visible");
  expect(reader().scrollTop).toBe(0);
});

it("hides the retained body when a new visit cannot verify visibility", async () => {
  await show("visible");
  await click("Forum");
  await click("Latest preview");
  expect(document.body.textContent).toContain("Last verified copy");
  await show("hidden");
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "nearby_board") throw new Error("Visibility unavailable");
  });
  await show("visible");
  expect(document.body.textContent).not.toContain("Last verified copy");
  expect(document.body.textContent).toContain("Visibility unavailable");
  await escapeFrom(document.querySelector("[data-forum-surface]")!);
  await click("Back to posts");
  expect(document.body.textContent).not.toContain("Back to posts");
});

it("keeps the acknowledged draft version across a chat interruption during save", async () => {
  await show("visible");
  await click("Forum");
  await click("Write a post");
  await setText(document.querySelector("textarea")!, "Delayed save");
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementationOnce(async () => pending);
  await click(i18n.t("nearby.keep"));
  expect(invoke).toHaveBeenLastCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: expect.objectContaining({ kind: "draft" }),
    }),
  );
  await show("hidden");
  await show("visible");
  await act(async () => {
    finish();
    await pending;
  });
  await click(i18n.t("nearby.resume"));
  expect(document.querySelector("textarea")?.value).toBe("Delayed save");
  await setText(document.querySelector("textarea")!, "Next edit");
  await click(i18n.t("nearby.keep"));
  expect(invoke).toHaveBeenCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: expect.objectContaining({
        previous: expect.stringContaining("Delayed save"),
        draft: expect.stringContaining("Next edit"),
      }),
    }),
  );
});

it("keeps a draft when returning to chat and resumes without publishing", async () => {
  await click("Forum");
  await click("Write a post");
  await setText(document.querySelector("textarea")!, "Draft in progress");
  await click(i18n.t("nearby.keep"));
  await click(i18n.t("workspace.chat"));
  expect(document.querySelector("main")).toBeNull();
  await click("Forum");
  await click(i18n.t("nearby.resume"));
  expect(document.querySelector("textarea")?.value).toBe("Draft in progress");
  expect(invoke).not.toHaveBeenCalledWith("nearby_write", expect.anything());
});

it("tracks the revision actually read and leaves newer versions unread", async () => {
  await click("Forum");
  await click("Latest preview");
  await click("Back to posts");
  await click(i18n.t("nearby.unread"));
  expect(button("Latest preview")).toBeDefined();
  read = async () => ({ body: "Current", revision: 2 });
  await click("Latest preview");
  await click("Back to posts");
  expect(document.body.textContent).not.toContain("Latest preview");
  expect(document.body.textContent).toContain(i18n.t("nearby.noMatches"));
});

it("filters signed previews by tag and sorts the local page without fetching media", async () => {
  board.posts = [
    { ...post, preview: "Older #本地", updated: 1000 },
    { ...post, id: "new", preview: "Newer", updated: 2000 },
  ];
  await click("Forum");
  await click(i18n.t("nearby.recent"));
  expect(document.querySelector("li")?.textContent).toContain("Newer");
  await act(async () => {
    [...document.querySelectorAll("button")]
      .find((b) => b.textContent === "#本地")!
      .click();
  });
  expect(document.querySelectorAll("li")).toHaveLength(1);
  expect(document.querySelector("li")?.textContent).toContain("Older");
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it("requires a fresh deletion confirmation when another visit replaces the parked draft", async () => {
  const saved = (text: string) =>
    JSON.stringify({
      id: "a".repeat(32),
      title: "Retained",
      text,
      revision: 0,
      markdown: true,
      images: [],
    });
  board.workspace = { draft: saved("first"), history: true, seen: [] };
  await click("Forum");
  await click(i18n.t("nearby.deleteDraft"));
  expect(button(i18n.t("nearby.confirmDraft"))).toBeDefined();
  board.workspace = { ...board.workspace, draft: saved("replacement") };
  await click("Refresh");
  await click(i18n.t("nearby.deleteDraft"));
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: expect.objectContaining({ kind: "draft", draft: null }),
    }),
  );
  await click(i18n.t("nearby.confirmDraft"));
  expect(invoke).toHaveBeenCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: { kind: "draft", previous: saved("replacement"), draft: null },
    }),
  );
});
it("restores the encrypted workspace and preserves saved text if a replacement fails", async () => {
  const draft = JSON.stringify({
    id: "a".repeat(32),
    title: "Retained",
    text: "Local text",
    revision: 0,
    markdown: true,
    images: [],
  });
  board.workspace = {
    draft,
    history: true,
    seen: [[post.author, post.id, post.revision]],
  };
  await click("Forum");
  await click(i18n.t("nearby.unread"));
  expect(document.body.textContent).not.toContain("Latest preview");
  await click(i18n.t("nearby.resume"));
  const field = document.querySelector("textarea")!;
  expect(field.value).toBe("Local text");
  await setText(field, "new text");
  vi.mocked(invoke).mockRejectedValueOnce(Error("Draft changed"));
  await click(i18n.t("nearby.keep"));
  expect(field.value).toBe("new text");
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "Draft changed",
  );
  await click(i18n.t("nearby.keep"));
  expect(invoke).toHaveBeenCalledWith(
    "nearby_personal",
    expect.objectContaining({
      change: {
        kind: "draft",
        previous: draft,
        draft: expect.stringContaining("new text"),
      },
    }),
  );
});
it("only prefetches two eligible entries on opt-in, without marking either read", async () => {
  board.peers = [post.device];
  board.posts = [
    post,
    ...["a", "b", "c"].map((id) => ({ ...post, id, cached: false })),
  ];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  const reads = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_read");
  expect(reads()).toHaveLength(0);
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  expect(reads().map(([, args]) => (args as { id: string }).id)).toEqual([
    "a",
    "b",
  ]);
  expect(invoke).not.toHaveBeenCalledWith("nearby_personal", expect.anything());
});
it("filters the author before pagination and restores the previous search and filter", async () => {
  await click("Forum");
  await click("Offline");
  await setText(
    document.querySelector<HTMLInputElement>("input[type=search]")!,
    "latest",
  );
  await click("Latest preview");
  await act(async () =>
    document.querySelector<HTMLButtonElement>("p button")!.click(),
  );
  expect(invoke).toHaveBeenCalledWith(
    "nearby_board",
    expect.objectContaining({
      query: { author: post.author, recent: true },
      offset: 0,
    }),
  );
  expect(document.querySelector("h3")?.textContent).toBeTruthy();
  await click("Discover");
  expect(
    document.querySelector<HTMLInputElement>("input[type=search]")?.value,
  ).toBe("latest");
  expect(button("Offline").getAttribute("aria-pressed")).toBe("true");
});

it("requires another read when a new signature replaces identical text and revision", async () => {
  const original = {
    ...post,
    digest: "same",
    signed_revision: "first",
    carry: false,
    carry_ticket: "ab".repeat(16),
  };
  board.posts = [original];
  read = async () => ({
    body: "Verified",
    revision: 2,
    digest: "same",
    signed_revision: "first",
  });
  await click("Forum");
  await click("Latest preview");
  expect(document.body.textContent).toContain(i18n.t("workspace.assist"));
  board = {
    ...board,
    posts: [{ ...original, signed_revision: "second" }],
  };
  await changeMembership();
  expect(document.body.textContent).not.toContain(i18n.t("workspace.assist"));
  expect(button(i18n.t("nearby.fetchLatest"))).toBeDefined();
});

it("saves and relays the reviewed version in a single explicit request", async () => {
  const ticket = "ab".repeat(16);
  board = {
    ...board,
    posts: [{ ...post, carry: false, carry_ticket: ticket }],
  };
  read = async () => ({ body: "Verified", revision: 2 });
  await click("Forum");
  await click("Latest preview");
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(
        ([cmd, args]) =>
          cmd === "nearby_personal" &&
          (args as { change: { kind: string } }).change.kind === "carry",
      ),
  ).toBe(false);
  const check = [...document.querySelectorAll("input[type=checkbox]")].find(
    (el) =>
      el.parentElement?.textContent?.includes(
        "Save and relay this version only",
      ),
  ) as HTMLInputElement;
  expect(check.checked).toBe(false);
  await act(async () => check.click());
  const calls = vi.mocked(invoke).mock.calls;
  expect(calls.some(([cmd]) => cmd === "nearby_bookmark")).toBe(false);
  expect(
    calls.find(
      ([cmd, args]) =>
        cmd === "nearby_personal" &&
        (args as { change: { kind: string } }).change.kind === "carry",
    ),
  ).toMatchObject([
    "nearby_personal",
    {
      change: {
        kind: "carry",
        revision: 2,
        ticket,
        enabled: true,
        device: post.device,
        id: post.id,
      },
    },
  ]);
});

it("refreshes both selections from the board after a lost paired receipt and stops only the comment", async () => {
  const ticket = "ab".repeat(16);
  const reviewed = {
    ...post,
    author_key: "4".repeat(64),
    carry: false,
    carry_ticket: ticket,
  };
  board = { ...board, scope: "lan", posts: [reviewed] };
  read = async () => ({ body: "Verified", revision: 2 });
  const original = vi.mocked(invoke).getMockImplementation()!;
  const writes: unknown[] = [];
  let retention = "cached";
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd !== "nearby_discussion") return original(cmd, args);
    const { action } = args as { action: { kind: string; desired?: string } };
    if (action.kind === "read")
      return {
        status: "active",
        grant: "5".repeat(64),
        scope: "lan",
        paused: false,
        generation: String(writes.length),
        automatic: retention === "relay",
        next: null,
        choices: { participate: false, advertise: false },
        comments: [
          {
            id: "6".repeat(64),
            actor: "reader",
            text: "Relay just me",
            mine: false,
            deleted: false,
            retention,
            reply_to: null,
            parent: null,
          },
        ],
      };
    if (action.kind === "review_post") return { status: "reviewed", bytes: 8 };
    writes.push(action);
    retention = action.desired!;
    if (retention === "relay") {
      board = {
        ...board,
        posts: [{ ...reviewed, carry: true, carry_ticket: "cd".repeat(16) }],
      };
      throw Error("receipt lost after commit");
    }
    return { status: "saved", id: null };
  });
  await click("Forum");
  await click("Latest preview");
  await click("Relay comment");
  const also = Array.from(
    host.querySelectorAll<HTMLInputElement>("input"),
  ).find((el) =>
    el.closest("label")?.textContent?.includes("Also relay this post"),
  )!;
  expect(also.checked).toBe(false);
  await act(async () => also.click());
  await click("Relay both");
  expect(writes).toEqual([
    expect.objectContaining({
      kind: "retain",
      desired: "relay",
      also_post: { device: post.device, ticket, revision: 2 },
    }),
  ]);
  expect(host.textContent).toContain(i18n.t("workspace.stop"));
  await click("Stop relaying");
  expect(writes[1]).toMatchObject({
    kind: "retain",
    desired: "saved",
    expected: "relay",
    also_post: null,
  });
  expect(host.textContent).toContain(i18n.t("workspace.stop"));
  expect(host.textContent).toContain(i18n.t("discussion.private"));
  expect(
    vi
      .mocked(invoke)
      .mock.calls.some(
        ([cmd]) =>
          cmd === "nearby_bookmark" || cmd === "nearby_stop_saved_carry",
      ),
  ).toBe(false);
});

it("resumes the replacement saved draft after cancelling a parked editor", async () => {
  const saved = (text: string) =>
    JSON.stringify({
      id: "a".repeat(32),
      title: "Saved",
      text,
      revision: 0,
      markdown: true,
      images: [],
    });
  board.workspace = { draft: saved("first"), history: true, seen: [] };
  await show("visible");
  await click("Forum");
  await click(i18n.t("nearby.resume"));
  await show("hidden");
  board.workspace = { ...board.workspace, draft: saved("replacement") };
  await show("visible");
  expect(document.querySelector("textarea")?.value).toBe("first");
  await click(i18n.t("common.cancel"));
  await click(i18n.t("nearby.resume"));
  expect(document.querySelector("textarea")?.value).toBe("replacement");
});

it("reports both unconfirmed redistribution and retained draft after a hidden write", async () => {
  board.workspace = {
    draft: JSON.stringify({
      id: "a".repeat(32),
      title: "Saved",
      text: "Pending publication",
      revision: 0,
      markdown: true,
      images: [],
    }),
    history: true,
    seen: [],
  };
  await show("visible");
  await click("Forum");
  await click(i18n.t("nearby.resume"));
  const label = Array.from(document.querySelectorAll("label")).find((el) =>
    el.textContent?.includes(i18n.t("workspace.permission")),
  );
  await act(async () => label!.querySelector("input")!.click());
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementationOnce(async () => pending);
  await click("Publish");
  expect(invoke).toHaveBeenCalledWith("nearby_write", expect.anything());
  await show("hidden");
  await act(async () => finish());
  await show("visible");
  expect(document.body.textContent).toContain(i18n.t("workspace.partial"));
  expect(document.body.textContent).toContain(
    i18n.t("nearby.savedDraftRemains"),
  );
});

it("prefetches reachable signed copies before stale revisions without changing authorship", async () => {
  board.peers = ["relay"];
  board.posts = [
    { ...post, stale: true, carrier: "relay" },
    { ...post, id: "lost", cached: false, carrier: "offline" },
    { ...post, id: "new", cached: false, carrier: "relay", carry: true },
  ];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  expect(document.body.textContent).toContain("Older copy offline");
  expect(document.body.textContent).toContain("Helping distribute");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  const requests = vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "nearby_read");
  expect(requests.map(([, args]) => (args as { id: string }).id)).toEqual([
    "new",
    post.id,
  ]);
  expect(requests[0][1]).toMatchObject({
    author: post.author,
    device: post.device,
  });
  expect(invoke).not.toHaveBeenCalledWith("nearby_personal", expect.anything());
});

it("matches reordered full-width words in the local preview without downloading", async () => {
  await click("Forum");
  const search = document.querySelector<HTMLInputElement>(
    'input[type="search"]',
  )!;
  await setText(search, "ＰＲＥＶＩＥＷ   latest");
  expect(button(post.preview)).toBeDefined();
  await setText(search, "preview missing");
  expect(document.body.textContent).not.toContain(post.preview);
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it("keeps the old article while retrying the latest version in place", async () => {
  await click("Forum");
  await click(post.preview);
  read = async () => {
    throw unavailable;
  };
  await click("Get latest version");
  expect(document.body.textContent).toContain("Last verified copy");
  read = async () => ({ body: "New version", revision: post.revision });
  await click("Get latest version");
  expect(document.body.textContent).toContain("New version");
  expect(document.body.textContent).not.toContain("Last verified copy");
  expect(document.body.textContent).not.toContain("Get latest version");
});

it("allows a reachable sibling as a prefetch candidate only for the same account", async () => {
  useChat.setState({
    peers: [
      {
        user_id: "sibling",
        name: "Other device",
        account_id: post.author,
        addr: "127.0.0.1:8888",
        post_office: false,
      },
    ],
  });
  board.peers = ["sibling"];
  board.posts = [
    { ...post, id: "someone-else", author: "Other", cached: false },
    { ...post, cached: false },
  ];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  const reads = vi
    .mocked(invoke)
    .mock.calls.filter(([cmd]) => cmd === "nearby_read");
  expect(reads).toHaveLength(1);
  expect(reads[0][1]).toMatchObject({ author: post.author, id: post.id });
});

it("retries a saved detail directly and keeps the note accessible when the board fails on return", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let fail = false,
    attempts = 0;
  const item = {
    post,
    withdrawn: false,
    saved_revision: 2,
    body: "Offline body",
    note: "draft",
  };
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board" && fail)
      return Promise.reject(Error("board unavailable"));
    if (cmd === "nearby_favorites") return Promise.resolve([[item], false]);
    if (cmd === "nearby_favorite")
      return ++attempts === 1
        ? Promise.reject(Error("busy"))
        : Promise.resolve(fail ? { ...item, note: "Other edit" } : item);
    return base(cmd, args, opt);
  });
  await show("visible");
  await click("Forum");
  await click("Saved posts");
  expect(document.activeElement?.textContent).toContain(i18n.t("nearby.back"));
  await click("Latest preview");
  expect(document.activeElement).toBe(button("Retry"));
  await click("Retry");
  expect(attempts).toBe(2);
  await setText(document.querySelector("textarea")!, "unsaved note");
  await show("hidden");
  fail = true;
  await show("visible");
  await click(i18n.t("common.dismiss"));
  expect(document.querySelector("textarea")?.value).toBe("unsaved note");
  expect(document.body.textContent).toContain("Other edit");
  expect(button("Save").disabled).toBe(true);
  await setText(document.querySelector("textarea")!, "Other edit");
  await setText(document.querySelector("textarea")!, "Fresh local edit");
  expect(button("Save").disabled).toBe(false);
  await show("hidden");
  fail = false;
  await show("visible");
  expect(button("Save").disabled).toBe(true);
  await click("I reviewed the saved note");
  expect(button("Save").disabled).toBe(false);
  expect(
    document
      .querySelector("textarea")
      ?.closest("[hidden], [style*='display: none']"),
  ).toBeNull();
  expect(button("Saved posts").disabled).toBe(false);
});

it("retains an accepted merge across a hidden visit without reopening the submitted draft", async () => {
  board.posts = [{ ...post, owned: true }];
  const base = vi.mocked(invoke).getMockImplementation()!;
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_conflicts")
      return Promise.resolve(
        ["first", "second"].map((head) => ({
          head,
          body: head,
          markdown: false,
        })),
      );
    if (cmd === "nearby_resolve") return pending;
    return base(cmd, args, opt);
  });
  await show("visible");
  await click("Forum");
  await click(post.preview);
  await click("Review concurrent edits");
  await setText(document.querySelector("textarea")!, "Reviewed");
  await click("Save merged version");
  await show("hidden");
  await act(async () => finish());
  await show("visible");
  expect(document.querySelector("textarea")).toBeNull();
  expect(button(post.preview)).toBeDefined();
});

it("keeps the confirmed saved page after a failed next page and distinguishes list metadata from missing detail content", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let attempts = 0;
  const item = {
    post,
    withdrawn: false,
    saved_revision: post.revision,
    body: null,
  };
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorite") return Promise.resolve(item);
    if (cmd === "nearby_favorites") {
      if (!(args as { offset: number }).offset)
        return Promise.resolve([[item], true]);
      if (++attempts <= 2) return Promise.reject(Error("next page failed"));
      return Promise.resolve([
        [{ ...item, post: { ...post, id: "next", preview: "Next item" } }],
        false,
      ]);
    }
    return base(cmd, args, opt);
  });
  await show("visible");
  await click("Forum");
  await click("Saved posts");
  expect(button(post.preview).textContent).toContain(i18n.t("nearby.cached"));
  await click("Next page");
  await show("hidden");
  await show("visible");
  expect(attempts).toBe(1);
  expect(button(post.preview)).toBeDefined();
  await click(post.preview);
  expect(document.body.textContent).toContain(i18n.t("nearby.pending"));
  await click("Saved posts");
  await click("Next page");
  await click("Retry");
  expect(document.activeElement).toBe(button("Next item"));
});

it("filters the current page by redistribution permission without opening a post", async () => {
  board.posts = [
    post,
    { ...post, id: "shared", preview: "Shared entry", carry: true },
  ];
  await click("Forum");
  await click("Sharing");
  expect(button("Shared entry")).toBeDefined();
  expect(document.body.textContent).not.toContain(post.preview);
  await click("Discover");
  expect(button(post.preview)).toBeDefined();
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it("does not clear a newer ordinary edit when the earlier merge is accepted after returning", async () => {
  read = async () => ({ body: "Last verified copy", revision: 2 });
  board.posts = [{ ...post, owned: true }];
  const base = vi.mocked(invoke).getMockImplementation()!;
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_write")
      return Promise.reject(Error("revision changed"));
    if (cmd === "nearby_conflicts")
      return Promise.resolve(
        ["first", "second"].map((head) => ({
          head,
          body: head,
          markdown: false,
        })),
      );
    if (cmd === "nearby_resolve") return pending;
    return base(cmd, args, opt);
  });
  await show("visible");
  await click("Forum");
  await click(post.preview);
  await click("Edit");
  await click("Save");
  await click("Review concurrent edits");
  await click("Save merged version");
  expect(invoke).toHaveBeenCalledWith("nearby_resolve", expect.anything());
  await show("hidden");
  await show("visible");
  const field = () =>
    document.querySelector<HTMLTextAreaElement>("fieldset textarea")!;
  await setText(field(), "Newer ordinary edit");
  await act(async () => finish());
  expect(field()?.value).toBe("Newer ordinary edit");
});

it("submits reviewed and draft images in manifest order while merging", async () => {
  board.posts = [{ ...post, owned: true }];
  const local = "a".repeat(64),
    remote = "b".repeat(64);
  const body = (digest: string) =>
    "\u001emesh-forum-markdown/1\n" +
    digest +
    " 3\n\n![art](mesh-image:" +
    digest +
    ")";
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_read")
      return Promise.resolve({
        body: body(local),
        images: ["YWJj"],
        revision: 2,
        markdown: true,
      });
    if (cmd === "nearby_write")
      return Promise.reject(
        Error("Resolve concurrent nearby edits before editing."),
      );
    if (cmd === "nearby_conflicts")
      return Promise.resolve([
        { head: "one", body: body(remote), markdown: true },
        { head: "two", body: "text", markdown: false },
      ]);
    if (cmd === "nearby_conflict_images") return Promise.resolve(["ZGVm"]);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click(post.preview);
  await click("Edit");
  await click("Save");
  await click("Review concurrent edits");
  const merge = document.querySelector<HTMLTextAreaElement>(
    'textarea[aria-label="Merged post text"]',
  )!;
  await setText(merge, merge.value + " ![second](mesh-image:" + remote + ")");
  await click("Save merged version");
  expect(invoke).toHaveBeenCalledWith(
    "nearby_resolve",
    expect.objectContaining({
      images: ["ZGVm", "YWJj"],
      markdown: true,
      heads: ["one", "two"],
    }),
  );
});

it("requires a current body before editing and lets the author review a newer base without overwriting the draft", async () => {
  board.posts = [{ ...post, owned: true }];
  const base = vi.mocked(invoke).getMockImplementation()!;
  let writes = 0;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_write" && !writes++)
      return Promise.reject(
        Error("Post was withdrawn or changed. Refresh before editing."),
      );
    if (cmd === "nearby_conflicts") return Promise.resolve([]);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click(post.preview);
  expect(button("Edit").disabled).toBe(true);
  read = async () => ({ body: "Current", revision: 2 });
  await click("Get latest version");
  await click("Edit");
  await setText(document.querySelector("textarea")!, "My changes");
  await click("Save");
  read = async () => ({ body: "Other changes", revision: 3 });
  await click("Review concurrent edits");
  expect(document.body.textContent).toContain("Other changes");
  await click(i18n.t("nearby.rebase"));
  expect(document.querySelector("textarea")?.value).toBe("My changes");
  expect(writes).toBe(1);
  await click("Save");
  expect(invoke).toHaveBeenCalledWith(
    "nearby_write",
    expect.objectContaining({ body: "My changes", revision: 3 }),
  );
});

it("rechecks the saved copy on revision change while retaining the local note", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let copy = {
    post,
    body: "Saved",
    note: "Note",
    saved_revision: 2,
    withdrawn: false,
    current: true,
  };
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites") return Promise.resolve([[copy], false]);
    if (cmd === "nearby_favorite") return Promise.resolve(copy);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Saved posts");
  await click(post.preview);
  await setText(document.querySelector("textarea")!, "Unsaved");
  copy = { ...copy, current: false, post: { ...post, revision: 3 } };
  board = { ...board, posts: [copy.post] };
  await changeMembership();
  expect(document.body.textContent).toContain(i18n.t("nearby.stale"));
  expect(document.querySelector("textarea")?.value).toBe("Unsaved");
});

it("compares the saved note at commit and keeps both edits on a mismatch", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  let item = {
    post,
    body: "Saved",
    note: "Baseline",
    saved_revision: 2,
    withdrawn: false,
    current: true,
  };
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites") return Promise.resolve([[item], false]);
    if (cmd === "nearby_favorite") return Promise.resolve(item);
    if (cmd === "nearby_set_saved_note") {
      const { expected, note } = args as { expected: string; note: string };
      if (expected !== item.note) return Promise.resolve(false);
      item = { ...item, note };
      return Promise.resolve(true);
    }
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Saved posts");
  await click(post.preview);
  await setText(document.querySelector("textarea")!, "My edit");
  item = { ...item, note: "Other session" };
  await click("Save");
  expect(document.querySelector("textarea")?.value).toBe("My edit");
  expect(document.body.textContent).toContain("Other session");
  expect(button("Save").disabled).toBe(true);
  await click("I reviewed the saved note");
  await click("Save");
  expect(item.note).toBe("My edit");
});

it("opens local saved posts even if the first board read fails", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_board")
      return Promise.reject(Error("Board unavailable"));
    if (cmd === "nearby_favorite") return Promise.resolve(null);
    if (cmd === "nearby_favorites")
      return Promise.resolve([
        [{ post, saved_revision: 2, body: null }],
        false,
      ]);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Saved posts");
  expect(button(post.preview)).toBeDefined();
  await click(post.preview);
  expect(document.body.textContent).toContain(i18n.t("nearby.savedGone"));
  expect(document.activeElement?.textContent).toContain(
    i18n.t("nearby.refresh"),
  );
  await click("Back to posts");
  expect(document.activeElement).toBe(button("Saved posts"));
  expect(button("Refresh")).toBeDefined();
});

it("keeps a Moment after audience replacement or capacity refusal and retries the same submission", async () => {
  await openMomentsPage([]);
  await click("New moment");
  await setText(document.querySelector("textarea")!, "keep me");
  const writes: Record<string, unknown>[] = [];
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "moment_feed")
      return {
        audience: "replacement",
        recipients: [["account", "replacement-device"]],
        readers: 1,
        posts: [],
        peers: [],
        more: false,
      };
    if (cmd === "moment_write") {
      writes.push(args as Record<string, unknown>);
      return writes.length === 1 ? "changed" : "full";
    }
  });
  await click("Publish");
  expect(document.body.textContent).toContain(i18n.t("moments.changed"));
  expect(document.querySelector("form details[open]")?.textContent).toContain(
    "replacement-device",
  );
  expect(writes).toHaveLength(1);
  expect(button("Publish").disabled).toBe(true);
  await click("Confirm audience");
  await click("Publish");
  expect(document.body.textContent).toContain(i18n.t("moments.full"));
  expect(document.querySelector("textarea")?.value).toBe("keep me");
  expect(writes.map((w) => w.audience)).toEqual(["snapshot", "replacement"]);
  expect(writes[0].request).toBeTruthy();
  expect(writes[1].request).toBe(writes[0].request);
});

it("shows changed Moments before a slow peer drains and skips unchanged page reads", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const read = vi.fn(async () => {});
  const cursor = { current: "" };
  let finish!: () => void;
  const slow = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementation(async (_, args) => {
    if ((args as { device: string }).device === "b") {
      await slow;
      return [false, false];
    }
    return [true, true];
  });
  const pass = refreshMoments(
    { owner: "owner", view: "view" },
    ["a", "b"],
    cursor,
    () => true,
    read,
  );
  await vi.waitFor(() => expect(read).toHaveBeenCalledTimes(1));
  finish();
  expect(await pass).toBe("moments.incomplete");
  expect(read).toHaveBeenCalledTimes(1);
});

it("keeps unavailable Moments neutral, backs off on return and allows immediate manual recovery", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const cursor = { current: "" };
  const now = vi.spyOn(performance, "now").mockReturnValue(0);
  const read = vi.fn(async () => {});
  const pass = (manual = false, peers = ["a", "a"]) =>
    refreshMoments(
      { owner: "owner", view: crypto.randomUUID() },
      peers,
      cursor,
      () => true,
      read,
      undefined,
      manual,
    );
  try {
    vi.mocked(invoke).mockRejectedValue({
      kind: "authorization",
      message: "unavailable",
    });
    expect(await pass()).toBe("moments.noPeers");
    expect(await pass()).toBe("moments.noPeers");
    expect(invoke).toHaveBeenCalledTimes(1);
    now.mockReturnValue(5000);
    await pass();
    now.mockReturnValue(10000);
    await pass();
    expect(invoke).toHaveBeenCalledTimes(2);
    vi.mocked(invoke).mockResolvedValue([false, false]);
    expect(await pass(false, ["a", "b"])).toBe("moments.partial");
    expect(await pass(true)).toBe("moments.updated");
    expect(await pass()).toBe("moments.updated");
    expect(invoke).toHaveBeenCalledTimes(5);
    expect(read).not.toHaveBeenCalled();
  } finally {
    now.mockRestore();
  }
});

it("bounds Moments cooldowns and forgets retired devices without a timer", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const cursor: import("./momentRefresh").RefreshCursor = { current: "" };
  const now = vi.spyOn(performance, "now").mockReturnValue(0);
  try {
    const pass = (devices: string[]) =>
      refreshMoments(
        { owner: "owner", view: "visit" },
        devices,
        cursor,
        () => true,
        async () => {},
        undefined,
        true,
      );
    vi.mocked(invoke).mockRejectedValue({ kind: "authorization" });
    const devices = Array.from({ length: 150 }, (_, i) => String(i));
    for (let i = 0; i < 9; i++) await pass(devices);
    expect(cursor.cooldowns?.size).toBe(128);
    for (let i = 0; i < 7; i++) await pass(["a"]);
    expect(cursor.cooldowns?.get("a")?.delay).toBe(60000);
    await pass([]);
    expect(cursor.cooldowns?.size).toBe(0);
  } finally {
    now.mockRestore();
  }
});

it("does not present an unavailable empty cache as a completed Moments refresh", async () => {
  const { MomentsDialog } = await import("./MomentsDialog");
  let outcome = "authorization";
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "moment_feed")
      return {
        posts: [],
        peers: ["remote"],
        more: false,
        readers: 0,
        audience: "snapshot",
      };
    if (cmd === "moment_refresh") {
      if (outcome === "success") return [false, false];
      throw { kind: outcome };
    }
  });
  await act(async () =>
    root.render(createElement(MomentsDialog, { ready: true })),
  );
  await click("Moments");
  expect(document.body.textContent).toContain(i18n.t("moments.emptyLocal"));
  expect(document.body.textContent).not.toContain(i18n.t("moments.empty"));
  expect(document.body.textContent).not.toContain(i18n.t("moments.cached"));
  outcome = "io";
  await click("Refresh");
  expect(document.body.textContent).toContain(i18n.t("moments.cached"));
  outcome = "success";
  await click("Refresh");
  expect(document.body.textContent).toContain(i18n.t("moments.empty"));
  expect(document.body.textContent).not.toContain(i18n.t("moments.emptyLocal"));
  expect(document.body.textContent).toContain(i18n.t("moments.updated"));
  await act(async () =>
    usePrivacy.setState({
      snapshot: {
        owner: "owner",
        version: 1,
        invisible: true,
        allowed_accounts: [],
      },
    }),
  );
  expect(document.body.textContent).not.toContain(i18n.t("moments.updated"));
  expect(document.body.textContent).toContain(i18n.t("moments.emptyLocal"));
  await click("My moments");
  let release!: () => void;
  vi.mocked(invoke).mockReturnValueOnce(
    new Promise((resolve) => {
      release = () =>
        resolve({
          posts: [],
          peers: ["remote"],
          more: false,
          readers: 0,
          audience: "snapshot",
        });
    }),
  );
  await click("Refresh");
  expect(button("Refresh").disabled).toBe(true);
  expect(document.body.textContent).toContain(i18n.t("moments.refreshing"));
  await act(async () => release());
  expect(button("Refresh").disabled).toBe(false);
  expect(document.body.textContent).toContain(i18n.t("moments.emptyMine"));
  vi.mocked(invoke).mockRejectedValueOnce(new Error("local read"));
  await click("Refresh");
  expect(button("Refresh").disabled).toBe(false);
  expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
  await click("Retry");
  await click("Back");
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "moment_refresh"),
  ).toHaveLength(3);
});

it("rotates Moment peers after the admission window and shares overlapping requests", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const now = vi.spyOn(performance, "now").mockReturnValue(0);
  try {
    const cursor = { current: "" };
    const view = { owner: "owner", view: "visit" };
    const read = vi.fn(async () => {});
    const devices: string[] = [];
    vi.mocked(invoke).mockImplementation(async (_, args) => {
      devices.push((args as { device: string }).device);
      await Promise.resolve();
      now.mockReturnValue(16000);
      return [false, false];
    });
    const pass = () =>
      refreshMoments(view, ["a", "b", "c"], cursor, () => true, read);
    const first = pass();
    const same = refreshMoments(
      view,
      ["a", "b"],
      { current: "" },
      () => true,
      read,
    );
    expect(await first).toBe("moments.incomplete");
    await same;
    expect(devices).toEqual(["a", "b"]);
    await pass();
    expect(devices[2]).toBe("c");
    expect(read).not.toHaveBeenCalled();
  } finally {
    now.mockRestore();
  }
});

it("waits through a 12-second Moment transfer and observes a late commit only for a live view", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  vi.useFakeTimers();
  try {
    const late = vi.fn();
    const read = vi.fn(async () => {});
    for (const delay of [12000, 19000, 19000]) {
      let alive = true;
      vi.mocked(invoke).mockImplementationOnce(
        () =>
          new Promise((resolve) =>
            setTimeout(() => resolve([true, false]), delay),
          ),
      );
      const pass = refreshMoments(
        { owner: "owner", view: "v" },
        ["a"],
        { current: "" },
        () => alive,
        read,
        late,
      );
      await vi.advanceTimersByTimeAsync(18000);
      expect(await pass).toBe(
        delay === 12000 ? "moments.updated" : "moments.cached",
      );
      if (late.mock.calls.length) alive = false;
      await vi.advanceTimersByTimeAsync(1000);
    }
    expect(read).toHaveBeenCalledTimes(1);
    expect(late).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

it("keeps the reachable count stable during a background read and does no idle work", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  board = { ...board, peers: ["a", "b", "c"], scope: "all_eligible" };
  let finish!: () => void;
  let slow = false;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? slow
        ? new Promise((resolve) => {
            finish = () => resolve({ next: null });
          })
        : Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  await click("Forum");
  vi.useFakeTimers();
  const { updates } = vi
    .mocked(invoke)
    .mock.calls.find(([cmd]) => cmd === "nearby_watch")![1] as {
    updates: { onmessage: (device: string) => void };
  };
  const count = vi.mocked(invoke).mock.calls.length;
  await act(async () => {
    for (let i = 0; i < 100; i++) useContactPolicy.setState({ contacts: {} });
    await vi.advanceTimersByTimeAsync(60000);
  });
  expect(invoke).toHaveBeenCalledTimes(count);
  slow = true;
  updates.onmessage("b");
  await flushForum();
  expect(document.body.textContent).toContain(
    i18n.t("workspace.sources", { count: 3 }),
  );
  expect(document.body.textContent).not.toContain(i18n.t("workspace.sync"));
  await act(async () => finish());
  expect(vi.getTimerCount()).toBe(0);
});

it("pauses the serial reader when hidden, resumes only unfinished work and disposes pending deadlines", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  board = { ...board, peers: ["a", "b", "c"], scope: "all_eligible" };
  const requested: string[] = [];
  let finish!: () => void;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd !== "nearby_refresh") return base(cmd, args, opt);
    requested.push((args as { device: string }).device);
    if (requested.length === 1)
      return new Promise((resolve) => {
        finish = () => resolve({ next: null });
      });
    return Promise.resolve({ next: null });
  });
  await click("Forum");
  vi.useFakeTimers();
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  const change = () => document.dispatchEvent(new Event("visibilitychange"));
  try {
    await act(async () => {
      change();
      finish();
    });
    await flushForum();
    expect(requested).toEqual(["a"]);
    expect(vi.getTimerCount()).toBe(0);
    visibility.mockReturnValue("visible");
    await act(async () => {
      change();
      change();
    });
    expect(requested).toEqual(["a", "b", "c"]);
    const calls = vi.mocked(invoke).mock.calls.length;
    await act(async () => {
      change();
      window.dispatchEvent(new Event("focus"));
    });
    expect(invoke).toHaveBeenCalledTimes(calls);
  } finally {
    visibility.mockRestore();
  }
});

it("lets explicit page navigation commit before a queued roster projection", async () => {
  board = { ...board, more: true };
  await click("Forum");
  const base = vi.mocked(invoke).getMockImplementation()!;
  const offsets: number[] = [];
  let finish!: () => void;
  const hold = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.mocked(invoke).mockImplementation(async (cmd, args, opt) => {
    if (cmd === "nearby_board") {
      offsets.push((args as { offset: number }).offset);
      if (offsets.length === 1) await hold;
    }
    return base(cmd, args, opt);
  });
  vi.useFakeTimers();
  await click("Next page");
  await act(async () =>
    useChat.setState({
      peers: [
        {
          user_id: "new",
          name: "New",
          account_id: "new",
          addr: "127.0.0.1:1234",
          post_office: false,
        },
      ],
    }),
  );
  await flushForum();
  expect(offsets).toEqual([128]);
  await act(async () => finish());
  expect(offsets).toEqual([128, 128]);
  expect(document.body.textContent).toContain("Earlier post");
});

it("parks Moments work while hidden, drains only pending work and stays idle on focus", async () => {
  const { MomentsDialog } = await import("./MomentsDialog");
  await act(async () =>
    root.render(createElement(MomentsDialog, { ready: true })),
  );
  const visibility = vi
    .spyOn(document, "visibilityState", "get")
    .mockReturnValue("hidden");
  const change = () => document.dispatchEvent(new Event("visibilitychange"));
  const devices: string[] = [];
  const reads: boolean[] = [];
  let release!: () => void;
  const hold = new Promise<void>((resolve) => {
    release = resolve;
  });
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd === "moment_feed") {
      reads.push((args as { includePeers: boolean }).includePeers);
      return {
        posts: [],
        peers: ["a", "b", "c"],
        audience: "snapshot",
        readers: 0,
        more: false,
      };
    }
    if (cmd === "moment_refresh") {
      const { device } = args as { device: string };
      devices.push(device);
      await hold;
      return [device === "a", false];
    }
  });
  try {
    await act(async () => {
      button("Moments").click();
      await import("./MomentsContents");
    });
    expect(reads).toEqual([]);
    visibility.mockReturnValue("visible");
    await act(async () => {
      change();
      change();
    });
    expect(devices).toEqual(["a", "b"]);
    visibility.mockReturnValue("hidden");
    await act(async () => {
      change();
      release();
    });
    expect(devices).toEqual(["a", "b"]);
    expect(reads).toEqual([true]);
    visibility.mockReturnValue("visible");
    await act(async () => {
      change();
      change();
    });
    expect(devices).toEqual(["a", "b", "c"]);
    expect(reads).toEqual([true, false]);
    await act(async () => {
      change();
      window.dispatchEvent(new Event("focus"));
    });
    expect(devices).toHaveLength(3);
    expect(reads).toHaveLength(2);
    await click("My moments");
    expect(reads).toEqual([true, false, false]);
    expect(devices).toHaveLength(3);
  } finally {
    visibility.mockRestore();
    release();
  }
});

it("limits fast Moments exchanges by count and rotates without a background timer", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const devices: string[] = [];
  const peers = Array.from({ length: 40 }, (_, i) =>
    String(i).padStart(2, "0"),
  );
  const cursor = { current: "" };
  vi.mocked(invoke).mockImplementation(async (_, args) => {
    devices.push((args as { device: string }).device);
    return [false, false];
  });
  vi.useFakeTimers();
  try {
    const pass = () =>
      refreshMoments(
        { owner: "owner", view: "visit" },
        peers,
        cursor,
        () => true,
        async () => {},
      );
    expect(await pass()).toBe("moments.incomplete");
    expect(devices).toEqual(peers.slice(0, 16));
    await pass();
    expect(devices).toEqual(peers.slice(0, 32));
    await vi.advanceTimersByTimeAsync(600000);
    expect(devices).toHaveLength(32);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    vi.useRealTimers();
  }
});

it("coalesces Moments privacy bursts behind one real read and drops stale pages", async () => {
  await openMomentsPage([]);
  const snapshot = usePrivacy.getState().snapshot;
  let release!: () => void;
  const hold = new Promise<void>((resolve) => {
    release = resolve;
  });
  const reads: boolean[] = [];
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    if (cmd !== "moment_feed") return;
    reads.push((args as { includePeers: boolean }).includePeers);
    const stale = reads.length === 1;
    if (stale) await hold;
    return {
      posts: [
        {
          ...post,
          stamp: 1,
          images: [],
          text: stale ? "obsolete" : "current page",
        },
      ],
      peers: ["a"],
      audience: "snapshot",
      readers: 0,
      more: false,
    };
  });
  try {
    for (let i = 0; i < 10; i++)
      await act(async () =>
        usePrivacy.setState({
          snapshot: {
            owner: "owner",
            version: 1,
            invisible: i % 2 === 0,
            allowed_accounts: [],
          },
        }),
      );
    expect(reads).toEqual([false]);
    await act(async () => release());
    expect(reads).toEqual([false, false]);
    expect(document.body.textContent).toContain("current page");
    expect(document.body.textContent).not.toContain("obsolete");
    expect(invoke).not.toHaveBeenCalledWith(
      "moment_refresh",
      expect.anything(),
    );
  } finally {
    release();
    await act(async () => usePrivacy.setState({ snapshot }));
  }
});

it("retains the Moments read slot past the watchdog and recovers after real settlement", async () => {
  const { momentActivity, momentPageReader } = await import("./momentRefresh");
  const read = momentPageReader();
  const activity = momentActivity();
  vi.useFakeTimers();
  try {
    let release!: () => void;
    const hold = new Promise<void>((resolve) => {
      release = resolve;
    });
    const request = vi.fn(() => hold);
    const first = expect(read(activity, request)).rejects.toThrow("timed out");
    const next = expect(read(activity, request)).rejects.toThrow(
      "still pending",
    );
    await vi.advanceTimersByTimeAsync(10000);
    await Promise.all([first, next]);
    await expect(read(activity, request)).rejects.toThrow("still pending");
    expect(request).toHaveBeenCalledTimes(1);
    expect(vi.getTimerCount()).toBe(0);
    release();
    await vi.advanceTimersByTimeAsync(0);
    await expect(read(activity, async () => "fresh")).resolves.toBe("fresh");
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    activity.dispose();
    vi.useRealTimers();
  }
});

it("preserves a local note through unavailable copies, explicit retries, and discard cancellation", async () => {
  const item = {
    post: { ...post, carry: true },
    saved_revision: 2,
    body: "Loaded",
    note: "private",
    withdrawn: false,
  };
  let detail: typeof item | null = item;
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites")
      return Promise.resolve([[item], !(args as { offset: number }).offset]);
    if (cmd === "nearby_favorite") return Promise.resolve(detail);
    return base(cmd, args, opt);
  });
  await click("Forum");
  await click("Saved posts");
  await click("Next page");
  await click(i18n.t("nearby.previous"));
  expect(invoke).toHaveBeenCalledWith("nearby_favorites", {
    owner: "owner",
    offset: 0,
  });
  await click(post.preview);
  vi.mocked(invoke).mockRejectedValueOnce(Error("busy"));
  await click(i18n.t("workspace.stop"));
  expect(document.body.textContent).toContain("busy");
  await click(i18n.t("workspace.stop"));
  expect(invoke).toHaveBeenCalledWith("nearby_stop_saved_carry", {
    author: post.author,
    owner: "owner",
    id: post.id,
  });
  expect(document.body.textContent).not.toContain(i18n.t("workspace.stop"));
  const field = () => document.querySelector("textarea")!;
  await setText(field(), "local draft");
  detail = null;
  await click(i18n.t("nearby.checkCopy"));
  expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
  vi.mocked(invoke).mockRejectedValueOnce(Error("temporarily unavailable"));
  await click(i18n.t("common.retry"));
  expect(document.body.textContent).toContain("temporarily unavailable");
  detail = { ...item, note: "remote update" };
  await click(i18n.t("common.retry"));
  expect(field().value).toBe("local draft");
  expect(document.body.textContent).toContain("remote update");
  await setText(field(), "remote update");
  await setText(field(), "pending");
  const escape = () =>
    act(async () => {
      field().dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  await escape();
  expect(button(i18n.t("workspace.discard"))).toBeDefined();
  await escape();
  expect(field().value).toBe("pending");
  await escape();
  await click("Cancel");
  expect(field().value).toBe("pending");
  await escape();
  await click(i18n.t("workspace.discard"));
  expect(document.querySelector("textarea")).toBeNull();
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_set_saved_note",
    expect.anything(),
  );
});

it("requires explicit replacement or discard of a parked merge and accepts new work only below the draft limit", async () => {
  const { NearbyConflictEditor } = await import("./NearbyConflictEditor");
  const { nearbyApi } = await import("@/lib/api/nearby");
  const api = nearbyApi("owner", "view");
  const saved = { text: "retained", markdown: false, images: [] };
  const drafts = new Map([[post.id, saved]]);
  const onReview = vi.fn();
  const onDraftCountChange = vi.fn();
  const render = (id: string) =>
    act(async () =>
      root.render(
        createElement(NearbyConflictEditor, {
          key: id,
          id,
          api,
          drafts,
          onResolved: vi.fn(),
          onReview,
          onDraftCountChange,
        }),
      ),
    );
  vi.spyOn(api, "conflicts").mockResolvedValue([
    { head: "one", body: "updated", markdown: false },
    { head: "two", body: "other", markdown: false },
  ]);
  await render(post.id);
  await click("Review concurrent edits");
  await click("Use this version");
  await click("Cancel");
  expect(drafts.get(post.id)).toBe(saved);
  await click(i18n.t("nearby.resume"));
  expect(document.querySelector("textarea")?.value).toBe("retained");
  await click(i18n.t("nearby.edit"));
  expect(onReview).toHaveBeenLastCalledWith(false);
  await click("Review concurrent edits");
  await click("Use this version");
  await click(i18n.t("workspace.replace"));
  expect(drafts.get(post.id)?.text).toBe("updated");
  await click(i18n.t("nearby.edit"));
  await click(i18n.t("workspace.discard"));
  await click("Cancel");
  expect(drafts.has(post.id)).toBe(true);
  await click(i18n.t("workspace.discard"));
  drafts.set("other", saved);
  await click(i18n.t("nearby.confirmDraft"));
  expect(onDraftCountChange).toHaveBeenLastCalledWith(1);
  await render("other");
  await click(i18n.t("workspace.discard"));
  await click(i18n.t("nearby.confirmDraft"));
  expect(onDraftCountChange).toHaveBeenLastCalledWith(0);
  expect(drafts.size).toBe(0);
  for (let i = 0; i < 8; i++) drafts.set(String(i), saved);
  await render("new");
  await click("Review concurrent edits");
  expect(document.body.textContent).toContain(i18n.t("workspace.mergeLimit"));
  expect(api.conflicts).toHaveBeenCalledTimes(2);
});

async function escapeFrom(field: Element, composing = false) {
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
        isComposing: composing,
      }),
    );
  });
}

it("unwinds Forum overlays, query and reader before returning to chat", async () => {
  await click("Forum");
  const panel = document.querySelector("[data-forum-surface]")!;
  const query = document.querySelector<HTMLInputElement>("input[type=search]")!;
  await setText(query, "latest");
  await escapeFrom(query, true);
  expect(query.value).toBe("latest");
  await escapeFrom(query);
  expect(query.value).toBe("");
  const checkbox = [
    ...panel.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
  ].find((el) =>
    el.parentElement?.textContent?.includes(i18n.t("nearby.hosting")),
  )!;
  const details = checkbox.closest("details")!;
  details.open = true;
  await act(async () => checkbox.click());
  expect(invoke).toHaveBeenCalledWith("nearby_scope", {
    owner: "owner",
    hosting: true,
    scope: "off",
  });
  await escapeFrom(checkbox);
  expect(details.open).toBe(false);
  expect(document.activeElement).toBe(details.querySelector("summary"));
  details.open = true;
  await escapeFrom(panel);
  expect(details.open).toBe(false);
  vi.mocked(invoke).mockResolvedValueOnce(123);
  await click("Clear browsing cache");
  expect(panel.textContent).toContain("123");
  await escapeFrom(panel);
  expect(panel.textContent).not.toContain("123");
  expect(invoke).not.toHaveBeenCalledWith(
    "nearby_clear_cache",
    expect.anything(),
  );
  await click(post.preview);
  expect(panel.textContent).toContain("Last verified copy");
  await escapeFrom(panel);
  expect(panel.textContent).not.toContain("Last verified copy");
  await click("Write a post");
  await setText(document.querySelector("textarea")!, "draft");
  await click("Cancel");
  await escapeFrom(panel);
  expect(document.querySelector("textarea")?.value).toBe("draft");
  await click("Cancel");
  await click("Cancel");
  expect(document.querySelector("textarea")?.value).toBe("draft");
  await click("Cancel");
  await click(i18n.t("workspace.discard"));
  expect(document.querySelector("textarea")).toBeNull();
  await escapeFrom(panel);
  expect(document.querySelector("[data-forum-surface]")).toBeNull();
});

it.each([true, false])(
  "publishes a resumed draft once and handles independent follow-up failures (%s)",
  async (fails) => {
    const saved = JSON.stringify({
      id: "a".repeat(32),
      title: "Saved",
      text: "Pending publication",
      revision: 0,
      markdown: true,
      images: [],
    });
    board.workspace = { draft: saved, history: true, seen: [] };
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation(async (cmd, args, opt) => {
      if (cmd === "nearby_personal") {
        const { change } = args as { change: { kind: string; draft: string } };
        if (fails) throw Error("rejected " + change.kind);
        if (change.kind === "draft")
          board.workspace = { draft: change.draft, history: true, seen: [] };
      }
      return base(cmd, args, opt);
    });
    await click("Forum");
    await click(i18n.t("nearby.deleteDraft"));
    await escapeFrom(document.querySelector("[data-forum-surface]")!);
    expect(document.activeElement).toBe(button(i18n.t("nearby.deleteDraft")));
    await click(i18n.t("nearby.resume"));
    const grant = [...document.querySelectorAll("label")]
      .find((label) =>
        label.textContent?.includes(i18n.t("workspace.permission")),
      )!
      .querySelector("input")!;
    for (let n = 0; n < 3; n++) await act(async () => grant.click());
    await click("Publish");
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_write"),
    ).toHaveLength(1);
    expect(invoke).toHaveBeenCalledWith(
      "nearby_personal",
      expect.objectContaining({
        change: expect.objectContaining({
          kind: "carry",
          enabled: true,
          revision: 1,
        }),
      }),
    );
    expect(invoke).toHaveBeenCalledWith(
      "nearby_personal",
      expect.objectContaining({
        change: { kind: "draft", previous: saved, draft: null },
      }),
    );
    if (fails) {
      expect(document.body.textContent).toContain("rejected carry");
      expect(document.body.textContent).toContain("rejected draft");
      expect(button(i18n.t("nearby.resume"))).toBeDefined();
    } else
      expect(document.body.textContent).not.toContain(i18n.t("nearby.resume"));
  },
);

it("restores a failed Moments page transition, retains the visible anchor and retries a denied deletion", async () => {
  const posts = Array.from({ length: 8 }, (_, i) => ({
    ...post,
    id: String(i),
    owned: true,
    stamp: 1,
    text: "Moment " + i,
    images: [],
  }));
  await openMomentsPage(posts);
  vi.mocked(invoke).mockRejectedValueOnce(Error("listing unavailable"));
  await click(i18n.t("nearby.next"));
  await click(i18n.t("moments.returnView"));
  expect(document.body.textContent).toContain("Moment 0");
  const first = document.querySelector<HTMLElement>("article[data-post]")!;
  const pane = first.closest<HTMLElement>(".overflow-y-auto")!;
  Object.defineProperty(pane, "clientHeight", {
    value: 400,
    configurable: true,
  });
  vi.spyOn(first, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 55, 200, 40),
  );
  pane.scrollTop = 100;
  pane.dispatchEvent(new Event("scroll"));
  await click("Refresh");
  expect(pane.scrollTop).toBe(100);
  await click("Delete moment");
  vi.mocked(invoke).mockResolvedValueOnce("unavailable");
  await click("Delete moment");
  expect(document.body.textContent).toContain(i18n.t("moments.deleteFailed"));
  await click("Cancel");
  await click(i18n.t("common.retry"));
  await click("Delete moment");
  expect(document.body.textContent).toContain(i18n.t("moments.deleted"));
});

it("keeps the draft when escaping the audience, closing the editor and reviewing full storage", async () => {
  await openMomentsPage([]);
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation(async (cmd, args, opt) => {
    if (cmd === "moment_write") return "full";
    if (cmd === "moment_feed")
      return {
        audience: "snapshot",
        readers: 1,
        recipients: [["account", "device"]],
        posts: [],
        peers: [],
        more: false,
      };
    return base(cmd, args, opt);
  });
  await click("Refresh");
  await click("New moment");
  const text = document.querySelector("textarea")!;
  await setText(text, "kept");
  const details = document.querySelector("form details")!;
  details.setAttribute("open", "");
  details.querySelector("summary")!.focus();
  await escapeFrom(details.querySelector("summary")!);
  expect(details.hasAttribute("open")).toBe(false);
  await escapeFrom(text, true);
  expect(document.querySelector("textarea")).toBe(text);
  await escapeFrom(text);
  await click("Resume draft");
  expect(document.querySelector("textarea")?.value).toBe("kept");
  await click("Publish");
  await click(i18n.t("moments.keep") + " · " + i18n.t("moments.mine"));
  await click("Resume draft");
  expect(document.querySelector("textarea")?.value).toBe("kept");
});

it("restores the visible post anchor after browsing saved posts", async () => {
  await click("Forum");
  const row = button(post.preview).closest<HTMLElement>("[data-forum-focus]")!;
  const pane = row.closest<HTMLElement>('[tabindex="-1"]')!;
  Object.defineProperty(pane, "clientHeight", { value: 200 });
  pane.getBoundingClientRect = () => new DOMRect(0, 10, 300, 200);
  row.getBoundingClientRect = () => new DOMRect(0, 60, 300, 80);
  pane.scrollTop = 180;
  pane.dispatchEvent(new Event("scroll"));
  vi.mocked(invoke).mockResolvedValueOnce([[], false]);
  await click("Saved posts");
  const measure = vi
    .spyOn(HTMLElement.prototype, "getBoundingClientRect")
    .mockImplementation(function (this: HTMLElement) {
      return this.dataset.forumFocus === row.dataset.forumFocus
        ? new DOMRect(0, 100, 300, 80)
        : new DOMRect();
    });
  try {
    await click(i18n.t("nearby.back"));
  } finally {
    measure.mockRestore();
  }
  expect(pane.scrollTop).toBe(220);
  expect(invoke).not.toHaveBeenCalledWith("nearby_read", expect.anything());
});

it("invalidates cached previews only when permission membership changes", async () => {
  const privacy = (ids: string[], blocked: string[] = []) =>
    act(async () =>
      usePrivacy.setState({
        snapshot: {
          owner: "owner",
          version: 1,
          invisible: false,
          blocked_accounts: blocked,
          allowed_accounts: ids.map((id) => ({
            id,
            name: id,
            source: "Manual",
          })),
        },
      }),
    );
  await privacy(["one", "two"]);
  await click("Forum");
  const boards = () =>
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_board")
      .length;
  const count = boards();
  await privacy(["two", "one"]);
  expect(boards()).toBe(count);
  board = { ...board, posts: [] };
  await privacy(["two", "three"]);
  expect(document.body.textContent).not.toContain(post.preview);
  board = { ...board, posts: [post] };
  await privacy(["two", "three"], ["other"]);
  expect(document.body.textContent).toContain(post.preview);
  await changeMembership();
  board = { ...board, posts: [] };
  await act(async () =>
    useContactPolicy.setState({
      contacts: { second: { account_id: "second", name: "Second" } },
    }),
  );
  expect(document.body.textContent).not.toContain(post.preview);
});

it("discards corrupt parked data without overwriting active edits or losing a failed save", async () => {
  board.workspace = { draft: "{", history: true, seen: [] };
  await show("visible");
  await click("Forum");
  expect(document.body.textContent).not.toContain(i18n.t("nearby.resume"));
  await click("Write a post");
  await setText(document.querySelector("textarea")!, "preserve me");
  vi.mocked(invoke).mockRejectedValueOnce(Error("busy store"));
  await click(i18n.t("nearby.keep"));
  expect(document.body.textContent).toContain("busy store");
  await show("hidden");
  board.workspace = { ...board.workspace, draft: "{}" };
  await show("visible");
  expect(document.querySelector("textarea")?.value).toBe("preserve me");
  await click(i18n.t("common.cancel"));
  await click(i18n.t("workspace.discard"));
  expect(document.querySelector("textarea")).toBeNull();
  expect(document.body.textContent).not.toContain(i18n.t("nearby.resume"));
  expect(invoke).not.toHaveBeenCalledWith("nearby_write", expect.anything());
});

it.each(["Offline", "#help"])(
  "leaves the author feed when applying %s",
  async (filter) => {
    board.posts = [{ ...post, preview: "Latest preview #help" }];
    await click("Forum");
    await click("Latest preview");
    await act(async () =>
      document.querySelector<HTMLButtonElement>("p button")!.click(),
    );
    expect(document.querySelector("h3")).toBeTruthy();
    await click(filter);
    if (filter === "Offline")
      expect(button(filter).getAttribute("aria-pressed")).toBe("true");
    else
      expect(
        document.querySelector<HTMLInputElement>("input[type=search]")?.value,
      ).toBe(filter);
    expect(document.body.textContent).toContain("Latest preview");
  },
);

it("restores the body selection and scroll after keyboard entry and preview", async () => {
  await click("Forum");
  await click("Write a post");
  const title = document.querySelector<HTMLInputElement>(
    'form input[maxlength="80"]',
  )!;
  const body = document.querySelector("textarea")!;
  await act(async () => {
    title.focus();
    title.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(body);
  await setText(body, "Visible text");
  await act(async () => {
    body.setSelectionRange(2, 6);
    body.scrollTop = 25;
    button(i18n.t("messageFavorites.preview")).focus();
  });
  Object.defineProperty(body, "getClientRects", {
    value: () => [new DOMRect(0, 0, 100, 80)],
  });
  body.scrollTop = 35;
  body.dispatchEvent(new Event("scroll"));
  await click(i18n.t("messageFavorites.preview"));
  expect(body.closest("label")?.hidden).toBe(true);
  body.scrollTop = 0;
  await click(i18n.t("nearby.edit"));
  expect(document.activeElement).toBe(body);
  expect([body.selectionStart, body.selectionEnd, body.scrollTop]).toEqual([
    2, 6, 35,
  ]);
});

it("retries the failed saved page, invalidates changed previews and retires an unavailable detail", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  const item = { post, withdrawn: false, saved_revision: 2, body: "verified" };
  const pages = vi
    .fn()
    .mockRejectedValueOnce(Error("index unavailable"))
    .mockResolvedValue([[item], false]);
  let missing = false;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites") return pages(args);
    if (cmd === "nearby_favorite")
      return missing
        ? Promise.reject(Error("gone offline"))
        : Promise.resolve(item);
    return base(cmd, args, opt);
  });
  await show("visible");
  await click("Forum");
  await click("Saved posts");
  expect(document.body.textContent).toContain("index unavailable");
  await click(i18n.t("common.retry"));
  expect(pages).toHaveBeenCalledTimes(2);
  board = { ...board, posts: [{ ...post, revision: 3 }] };
  await changeMembership();
  expect(pages).toHaveBeenCalledTimes(3);
  await click(post.preview);
  expect(document.body.textContent).toContain("verified");
  missing = true;
  await show("hidden");
  await show("visible");
  expect(document.body.textContent).toContain("gone offline");
  const prior = pages.mock.calls.length;
  await click("Saved posts");
  expect(pages).toHaveBeenCalledTimes(prior + 1);
  expect(document.querySelector("textarea")).toBeNull();
});

it("returns to the reader after stopping redistribution even when refreshing the board fails", async () => {
  const base = vi.mocked(invoke).getMockImplementation()!;
  board.posts = [{ ...post, carry: true }];
  const item = {
    post: board.posts[0],
    note: "",
    saved_revision: 2,
    body: "saved",
    withdrawn: false,
  };
  let stopped = false;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "nearby_favorites") return Promise.resolve([[item], false]);
    if (cmd === "nearby_favorite") return Promise.resolve(item);
    if (cmd === "nearby_stop_saved_carry") {
      stopped = true;
      return Promise.resolve();
    }
    if (cmd === "nearby_board" && stopped)
      return Promise.reject(Error("offline"));
    return base(cmd, args, opt);
  });
  read = async () => ({ body: "verified", revision: 2 });
  await click("Forum");
  await click(post.preview);
  await click("Saved posts");
  await click(post.preview);
  await click(i18n.t("workspace.stop"));
  await click("Saved posts");
  await click(i18n.t("nearby.backToReader"));
  expect(document.body.textContent).toContain("verified");
  const assist = [
    ...document.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
  ].find((el) =>
    el.parentElement?.textContent?.includes("Save and relay this version only"),
  );
  expect(assist?.checked).toBe(false);
});

it.each(["photo", "delete"])(
  "retires the %s overlay if a refreshed Moment disappears",
  async (mode) => {
    const posts = [
      { ...post, owned: true, stamp: 1, text: "Retire me", images: ["YQ=="] },
    ];
    await openMomentsPage(posts);
    if (mode === "delete") await click("Delete moment");
    else
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>("article img")!
          .closest("button")!
          .click(),
      );
    posts.length = 0;
    await click(i18n.t("nearby.refresh"));
    expect(document.body.textContent).not.toContain("Retire me");
    expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(1);
    expect(invoke).not.toHaveBeenCalledWith("moment_write", expect.anything());
  },
);

it("keeps the first visible Moment in place when refresh inserts a post before it", async () => {
  const posts = [0, 1].map((i) => ({
    ...post,
    id: String(i),
    owned: true,
    stamp: 1,
    text: "Story " + i,
    images: [],
  }));
  await openMomentsPage(posts);
  const pane = document
    .querySelector("article")!
    .closest<HTMLElement>(".overflow-y-auto")!;
  Object.defineProperty(pane, "clientHeight", { value: 200 });
  pane.scrollTop = 100;
  pane.dispatchEvent(new Event("scroll"));
  const rows = document.querySelectorAll("article");
  rows[0].getBoundingClientRect = () => new DOMRect(0, -100, 200, 80);
  rows[1].getBoundingClientRect = () => new DOMRect(0, 20, 200, 80);
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
    if (cmd === "moment_feed") {
      posts.unshift({ ...posts[0], id: "new", text: "Inserted" });
      rows[1].getBoundingClientRect = () => new DOMRect(0, 120, 200, 80);
    }
    return base(cmd, args, opt);
  });
  await click(i18n.t("nearby.refresh"));
  expect(document.body.textContent).toContain("Inserted");
  expect(pane.scrollTop).toBe(200);
});

it.each([true, false])(
  "clears a resumed edit after resolving its reviewed heads only when draft cleanup succeeds (%s)",
  async (failCleanup) => {
    const id = "a".repeat(32);
    const saved = JSON.stringify({
      id,
      title: "Saved",
      text: "reviewed draft",
      revision: 2,
      markdown: true,
      images: [],
    });
    board.workspace = { draft: saved, history: true, seen: [] };
    const base = vi.mocked(invoke).getMockImplementation()!;
    let resolved = false;
    vi.mocked(invoke).mockImplementation(async (cmd, args, opt) => {
      if (cmd === "nearby_write") throw Error("revision changed");
      if (cmd === "nearby_conflicts")
        return [
          { head: "one", body: "other", markdown: false },
          { head: "two", body: "latest", markdown: false },
        ];
      if (cmd === "nearby_resolve") {
        resolved = true;
        return;
      }
      if (cmd === "nearby_personal") {
        if (failCleanup) throw Error("draft cleanup failed");
        board.workspace = { draft: null, history: true, seen: [] };
        return;
      }
      if (resolved && cmd === "nearby_board" && !failCleanup)
        throw Error("board failed");
      return base(cmd, args, opt);
    });
    await click("Forum");
    await click(i18n.t("nearby.resume"));
    await click("Save");
    await click(i18n.t("messageFavorites.preview"));
    await click("Review concurrent edits");
    await click("Save merged version");
    expect(invoke).toHaveBeenCalledWith(
      "nearby_resolve",
      expect.objectContaining({ id, heads: ["one", "two"] }),
    );
    expect(invoke).toHaveBeenCalledWith(
      "nearby_personal",
      expect.objectContaining({
        change: expect.objectContaining({ previous: saved, draft: null }),
      }),
    );
    expect(document.querySelector("textarea")).toBeNull();
    if (failCleanup) {
      expect(document.body.textContent).toContain("draft cleanup failed");
      await click(i18n.t("nearby.resume"));
      expect(document.querySelector("textarea")?.value).toBe("reviewed draft");
    } else {
      expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
      expect(document.body.textContent).not.toContain(i18n.t("nearby.resume"));
    }
  },
);

it("coalesces changed Moment projections, retries failed previews and rejects malformed exchange replies", async () => {
  const { refreshMoments } = await import("./momentRefresh");
  const args = { owner: "owner", view: "combined" };
  const cursor = { current: "", cooldowns: new Map() };
  const reread = vi
    .fn(async () => {})
    .mockRejectedValueOnce(Error("local read"));
  vi.mocked(invoke).mockImplementation(async (_cmd, args) =>
    (args as { device: string }).device === "bad" ? [true, 1] : [true, false],
  );
  expect(
    await refreshMoments(
      args,
      ["one", "two", "bad"],
      cursor,
      () => true,
      reread,
    ),
  ).toBe("moments.partial");
  expect(reread).toHaveBeenCalledTimes(2);
  expect([...cursor.cooldowns.keys()]).toEqual(["bad"]);
  expect(await refreshMoments(args, ["bad"], cursor, () => true, reread)).toBe(
    "moments.noPeers",
  );
  expect(
    await refreshMoments(
      args,
      ["bad"],
      cursor,
      () => true,
      reread,
      undefined,
      true,
    ),
  ).toBe("moments.cached");
  expect(cursor.cooldowns.get("bad").delay).toBe(10000);
});

it.each(["detail", "remove", "note", "stop"] as const)(
  "isolates a retired saved %s request from the next visit",
  async (op) => {
    const item = {
      post: { ...post, carry: true },
      saved_revision: 2,
      withdrawn: false,
      body: "Local body",
    };
    const base = vi.mocked(invoke).getMockImplementation()!;
    const commands = {
      detail: "nearby_favorite",
      remove: "nearby_remove_bookmark",
      note: "nearby_set_saved_note",
      stop: "nearby_stop_saved_carry",
    };
    const pending = commands[op];
    let release!: (value: unknown) => void;
    const held = new Promise((resolve) => {
      release = resolve;
    });
    vi.mocked(invoke).mockImplementation((cmd, args, opt) => {
      if (cmd === pending) return held;
      if (cmd === "nearby_favorites")
        return Promise.resolve([
          [
            item,
            {
              ...item,
              post: { ...post, id: "other", preview: "Another title" },
            },
          ],
          false,
        ]);
      if (cmd === "nearby_favorite") return Promise.resolve(item);
      return base(cmd, args, opt);
    });
    await show("visible");
    await click("Forum");
    await click("Saved posts");
    await click(post.preview);
    if (op === "remove") {
      await click("Remove from saved posts");
      await click("Remove");
    }
    if (op === "note") {
      await setText(document.querySelector("textarea")!, "change");
      await click("Save");
    }
    if (op === "stop") await click(i18n.t("workspace.stop"));
    expect(invoke).toHaveBeenCalledWith(pending, expect.anything());
    await escapeFrom(button(op === "detail" ? "Back to posts" : "Saved posts"));
    await show("hidden");
    await act(async () => {
      release(op === "detail" ? item : true);
      await held;
    });
    await act(async () =>
      root.render(createElement(NearbyDialog, { ready: true })),
    );
    await click("Forum");
    expect(document.body.textContent).not.toContain("Local body");
    expect(document.querySelector("textarea")).toBeNull();
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === pending),
    ).toHaveLength(1);
  },
);

it("reports unexpected prefetch failures and restores focus on a failed manual read", async () => {
  board.peers = [post.device];
  board.posts = [{ ...post, cached: false }];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.resolve({ next: null })
      : base(cmd, args, opt),
  );
  read = async () => {
    throw Error("corrupt local body");
  };
  await click("Forum");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  expect(document.body.textContent).toContain("corrupt local body");
  await act(async () => {
    (document.activeElement as HTMLElement).blur();
    button(post.preview).click();
  });
  expect(document.activeElement?.getAttribute("data-forum-focus")).toBe(
    post.author + ":" + post.id,
  );
  expect(invoke).not.toHaveBeenCalledWith("nearby_personal", expect.anything());
});

it.each([
  "prefetch",
  "hosting",
  "scope",
  "size",
  "clear",
  "read",
  "assist",
  "history",
])(
  "avoids follow-up requests after the Forum visit ends during %s",
  async (op) => {
    board.posts = [{ ...post, carry: false }];
    if (op === "prefetch" || op === "history") {
      board.peers = [post.device];
      board.posts = [{ ...post, cached: false }];
      const base = vi.mocked(invoke).getMockImplementation()!;
      vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
        cmd === "nearby_refresh"
          ? Promise.resolve({ next: 10 })
          : base(cmd, args, opt),
      );
    }
    read = async () => ({ body: "current", revision: 2 });
    await click("Forum");
    if (op === "assist") await click(post.preview);
    if (op === "clear") {
      vi.mocked(invoke).mockResolvedValueOnce(300);
      await click("Clear browsing cache");
    }
    let release!: (result: unknown) => void;
    const pending = new Promise((resolve) => {
      release = resolve;
    });
    const hold = vi.fn(() => pending);
    if (op === "read")
      vi.mocked(invoke).mockResolvedValueOnce({ body: "current", revision: 2 });
    vi.mocked(invoke).mockImplementationOnce(hold);
    if (["prefetch", "hosting", "assist"].includes(op)) {
      const field = [
        ...document.querySelectorAll<HTMLInputElement>("input[type=checkbox]"),
      ].find((el) =>
        el.parentElement?.textContent?.includes(
          i18n.t(op === "assist" ? "workspace.assist" : "nearby." + op),
        ),
      )!;
      await act(async () => field.click());
    } else if (op === "scope") {
      await act(async () => {
        const select = document.querySelector("select")!;
        select.value = "lan";
        select.dispatchEvent(new Event("change", { bubbles: true }));
      });
    } else if (op === "size") await click("Clear browsing cache");
    else if (op === "clear")
      await click("Clear browsing cache and keep saved posts?");
    else if (op === "history") await click("Older posts from Author");
    else await click(post.preview);
    expect(hold).toHaveBeenCalledOnce();
    await act(async () => root.render(null));
    vi.mocked(invoke).mockClear();
    await act(async () => {
      release(
        op === "history"
          ? { next: null }
          : op === "size"
            ? 300
            : { body: "retired", revision: 2 },
      );
      await pending;
    });
    expect(invoke).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("retired");
  },
);

it.each(["keep", "write", "grant", "cleanup"])(
  "stops a retired runtime from committing a late %s result to the editor",
  async (step) => {
    const raw = JSON.stringify({
      id: "b".repeat(32),
      revision: 0,
      text: "pending",
      title: "Saved",
      markdown: false,
      images: [],
    });
    board.workspace = { draft: raw, history: true, seen: [] };
    await click("Forum");
    await click(i18n.t("nearby.resume"));
    if (step === "grant") {
      const allow = [...document.querySelectorAll("label")]
        .find((l) => l.textContent?.includes(i18n.t("workspace.permission")))!
        .querySelector("input")!;
      await act(async () => allow.click());
    }
    let release!: () => void;
    const pending = new Promise<void>((resolve) => {
      release = resolve;
    });
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
      cmd === (step === "write" ? "nearby_write" : "nearby_personal")
        ? pending
        : base(cmd, args, opt),
    );
    await click(step === "keep" ? i18n.t("nearby.keep") : "Publish");
    expect(invoke).toHaveBeenCalledWith(
      step === "write" ? "nearby_write" : "nearby_personal",
      expect.anything(),
    );
    session.current = false;
    vi.mocked(invoke).mockClear();
    await act(async () => {
      release();
      await pending;
    });
    expect(invoke).not.toHaveBeenCalled();
    expect(document.querySelector("textarea")?.value).toBe("pending");
  },
);

it("retains a replacement merge draft when the reviewed write completes on an earlier draft", async () => {
  const { NearbyConflictEditor } = await import("./NearbyConflictEditor");
  const { nearbyApi } = await import("@/lib/api/nearby");
  const api = nearbyApi("owner", "view");
  const drafts = new Map();
  const resolved = vi.fn();
  const review = vi.fn();
  const initial = { text: "my draft", images: [], markdown: false };
  vi.spyOn(api, "conflicts").mockResolvedValue([
    { head: "one", body: "one", markdown: false },
    { head: "two", body: "two", markdown: false },
  ]);
  let finish!: () => void;
  const pending = new Promise<void>((resolve) => {
    finish = resolve;
  });
  vi.spyOn(api, "resolve").mockImplementationOnce(() => pending);
  await act(async () =>
    root.render(
      createElement(NearbyConflictEditor, {
        id: post.id,
        api,
        drafts,
        initial,
        onResolved: resolved,
        onReview: review,
      }),
    ),
  );
  await click("Review concurrent edits");
  await click("Save merged version");
  expect(api.resolve).toHaveBeenCalledOnce();
  drafts.set(post.id, { ...initial, text: "newer" });
  await act(async () => {
    finish();
    await pending;
  });
  expect(drafts.get(post.id).text).toBe("newer");
  expect(resolved).not.toHaveBeenCalled();
  expect(review).toHaveBeenLastCalledWith(false);
});

it("parks photo conversion, restores a retry and lets Escape dismiss the audience before the composer", async () => {
  const { WorkspaceProvider } = await import("../WorkspacePanel");
  const { Dialog } = await import("@/components/ui/dialog");
  const { useMomentDraft } = await import("./useMomentDraft");
  const { default: Moments } = await import("./MomentsContents");
  const media = await import("./forumContent");
  const platform = await import("@/lib/platform");
  const mac = vi.spyOn(platform, "isMacOverlay").mockReturnValue(true);
  let fail!: (reason: Error) => void;
  const prepare = vi.spyOn(media, "prepareForumImage").mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  vi.mocked(invoke).mockImplementation(async (cmd) =>
    cmd === "moment_feed"
      ? {
          audience: "local",
          posts: [],
          peers: [],
          more: false,
          readers: 1,
          recipients: [["a", "b"]],
        }
      : undefined,
  );
  function Panel() {
    return createElement(Moments, useMomentDraft());
  }
  const render = (mode: "visible" | "hidden") =>
    act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(
            WorkspaceProvider,
            { value: true },
            createElement(Activity, { mode, children: createElement(Panel) }),
          ),
        ),
      ),
    );
  try {
    await render("visible");
    await click("New moment");
    const field = document.querySelector("textarea")!;
    await setText(field, "restore");
    const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
    Object.defineProperty(input, "files", {
      value: [new File(["x"], "lake.png")],
    });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await render("hidden");
    await act(async () => fail(Error("stale")));
    await render("visible");
    expect(host.textContent).toContain("lake.png");
    const pick = vi.spyOn(input, "click").mockImplementation(() => {});
    await click(i18n.t("common.retry") + " · " + i18n.t("nearby.addImage"));
    expect(pick).toHaveBeenCalledOnce();
    await click(i18n.t("common.dismiss"));
    const details = host.querySelector<HTMLDetailsElement>("form details")!;
    details.open = true;
    await escapeFrom(details.querySelector("summary")!, true);
    expect(details.open).toBe(true);
    await escapeFrom(details.querySelector("summary")!);
    expect(details.open).toBe(false);
    await escapeFrom(field);
    expect(host.querySelector("textarea")).toBeNull();
    await click("Resume draft");
    expect(host.querySelector("textarea")?.value).toBe("restore");
  } finally {
    prepare.mockRestore();
    mac.mockRestore();
  }
});

it.each([true, false])(
  "refreshes a paginated Moments view from the first page (own feed %s)",
  async (own) => {
    const posts = Array.from({ length: 8 }, (_, i) => ({
      ...post,
      owned: true,
      id: String(i),
      text: "First " + i,
      images: [],
      stamp: 1,
    }));
    await openMomentsPage(posts);
    const base = vi.mocked(invoke).getMockImplementation()!;
    vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
      cmd === "moment_feed" && (args as { offset: number }).offset === 8
        ? Promise.resolve({
            audience: "snapshot",
            posts: [{ ...posts[0], text: "Later" }],
            readers: 1,
            more: false,
            peers: [],
          })
        : base(cmd, args, opt),
    );
    if (own) await click(i18n.t("moments.mine"));
    await click(i18n.t("nearby.next"));
    expect(document.body.textContent).toContain("Later");
    await click(i18n.t("workspace.latestMoments"));
    expect(document.body.textContent).toContain("First 0");
    expect(invoke).toHaveBeenLastCalledWith(
      "moment_feed",
      expect.objectContaining({ offset: 0, author: own ? "me" : null }),
    );
  },
);

it("filters sibling devices and reloads after a timed out Moment arrives without launching another exchange", async () => {
  const old = useChat.getState();
  const peer = {
    user_id: "sibling",
    account_id: "self",
    name: "Sibling",
    post_office: false,
    addr: "localhost",
  };
  useChat.setState({
    myId: "here",
    myAccountId: "self",
    peers: [peer, { ...peer, user_id: "other", account_id: "friend" }],
  });
  let release!: (data: boolean[]) => void;
  const response = new Promise<boolean[]>((resolve) => {
    release = resolve;
  });
  const { MomentsDialog } = await import("./MomentsDialog");
  vi.useFakeTimers();
  vi.mocked(invoke).mockImplementation(async (cmd) => {
    if (cmd === "moment_feed")
      return {
        audience: "snapshot",
        posts: [],
        readers: 1,
        more: false,
        peers: ["here", "sibling", "other"],
      };
    if (cmd === "moment_refresh") return response;
  });
  try {
    await act(async () =>
      root.render(createElement(MomentsDialog, { ready: true })),
    );
    await act(async () => {
      button("Moments").click();
      await import("./MomentsContents");
    });
    await act(async () => vi.advanceTimersByTimeAsync(18001));
    expect(invoke).toHaveBeenCalledWith(
      "moment_refresh",
      expect.objectContaining({ device: "other" }),
    );
    const count = (name: string) =>
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === name).length;
    const before = count("moment_feed");
    await act(async () => release([true, false]));
    expect(count("moment_feed")).toBe(before + 1);
    expect(count("moment_refresh")).toBe(1);
  } finally {
    await act(async () => useChat.setState(old, true));
  }
});

it("reports unexpected refresh errors without dropping local posts", async () => {
  board.peers = [post.device];
  const base = vi.mocked(invoke).getMockImplementation()!;
  vi.mocked(invoke).mockImplementation((cmd, args, opt) =>
    cmd === "nearby_refresh"
      ? Promise.reject(Error("malformed response"))
      : base(cmd, args, opt),
  );
  await click("Forum");
  expect(document.body.textContent).toContain("malformed response");
  expect(document.body.textContent).toContain(post.preview);
});

it.each(["publish", "resolve"])(
  "reports a failed snapshot without repeating an accepted %s",
  async (op) => {
    board.posts = [{ ...post, owned: true }];
    const base = vi.mocked(invoke).getMockImplementation()!;
    let accepted = false;
    const write = op === "publish" ? "nearby_write" : "nearby_resolve";
    vi.mocked(invoke).mockImplementation(async (cmd, args, opt) => {
      if (cmd === "nearby_conflicts")
        return [
          { head: "a", body: "first", markdown: false },
          { head: "b", body: "second", markdown: false },
        ];
      if (cmd === write) {
        accepted = true;
        return;
      }
      if (accepted && cmd === "nearby_board") throw Error("missed snapshot");
      return base(cmd, args, opt);
    });
    await click("Forum");
    if (op === "publish") {
      await click("Write a post");
      await setText(document.querySelector("textarea")!, "Publish once");
      await click("Publish");
    } else {
      await click(post.preview);
      await click("Review concurrent edits");
      await click("Use this version");
      await click("Save merged version");
    }
    expect(document.body.textContent).toContain(i18n.t("common.loadFailed"));
    expect(
      vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === write),
    ).toHaveLength(1);
    expect(document.querySelector("textarea")).toBeNull();
  },
);

it("handles a failed initial snapshot from a retired runtime by opening a fresh view", async () => {
  vi.mocked(invoke).mockRejectedValueOnce(Error("inactive runtime"));
  await click("Forum");
  expect(document.body.textContent).toContain("inactive runtime");
  session.current = false;
  await click("Refresh");
  expect(invoke).toHaveBeenCalledWith("nearby_close", expect.anything());
  session.current = true;
  await click("Refresh");
  expect(document.body.textContent).toContain(post.preview);
});

it.each(["heads", "failure", "read"])(
  "drops stale %s when the editor closes during conflict review",
  async (phase) => {
    const { NearbyConflictEditor } = await import("./NearbyConflictEditor");
    const { nearbyApi } = await import("@/lib/api/nearby");
    const api = nearbyApi("owner", "view");
    let settle!: () => void;
    const pending = new Promise<never[]>((resolve, reject) => {
      settle = () =>
        phase === "failure" ? reject(Error("old error")) : resolve([]);
    });
    vi.mocked(invoke).mockImplementation(async (cmd) =>
      cmd === "nearby_conflicts" && phase === "read" ? [] : pending,
    );
    const review = vi.fn(),
      rebase = vi.fn();
    await act(async () =>
      root.render(
        createElement(NearbyConflictEditor, {
          id: post.id,
          api,
          drafts: new Map(),
          device: post.device,
          baseRevision: 1,
          onResolved: vi.fn(),
          onReview: review,
          onRebase: rebase,
        }),
      ),
    );
    await click("Review concurrent edits");
    expect(invoke).toHaveBeenCalledWith(
      phase === "read" ? "nearby_read" : "nearby_conflicts",
      expect.anything(),
    );
    await act(async () => root.render(null));
    review.mockClear();
    await act(async () => {
      settle();
      await pending.catch(() => {});
    });
    expect(review).not.toHaveBeenCalled();
    expect(rebase).not.toHaveBeenCalled();
  },
);

it("keeps extra tags in the excerpt and derives author availability only from live non-office peers", async () => {
  board.posts = [
    { ...post, preview: "Title\n\nSummary #one #two #three #four" },
  ];
  const peer = {
    user_id: "account-office",
    name: "Office",
    post_office: true,
    account_id: post.author,
    addr: "localhost",
  };
  useChat.setState({ peers: [peer] });
  await click("Forum");
  const card = button("Summary");
  expect(card.textContent).toContain("#four");
  expect(card.textContent).not.toContain("#one");
  await act(async () => card.click());
  await act(async () =>
    document.querySelector<HTMLButtonElement>("p button")!.click(),
  );
  const status = () => document.querySelector("h3")?.parentElement?.textContent;
  expect(status()).toContain(i18n.t("presence.offline"));
  await act(async () =>
    useChat.setState({
      peers: [{ ...peer, post_office: false, online: true }],
    }),
  );
  expect(status()).toContain(i18n.t("presence.online"));
});

it("confirms replacing a parked merge with the selected alternative instead of applying a stale head", async () => {
  const { NearbyConflictEditor } = await import("./NearbyConflictEditor");
  const { nearbyApi } = await import("@/lib/api/nearby");
  const api = nearbyApi("owner", "view");
  const saved = { text: "previous", markdown: false, images: [] };
  const drafts = new Map([[post.id, saved]]);
  vi.spyOn(api, "conflicts").mockResolvedValue([
    { head: "one", body: "current", markdown: false },
    { head: "two", body: "other", markdown: false },
  ]);
  await act(async () =>
    root.render(
      createElement(NearbyConflictEditor, {
        id: post.id,
        api,
        drafts,
        onResolved: vi.fn(),
      }),
    ),
  );
  await click("Review concurrent edits");
  await click("Use this version");
  expect(drafts.get(post.id)).toBe(saved);
  await click(i18n.t("workspace.replace"));
  expect(drafts.get(post.id)?.text).toBe("current");
  expect(invoke).not.toHaveBeenCalledWith("nearby_resolve", expect.anything());
});

it("refuses a broken image manifest when restoring parked text", async () => {
  const { restoreDraft } = await import("./forumWorkspace");
  const image = { digest: "a".repeat(64), bytes: 1, data: "YQ==" };
  const restore = (value: unknown) =>
    restoreDraft(
      JSON.stringify({
        id: "a".repeat(32),
        title: "Saved",
        text: "body",
        markdown: true,
        revision: 1,
        images: [value],
      }),
    );
  expect(restore(image).images).toEqual([image]);
  for (const invalid of [
    null,
    { ...image, digest: "unknown" },
    { ...image, bytes: 0 },
    { ...image, data: null },
    { ...image, bytes: 1.5 },
    { ...image, bytes: 1024 * 1024 },
  ])
    expect(() => restore(invalid)).toThrow("Invalid forum draft");
});
