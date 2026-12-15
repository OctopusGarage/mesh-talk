// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { DeviceName } from "./DeviceName";
import { PersonalDownloadLimit } from "./settings/FileSettings";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("./AttachmentReceiveSettings", () => ({
  AttachmentReceiveSettings: () => null,
}));
vi.mock("@/store/auth", () => ({}));
vi.mock("@/store/chat", () => ({}));
let root: Root, host: HTMLDivElement;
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
async function choose(value: string) {
  await act(async () => {
    const select = host.querySelector("select")!;
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

const scope = { owner: "me", device: "pc" };
async function type(value: string) {
  await act(async () => {
    const input = host.querySelector("input")!;
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("keeps a failed rename editable and saves only this device’s identity", async () => {
  const saved = vi.fn();
  invoke.mockResolvedValueOnce({ label: "Mac", shareLabel: false });
  await act(async () =>
    root.render(createElement(DeviceName, { ...scope, saved })),
  );
  await act(async () => host.querySelector("button")!.click());
  await type(" Desk ");
  await act(async () =>
    host.querySelector<HTMLInputElement>('[type="checkbox"]')!.click(),
  );
  const submit = () =>
    act(async () => host.querySelectorAll("button")[1].click());
  invoke.mockRejectedValueOnce(new Error("locked"));
  await submit();
  expect(saved).not.toHaveBeenCalled();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  const value = { label: "Desk", shareLabel: true };
  invoke.mockResolvedValueOnce(value);
  await submit();
  expect(invoke).toHaveBeenLastCalledWith("owner_device_setting", {
    ...scope,
    action: { kind: "rename", value },
  });
  expect(saved).toHaveBeenCalledWith("Desk");
  expect(host.textContent).toContain("Desk");
});
it("saves only the download threshold and validates custom sizes", async () => {
  invoke.mockImplementation(async (_, { action }) =>
    action.kind === "downloadLimit" ? 50 : action.mib,
  );
  await act(async () =>
    root.render(createElement(PersonalDownloadLimit, scope)),
  );
  await choose("custom");
  await type("0");
  expect(host.querySelector("button")!.disabled).toBe(true);
  await type("25");
  await act(async () => host.querySelector("button")!.click());
  for (const [choice, mib] of [
    ["custom", 25],
    ["all", null],
    ["0", 0],
    ["10", 10],
  ] as const) {
    if (choice !== "custom") await choose(choice);
    expect(invoke).toHaveBeenLastCalledWith("owner_device_setting", {
      ...scope,
      action: { kind: "setDownloadLimit", mib },
    });
  }
});
