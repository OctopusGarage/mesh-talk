// @vitest-environment jsdom
import { act, createElement, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePresence } from "@/store/presence";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";

vi.mock("@/store/chat", async () => {
  const { create } = await import("zustand");
  return {
    useChat: create(() => ({
      peers: [{ account_id: "alice", user_id: "device-alice" }],
    })),
  };
});
vi.mock("@/lib/motion", () => ({ useMotionOK: () => false, fadeSlideUp: {} }));

import { VerifyContactDialog } from "./VerifyContactDialog";

it("labels an unverified contact's safety action without claiming trust", async () => {
  await i18n.changeLanguage("en");
  const html = renderToStaticMarkup(
    createElement(VerifyContactDialog, { accountId: "alice", name: "Alice" }),
  );

  expect(html).toContain('data-trust="unverified"');
  expect(html).toContain(`aria-label="${i18n.t("verify.title")}"`);
  expect(html).not.toContain('data-trust="verified"');
});

vi.mock("./AccountProfilePanel", () => ({ AccountProfilePanel: () => null }));
vi.mock("./AccountBindingRecovery", () => ({
  AccountBindingRecovery: () => null,
}));
const api = vi.hoisted(() => ({
  safetyNumber: vi.fn(),
  getTrust: vi.fn(),
  markVerified: vi.fn(),
}));
vi.mock("@/lib/api", () => ({ chat: api }));
it("ignores a verification history response after the local session changes", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  let finish!: (value: unknown) => void;
  api.getTrust
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockImplementation(() => new Promise(() => {}));
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 1,
  });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(VerifyContactDialog, {
          accountId: "alice",
          name: "Alice",
        }),
      ),
    );
    await act(async () => {
      useAuth.setState({ generation: 2 });
      finish({ verified: true, fingerprint_changed: false });
    });
    expect(
      host
        .querySelector('[data-testid="verify-trigger"]')
        ?.getAttribute("data-trust"),
    ).toBe("unverified");
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
it("requires a fresh safety number after reopening even when refresh fails", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 3,
  });
  api.getTrust.mockResolvedValue({
    verified: false,
    fingerprint_changed: false,
  });
  api.safetyNumber
    .mockResolvedValueOnce({ grouped: "12345", words: ["one"] })
    .mockRejectedValueOnce(Error("unavailable"))
    .mockResolvedValueOnce({ grouped: "67890", words: ["two"] });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const trigger = () =>
    host.querySelector<HTMLButtonElement>('[data-testid="verify-trigger"]')!;
  const mark = () =>
    document.querySelector<HTMLButtonElement>(
      '[data-testid="verify-mark-button"]',
    )!;
  try {
    await act(async () =>
      root.render(
        createElement(VerifyContactDialog, {
          accountId: "alice",
          name: "Alice",
        }),
      ),
    );
    await act(async () => trigger().click());
    expect(mark().disabled).toBe(false);
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    await act(async () => trigger().click());
    expect(api.safetyNumber).toHaveBeenCalledTimes(2);
    expect(mark().disabled).toBe(true);
    expect(document.body.textContent).not.toContain("12345");
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === i18n.t("common.retry"))!
        .click(),
    );
    expect(mark().disabled).toBe(false);
    expect(api.safetyNumber).toHaveBeenCalledTimes(3);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
it("ignores a delayed trust read after explicit verification", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 4,
  });
  let resolveOld!: (value: unknown) => void;
  api.getTrust
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveOld = resolve;
        }),
    )
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce({ verified: false, fingerprint_changed: true })
    .mockResolvedValueOnce({ verified: true, fingerprint_changed: false });
  api.safetyNumber.mockResolvedValue({ grouped: "12345", words: ["one"] });
  let finishWrite!: () => void;
  api.markVerified.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finishWrite = resolve;
      }),
  );
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(VerifyContactDialog, {
          accountId: "alice",
          name: "Alice",
        }),
      ),
    );
    const trigger = host.querySelector<HTMLButtonElement>(
      '[data-testid="verify-trigger"]',
    )!;
    await act(async () => trigger.click());
    expect(
      document.querySelector<HTMLButtonElement>(
        '[data-testid="verify-mark-button"]',
      )!.disabled,
    ).toBe(true);
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[role="alert"] button')!
        .click(),
    );
    expect(trigger.dataset.trust).toBe("changed");
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="verify-mark-button"]')!
        .click(),
    );
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    await act(async () => trigger.click());
    expect(
      document.querySelector<HTMLButtonElement>(
        '[data-testid="verify-mark-button"]',
      )!.disabled,
    ).toBe(true);
    await act(async () => finishWrite());
    expect(trigger.dataset.trust).toBe("verified");
    await act(async () =>
      resolveOld({ verified: false, fingerprint_changed: false }),
    );
    expect(trigger.dataset.trust).toBe("verified");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("reads current presence on opening and ignores lease renewals with the same dot", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const initial = usePresence.getState().map;
  const peers = useChat.getState().peers;
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
  });
  api.getTrust
    .mockReset()
    .mockResolvedValue({ verified: true, fingerprint_changed: false });
  api.safetyNumber
    .mockReset()
    .mockResolvedValue({ grouped: "12345", words: ["one"] });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const onRender = vi.fn();
  const renew = (seconds: number) =>
    act(async () =>
      usePresence.setState({
        map: {
          alice: {
            online: true,
            last_seen_secs: 0,
            online_expires_in_secs: seconds,
          },
        },
      }),
    );
  const status = () =>
    document
      .querySelector('[data-testid="verify-dialog"] [role="status"]')
      ?.getAttribute("aria-label");
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "verify", onRender },
          createElement(VerifyContactDialog, {
            accountId: "alice",
            name: "Alice",
          }),
        ),
      ),
    );
    const closed = onRender.mock.calls.length;
    expect(closed).toBeGreaterThan(0);
    for (let i = 0; i < 30; i++) await renew(15 - (i % 3));
    await act(async () =>
      useChat.setState({ peers: [{ ...peers[0], name: "New label" }] }),
    );
    expect(onRender).toHaveBeenCalledTimes(closed);
    const trigger = host.querySelector<HTMLButtonElement>(
      '[data-testid="verify-trigger"]',
    )!;
    expect(trigger.dataset.trust).toBe("verified");
    api.getTrust.mockResolvedValue({
      verified: false,
      fingerprint_changed: true,
    });
    await act(async () =>
      useChat.setState({ peers: [{ ...peers[0], user_id: "replacement" }] }),
    );
    expect(api.getTrust).toHaveBeenLastCalledWith(
      "owner",
      "alice",
      "replacement",
    );
    expect(trigger.dataset.trust).toBe("changed");
    await act(async () => trigger.click());
    expect(status()).toBe(i18n.t("presence.online"));
    const opened = onRender.mock.calls.length;
    await renew(14);
    expect(onRender).toHaveBeenCalledTimes(opened);
    await act(async () => usePresence.setState({ map: {} }));
    expect(status()).toBe(i18n.t("presence.offline"));
  } finally {
    await act(async () => root.unmount());
    host.remove();
    usePresence.setState({ map: initial });
    useChat.setState({ peers });
    vi.unstubAllGlobals();
  }
});
