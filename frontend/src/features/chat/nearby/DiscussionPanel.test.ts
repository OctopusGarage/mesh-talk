// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, it, expect, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  nearbyApi,
  type DiscussionState,
  type DiscussionAction,
  type DiscussionComment,
} from "@/lib/api/nearby";
import i18n from "@/lib/i18n";
import { DiscussionPanel } from "./DiscussionPanel";
import { RelayManager } from "./RelayManager";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
const post = {
  id: "a".repeat(32),
  device: "origin",
  carrier: "provider",
  author: "author",
  author_key: "b".repeat(64),
  revision: 1,
  preview: "public",
  owned: false,
  cached: true,
  carry: false,
  carry_ticket: "1".repeat(32),
  updated: 0,
};
const comment: DiscussionComment = {
  id: "c".repeat(64),
  actor: "carol",
  text: "<b>plain</b>",
  reply_to: null,
  parent: null,
  mine: false,
  deleted: false,
  retention: "cached",
};
const active: Extract<DiscussionState, { status: "active" }> = {
  status: "active",
  scope: "lan",
  grant: "d".repeat(64),
  generation: "42",
  paused: false,
  automatic: true,
  choices: { participate: true, advertise: false },
  comments: [comment],
  next: null,
};
let api: ReturnType<typeof nearbyApi>;
let host: HTMLDivElement;
let root: Root;
let page: DiscussionState;
let read: (after: string | null) => Promise<DiscussionState>;
let submit: (action: DiscussionAction) => void;
let actions: DiscussionAction[];

beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  await i18n.changeLanguage("en");
  api = nearbyApi("owner", "view");
  page = active;
  read = async () => page;
  actions = [];
  submit = () => {};
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd, args) => {
      if (cmd !== "nearby_discussion") throw Error("unexpected call");
      const { action } = args as {
        action:
          | DiscussionAction
          | { kind: "review_post" }
          | { kind: "read"; after: string | null };
      };
      if (action.kind === "read") return read(action.after);
      if (action.kind === "review_post")
        return { status: "reviewed", bytes: 1327 };
      actions.push(action);
      submit(action);
      if (action.kind === "pull")
        return {
          status: "pulled",
          next: actions.length === 1 ? 3 : 0,
          matched: true,
          received: 2,
        };
      return { status: "saved", id: "id" };
    });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

