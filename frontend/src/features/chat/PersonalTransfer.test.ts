// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { PersonalDownload } from "./PersonalTransfer";
const { invoke, refresh, current } = vi.hoisted(() => ({
  invoke: vi.fn(),
  refresh: vi.fn(),
  current: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (s: unknown) => unknown) => select({ user: { id: "me" } }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: unknown) => unknown) =>
    select({ myAccountId: "mine", peers: [] }),
  captureChatOwnership: () => ({ current }),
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
  current.mockReturnValue(true);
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

async function toggle(expanded: boolean) {
  await act(async () => {
    const el = host.querySelector("details")!;
    el.open = expanded;
    el.dispatchEvent(new Event("toggle"));
  });
}
it("clears plaintext on close and treats a failed source probe as unavailable", async () => {
  await card(true);
  await choose("plaintext");
  await toggle(false);
  invoke.mockImplementation(async (_, { action }) => {
    if (action.kind === "devices") return [{ id: "pc", name: "Desk" }];
    throw new Error("unavailable");
  });
  await toggle(true);
  expect(host.querySelector("select")!.value).toBe("encrypted");
  expect(host.querySelector("button")!.disabled).toBe(true);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
});
it.each(["queue", "download", "failure"])(
  "ignores %s after ownership changes",
  async (action) => {
    await card(true);
    invoke.mockClear();
    current.mockReturnValueOnce(false);
    await act(async () => host.querySelector("button")!.click());
    expect(invoke).not.toHaveBeenCalled();
    invoke.mockImplementationOnce(async () => {
      current.mockReturnValue(false);
      if (action === "failure") throw new Error("retired");
      return true;
    });
    await act(async () =>
      host
        .querySelector<HTMLElement>(action === "queue" ? "input" : "button")!
        .click(),
    );
    expect(invoke).toHaveBeenCalledTimes(1);
    expect(host.querySelector("input")!.checked).toBe(false);
    expect(refresh).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);
it.each(["devices", "label", "queue", "error"])(
  "drops late %s reads after closing the card",
  async (pending) => {
    let finish!: () => void;
    const late = new Promise((resolve, reject) => {
      finish = () =>
        pending === "error" ? reject(new Error("closed")) : resolve(true);
    });
    invoke.mockImplementation(async (_, { action }) => {
      if (action.kind === (pending === "error" ? "queue" : pending))
        return late;
      return action.kind === "devices" ? [{ id: "pc", name: "Desk" }] : false;
    });
    await act(async () =>
      root.render(createElement(PersonalDownload, { file: "id" })),
    );
    await toggle(true);
    await toggle(false);
    await act(async () => finish());
    expect(host.querySelector("select")).toBeNull();
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(refresh).not.toHaveBeenCalled();
  },
);
