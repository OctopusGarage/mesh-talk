// @vitest-environment jsdom
import { act, createElement as h } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { ReactionSummaryDialog } from "./ReactionSummaryDialog";
import { useChat } from "@/store/chat";
const api = vi.hoisted(() => ({
  read: vi.fn(),
  toggle: vi.fn(),
  close: vi.fn(),
}));
vi.mock("@/store/ownership", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/store/ownership")>()),
  captureChatOwner: () => ({ owner: "local", current: () => true }),
}));
vi.mock("@/store/conversationReactions", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/store/conversationReactions")>()),
  readReactionPage: api.read,
}));
vi.mock("./useGroupControlOperation", () => ({
  useGroupControlOperation: () => ({
    busy: false,
    run: async (action: () => Promise<unknown>, refresh: () => void) => {
      await action();
      refresh();
    },
  }),
}));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));
const initial = useChat.getState();
let root: ReturnType<typeof createRoot>;
const host = document.createElement("div");
const row = { target: "a", emoji: "😀", count: 3, from_me: true };
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  root = createRoot(host);
  api.read.mockReset().mockResolvedValue({
    items: [row, { ...row, target: "b", emoji: "🦊" }],
    next: "next",
  });
  api.close.mockClear();
  api.toggle.mockReset();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  useChat.setState(initial);
  vi.unstubAllGlobals();
});
async function render(
  kind: "account" | "channel" = "account",
  readOnly = false,
) {
  const conversation = { kind, id: "p", name: "Peer" };
  useChat.setState({ active: conversation, toggleReaction: api.toggle });
  await act(async () =>
    root.render(
      h(ReactionSummaryDialog, {
        conversation,
        target: "a",
        readOnly,
        projection: [],
        close: api.close,
      }),
    ),
  );
}
function button(text: string) {
  const el = Array.from(document.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(text),
  );
  if (!el) throw Error(text);
  return el;
}
async function click(text: string) {
  await act(async () => button(text).click());
}
it("retries a failed page, filters unrelated targets and replaces rows during pagination", async () => {
  api.read.mockRejectedValueOnce(new Error("offline"));
  await render("account", true);
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "offline",
  );
  await click("message.retry");
  expect(button("😀").disabled).toBe(true);
  expect(document.body.textContent).not.toContain("🦊");
  api.read.mockResolvedValueOnce({ items: [], next: null });
  await click("message.reactionsNext");
  expect(api.read.mock.calls[2][3]).toBe("next");
  expect(document.body.textContent).toContain("message.reactionsEmpty");
  await click("message.reactionsStart");
  expect(api.read.mock.calls[3][3]).toBeNull();
  expect(button("😀").ariaPressed).toBe("true");
});
it.each(["account", "channel"] as const)(
  "shows toggle failures, reloads a successful %s reaction and refuses a stale target",
  async (kind) => {
    await render(kind);
    api.toggle.mockResolvedValueOnce("denied");
    await click("😀");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "denied",
    );
    expect(api.read).toHaveBeenCalledOnce();
    await click("😀");
    expect(api.toggle).toHaveBeenCalledWith("a", "😀", true);
    expect(api.read).toHaveBeenCalledTimes(2);
    act(() => useChat.setState({ active: null }));
    await click("😀");
    expect(api.close).toHaveBeenCalledOnce();
    expect(api.toggle).toHaveBeenCalledTimes(2);
  },
);
