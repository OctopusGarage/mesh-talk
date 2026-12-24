// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChat } from "@/store/chat";
import { usePrivacy } from "@/store/privacy";
import { useAuth } from "@/store/auth";
import type { PeerInfo } from "@/lib/types";
import { ChatApp } from "./ChatApp";

const mocks = vi.hoisted(() => ({
  shell: vi.fn(),
  invoke: vi.fn(),
  language: "en",
}));
// The idle shell never opens Help. Avoid loading the workspace manifest in jsdom.
vi.mock("@/features/help/metadata", () => ({ HELP_VERSION: "test" }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: mocks.invoke }));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { resolvedLanguage: mocks.language },
  }),
}));
vi.mock("./Sidebar", () => ({
  Sidebar: ({ onForum }: { onForum: () => void }) => {
    mocks.shell();
    return createElement(
      "button",
      { "data-forum-shortcut": "", onClick: onForum },
      "Forum",
    );
  },
}));
vi.mock("./nearby/NearbyDialog", () => ({
  ForumPage: ({
    parked,
    setParked,
    onClose,
  }: import("./nearby/NearbyDialog").ForumPageProps) =>
    createElement(
      "button",
      {
        "data-page": "",
        onClick: () => {
          setParked({
            title: "Private draft",
            id: "draft",
            text: "text",
            images: [],
            markdown: true,
            revision: 0,
          });
          onClose();
        },
      },
      parked?.title ?? "Empty",
    ),
}));
vi.mock("./ConversationView", () => ({ ConversationView: () => null }));
vi.mock("./DirectTransfer", () => ({ DirectTransfers: () => null }));
vi.mock("./CallDialog", () => ({ CallDialog: () => null }));
vi.mock("./AccountProtectionNotice", () => ({
  AccountProtectionNotice: () => null,
}));
vi.mock("./DeliveryRecoveryProvider", () => ({
  DeliveryRecoveryProvider: ({ children }: { children: ReactNode }) => children,
}));
vi.mock(import("@/lib/motion"), async (original) => ({
  ...(await original()),
  useMotionOK: () => false,
}));

let root: Root;
let host: HTMLDivElement;
function peer(id: string, account = "account-a"): PeerInfo {
  return {
    user_id: id,
    account_id: account,
    name: "Fixture",
    addr: "127.0.0.1:1",
    post_office: false,
  };
}
function contexts() {
  return mocks.invoke.mock.calls
    .filter(([command]) => command === "set_notification_context")
    .map(([, args]) => args);
}
async function mount() {
  await act(async () => root.render(createElement(ChatApp)));
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.invoke.mockReset().mockResolvedValue(undefined);
  mocks.shell.mockClear();
  mocks.language = "en";
  useAuth.setState({ user: null, generation: 1 });
  useChat.setState({
    ready: false,
    error: null,
    active: { kind: "channel", id: "channel-a", name: "Channel A" },
    peers: [peer("device-a")],
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});

it("reads call preferences for the ready runtime after a cold login", async () => {
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  await mount();
  mocks.invoke.mockClear();
  await act(async () =>
    useChat.setState({
      ready: true,
      runEpoch: useChat.getState().runEpoch + 1,
    }),
  );
  expect(
    mocks.invoke.mock.calls.filter(([cmd]) => cmd === "get_app_settings"),
  ).toHaveLength(1);
});

it("keeps the channel context and shell quiet through heartbeat and identical selection replacements", async () => {
  await mount();
  const calls = contexts().length;
  const renders = mocks.shell.mock.calls.length;
  for (let tick = 0; tick < 3; tick++) {
    await act(async () =>
      useChat.setState({
        peers: [{ ...peer("device-a"), name: `Lease ${tick}` }],
        active: { kind: "channel", id: "channel-a", name: "Channel A" },
      }),
    );
  }
  expect(contexts()).toHaveLength(calls);
  expect(mocks.shell).toHaveBeenCalledTimes(renders);
});

it("ignores account peer order, names and unrelated devices but publishes matching membership changes", async () => {
  useChat.setState({
    active: { kind: "account", id: "account-a", name: "Account A" },
    peers: [peer("device-b"), peer("device-a")],
  });
  await mount();
  const calls = contexts().length;
  const renders = mocks.shell.mock.calls.length;
  await act(async () =>
    useChat.setState({
      active: { kind: "account", id: "account-a", name: "Account A" },
      peers: [
        { ...peer("device-a"), name: "Renamed" },
        peer("device-z", "other"),
        peer("device-b"),
      ],
    }),
  );
  expect(contexts()).toHaveLength(calls);
  expect(mocks.shell).toHaveBeenCalledTimes(renders);
  await act(async () =>
    useChat.setState({ peers: [peer("device-c"), peer("device-a")] }),
  );
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activePeerDevices: ["device-a", "device-c"],
    activeChannel: null,
  });
  expect(contexts()).toHaveLength(calls + 2);
  await act(async () => useChat.setState({ peers: [] }));
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activePeerDevices: [],
    activeChannel: null,
  });
  expect(contexts()).toHaveLength(calls + 4);
});

