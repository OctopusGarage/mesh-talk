// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, vi, it, expect } from "vitest";
import i18n from "@/lib/i18n";
import { chat, type RecallPolicy } from "@/lib/api/chat";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import { RecallMode } from "./RecallMode";
const scope = {
  owner: "a",
  expectedAccount: "account",
  convId: "b",
  isChannel: false,
};
const policy: RecallPolicy = {
  enabled: false,
  loading: false,
  pending: false,
  incoming: false,
  can_manage: true,
  revision: "v1",
};
let root: Root;
let host: HTMLDivElement;
const select = (id: string) =>
  document.querySelector<HTMLButtonElement>(
    `[data-testid="recall-mode-${id}"]`,
  );
const close = vi.fn();
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  await i18n.changeLanguage("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.spyOn(chat, "changeRecallPolicy").mockResolvedValue();
  vi.spyOn(chat, "recallPolicy").mockResolvedValue(policy);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  close.mockClear();
});
async function render(isChannel = false, open = true) {
  await act(async () =>
    root.render(
      createElement(RecallMode, {
        ...scope,
        isChannel,
        open,
        onOpenChange: close,
      }),
    ),
  );
}
it("requires a specific incoming offer before accepting and retains the warning outside the dialog", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, pending: true, incoming: true })
    .mockResolvedValue({ ...policy, enabled: true });
  await render();
  expect(select("request")).toBeNull();
  expect(select("decline")).toBeTruthy();
  await act(async () => select("accept")!.click());
  expect(chat.changeRecallPolicy).toHaveBeenCalledWith(scope, "accept", "v1");
  expect(close).toHaveBeenCalledWith(false);
  await render(false, false);
  expect(select("banner")!.textContent).toContain("Either person");
  expect(select("banner")!.querySelector("button")).toBeNull();
});
it("keeps members informed without granting them owner actions", async () => {
  vi.mocked(chat.recallPolicy).mockResolvedValue({
    ...policy,
    enabled: true,
    can_manage: false,
  });
  await render(true);
  expect(select("banner")!.textContent).toContain("Members");
  expect(select("stop")).toBeNull();
  expect(select("enable")).toBeNull();
  expect(select("request")).toBeNull();
});
it("ignores other owners and keeps the warning through a failed refresh", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, enabled: true })
    .mockRejectedValueOnce(new Error());
  await render();
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: "other" }),
  );
  expect(chat.recallPolicy).toHaveBeenCalledTimes(1);
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner }),
  );
  expect(select("banner")!.textContent).toContain("Either person");
  expect(select("stop")).toBeNull();
});
it.each([
  ["request", false, false],
  ["cancel", false, true],
  ["enable", true, false],
  ["stop", true, false],
] as const)(
  "submits %s against the displayed revision",
  async (action, isChannel, pending) => {
    vi.mocked(chat.recallPolicy).mockResolvedValue({
      ...policy,
      pending,
      enabled: action === "stop",
    });
    await render(isChannel);
    await act(async () => select(action)!.click());
    expect(chat.changeRecallPolicy).toHaveBeenCalledWith(
      { ...scope, isChannel },
      action,
      "v1",
    );
  },
);
it("finishes a bounded projection and shows the recorded changes only in details", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, loading: true })
    .mockResolvedValue({
      ...policy,
      changes: [
        [1000, false],
        [500, true],
      ],
    });
  await render(true);
  expect(chat.recallPolicy).toHaveBeenCalledTimes(2);
  expect(document.querySelectorAll("time")).toHaveLength(2);
  expect(select("banner")).toBeNull();
});
