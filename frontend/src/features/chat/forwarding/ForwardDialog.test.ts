// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChannelInfo } from "@/lib/types";
import type { ForwardBatch, ForwardResult } from "@/lib/api/messageForwarding";

const fixture = vi.hoisted(() => ({
  revision: 1,
  accounts: [{ account_id: "bob", names: ["Bob"] }],
  channels: [] as ChannelInfo[],
  favorites: {},
  inspect: vi.fn(),
  list: vi.fn(),
  send: vi.fn(),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (state: typeof fixture) => unknown) => select(fixture),
  displayName: (_favorites: unknown, _id: string, name: string) => name,
}));
vi.mock("@/store/ownership", () => ({
  currentRuntimeAccountId: () => "owner",
  captureRuntimeOwner: () => {
    const revision = fixture.revision;
    return { owner: "owner", current: () => fixture.revision === revision };
  },
}));
vi.mock("@/lib/api/messageForwarding", () => ({
  messageForwarding: fixture,
}));
vi.mock("@/components/ui/dialog", () => ({
  Dialog: ({ children }: { children: React.ReactNode }) => children,
  DialogContent: ({ children }: { children: React.ReactNode }) =>
    createElement("div", { "data-testid": "forward-dialog" }, children),
  DialogHeader: ({ children }: { children: React.ReactNode }) => children,
  DialogTitle: ({ children }: { children: React.ReactNode }) => children,
  DialogDescription: ({ children }: { children: React.ReactNode }) => children,
}));
import { ForwardDialog } from "./ForwardDialog";

const source = {
  kind: "account" as const,
  target: "alice",
  message_ids: ["source"],
};
const request = {
  operation_id: "original-operation",
  source,
  destinations: [{ kind: "channel" as const, target: "group" }],
  mode: "individual" as const,
};
function batch(status: "pending" | "accepted" | "failed" = "pending") {
  return {
    request,
    result: {
      operation_id: request.operation_id,
      items: [
        {
          target: request.destinations[0],
          source_id: "source",
          message_id: status === "accepted" ? "public-event" : null,
          status,
          error: status === "failed" ? "Route unavailable" : null,
        },
      ],
    },
  };
}
let host: HTMLDivElement;
let root: Root;
let accepted: (result: ForwardResult) => void;
beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  vi.useFakeTimers();
  fixture.revision = 1;
  fixture.channels = [];
  fixture.accounts = [{ account_id: "bob", names: ["Bob"] }];
  fixture.inspect.mockReset().mockResolvedValue({
    messages: [{ id: "source", text: "Canonical preview" }],
  });
  fixture.list.mockReset().mockResolvedValue([]);
  fixture.send.mockReset().mockImplementation((_owner, sent) => ({
    operation_id: sent.operation_id,
    items: [{ ...batch().result.items[0], target: sent.destinations[0] }],
  }));
  accepted = vi.fn<(result: ForwardResult) => void>();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
});
async function render() {
  await act(async () =>
    root.render(
      createElement(ForwardDialog, {
        source,
        onClose: vi.fn(),
        onAccepted: accepted,
      }),
    ),
  );
}
async function click(label: string) {
  const button = [...host.querySelectorAll("button")].find((button) =>
    button.textContent?.includes(label),
  );
  expect(button, `button ${label} must be available`).toBeDefined();
  await act(async () => button!.click());
}
it.each([false, true])(
  "ends a stalled source inspection without enabling uninspected forwarding (resume=%s)",
  async (resume) => {
    let finish!: (value: { messages: { id: string; text: string }[] }) => void;
    const stalled = new Promise((resolve) => {
      finish = resolve;
    });
    if (resume) fixture.list.mockResolvedValue([batch()]);
    else fixture.inspect.mockReturnValueOnce(stalled);
    await render();
    if (resume) {
      fixture.inspect.mockReturnValueOnce(stalled);
      await click("Review 1");
    }
    try {
      await act(async () => vi.advanceTimersByTimeAsync(10_001));
      expect(host.querySelector('[role="alert"]')?.textContent ?? "").toMatch(
        /timed out/i,
      );
      expect(host.textContent).not.toContain("Loading");
      if (!resume) {
        await act(async () =>
          host
            .querySelector<HTMLInputElement>('input[type="checkbox"]')!
            .click(),
        );
        const send = [...host.querySelectorAll("button")].find((button) =>
          button.textContent?.includes("Confirm and send"),
        );
        expect(send?.disabled).toBe(true);
      }
      await act(async () =>
        finish({ messages: [{ id: "source", text: "Late private preview" }] }),
      );
      expect(host.textContent).not.toContain("Late private preview");
      expect(fixture.send).not.toHaveBeenCalled();
    } finally {
      await act(async () => finish({ messages: [] }));
    }
  },
);