it("does not rescan unrelated devices on chat store updates", async () => {
  let reads = 0;
  const unrelated = {
    ...peer("other"),
    get account_id() {
      reads++;
      return "unrelated";
    },
  };
  useChat.setState({
    active: { kind: "account", id: "account-a", name: "Account A" },
    peers: [unrelated, peer("device-a")],
  });
  await mount();
  const initialReads = reads;
  await act(async () => useChat.setState({ expiryNow: Date.now() }));
  expect(reads).toBe(initialReads);
});

it("publishes conversation changes and clears on generation replacement and unmount with increasing revisions", async () => {
  await mount();
  await act(async () =>
    useChat.setState({
      active: { kind: "channel", id: "channel-b", name: "Channel B" },
    }),
  );
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activePeerDevices: [],
    activeChannel: "channel-b",
  });
  const calls = contexts().length;
  await act(async () => useAuth.setState({ generation: 2 }));
  expect(contexts().slice(-2)).toMatchObject([
    { activePeerDevices: [], activeChannel: null },
    { activePeerDevices: [], activeChannel: "channel-b" },
  ]);
  expect(contexts()).toHaveLength(calls + 2);
  await act(async () => root.unmount());
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activePeerDevices: [],
    activeChannel: null,
  });
  const revisions = contexts().map((context) => context.revision as number);
  expect(
    revisions.every(
      (revision, index) => index === 0 || revision > revisions[index - 1],
    ),
  ).toBe(true);
});

it("publishes language changes without requiring a conversation change", async () => {
  await mount();
  expect(contexts()[contexts().length - 1]).toMatchObject({
    language: "en",
    activeChannel: "channel-a",
  });
  mocks.language = "zh-Hans";
  await mount();
  expect(contexts()[contexts().length - 1]).toMatchObject({
    language: "zh-Hans",
    activeChannel: "channel-a",
  });
});

it("surfaces a native visibility read failure for the signed-in user", async () => {
  mocks.invoke.mockImplementation(async (command) => {
    if (command === "load_hidden_messages")
      throw new Error("Unreadable visibility profile");
    return [];
  });
  useAuth.setState({
    user: { id: "alice" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
  });
  await mount();
  expect(useChat.getState().error).toBe("Unreadable visibility profile");
  expect(mocks.invoke).toHaveBeenCalledWith("load_hidden_messages", {
    owner: "alice",
    legacy: null,
  });
});

it("recovers a failed privacy read on focus and stops retrying after success", async () => {
  let reads = 0;
  mocks.invoke.mockImplementation(async (command) => {
    if (command !== "get_privacy") return [];
    if (++reads <= 2) throw new Error("Temporary privacy read failure");
    return {
      owner: "alice",
      version: 2,
      invisible: false,
      allowed_accounts: [],
      contacts_only: false,
      blocked_accounts: [],
    };
  });
  useAuth.setState({
    user: { id: "alice" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
  });
  useChat.setState({ ready: true });
  await mount();
  expect(usePrivacy.getState().error).toBe("load");
  // A settings read can start while the focus recovery callback is queued.
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
    await usePrivacy.getState().load("alice");
  });
  expect(reads).toBe(2);
  expect(usePrivacy.getState().error).toBe("load");
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(usePrivacy.getState().loaded).toBe(true);
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(reads).toBe(3);
});