async function open(reviewPost = post, onPostChange?: () => Promise<unknown>) {
  await act(async () =>
    root.render(
      createElement(DiscussionPanel, {
        api,
        post: reviewPost,
        peers: ["provider"],
        currentBody: true,
        onPostChange,
        current: () => true,
        sharing: "off",
        disabled: false,
      }),
    ),
  );
}
function button(label: string) {
  const btn = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === label,
  );
  expect(btn, label).toBeDefined();
  return btn!;
}
const click = (label: string) => act(async () => button(label).click());
const input = () => host.querySelector("textarea")!;
const type = (text: string) =>
  act(async () => {
    const field = input();
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(field, text);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
const refresh = () => act(async () => api.invalidateDiscussion());

it("reads locally, asks only the known provider on demand and changes only the selected choice", async () => {
  page = { status: "absent" };
  await open();
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("nearby_discussion", {
    owner: "owner",
    view: "view",
    id: post.id,
    authorKey: post.author_key,
    action: { kind: "read", after: null },
  });
  submit = () => {
    throw Error("offline");
  };
  await click("Check for discussion");
  expect(host.textContent).toContain(i18n.t("discussion.unavailable"));
  expect(actions).toEqual([{ kind: "join", device: "provider" }]);
  submit = () => {
    page = { ...active, choices: { ...active.choices, participate: false } };
  };
  await click("Check for discussion");
  expect(host.textContent).not.toContain("Like");
  expect(input()).toBeNull();
  await act(async () =>
    host.querySelectorAll<HTMLInputElement>("input")[0].click(),
  );
  expect(actions[2]).toEqual({
    kind: "choices",
    generation: active.generation,
    choices: { participate: true, advertise: false },
  });
  expect(host.textContent).toContain(i18n.t("discussion.paused"));
});

it("saves privately then selects only this comment and stops without removing the save", async () => {
  await open();
  submit = (action) => {
    if (action.kind === "retain")
      page = {
        ...active,
        comments: [{ ...comment, retention: action.desired }],
      };
  };
  await click("Save privately");
  expect(host.textContent).toContain("Saved privately");
  await click("Relay comment");
  expect(actions).toHaveLength(1);
  expect(host.textContent).toContain("1327");
  expect(host.querySelector<HTMLInputElement>("li input")!.checked).toBe(false);
  await click("Relay comment only");
  expect(host.textContent).toContain(i18n.t("discussion.suspended"));
  await click("Stop relaying");
  expect(actions).toEqual(
    [
      ["cached", "saved"],
      ["saved", "relay"],
      ["relay", "saved"],
    ].map(([expected, desired]) => ({
      kind: "retain",
      expected,
      desired,
      also_post: null,
      grant: active.grant,
      target: comment.id,
      generation: "42",
      intent: expect.stringMatching(/^[0-9a-f]{32}$/),
    })),
  );
});

it.each([
  ["already relayed", { ...post, carry: true }, false],
  ["owned", { ...post, owned: true }, false],
  ["missing its ticket", { ...post, carry_ticket: "" }, true],
] as const)(
  "offers only comment relay when the post is %s",
  async (_, source, unavailable) => {
    const preview = vi.spyOn(api, "reviewRelayPost");
    await open(source);
    await click("Relay comment");
    expect(preview).not.toHaveBeenCalled();
    expect(host.querySelector("li input")).toBeNull();
    expect(
      host.textContent?.includes(i18n.t("discussion.postUnavailable")),
    ).toBe(unavailable);
    expect(actions).toEqual([]);
    await click("Relay comment only");
    expect(actions).toEqual([
      expect.objectContaining({
        kind: "retain",
        desired: "relay",
        also_post: null,
      }),
    ]);
  },
);

it("can release a private save or stop a deleted comment's proof without pinning a body", async () => {
  page = { ...active, comments: [{ ...comment, retention: "saved" }] };
  await open();
  await click("Remove save");
  page = {
    ...active,
    comments: [{ ...comment, retention: "relay", deleted: true, text: null }],
  };
  await refresh();
  expect(host.textContent).toContain(i18n.t("discussion.proof"));
  expect(host.textContent).not.toContain(comment.text);
  await click("Stop relaying");
  expect(actions).toEqual(
    ["saved", "relay"].map((expected) =>
      expect.objectContaining({
        kind: "retain",
        target: comment.id,
        expected,
        desired: "cached",
        also_post: null,
      }),
    ),
  );
});

it("ignores a failed preview after cancellation and keeps the next review valid", async () => {
  let reject!: (reason: Error) => void;
  vi.spyOn(api, "reviewRelayPost").mockImplementationOnce(
    () =>
      new Promise((_, fail) => {
        reject = fail;
      }),
  );
  await open();
  await click("Relay comment");
  expect(button("Relay comment only").disabled).toBe(true);
  await click("Cancel");
  await click("Relay comment");
  await act(async () => reject(Error("late eviction")));
  expect(host.textContent).toContain("1327");
  expect(host.querySelector<HTMLInputElement>("li input")?.checked).toBe(false);
  expect(actions).toHaveLength(0);
});

it("requires fresh consent after the post changes, then rereads both choices on a lost receipt", async () => {
  const snapshot = vi.fn(async () => {});
  await open(post, snapshot);
  const review = async () => {
    await click("Relay comment");
    await act(async () =>
      host.querySelector<HTMLInputElement>("li input")!.click(),
    );
  };
  await review();
  const newer = { ...post, revision: 2, carry_ticket: "2".repeat(32) };
  await open(newer, snapshot);
  expect(host.querySelector("li input")).toBeNull();
  expect(actions).toEqual([]);
  await review();
  submit = () => {
    throw Error("lost");
  };
  await click("Relay both");
  expect(snapshot).toHaveBeenCalledOnce();
  expect(actions[0]).toMatchObject({
    kind: "retain",
    expected: "cached",
    desired: "relay",
    also_post: { revision: 2, device: post.device, ticket: newer.carry_ticket },
  });
  await click("Relay both");
  expect(actions[1]).toEqual(actions[0]);
});

it("reports a failed post refresh after a paired save and still reloads comment retention", async () => {
  const snapshot = vi.fn(async () => {
    throw Error("post unavailable");
  });
  await open(post, snapshot);
  await click("Relay comment");
  await act(async () =>
    host.querySelector<HTMLInputElement>("li input")!.click(),
  );
  submit = () => {
    page = { ...active, comments: [{ ...comment, retention: "relay" }] };
  };
  await click("Relay both");
  expect(snapshot).toHaveBeenCalledOnce();
  expect(host.textContent).toContain(i18n.t("discussion.failed"));
  expect(button("Stop relaying").disabled).toBe(false);
  expect(actions).toHaveLength(1);
});

it.each(["saved", "lost"])(
  "ignores a late %s paired receipt after leaving the post",
  async (outcome) => {
    const snapshot = vi.fn(async () => {});
    let finish!: () => void;
    vi.spyOn(api, "actOnDiscussion").mockImplementationOnce(
      () =>
        new Promise((resolve, reject) => {
          finish = () => {
            if (outcome === "saved") resolve({ status: "saved", id: null });
            else reject(Error("lost receipt"));
          };
        }),
    );
    await open(post, snapshot);
    await click("Relay comment");
    await act(async () =>
      host.querySelector<HTMLInputElement>("li input")!.click(),
    );
    await click("Relay both");
    expect(button("Relay both").disabled).toBe(true);
    await act(async () => root.render(null));
    const calls = vi.mocked(invoke).mock.calls.length;
    await act(async () => finish());
    expect(invoke).toHaveBeenCalledTimes(calls);
    expect(snapshot).not.toHaveBeenCalled();
  },
);

it("requests only one explicit receive turn and never enables sharing or auto-pages", async () => {
  page = {
    ...active,
    automatic: false,
    choices: { participate: false, advertise: false },
  };
  await open();
  expect(actions).toEqual([]);
  await click("Fetch comments");
  expect(actions).toEqual([{ kind: "pull", after: 0, device: "provider" }]);
  await click("Fetch more");
  expect(actions[1]).toEqual({ kind: "pull", after: 3, device: "provider" });
  expect(button("Fetch more").disabled).toBe(false);
  expect(actions).toHaveLength(2);
});

it("shows old comments as local read-only history", async () => {
  page = { ...active, grant: null };
  await open();
  expect(host.textContent).toContain(comment.text);
  expect(host.querySelector("button,textarea,input")).toBeNull();
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("keeps an exact reply intent through a lost receipt, enforces the byte limit and clears only after commit", async () => {
  await open();
  expect(host.textContent).toContain(comment.text);
  expect(host.querySelector("li b")).toBeNull();
  expect(host.textContent).not.toContain("Delete comment");
  await click("Reply");
  expect(document.activeElement).toBe(input());
  await type("🍀".repeat(1025));
  expect(button("Send").disabled).toBe(true);
  const reply = "🍀".repeat(1024);
  await type(reply);
  submit = () => {
    throw Error("lost");
  };
  await click("Send");
  expect(input().value).toBe(reply);
  submit = () => {};
  await click("Save privately");
  await click("Send");
  expect(actions[0]).toEqual({
    kind: "comment",
    text: reply,
    reply_to: comment.id,
    intent: expect.any(String),
  });
  expect(actions[2]).toEqual(actions[0]);
  expect(input().value).toBe("");
});

it("keeps a reply independent of late or deleted parents and requires owner confirmation to delete", async () => {
  const own = {
    ...comment,
    id: "mine",
    actor: "me",
    mine: true,
    text: "surviving reply",
    reply_to: comment.id,
  };
  page = { ...active, comments: [own] };
  await open();
  const quote = () => host.querySelector("blockquote")!.textContent;
  expect(quote()).toBe(i18n.t("discussion.missing"));
  page = {
    ...active,
    comments: [
      {
        ...own,
        parent: {
          actor: "carol",
          deleted: false,
          excerpt: "parent-only phrase",
        },
      },
    ],
  };
  await refresh();
  expect(quote()).toContain("parent-only phrase");
  page = {
    ...active,
    comments: [
      { ...own, parent: { actor: "carol", deleted: true, excerpt: null } },
    ],
  };
  await refresh();
  expect(host.textContent).not.toContain("parent-only phrase");
  expect(quote()).toBe(i18n.t("discussion.deleted"));
  expect(host.textContent).toContain("surviving reply");
  await click("Delete comment");
  expect(actions).toHaveLength(0);
  submit = () => {
    page = { ...active, comments: [{ ...own, deleted: true, text: null }] };
  };
  await click("Delete comment");
  expect(actions).toEqual([
    { kind: "delete", target: "mine", intent: expect.any(String) },
  ]);
  expect(host.textContent).not.toContain("surviving reply");
});

it("keeps a failed deletion cancellable without submitting it again", async () => {
  page = { ...active, comments: [{ ...comment, mine: true }] };
  await open();
  submit = () => {
    throw Error("write failed");
  };
  await click("Delete comment");
  await click("Delete comment");
  expect(host.textContent).toContain(i18n.t("discussion.failed"));
  await click("Cancel");
  expect(host.textContent).not.toContain(i18n.t("discussion.confirm"));
  expect(host.textContent).toContain(comment.text);
  expect(actions).toHaveLength(1);
});

it("can advance past a hidden page and never redirects a draft when its parent disappears", async () => {
  read = async (after) =>
    after ? active : { ...active, comments: [], next: "cursor" };
  await open();
  await click("Next page");
  expect(host.textContent).toContain(comment.text);
  await click("Reply");
  await type("unsent");
  await click("First page");
  expect(input().value).toBe("unsent");
  expect(button("Send").disabled).toBe(true);
  await click("Cancel reply");
  expect(button("Send").disabled).toBe(false);
});

it("clears blocked content immediately and coalesces events during a read racing withdrawal", async () => {
  await open();
  let finish!: (view: DiscussionState) => void;
  read = () =>
    new Promise((resolve) => {
      finish = resolve;
    });
  await refresh();
  await act(async () => {
    api.invalidateDiscussion(true);
    for (let i = 0; i < 8; i++) api.invalidateDiscussion();
  });
  expect(host.textContent).not.toContain(comment.text);
  expect(invoke).toHaveBeenCalledTimes(2);
  read = async () => ({ status: "closed" });
  await act(async () => finish(active));
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(host.textContent).toContain(i18n.t("discussion.closed"));
  expect(host.textContent).not.toContain(comment.text);
  expect(host.querySelector("button")).toBeNull();
  expect(actions).toEqual([]);
});

it("discards a read completed while hidden and refreshes once on return", async () => {
  let finish!: (view: DiscussionState) => void;
  read = () =>
    new Promise((resolve) => {
      finish = resolve;
    });
  await open();
  const visibility = vi.spyOn(document, "visibilityState", "get");
  try {
    visibility.mockReturnValue("hidden");
    await act(async () => finish(active));
    expect(host.textContent).not.toContain(comment.text);
    expect(invoke).toHaveBeenCalledTimes(1);
    read = async () => ({ status: "closed" });
    visibility.mockReturnValue("visible");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(invoke).toHaveBeenCalledTimes(2);
    expect(host.textContent).toContain(i18n.t("discussion.closed"));
    expect(actions).toHaveLength(0);
  } finally {
    visibility.mockRestore();
  }
});

it("keeps the failed page cursor and a single native read through a timeout and retry", async () => {
  vi.useFakeTimers();
  let release!: (value: DiscussionState) => void;
  const positions: (string | null)[] = [];
  read = async (after) => {
    positions.push(after);
    if (!after) return { ...active, next: "later" };
    if (positions.length === 2)
      return new Promise((resolve) => {
        release = resolve;
      });
    return { status: "conflict" };
  };
  try {
    await open();
    await click("Next page");
    await act(async () => vi.advanceTimersByTimeAsync(10010));
    await click(i18n.t("common.retry"));
    expect(positions).toEqual([null, "later"]);
    await act(async () => release(active));
    expect(positions).toEqual([null, "later", "later"]);
    expect(host.textContent).toContain(i18n.t("discussion.conflict"));
    expect(host.textContent).not.toContain(comment.text);
  } finally {
    vi.useRealTimers();
  }
});

it("keeps unsent text on storage failure and queues sync only when sharing is enabled", async () => {
  await open();
  await type("pending comment");
  submit = () => {
    throw { kind: "storage-full", message: "storage limit" };
  };
  await click("Send");
  expect(input().value).toBe("pending comment");
  expect(host.textContent).toContain(i18n.t("discussion.capacity"));
  expect(host.textContent).not.toContain(i18n.t("discussion.sync"));
  submit = () => {};
  await act(async () =>
    root.render(
      createElement(DiscussionPanel, {
        api,
        post,
        current: () => true,
        sharing: "lan",
        disabled: false,
      }),
    ),
  );
  await click(i18n.t("discussion.sync"));
  expect(actions[1]).toEqual({ kind: "refresh" });
  expect(host.textContent).toContain(i18n.t("discussion.queued"));
});

it("lets a reader decline the post after a failed preview and never silently converts a pair", async () => {
  const preview = vi
    .spyOn(api, "reviewRelayPost")
    .mockRejectedValue(Error("evicted"));
  await open();
  expect(preview).not.toHaveBeenCalled();
  await click("Relay comment");
  expect(host.textContent).toContain(i18n.t("discussion.postUnavailable"));
  expect(host.querySelector("li input")).toBeNull();
  await click("Cancel");
  expect(actions).toHaveLength(0);
  await click("Relay comment");
  await click("Relay comment only");
  expect(actions[0]).toMatchObject({ kind: "retain", also_post: null });
});

it("ignores a late review after a privacy change and retires the reader on close", async () => {
  let complete!: (value: { status: "reviewed"; bytes: number }) => void;
  vi.spyOn(api, "reviewRelayPost").mockImplementation(
    () =>
      new Promise((resolve) => {
        complete = resolve;
      }),
  );
  await open();
  await click("Relay comment");
  page = { status: "closed" };
  await act(async () => api.invalidateDiscussion(true));
  await act(async () => complete({ status: "reviewed", bytes: 123 }));
  expect(host.textContent).not.toContain(comment.text);
  expect(host.querySelector("li input")).toBeNull();
  await act(async () => root.render(null));
  const n = vi.mocked(invoke).mock.calls.length;
  await refresh();
  expect(invoke).toHaveBeenCalledTimes(n);
  expect(actions).toHaveLength(0);
});

it("retries local management reads and refreshes the page after failed cache cleanup", async () => {
  const list = vi
    .spyOn(api, "relayPage")
    .mockRejectedValueOnce(Error("busy"))
    .mockResolvedValue({
      status: "page",
      generation: "42",
      entries: [],
      more: false,
    });
  vi.spyOn(api, "trimComments").mockRejectedValue(Error("locked"));
  await act(async () =>
    root.render(
      createElement(RelayManager, {
        api,
        current: () => true,
        disabled: false,
        sharingOff: true,
      }),
    ),
  );
  await click(i18n.t("discussion.manage"));
  expect(host.textContent).toContain(i18n.t("common.loadFailed"));
  await click(i18n.t("common.retry"));
  expect(host.textContent).toContain(i18n.t("discussion.none"));
  await click(i18n.t("discussion.trim"));
  expect(list.mock.calls).toEqual(Array(3).fill([false, null]));
  expect(host.textContent).toContain(i18n.t("discussion.failed"));
  expect(button(i18n.t("discussion.trim")).disabled).toBe(false);
});

it("manages local pins without a post or a peer, clears previews on blocking and stops choices independently", async () => {
  const pin = {
    grant: active.grant,
    target: comment.id,
    relay: true,
    removed: false,
    paused: false,
    preview: "private preview",
    participate: false,
    advertise: false,
  };
  let blocked = false;
  const calls: unknown[] = [];
  vi.mocked(invoke).mockImplementation(async (cmd, args) => {
    expect(cmd).toBe("nearby_relays");
    expect(args).toMatchObject({ owner: "owner", view: "view" });
    const { action } = args as {
      action: { kind: string; controls?: boolean; after?: unknown };
    };
    calls.push(action);
    if (action.kind === "trim") return { status: "trimmed", removed: 32 };
    if (action.kind === "stop") return { status: "saved" };
    const entry = action.controls
      ? {
          ...pin,
          target: null,
          relay: false,
          participate: true,
          advertise: true,
          preview: null,
        }
      : blocked
        ? { ...pin, preview: null, paused: true }
        : pin;
    return {
      status: "page",
      generation: "9007199254740999",
      entries: action.after ? [] : [entry],
      more: !action.controls && !action.after,
    };
  });
  await act(async () =>
    root.render(
      createElement(RelayManager, {
        api,
        current: () => true,
        disabled: false,
        sharingOff: true,
      }),
    ),
  );
  expect(invoke).not.toHaveBeenCalled();
  await click(i18n.t("discussion.manage"));
  expect(host.textContent).toContain("private preview");
  await click("Next page");
  expect(calls[1]).toEqual({
    kind: "list",
    controls: false,
    after: [active.grant, comment.id],
  });
  await click("First page");
  blocked = true;
  await act(async () => api.invalidateDiscussion(true));
  expect(host.textContent).not.toContain("private preview");
  expect(host.textContent).toContain(i18n.t("discussion.hidden"));
  await click("Stop relaying");
  const stop = {
    kind: "stop",
    grant: active.grant,
    target: comment.id,
    generation: "9007199254740999",
    forget: false,
  };
  expect(calls).toContainEqual(stop);
  await click(i18n.t("discussion.stopForget"));
  expect(calls).toContainEqual({ ...stop, forget: true });
  await click(i18n.t("discussion.permissions"));
  await click(i18n.t("discussion.revoke"));
  expect(calls).toContainEqual({ ...stop, target: null });
  await click(i18n.t("discussion.trim"));
  expect(calls).toContainEqual({ kind: "trim" });
  expect(host.textContent).toContain(
    i18n.t("discussion.trimmed", { total: 32 }),
  );
  await click(i18n.t("discussion.manage"));
  const n = calls.length;
  await refresh();
  expect(calls).toHaveLength(n);
});

it("keeps paired consent keyboard reachable and separate from disclosure and participation", async () => {
  await open();
  await click("Relay comment");
  const check = host.querySelector<HTMLInputElement>("li input")!;
  expect(document.activeElement?.textContent).toBe(
    i18n.t("discussion.relayHint"),
  );
  check.focus();
  expect(document.activeElement).toBe(check);
  expect(check.closest("label")?.textContent).toContain(
    i18n.t("discussion.grantHint"),
  );
  await act(async () => check.click());
  expect(button("Relay both").disabled).toBe(false);
  expect(actions).toHaveLength(0);
  await click("Cancel");
  expect(document.activeElement).toBe(button("Relay comment"));
  expect(actions).toHaveLength(0);
});

it("chooses a different supplier by keyboard and pointer without fetching until requested", async () => {
  await act(async () =>
    root.render(
      createElement(DiscussionPanel, {
        api,
        post,
        current: () => true,
        peers: ["provider", "carrier"],
        sharing: "off",
        disabled: false,
      }),
    ),
  );
  const field = host.querySelector<HTMLSelectElement>("select")!;
  field.focus();
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "ArrowUp",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  const items = document.querySelectorAll<HTMLElement>(
    '[role="menuitemradio"]',
  );
  expect(items).toHaveLength(2);
  await act(async () => items[1].click());
  expect(field.value).toBe("carrier");
  expect(actions).toEqual([]);
  await click("Fetch comments");
  expect(actions).toEqual([{ kind: "pull", device: "carrier", after: 0 }]);
});
