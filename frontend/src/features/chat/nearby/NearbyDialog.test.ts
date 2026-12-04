// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import i18n from "@/lib/i18n";
import type { NearbyBoard } from "@/lib/api/nearby";
import { NearbyDialog } from "./NearbyDialog";

const session = vi.hoisted(() => ({ current: true }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: { subscribe: () => () => {} },
}));
vi.mock("@/store/privacy", () => ({
  usePrivacy: { subscribe: () => () => {} },
}));
vi.mock("@/store/chat", () => ({
  useChat: {
    getState: () => ({ accounts: [], peers: [], favorites: {} }),
    subscribe: () => () => {},
  },
}));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({
    owner: "owner",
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
  const match = [...document.querySelectorAll("button")].find((b) =>
    b.textContent?.includes(label),
  );
  expect(match, label).toBeDefined();
  return match!;
};
const click = (label: string) => act(async () => button(label).click());
beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  await i18n.changeLanguage("en");
  session.current = true;
  board = { more: false, sharing: false, peers: [], posts: [post] };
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
      if (cmd === "nearby_read") return read();
      if (cmd === "nearby_write") {
        const { body } = args as { body: string | null };
        board = {
          ...board,
          posts: body ? [{ ...post, owned: true, preview: body }] : [],
        };
      }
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
});

it("opens only on demand, shows cached fallback status, closes the matching view", async () => {
  expect(invoke).not.toHaveBeenCalled();
  await click("Nearby posts");
  const call = vi.mocked(invoke).mock.calls[0];
  expect(call).toEqual([
    "nearby_board",
    { owner: "owner", view: expect.any(String), open: true, offset: 0 },
  ]);
  await click("Saved for offline reading");
  expect(document.body.textContent).toContain("Last verified copy");
  expect(document.body.textContent).toContain("previously saved revision");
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
  await click("Nearby posts");
  expect(document.body.textContent).toContain("audience changes");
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
  const sharing = document.querySelector<HTMLInputElement>(
    "input[type=checkbox]",
  )!;
  expect(sharing.checked).toBe(false);
  await act(async () => sharing.click());
  expect(sharing.checked).toBe(true);
});

it("retires an in-flight body when the same local user's runtime changes", async () => {
  let resolve!: (value: { body: string; revision: number }) => void;
  read = () =>
    new Promise((done) => {
      resolve = done;
    });
  await click("Nearby posts");
  await click("Latest preview");
  session.current = false;
  await act(async () => resolve({ body: "retired body", revision: 2 }));
  expect(document.body.textContent).not.toContain("retired body");
  expect(
    vi.mocked(invoke).mock.calls.filter(([cmd]) => cmd === "nearby_board"),
  ).toHaveLength(1);
});

it("pages through the local index while every author is offline", async () => {
  board.more = true;
  await click("Nearby posts");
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
  await click("Nearby posts");
  await click("Latest preview");
  await click("Edit");
  const input = document.querySelector("textarea")!;
  expect(input.value).toBe("My text");
  vi.mocked(invoke).mockRejectedValueOnce(new Error("Author storage is full"));
  await click("Save");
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
  await click("Confirm withdrawal");
  expect(invoke).toHaveBeenCalledWith("nearby_write", {
    owner: "owner",
    id: "post",
    revision: 2,
    body: null,
  });
  expect(document.body.textContent).toContain("No nearby posts yet");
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
  await click("Nearby posts");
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
  await click("Nearby posts");
  await click("Next page");
  await click("Next page");
  expect(document.body.textContent).toContain("Earlier post");
});