it("restores chat focus and notification context while isolating forum drafts by runtime", async () => {
  // Both profiles have enabled Forum; a missing settings snapshot disables it.
  mocks.invoke.mockImplementation(async (cmd) =>
    cmd === "get_app_settings"
      ? { optional_features: { forum: true } }
      : undefined,
  );
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  useChat.setState({ ready: true });
  await mount();
  const shortcut = () =>
    host.querySelector<HTMLButtonElement>("[data-forum-shortcut]")!;
  const page = () => host.querySelector<HTMLButtonElement>("[data-page]")!;
  await act(async () => shortcut().click());
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activeChannel: null,
  });
  expect(shortcut()).toBeTruthy();
  await act(async () => page().click());
  expect(document.activeElement).toBe(shortcut());
  expect(contexts()[contexts().length - 1]).toMatchObject({
    activeChannel: "channel-a",
  });
  await act(async () => shortcut().click());
  expect(page().textContent).toBe("Private draft");
  await act(async () =>
    useAuth.setState({
      user: { id: "bob", username: "bob", display_name: "Bob" },
      generation: 2,
    }),
  );
  expect(page()).toBeNull();
  await act(async () => shortcut().click());
  expect(page().textContent).toBe("Empty");
});

it("measures the workspace beside the rail and retires focus mode across runtime replacement", async () => {
  const observations = new Map<Element, () => void>();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(private readonly measure: () => void) {}
      observe(target: Element) {
        observations.set(target, this.measure);
      }
      unobserve(target: Element) {
        observations.delete(target);
      }
      disconnect() {
        for (const [target, fn] of observations)
          if (fn === this.measure) observations.delete(target);
      }
    },
  );
  mocks.invoke.mockImplementation(async (cmd) =>
    cmd === "get_app_settings"
      ? { optional_features: { forum: true } }
      : undefined,
  );
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  useChat.setState({ ready: true });
  await mount();
  const shell = host.querySelector<HTMLElement>("[data-testid=chat-shell]")!;
  const rail = host.querySelector<HTMLElement>(".workspace-navigation")!;
  Object.defineProperty(shell, "clientWidth", { value: 900 });
  Object.defineProperty(rail, "offsetWidth", { value: 60 });
  await act(async () => observations.get(shell)!());
  const click = (selector: string) =>
    act(async () => host.querySelector<HTMLButtonElement>(selector)!.click());
  await click("[data-chat-pane] [data-forum-shortcut]");
  await click(".workspace-split-toggle");
  expect(host.querySelector("[role=separator]")).toBeTruthy();
  await click('[aria-label="workspace.focus"]');
  expect(host.querySelector("[role=separator]")).toBeNull();
  await act(async () =>
    useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 }),
  );
  expect(host.querySelector('[aria-label="workspace.focus"]')).toBeTruthy();
  expect(host.querySelector("[data-page]")).toBeNull();
});
it("retries draft reads and conflict writes through distinct recovery actions", async () => {
  const { useDrafts } = await import("@/store/drafts");
  const initial = useDrafts.getState();
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
  });
  const start = vi.fn(),
    flush = vi.fn();
  useDrafts.setState({ start, flush });
  try {
    await mount();
    start.mockClear();
    flush.mockClear();
    for (const error of ["load", "conflict"] as const) {
      await act(async () => useDrafts.setState({ error }));
      const retry = Array.from(host.querySelectorAll("button")).find(
        (b) =>
          b.textContent ===
          (error === "load" ? "drafts.retry" : "drafts.keepLocal"),
      )!;
      await act(async () => retry.click());
    }
    expect(start).toHaveBeenCalledWith(
      "alice",
      1,
      useChat.getState().myAccountId,
    );
    expect(flush).toHaveBeenCalledWith("keep-local");
  } finally {
    await act(async () => useDrafts.setState(initial, true));
  }
});
