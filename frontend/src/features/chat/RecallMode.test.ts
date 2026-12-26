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
it.each([false, true])(
  "keeps ordinary chat stable while recall checks recover (group=%s)",
  async (group) => {
    vi.mocked(chat.recallPolicy)
      .mockResolvedValueOnce({ ...policy, loading: true })
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce({ ...policy, enabled: true });
    await render(group, false);
    expect(select("banner")).toBeNull();
    expect(chat.recallPolicy).toHaveBeenCalledTimes(1);
    await act(async () =>
      notifySyncInvalidation({ kind: "state", owner: scope.owner }),
    );
    expect(select("banner")).toBeNull();
    await render(group);
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      i18n.t("recallMode.retryCheck"),
    );
    expect(select(group ? "enable" : "request")).toBeNull();
    const retry = Array.from(document.querySelectorAll("button")).find(
      (button) => button.textContent === i18n.t("common.retry"),
    );
    await act(async () => retry!.click());
    expect(select("banner")?.textContent).toContain(
      group ? "Members" : "Either person",
    );
    expect(chat.recallPolicy).toHaveBeenCalledTimes(3);
  },
);

it("continues an incomplete background projection once when the dialog opens", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, loading: true })
    .mockResolvedValueOnce({ ...policy, enabled: true });
  await render(false, false);
  expect(chat.recallPolicy).toHaveBeenCalledTimes(1);
  await render(false, true);
  expect(chat.recallPolicy).toHaveBeenCalledTimes(2);
  expect(select("banner")?.textContent).toContain("Either person");
});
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
it("shows the unverified state before the first read and gates invitation acceptance", async () => {
  let resolve!: (p: RecallPolicy) => void;
  const ready = vi.fn();
  vi.mocked(chat.recallPolicy).mockReturnValueOnce(
    new Promise((r) => (resolve = r)),
  );
  await act(async () =>
    root.render(
      createElement(RecallMode, {
        ...scope,
        isChannel: true,
        open: true,
        onOpenChange: close,
        onReadyChange: ready,
      }),
    ),
  );
  expect(document.body.textContent).not.toContain(
    "Standard recall lasts two minutes.",
  );
  expect(select("banner")?.textContent).toContain("Checking recall rules");
  expect(ready).toHaveBeenLastCalledWith(false);
  await act(async () =>
    resolve({ ...policy, enabled: true, can_manage: false }),
  );
  expect(ready).toHaveBeenLastCalledWith(true);
  expect(select("banner")?.textContent).toContain("Members");
});
it("blocks repeated submission until the rejected revision has been refreshed", async () => {
  let resolve!: (p: RecallPolicy) => void;
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, enabled: true })
    .mockReturnValue(new Promise((r) => (resolve = r)));
  vi.mocked(chat.changeRecallPolicy).mockRejectedValue(new Error("conflict"));
  await render();
  await act(async () => select("stop")!.click());
  expect(select("stop")!.disabled).toBe(true);
  await act(async () => select("stop")!.click());
  expect(chat.changeRecallPolicy).toHaveBeenCalledTimes(1);
  await act(async () => resolve({ ...policy, revision: "v2" }));
  expect(select("request")!.disabled).toBe(false);
});
it("does not leak late results into a different conversation", async () => {
  let resolve!: (p: RecallPolicy) => void;
  vi.mocked(chat.recallPolicy).mockReturnValueOnce(
    new Promise((r) => (resolve = r)),
  );
  await render();
  await act(async () =>
    root.render(
      createElement(RecallMode, {
        ...scope,
        convId: "other",
        key: "other",
        open: false,
        onOpenChange: close,
      }),
    ),
  );
  await act(async () => resolve({ ...policy, enabled: true }));
  expect(select("banner")).toBeNull();
});
it("keeps the existing warning during a bounded resync", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, enabled: true })
    .mockResolvedValue({ ...policy, loading: true });
  await render();
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner }),
  );
  expect(chat.recallPolicy).toHaveBeenCalledTimes(5);
  expect(select("banner")?.textContent).toContain("Either person");
  expect(select("stop")).toBeNull();
});
it("keeps an incoming request stable but suspends consent until verified", async () => {
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, pending: true, incoming: true })
    .mockResolvedValueOnce({ ...policy, loading: true });
  await render(false, false);
  const request = select("banner")?.textContent;
  expect(request).toContain(i18n.t("recallMode.incoming"));
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner }),
  );
  expect(select("banner")?.textContent).toContain(request);
  expect(select("banner")?.textContent).toContain(i18n.t("recallMode.syncing"));
  await render();
  expect(select("accept")).toBeNull();
  expect(select("decline")).toBeNull();
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner }),
  );
  expect(select("banner")).toBeNull();
  expect(select("request")).toBeTruthy();
});
it("waits for account confirmation instead of asking another device to accept again", async () => {
  vi.mocked(chat.recallPolicy).mockResolvedValue({
    ...policy,
    pending: true,
    incoming: true,
    confirming: true,
  });
  await render();
  expect(select("banner")?.textContent).toContain("both accounts");
  expect(select("accept")).toBeNull();
  expect(select("decline")).toBeTruthy();
});

