// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, vi, it, expect } from "vitest";
import "@/lib/i18n";
import { useDirectDevices } from "./useDirectDevices";
import { DirectSend, DirectTransfers } from "./DirectTransfer";

const { invoke, open, save, listen } = vi.hoisted(() => ({
  invoke: vi.fn(),
  open: vi.fn(),
  save: vi.fn(),
  listen: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open, save }));
vi.mock("@tauri-apps/api/event", () => ({ listen }));
let host: HTMLDivElement, root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.resetAllMocks();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
function TestPicker() {
  const routes = useDirectDevices("me", "peer");
  const [active, activate] = useState(false);
  return active
    ? createElement(DirectSend, {
        owner: "me",
        account: "peer",
        name: "Bob",
        routes,
        close: vi.fn(),
      })
    : createElement("button", {
        disabled: !routes.devices?.length,
        onClick: () => activate(true),
      });
}
async function send(key: string) {
  await act(async () => root.render(createElement(TestPicker, { key })));
  await act(async () => host.querySelector("button")!.click());
}
it("defaults to no checksum per send and binds one chosen device", async () => {
  invoke.mockResolvedValue([
    { id: "first", name: "Laptop" },
    { id: "second", name: "Desktop" },
  ]);
  open.mockResolvedValue("/source");
  for (const encrypted of [false, true])
    for (const enabled of [true, false]) {
      await send(String(encrypted) + String(enabled));
      const pick = document.querySelector<HTMLButtonElement>(
        '[data-testid="direct-pick"]',
      )!;
      const [protect, plain] =
        host.querySelectorAll<HTMLInputElement>("input[type=radio]");
      const checkbox = host.querySelector<HTMLInputElement>(
        "input[type=checkbox]",
      )!;
      expect(protect.checked).toBe(true);
      if (!encrypted) await act(async () => plain.click());
      expect(!!document.querySelector('[role="alert"]')).toBe(!encrypted);
      expect(checkbox.checked).toBe(false);
      expect(pick.disabled).toBe(false);
      const target = host.querySelector("select")!;
      expect(target.value).toBe("*");
      if (enabled)
        await act(async () => {
          target.value = "second";
          target.dispatchEvent(new Event("change", { bubbles: true }));
        });
      if (enabled) await act(async () => checkbox.click());
      await act(async () => pick.click());
      expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
        owner: "me",
        action: {
          kind: "send",
          device: enabled ? "second" : "*",
          account: "peer",
          path: "/source",
          protection: encrypted ? "encrypted" : "plaintext",
          checksum: enabled,
        },
      });
    }
});
it("does not send after a file picker outlives its conversation", async () => {
  invoke.mockResolvedValue([{ id: "single", name: "Laptop" }]);
  let resolve!: (path: string) => void;
  open.mockReturnValue(
    new Promise<string>((r) => {
      resolve = r;
    }),
  );
  await send("a");
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="direct-pick"]')!
      .click(),
  );
  await act(async () => root.render(null));
  await act(async () => resolve("/stale"));
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(
    invoke.mock.calls.every(([, args]) => args.action.kind === "devices"),
  ).toBe(true);
});
it("never sends to a different device when the selected route disappears in the picker", async () => {
  const selected = [{ id: "single", name: "Laptop" }];
  invoke
    .mockResolvedValueOnce(selected)
    .mockResolvedValueOnce(selected)
    .mockResolvedValue([{ id: "other", name: "Other" }]);
  open.mockResolvedValue("/file");
  await send("lost");
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="direct-pick"]')!
      .click(),
  );
  expect(open).toHaveBeenCalledOnce();
  expect(
    invoke.mock.calls.every(([, args]) => args.action.kind === "devices"),
  ).toBe(true);
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector("button")!.disabled).toBe(false);
  const target = host.querySelector("select")!;
  expect(target.value).toBe("");
  expect(target.options[0].disabled).toBe(true);
  expect(target.options[2].value).toBe("other");
  await act(async () => {
    target.value = "other";
    target.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(host.textContent).not.toContain("Direct transfer failed");
});
it("requires an explicit local destination and unsubscribes on logout", async () => {
  const stop = vi.fn();
  listen.mockResolvedValue(stop);
  invoke.mockResolvedValue([
    {
      id: "pending",
      name: "a.bin",
      account: "peer",
      device: "abc",
      phase: "offer",
      incoming: true,
      size: 100,
      done: 0,
      checksum: true,
    },
  ]);
  await act(async () =>
    root.render(createElement(DirectTransfers, { owner: "me" })),
  );
  expect(host.textContent).toContain("SHA-256");
  expect(save).not.toHaveBeenCalled();
  save.mockResolvedValueOnce(null).mockResolvedValueOnce("/chosen");
  await act(async () => host.querySelector("button")!.click());
  expect(invoke).toHaveBeenCalledTimes(1);
  await act(async () => host.querySelector("button")!.click());
  expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
    owner: "me",
    action: { kind: "answer", id: "pending", path: "/chosen" },
  });
  await act(async () => root.render(null));
  expect(stop).toHaveBeenCalledOnce();
});
it("shows speed and ETA from progress events and clears them on completion", async () => {
  let notify!: () => void;
  listen.mockImplementation(async (_, callback) => {
    notify = callback;
    return vi.fn();
  });
  const clock = vi.spyOn(performance, "now").mockReturnValue(0);
  const row = {
    id: "tx",
    name: "test",
    device: "abc",
    phase: "transferring",
    protection: "encrypted",
    size: 100000,
    done: 0,
  };
  invoke.mockImplementation(async () => [{ ...row }]);
  await act(async () =>
    root.render(createElement(DirectTransfers, { owner: "me" })),
  );
  expect(host.textContent).not.toContain("/s");
  clock.mockReturnValue(1000);
  row.done = 1000;
  await act(async () => notify());
  expect(host.textContent).toContain("/s");
  expect(host.textContent).toContain("2m left");
  clock.mockReturnValue(2000);
  row.done = 50500;
  await act(async () => notify());
  expect(host.textContent).toContain("1s left");
  expect(host.querySelector("progress")!.getAttribute("aria-label")).toBe(
    "test",
  );
  expect(host.querySelector("progress")!.value).toBe(50500);
  await act(async () => host.querySelector("button")!.click());
  expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
    owner: "me",
    action: { kind: "cancel", id: "tx" },
  });
  invoke.mockRejectedValueOnce(new Error("offline"));
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  row.phase = "cancelled";
  await act(async () => notify());
  expect(host.querySelector("progress")).toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.textContent).not.toContain("/s");
});
it("recovers subscription and list errors without losing the last offer", async () => {
  let notify!: () => void;
  listen
    .mockRejectedValueOnce(new Error("subscribe"))
    .mockImplementation(async (_, cb) => {
      notify = cb;
      return vi.fn();
    });
  invoke
    .mockResolvedValueOnce([
      {
        id: "one",
        name: "one.txt",
        phase: "offer",
        size: 10,
        device: "abc",
        incoming: true,
      },
    ])
    .mockRejectedValueOnce(new Error("list"))
    .mockResolvedValueOnce([]);
  await act(async () =>
    root.render(createElement(DirectTransfers, { owner: "me" })),
  );
  const retry = async () =>
    act(async () =>
      host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
  await retry();
  expect(host.textContent).toContain("one.txt");
  await act(async () => notify());
  expect(host.textContent).toContain("one.txt");
  expect(host.querySelectorAll("section button:disabled")).toHaveLength(2);
  await retry();
  expect(host.textContent).toBe("");
});
it("allows declining an encrypted offer without opening a save dialog", async () => {
  listen.mockResolvedValue(vi.fn());
  invoke
    .mockResolvedValueOnce([
      {
        id: "rx",
        device: "abc",
        phase: "offer",
        incoming: true,
        protection: "encrypted",
        size: 10,
      },
    ])
    .mockRejectedValueOnce(new Error("offline"));
  await act(async () =>
    root.render(createElement(DirectTransfers, { owner: "me" })),
  );
  expect(host.textContent).toContain("Incoming encrypted");
  await act(async () => host.querySelectorAll("button")[1].click());
  expect(save).not.toHaveBeenCalled();
  expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
    owner: "me",
    action: { kind: "answer", id: "rx", path: null },
  });
  expect(host.textContent).toContain("Incoming encrypted");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Action failed",
  );
});
it("keeps the picker closed if the route lookup no longer returns devices", async () => {
  invoke
    .mockResolvedValueOnce([{ id: "single", name: "Laptop" }])
    .mockResolvedValueOnce(null)
    .mockRejectedValue(new Error("disconnected"));
  await send("lost-before-picker");
  await act(async () => host.querySelector("button")!.click());
  expect(open).not.toHaveBeenCalled();
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Direct connection unavailable.",
  );
});
it("shows a failed send and refreshes devices without resending", async () => {
  invoke.mockImplementation(async (_, { action }) => {
    if (action.kind === "send") throw new Error("offline");
    return [{ id: "single", name: "Laptop" }];
  });
  open.mockResolvedValue("/source");
  await send("failed");
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Direct transfer failed",
  );
  expect(invoke.mock.calls.map(([, args]) => args.action.kind)).toEqual([
    "devices",
    "devices",
    "devices",
    "send",
    "devices",
  ]);
});
it("coalesces progress events and discards outstanding reads on logout", async () => {
  let notify!: () => void;
  listen.mockImplementation(async (_, callback) => {
    notify = callback;
    return vi.fn();
  });
  let finish!: (rows: unknown) => void;
  const pending = () =>
    new Promise((resolve) => {
      finish = resolve;
    });
  invoke
    .mockImplementationOnce(pending)
    .mockResolvedValueOnce(null)
    .mockImplementationOnce(pending);
  await act(async () =>
    root.render(createElement(DirectTransfers, { owner: "me" })),
  );
  notify();
  notify();
  expect(invoke).toHaveBeenCalledTimes(1);
  await act(async () =>
    finish([
      { id: "old", device: "abc", name: "old", phase: "sent", size: 10 },
    ]),
  );
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(host.textContent).toBe("");
  notify();
  await act(async () => root.render(null));
  await act(async () => finish([]));
  notify();
  expect(invoke).toHaveBeenCalledTimes(3);
});

it("uses authorized device names and preserves automatic selection", async () => {
  invoke.mockImplementation(async (_, { action }) =>
    action.kind === "label"
      ? action.device === "first"
        ? "Work Mac"
        : "Home PC"
      : [
          { id: "first", name: "macos" },
          { id: "second", name: "windows" },
        ],
  );
  await send("names");
  const select = host.querySelector("select")!;
  expect(select.value).toBe("*");
  expect(
    Array.from(select.options)
      .slice(1)
      .map((o) => o.text),
  ).toEqual(["Work Mac", "Home PC"]);
});
