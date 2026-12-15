// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { PersonalDownload } from "./PersonalTransfer";
const { invoke, refresh } = vi.hoisted(() => ({
  invoke: vi.fn(),
  refresh: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (s: unknown) => unknown) => select({ user: { id: "me" } }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: unknown) => unknown) =>
    select({ myAccountId: "mine", peers: [] }),
  captureChatOwnership: () => ({ current: () => true }),
}));
vi.mock("@/store/fileAvailability", () => ({
  refreshFileAvailability: refresh,
}));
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
async function card(online: boolean) {
  invoke.mockImplementation(async (_, { action }) =>
    action.kind === "devices"
      ? online
        ? [{ id: "pc", name: "Windows" }]
        : []
      : action.kind === "label"
        ? "Windows"
        : action.wanted,
  );
  await act(async () =>
    root.render(createElement(PersonalDownload, { file: "id" })),
  );
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => {
    const el = host.querySelector("details")!;
    el.open = true;
    el.dispatchEvent(new Event("toggle"));
  });
}
it("selects protection at download time and refreshes the exact card", async () => {
  await card(true);
  expect(host.querySelector("select")!.value).toBe("encrypted");
  for (const mode of ["encrypted", "plaintext", "standard"]) {
    await choose(mode);
    expect(!!host.querySelector('[role="alert"]')).toBe(mode === "plaintext");
    await act(async () => host.querySelector("button")!.click());
    expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
      owner: "me",
      action: {
        kind: "download",
        file: "id",
        protection: mode === "standard" ? null : mode,
      },
    });
    expect(refresh).toHaveBeenCalledWith(["id"]);
  }
  invoke.mockRejectedValueOnce(new Error("recalled"));
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(refresh).toHaveBeenCalledTimes(3);
});
it("keeps offline cards and schedules only an encrypted download", async () => {
  await card(false);
  expect(host.querySelector("button")!.disabled).toBe(true);
  for (const wanted of [true, false]) {
    await act(async () => host.querySelector("input")!.click());
    expect(invoke).toHaveBeenLastCalledWith("owner_direct_file", {
      owner: "me",
      action: { kind: "queue", file: "id", wanted },
    });
    expect(host.querySelector("input")!.checked).toBe(wanted);
  }
});