it("allows a recipient to be deselected before confirmation", async () => {
  await render();
  const box = host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  await act(async () => box.click());
  expect(box.checked).toBe(true);
  await act(async () => box.click());
  expect(box.checked).toBe(false);
  expect(fixture.send).not.toHaveBeenCalled();
});

it("retries an unavailable unfinished list without submitting or losing the draft", async () => {
  fixture.list
    .mockRejectedValueOnce(new Error("list offline"))
    .mockResolvedValue([batch("failed")]);
  await render();
  expect(host.textContent).toContain("list offline");
  await click("Retry");
  expect(fixture.list).toHaveBeenCalledTimes(2);
  expect(host.textContent).not.toContain("list offline");
  expect(fixture.send).not.toHaveBeenCalled();
  expect(document.activeElement?.tagName).toBe("INPUT");
});
it("blocks forwarding when a selected contact disappears and allows explicit removal", async () => {
  await render();
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  fixture.accounts = [];
  await render();
  expect(host.textContent).toContain("Remove unavailable recipients");
  await click("Confirm and send");
  expect(fixture.send).not.toHaveBeenCalled();
  await click("Remove");
  expect(host.textContent).not.toContain("Remove unavailable recipients");
});
it("shows observed commitment while the original send call remains outstanding", async () => {
  let finish!: (result: ForwardResult) => void;
  fixture.send.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await render();
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await click("Confirm and send");
  const sent = fixture.send.mock.calls[0][1];
  const committed = batch("accepted");
  committed.request = sent;
  committed.result.operation_id = sent.operation_id;
  committed.result.items[0].target = sent.destinations[0];
  try {
    fixture.list.mockResolvedValue([committed]);
    await act(async () => vi.advanceTimersByTimeAsync(2000));
    expect(host.textContent).toContain("Accepted for delivery");
    expect(host.textContent).not.toContain("Preparing and accepting messages");
    expect(fixture.send).toHaveBeenCalledOnce();
    expect(accepted).toHaveBeenCalledWith(committed.result);
  } finally {
    await act(async () => finish(committed.result));
  }
});

it.each(["member", "owner"] as const)(
  "offers a certified reference-only %s target while excluding inactive account roles",
  async (role) => {
    fixture.channels = [role, "unknown", "invited", "left", "dissolved"].map(
      (value) => ({
        channel_id: value,
        name: `Group ${value}`,
        owner: "sibling",
        member_count: 1,
        shared_reference: true,
        account_access: {
          account_id: "self",
          role: value,
          execution: { kind: "waiting_for_device" },
        },
      }),
    ) as ChannelInfo[];
    await render();
    expect(host.textContent).toContain(`Group ${role}`);
    for (const unavailable of ["unknown", "invited", "left", "dissolved"])
      expect(host.textContent).not.toContain(`Group ${unavailable}`);
  },
);

