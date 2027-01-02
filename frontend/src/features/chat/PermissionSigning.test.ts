// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { PermissionSigning } from "./PermissionSigning";

const calls = vi.hoisted(() => ({
  invoke: vi.fn(),
  prepare: vi.fn(),
  ready: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: calls.invoke }));
vi.mock("@/store/updateRestart", () => ({
  prepareUpdateRestart: calls.prepare,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  calls.ready.mockReset();
  calls.prepare.mockReset().mockResolvedValue(calls.ready);
  calls.invoke.mockReset();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});
async function show(status: string) {
  calls.invoke.mockResolvedValueOnce(status);
  await act(async () => root.render(createElement(PermissionSigning)));
}
async function click(label: string) {
  const button = Array.from(document.querySelectorAll("button")).find(
    (item) => item.textContent === label,
  );
  expect(button, label).toBeDefined();
  await act(async () => button!.click());
}

it("reads on visit and return, never provisions during a read or cancelled dialog", async () => {
  await show("off");
  await click("permissions.enable");
  expect(document.body.textContent).toContain("permissions.signing.enableHelp");
  await click("common.cancel");
  expect(calls.invoke.mock.calls).toEqual([["permission_signing_status"]]);
  calls.invoke.mockResolvedValueOnce("on");
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(host.textContent).toContain("permissions.signing.on");
  await act(async () => root.render(null));
  window.dispatchEvent(new Event("focus"));
  expect(calls.invoke).toHaveBeenCalledTimes(2);
});

it("coalesces focus events during a status read and stops reading after leaving settings", async () => {
  let finish!: (status: string) => void;
  calls.invoke.mockReturnValueOnce(
    new Promise<string>((resolve) => {
      finish = resolve;
    }),
  );
  await act(async () => root.render(createElement(PermissionSigning)));
  const focus = () => window.dispatchEvent(new Event("focus"));
  await act(async () => {
    focus();
    focus();
  });
  await act(async () => root.render(null));
  await act(async () => finish("off"));
  await act(async () => focus());
  expect(calls.invoke.mock.calls).toEqual([["permission_signing_status"]]);
  await show("on");
  expect(calls.invoke).toHaveBeenCalledTimes(2);
  expect(host.textContent).toContain("permissions.signing.on");
});

it("applies only a boolean choice and checks restart safety on both sides of the Keychain prompt", async () => {
  await show("off");
  await click("permissions.enable");
  calls.invoke.mockResolvedValueOnce("restart");
  await click("permissions.signing.enableAction");
  expect(calls.ready).toHaveBeenCalledTimes(2);
  expect(calls.invoke.mock.calls).toEqual([
    ["permission_signing_status"],
    ["change_permission_signing", { enable: true }],
    ["restart_after_signing"],
  ]);
});

it("keeps restart recoverable without repeating a removal after a draft edit", async () => {
  await show("repair");
  await click("permissions.signing.remove");
  calls.ready
    .mockImplementationOnce(() => {})
    .mockImplementationOnce(() => {
      throw Error("draft changed");
    });
  calls.invoke.mockResolvedValueOnce("restart");
  await click("permissions.signing.removeAction");
  expect(calls.invoke).toHaveBeenLastCalledWith("change_permission_signing", {
    enable: false,
  });
  expect(host.textContent).toContain("draft changed");
  await click("permissions.signing.restartAction");
  expect(calls.invoke).toHaveBeenCalledTimes(3);
  expect(calls.invoke).toHaveBeenLastCalledWith("restart_after_signing");
});

it("stays single-flight across visits and keeps cleanup failures visible", async () => {
  await show("on");
  await click("permissions.signing.remove");
  let finish!: (status: string) => void;
  calls.invoke.mockReturnValueOnce(
    new Promise<string>((resolve) => {
      finish = resolve;
    }),
  );
  await click("permissions.signing.removeAction");
  await act(async () => root.render(null));
  await act(async () => root.render(createElement(PermissionSigning)));
  await act(async () => window.dispatchEvent(new Event("focus")));
  expect(host.querySelector("button")?.disabled).toBe(true);
  expect(calls.invoke).toHaveBeenCalledTimes(2);
  await act(async () => finish("cleanup"));
  expect(host.textContent).toContain("permissions.signing.cleanup");
  expect(calls.invoke).toHaveBeenCalledTimes(2);
});

it("refuses active work, handles a cancelled system prompt and never claims success on failure", async () => {
  await show("off");
  calls.prepare.mockRejectedValueOnce(Error("active call"));
  await click("permissions.enable");
  await click("permissions.signing.enableAction");
  expect(calls.invoke).toHaveBeenCalledTimes(1);
  expect(host.textContent).toContain("active call");
  for (const result of ["cancelled", "failed"]) {
    calls.invoke.mockRejectedValueOnce(result);
    await click("permissions.enable");
    await click("permissions.signing.enableAction");
    expect(host.textContent).toContain("permissions.signing.off");
    expect(host.textContent).not.toContain("permissions.signing.on");
  }
  expect(host.textContent).toContain("permissions.signing.failed");
  expect(calls.invoke).toHaveBeenCalledTimes(3);
});

it("does not offer local signing for unsupported or externally signed builds", async () => {
  await show("unavailable");
  expect(host.textContent).toBe("");
});
