// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { ProtectedMessage } from "./ProtectedMessage";
import { useChat } from "@/store/chat";
import { useAppLock } from "@/store/appLock";
const api = vi.hoisted(() => ({
  revealMessage: vi.fn(),
  revealImage: vi.fn(),
}));
vi.mock("@/lib/api/chat", () => ({ chat: api }));
vi.mock("@/store/chat", async () => {
  const { create } = await import("zustand");
  return {
    captureChatOwnership: () => ({ owner: "local", current: () => true }),
    useChat: create(() => ({
      active: { kind: "account", id: "peer" },
      expiryNow: 0,
    })),
  };
});
vi.mock("@/store/auth", () => ({ useAuth: { subscribe: () => () => {} } }));
vi.mock("@/store/appLock", async () => ({
  useAppLock: (await import("zustand")).create(() => ({ locked: false })),
}));
vi.mock("@/lib/platform", () => ({ isMacOverlay: () => false }));
vi.mock("./protectedImage", () => ({
  createProtectedImageUrl: async () => "blob:private",
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(document, "hasFocus").mockReturnValue(true);
  vi.spyOn(document, "visibilityState", "get").mockReturnValue("visible");
  api.revealMessage
    .mockReset()
    .mockResolvedValue({ text: "private content", visible_for_ms: 30000 });
  useAppLock.setState({ locked: false });
  useChat.setState(useChat.getInitialState());
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});
function render(props: Parameters<typeof ProtectedMessage>[0]) {
  act(() => root.render(createElement(ProtectedMessage, props)));
}
async function click(selector = "button") {
  await act(async () =>
    host.querySelector<HTMLButtonElement>(selector)!.click(),
  );
}
function fill() {
  const input = host.querySelector("input")!;
  act(() => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "sample");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  return input;
}
it("forgets passwords on blur and Escape and verifies only an explicit submit", async () => {
  render({ id: "one", protection: "authenticate" });
  await click();
  fill();
  act(() => {
    window.dispatchEvent(new Event("blur"));
  });
  act(() => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(document.activeElement).toBe(host.querySelector("button"));
  await click();
  expect(host.querySelector("input")!.value).toBe("");
  const input = fill();
  act(() => {
    input.dispatchEvent(
      new KeyboardEvent("keydown", { bubbles: true, key: "Escape" }),
    );
  });
  expect(host.querySelector("input")).toBeNull();
  expect(api.revealMessage).not.toHaveBeenCalled();
  await click();
  fill();
  await click("[type=submit]");
  expect(api.revealMessage).toHaveBeenCalledExactlyOnceWith(
    "local",
    { kind: "account", target: "peer", message_id: "one" },
    "sample",
  );
  expect(host.textContent).toContain("private content");
  for (const type of ["copy", "cut"])
    expect(
      host.firstElementChild!.dispatchEvent(
        new Event(type, { bubbles: true, cancelable: true }),
      ),
    ).toBe(false);
  await click();
  expect(host.textContent).not.toContain("private content");
});
it.each(["lock", "switch", "hidden", "other", "reuse"])(
  "hides the revealed body on %s",
  async (reason) => {
    render({ id: "one", protection: "click" });
    await click();
    expect(host.textContent).toContain("private content");
    act(() => {
      if (reason === "lock") useAppLock.setState({ locked: true });
      if (reason === "switch") useChat.setState({ active: null });
      if (reason === "hidden") {
        vi.spyOn(document, "visibilityState", "get").mockReturnValue("hidden");
        document.dispatchEvent(new Event("visibilitychange"));
      }
      if (reason === "other")
        window.dispatchEvent(new CustomEvent("protected-message-reveal"));
      if (reason === "reuse")
        root.render(
          createElement(ProtectedMessage, { id: "two", protection: "click" }),
        );
    });
    expect(host.textContent).not.toContain("private content");
  },
);
it("rechecks expiry when opening before the next store tick", async () => {
  vi.useFakeTimers();
  const expiresAtMs = Date.now() + 100;
  render({ id: "one", protection: "click", expiresAtMs });
  host.querySelector("button")!.focus();
  vi.setSystemTime(expiresAtMs);
  await click();
  expect(host.querySelector('[role="status"]')?.textContent).toContain(
    "expired",
  );
  expect(api.revealMessage).not.toHaveBeenCalled();
});
it("revokes the local image URL on dismissal", async () => {
  const revokeObjectURL = vi.fn();
  vi.stubGlobal(
    "URL",
    class extends URL {
      static revokeObjectURL = revokeObjectURL;
    },
  );
  api.revealImage.mockResolvedValue([1, 2]);
  render({ id: "image", protection: "click", image: true });
  await click();
  expect(host.querySelector("img")?.src).toBe("blob:private");
  await click();
  expect(revokeObjectURL).toHaveBeenCalledWith("blob:private");
});