it("retains pending status and observes its exact batch without another submission", async () => {
  await render();
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await click("Confirm and send");
  expect(host.textContent).toContain("Waiting for a linked device");
  expect(host.textContent).toContain("1 pending");
  const sent = fixture.send.mock.calls[0][1];
  const committed = batch("accepted");
  committed.request = sent;
  committed.result.operation_id = sent.operation_id;
  committed.result.items[0].target = sent.destinations[0];
  fixture.list.mockResolvedValue([batch("accepted")]);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).not.toContain("Accepted for delivery");
  fixture.list.mockResolvedValue([committed]);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).toContain("Accepted for delivery");
  expect(fixture.send).toHaveBeenCalledTimes(1);
  expect(accepted).toHaveBeenLastCalledWith(committed.result);
});

it("does not present zero totals while the outcome is unknown", async () => {
  fixture.list.mockResolvedValue([]);
  fixture.send.mockRejectedValueOnce(new Error("No response"));
  await render();
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await click("Confirm and send");
  expect(host.textContent).toContain("Forwarding status unconfirmed.");
  expect(host.textContent).not.toContain("0 accepted");
});
it("observes an admitted batch after its send response is lost without submitting or inspecting again", async () => {
  await render();
  let retained = batch();
  fixture.send.mockImplementationOnce(async (_owner, sent) => {
    retained = batch();
    retained.request = sent;
    retained.result.operation_id = sent.operation_id;
    retained.result.items[0].target = sent.destinations[0];
    fixture.list.mockResolvedValue([retained]);
    throw new Error("Response lost after admission");
  });
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await click("Confirm and send");
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).toContain("Waiting for a linked device");
  expect(host.textContent).not.toContain("Forwarding status unconfirmed.");
  const committed = {
    ...retained,
    result: {
      ...retained.result,
      items: retained.result.items.map((item) => ({
        ...item,
        status: "accepted" as const,
        message_id: "public-event",
      })),
    },
  };
  fixture.list.mockResolvedValue([committed]);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).toContain("Accepted for delivery");
  expect(fixture.send).toHaveBeenCalledTimes(1);
  expect(fixture.inspect).toHaveBeenCalledTimes(1);
  expect(accepted).toHaveBeenLastCalledWith(committed.result);
});

it("reopens pending work and observes completion even after source inspection fails", async () => {
  fixture.inspect.mockRejectedValue(new Error("Source was recalled"));
  fixture.list.mockResolvedValue([batch()]);
  await render();
  await click("Review 1");
  expect(host.textContent).toContain("Waiting for a linked device");
  fixture.list.mockResolvedValue([batch("accepted")]);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).toContain("Accepted for delivery");
  expect(fixture.send).not.toHaveBeenCalled();
});

it("keeps recipients while retrying the original preview without sending", async () => {
  fixture.inspect.mockRejectedValueOnce(new Error("offline"));
  await render();
  const target = host.querySelector<HTMLInputElement>(
    'input[type="checkbox"]',
  )!;
  await act(async () => target.click());
  await click("Retry");
  expect(target.checked).toBe(true);
  expect(host.textContent).toContain("Canonical preview");
  expect(fixture.send).not.toHaveBeenCalled();
});
it("distinguishes same-name recipients in both the list and the confirmation", async () => {
  fixture.accounts.push({ account_id: "another-account", names: ["Bob"] });
  await render();
  const rows = [
    ...host.querySelectorAll<HTMLInputElement>('input[type="checkbox"]'),
  ];
  expect(rows[0].closest("label")?.textContent).toContain("Bob · bob");
  expect(rows[1].closest("label")?.textContent).toContain(
    "Bob · another-account",
  );
  await act(async () => rows[1].click());
  expect(host.querySelector('[role="status"]')?.textContent).toContain(
    "Bob · another-account",
  );
});
it("reconciles a failed-only retry after losing its reply", async () => {
  fixture.list.mockResolvedValue([batch("failed")]);
  fixture.send.mockImplementationOnce(async () => {
    fixture.list.mockResolvedValue([batch("accepted")]);
    throw new Error("Reply lost");
  });
  await render();
  await click("Review 1");
  await click("Retry unfinished items");
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(host.textContent).toContain("Accepted for delivery");
  expect(host.textContent).not.toContain("Route unavailable");
  expect(fixture.send).toHaveBeenCalledTimes(1);
  expect(accepted).toHaveBeenLastCalledWith(batch("accepted").result);
});