it("keeps an enabled warning when a stale read resolves during invalidation", async () => {
  let stale!: (p: RecallPolicy) => void;
  let latest!: (p: RecallPolicy) => void;
  vi.mocked(chat.recallPolicy)
    .mockResolvedValueOnce({ ...policy, enabled: true })
    .mockReturnValueOnce(new Promise((r) => (stale = r)))
    .mockReturnValueOnce(new Promise((r) => (latest = r)));
  await render();
  const invalidate = () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner });
  await act(async () => invalidate());
  await act(async () => invalidate());
  expect(select("stop")!.disabled).toBe(true);
  await act(async () => select("stop")!.click());
  expect(chat.changeRecallPolicy).not.toHaveBeenCalled();
  await act(async () => stale(policy));
  expect(select("banner")?.textContent).toContain("Either person");
  expect(select("request")).toBeNull();
  await act(async () => latest({ ...policy, enabled: true, revision: "v3" }));
  expect(chat.recallPolicy).toHaveBeenCalledTimes(3);
  expect(select("banner")?.textContent).toContain("Either person");
});

it.each(["accepted", "rejected"] as const)(
  "ignores an old mutation %s after the dialog is replaced",
  async (outcome) => {
    let finish!: () => void;
    vi.mocked(chat.changeRecallPolicy).mockReturnValueOnce(
      new Promise<void>((resolve, reject) => {
        finish =
          outcome === "accepted"
            ? resolve
            : () => reject(new Error("stale mutation"));
      }),
    );
    await render();
    await act(async () => select("request")!.click());
    const dismiss = [...document.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("common.close"),
    );
    expect(dismiss?.disabled).toBe(true);
    await act(async () => dismiss!.click());
    expect(close).not.toHaveBeenCalled();
    await act(async () =>
      root.render(
        createElement(RecallMode, {
          ...scope,
          key: "new",
          convId: "new",
          open: true,
          onOpenChange: close,
        }),
      ),
    );
    await act(async () => finish());
    expect(close).not.toHaveBeenCalled();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(select("request")!.disabled).toBe(false);
    expect(chat.recallPolicy).toHaveBeenCalledTimes(2);
  },
);

it("keeps invitation acceptance blocked until a retry verifies the rules", async () => {
  const ready = vi.fn();
  vi.mocked(chat.recallPolicy)
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce({ ...policy, enabled: true, can_manage: false });
  await act(async () =>
    root.render(
      createElement(RecallMode, {
        ...scope,
        isChannel: true,
        open: true,
        onOpenChange: close,
        onReadyChange: ready,
      }),
    ),
  );
  expect(ready).not.toHaveBeenCalledWith(true);
  const retry = Array.from(document.querySelectorAll("button")).find(
    (button) => button.textContent === i18n.t("common.retry"),
  );
  await act(async () => retry!.click());
  expect(ready).toHaveBeenLastCalledWith(true);
  expect(select("banner")?.textContent).toContain("Members");
  expect(chat.recallPolicy).toHaveBeenCalledTimes(2);
});

it("retries a superseded read failure and uses only the peer's latest offer", async () => {
  let fail!: () => void;
  vi.mocked(chat.recallPolicy)
    .mockReturnValueOnce(
      new Promise<RecallPolicy>((_, reject) => {
        fail = () => reject(new Error("stale read"));
      }),
    )
    .mockResolvedValue({
      ...policy,
      pending: true,
      incoming: true,
      revision: "peer-offer",
    });
  await render();
  await act(async () =>
    notifySyncInvalidation({ kind: "state", owner: scope.owner }),
  );
  expect(chat.recallPolicy).toHaveBeenCalledTimes(1);
  await act(async () => fail());
  expect(chat.recallPolicy).toHaveBeenCalledTimes(2);
  expect(select("accept")!.disabled).toBe(false);
  await act(async () => select("accept")!.click());
  expect(chat.changeRecallPolicy).toHaveBeenCalledWith(
    scope,
    "accept",
    "peer-offer",
  );
});
