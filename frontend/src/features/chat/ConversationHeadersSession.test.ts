// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { registerRuntimeSnapshot } from "@/store/ownership";
const runtime = vi.hoisted(() => ({ runEpoch: 1, identityEpoch: 1 }));
const api = vi.hoisted(() => ({
  getTrust: vi.fn(),
  requestDmRepair: vi.fn().mockResolvedValue(undefined),
  online: false,
}));
vi.mock("@/lib/api", () => ({ chat: api }));
vi.mock("@/store/chat", () => ({
  useChat: (selector: (state: unknown) => unknown) =>
    selector({
      ...runtime,
      peers: [{ account_id: "alice", user_id: "device-alice" }],
    }),
}));
vi.mock("@/store/presence", () => ({
  usePresenceFor: () => ({ online: api.online }),
  presenceStatus: () => "offline",
  presenceLabel: () => "Offline",
}));
vi.mock("@/components/identity", async () => ({
  IdentityCrest: (await import("@/components/identity/IdentityCrest"))
    .IdentityCrest,
  AvatarEditMenu: () => null,
}));
vi.mock("@/components/identity/IdentityGlyph", () => ({
  IdentityGlyph: ({ verified }: { verified: boolean }) =>
    createElement("span", { "data-verified": String(verified) }),
}));
vi.mock("./MemberProfileDialog", () => ({
  MemberProfileDialog: ({ target }: { target: { accountId: string } | null }) =>
    target && createElement("div", { "data-profile": target.accountId }),
}));
vi.mock("./PersonalDevices", () => ({ PersonalDevices: () => null }));
import { ChannelHeader, DmHeader } from "./ConversationHeaders";
it("rejects a pending verified crest response after the same owner signs in again", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 1,
  });
  let finish!: (value: unknown) => void;
  api.getTrust
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockImplementation(() => new Promise(() => {}));
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(DmHeader, { id: "alice", name: "Alice" })),
    );
    await act(async () => {
      useAuth.setState({ generation: 2 });
      finish({ verified: true, fingerprint_changed: false });
    });
    expect(
      host.querySelector("[data-verified]")?.getAttribute("data-verified"),
    ).toBe("false");
    const profile = host.querySelector(
      '[data-testid="conversation-member-profile"]',
    );
    expect(profile?.textContent).toContain("Offline");
    expect(profile?.getAttribute("title")).toBe("Offline");
    expect(profile?.getAttribute("aria-description")).toBe("Offline");
    expect(api.getTrust).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("retries a trust read after node identity recovery with unchanged owner and fingerprint", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
    generation: 1,
  });
  runtime.runEpoch = 1;
  runtime.identityEpoch = 1;
  registerRuntimeSnapshot(() => ({ ...runtime }));
  api.getTrust.mockReset();
  let finish!: (value: unknown) => void;
  api.getTrust
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({ verified: true, fingerprint_changed: false });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(createElement(DmHeader, { id: "alice", name: "Alice" })),
    );
    await act(async () => {
      runtime.identityEpoch++;
      finish({ verified: false, fingerprint_changed: false });
      root.render(createElement(DmHeader, { id: "alice", name: "Alice" }));
    });
    const profile = host.querySelector(
      '[data-testid="conversation-member-profile"]',
    );
    expect(profile?.textContent).toContain("Offline");
    expect(profile?.getAttribute("title")).toBe("Offline");
    expect(profile?.getAttribute("aria-description")).toBe("Offline");
    expect(api.getTrust).toHaveBeenCalledTimes(2);
    expect(
      host.querySelector("[data-verified]")?.getAttribute("data-verified"),
    ).toBe("true");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    registerRuntimeSnapshot(() => ({ runEpoch: 0, identityEpoch: 0 }));
  }
});

it("opens the accepted peer profile and dismisses it when the temporary pair changes", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  const host = document.createElement("div");
  const root = createRoot(host);
  const show = (account: string) =>
    act(async () =>
      root.render(
        createElement(ChannelHeader, {
          id: "topic",
          name: "Project",
          memberCount: 2,
          temporary: true,
          temporaryPeer: { account, name: account },
          archived: false,
          dissolved: false,
          left: false,
          pendingInvite: false,
        }),
      ),
    );
  const open = () =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="conversation-member-profile"]',
        )!
        .click(),
    );
  try {
    await show("alice");
    await open();
    expect(
      host.querySelector("[data-profile]")?.getAttribute("data-profile"),
    ).toBe("alice");
    await show("bob");
    expect(host.querySelector("[data-profile]")).toBeNull();
    expect(host.textContent).toContain("Project");
    await open();
    expect(
      host.querySelector("[data-profile]")?.getAttribute("data-profile"),
    ).toBe("bob");
  } finally {
    await act(async () => root.unmount());
  }
});

it("requests repair only when the open DM becomes online, independent of rerenders", async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  useAuth.setState({
    user: { id: "owner", username: "owner", display_name: "Owner" },
  });
  api.getTrust.mockResolvedValue({
    verified: false,
    fingerprint_changed: false,
  });
  const root = createRoot(document.createElement("div"));
  const render = () =>
    act(async () =>
      root.render(createElement(DmHeader, { id: "alice", name: "Alice" })),
    );
  try {
    await render();
    expect(api.requestDmRepair).not.toHaveBeenCalled();
    api.online = true;
    await render();
    await render();
    expect(api.requestDmRepair).toHaveBeenCalledExactlyOnceWith(
      "owner",
      "alice",
      "device-alice",
    );
  } finally {
    api.online = false;
    await act(async () => root.unmount());
  }
});
