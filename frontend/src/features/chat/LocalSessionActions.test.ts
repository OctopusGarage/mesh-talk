// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { auth } from "@/lib/api/auth";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { AccountProtectionNotice } from "./AccountProtectionNotice";
import { ClearHistoryButton } from "./ClearHistoryButton";
vi.mock("react-i18next", async (original) => ({
  ...(await original<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (s: string) => s }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const initialAuth = useAuth.getState(),
  initialChat = useChat.getState();
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  useChat.setState(initialChat, true);
  useAuth.setState(initialAuth, true);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});
async function click(id: string) {
  const el = document.querySelector<HTMLButtonElement>(
    '[data-testid="' + id + '"]',
  )!;
  await act(async () => el.click());
}
it("waits for a successful local clear, keeps failed confirmations open and resets on cancellation", async () => {
  const onCleared = vi.fn();
  const clearConversation = vi
    .fn()
    .mockResolvedValueOnce(false)
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(true);
  useChat.setState({ clearConversation });
  await act(async () =>
    root.render(
      createElement(ClearHistoryButton, { onCleared, withLabel: true }),
    ),
  );
  await click("clear-history");
  expect(clearConversation).not.toHaveBeenCalled();
  await click("clear-history-confirm");
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "clearHistoryFailed",
  );
  const cancel = Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent === "common.cancel",
  )!;
  await act(async () => cancel.click());
  await click("clear-history");
  expect(document.querySelector("[role=alert]")).toBeNull();
  await click("clear-history-confirm");
  expect(document.querySelector("[role=alert]")).not.toBeNull();
  expect(onCleared).not.toHaveBeenCalled();
  await click("clear-history-confirm");
  expect(onCleared).toHaveBeenCalledOnce();
  expect(
    document.querySelector("[data-testid=clear-history-dialog]"),
  ).toBeNull();
});
it("keeps failed credential saves retryable and announces a successful retry", async () => {
  const retrySavedSession = vi
    .fn()
    .mockResolvedValueOnce(false)
    .mockRejectedValueOnce(Error("locked"))
    .mockImplementationOnce(async () => {
      useAuth.setState({ savedSession: "saved" });
      return true;
    });
  useAuth.setState({ savedSession: "failed", retrySavedSession });
  useChat.setState({ ready: true });
  await act(async () => root.render(createElement(AccountProtectionNotice)));
  const retry = () => act(async () => host.querySelector("button")!.click());
  await retry();
  await retry();
  expect(host.querySelector("[role=alert]")?.textContent).toContain(
    "retrySaveFailed",
  );
  await retry();
  expect(host.querySelector("[role=status]")?.textContent).toContain(
    "savedOnDevice",
  );
  expect(host.querySelector("button")).toBeNull();
});
it("restores chat focus when the keyboard user dismisses the reminder", async () => {
  const onReturnToChat = vi.fn();
  useAuth.setState({ savedSession: "failed" });
  await act(async () =>
    root.render(createElement(AccountProtectionNotice, { onReturnToChat })),
  );
  host
    .querySelector<HTMLButtonElement>("[data-testid=account-protection-later]")!
    .focus();
  await click("account-protection-later");
  expect(onReturnToChat).toHaveBeenCalledOnce();
  expect(host.childElementCount).toBe(0);
});

it("explains missing source confirmation separately from saved credentials", async () => {
  useAuth.setState({ savedSession: "saved", registrationUnconfirmed: true });
  await act(async () => root.render(createElement(AccountProtectionNotice)));
  expect(host.querySelector("[role=alert]")?.textContent).toContain(
    "registrationUnknown",
  );
  expect(host.textContent).not.toContain("saveFailed");
  await click("account-protection-later");
  expect(host.childElementCount).toBe(0);
});

it("recovers a missing registration receipt for its owner after a normal sign-in", async () => {
  const read = vi
    .spyOn(auth, "enrollmentRegistrationNotice")
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false);
  useAuth.setState({
    user: { id: "published", username: "name", display_name: "User" },
    loginOperation: 8,
    registrationUnconfirmed: false,
  });
  await act(async () => root.render(createElement(AccountProtectionNotice)));
  expect(read).toHaveBeenCalledWith("published", false);
  expect(host.querySelector("[role=alert]")?.textContent).toContain(
    "registrationUnknown",
  );
  await click("account-protection-later");
  expect(read).toHaveBeenLastCalledWith("published", true);
  expect(host.childElementCount).toBe(0);
});
it("never applies an old registration notice to the next account", async () => {
  let done!: (value: boolean) => void;
  vi.spyOn(auth, "enrollmentRegistrationNotice")
    .mockReturnValueOnce(
      new Promise((resolve) => {
        done = resolve;
      }),
    )
    .mockResolvedValue(false);
  useAuth.setState({
    user: { id: "prior", username: "old", display_name: "Prior" },
    loginOperation: 4,
    registrationUnconfirmed: false,
  });
  await act(async () => root.render(createElement(AccountProtectionNotice)));
  await act(async () =>
    useAuth.setState({
      user: { id: "later", username: "new", display_name: "Next" },
      loginOperation: 5,
    }),
  );
  await act(async () => done(true));
  expect(host.childElementCount).toBe(0);
});
