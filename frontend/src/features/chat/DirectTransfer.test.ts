// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, vi, it, expect } from "vitest";
import "@/lib/i18n";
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
  vi.unstubAllGlobals();
});
const send = (key: string) =>
  act(async () =>
    root.render(
      createElement(DirectSend, {
        key,
        owner: "me",
        account: "peer",
        name: "Bob",
        close: vi.fn(),
      }),
    ),
  );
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
        '[role="dialog"] button:not([aria-label])',
      )!;
      const [protect, checkbox] = document.querySelectorAll<HTMLInputElement>(
        "input[type=checkbox]",
      )!;
      expect(protect.checked).toBe(true);
      if (!encrypted) await act(async () => protect.click());
      expect(!!document.querySelector('[role="dialog"] [role="alert"]')).toBe(
        !encrypted,
      );
      expect(checkbox.checked).toBe(false);
      expect(pick.disabled).toBe(true);
      await act(async () =>
        document
          .querySelectorAll<HTMLInputElement>("input[type=radio]")[1]
          .click(),
      );
      if (enabled) await act(async () => checkbox.click());
      await act(async () => pick.click());
      expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
        owner: "me",
        action: {
          kind: "send",
          device: "second",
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
      .querySelector<HTMLButtonElement>(
        '[role="dialog"] button:not([aria-label])',
      )!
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
      .querySelector<HTMLButtonElement>(
        '[role="dialog"] button:not([aria-label])',
      )!
      .click(),
  );
  expect(open).toHaveBeenCalledOnce();
  expect(
    invoke.mock.calls.every(([, args]) => args.action.kind === "devices"),
  ).toBe(true);
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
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