it("removes a completed retry before returning to the draft", async () => {
  fixture.list.mockResolvedValue([batch("failed")]);
  fixture.send.mockResolvedValueOnce(batch("accepted").result);
  await render();
  await click("Review 1");
  await click("Retry unfinished items");
  await click("Back to forwarding draft");
  expect(host.textContent).not.toContain("Review 1");
});
it("returns from a previous batch without replacing the unsent recipients", async () => {
  const prior: ForwardBatch = batch("failed");
  prior.request = {
    ...prior.request,
    destinations: [{ kind: "account", target: "another" }],
    mode: "merged",
  };
  fixture.list.mockResolvedValue([prior]);
  await render();
  const first = () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  await act(async () => first().click());
  await click("Review 1");
  await click("Back to forwarding draft");
  expect(first().checked).toBe(true);
  expect(fixture.send).not.toHaveBeenCalled();
  await click("Confirm and send");
  expect(fixture.send.mock.calls[0][1].mode).toBe("individual");
  expect(fixture.send.mock.calls[0][1].destinations).not.toEqual(
    prior.request.destinations,
  );
});
it("reinspects the resumed message IDs before allowing a failed batch retry", async () => {
  const resumed = batch("failed");
  resumed.request = {
    ...request,
    source: { ...source, message_ids: ["earlier"] },
  };
  fixture.list.mockResolvedValue([resumed]);
  await render();
  fixture.inspect.mockRejectedValueOnce(new Error("Offline"));
  await click("Review 1");
  fixture.inspect.mockResolvedValueOnce({
    messages: [{ id: "earlier", text: "Earlier batch" }],
  });
  await click("Reload preview");
  expect(fixture.inspect).toHaveBeenLastCalledWith(
    "owner",
    resumed.request.source,
  );
  expect(host.textContent).toContain("Earlier batch");
  expect(fixture.send).not.toHaveBeenCalled();
  await click("Retry unfinished items");
  expect(fixture.send).toHaveBeenCalledExactlyOnceWith(
    "owner",
    resumed.request,
  );
});

it("retries partial failures with the original batch request while retaining pending siblings", async () => {
  const mixed = batch();
  mixed.request = {
    ...request,
    source: {
      ...source,
      message_ids: ["source", "failed-source", "accepted-source"],
    },
  };
  mixed.result.items.push({
    ...batch("failed").result.items[0],
    source_id: "failed-source",
  });
  mixed.result.items.push({
    ...batch("accepted").result.items[0],
    source_id: "accepted-source",
  });
  fixture.list.mockResolvedValue([mixed]);
  fixture.send.mockResolvedValue(mixed.result);
  await render();
  await click("Review 2");
  await click("Retry unfinished items");
  expect(fixture.send).toHaveBeenCalledExactlyOnceWith("owner", mixed.request);
  expect(host.textContent).toContain("Waiting for a linked device");
  expect(host.textContent).toContain("Accepted for delivery");
  expect(host.textContent).toContain("Route unavailable");
});

it("does not overlap pending reads or publish a retired owner's completion", async () => {
  fixture.list.mockResolvedValue([batch()]);
  await render();
  await click("Review 1");
  let resolve!: (value: ReturnType<typeof batch>[]) => void;
  fixture.list.mockImplementationOnce(
    () =>
      new Promise((r) => {
        resolve = r;
      }),
  );
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  const calls = fixture.list.mock.calls.length;
  await act(async () => vi.advanceTimersByTimeAsync(4000));
  expect(fixture.list).toHaveBeenCalledTimes(calls);
  fixture.revision++;
  await act(async () => resolve([batch("accepted")]));
  expect(accepted).not.toHaveBeenCalled();
  expect(host.textContent).not.toContain("Accepted for delivery");
});
