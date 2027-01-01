// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { SettingsController } from "./useSettingsController";

const mocks = vi.hoisted(() => ({
  listen: vi.fn(),
  peers: [] as object[],
  update: vi.fn(),
  status: vi.fn(),
  override: vi.fn(),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@/lib/api/chat", () => ({
  chat: {
    groupFileSharingStatus: mocks.status,
    setGroupFileSharingOverride: mocks.override,
  },
}));
vi.mock("@/lib/i18n", () => ({ default: {} }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, options?: { size?: string }) =>
      options?.size ? key + " " + options.size : key,
  }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: { peers: object[] }) => unknown) =>
    select({ peers: mocks.peers }),
}));
vi.mock("@/store/privacy", () => ({
  usePrivacy: (select: (s: object) => unknown) =>
    select({
      owner: "alice",
      loaded: true,
      loading: false,
      busy: false,
      snapshot: { invisible: false },
    }),
}));
vi.mock("../PrivacySettings", () => ({ PrivacySettings: () => null }));
vi.mock("../OfflineConnectDialog", () => ({
  OfflineConnectDialog: ({ open }: { open: boolean }) =>
    open ? createElement("div", { "data-testid": "manual-connect" }) : null,
}));
import {
  NetworkSettings,
  DiscoverySettings,
  AssistanceSettings,
  DeliverySettings,
} from "./NetworkSettings";
let host: HTMLDivElement;
let root: Root;
let controller: SettingsController;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mocks.peers = [];
  mocks.listen.mockReset().mockResolvedValue(() => {});
  mocks.update.mockReset();
  mocks.status.mockReset().mockResolvedValue({
    network_cost: "unrestricted",
    paused: false,
    override_enabled: false,
  });
  mocks.override.mockReset();
  host = document.createElement("div");
  root = createRoot(host);
  controller = {
    owner: "alice",
    saving: false,
    update: mocks.update,
    settings: {
      calls_enabled: true,
      physical_lan_only: false,
      bridge_discovery_enabled: true,
      origin_sharing_enabled: false,
      post_office_enabled: true,
      post_office_send_enabled: true,
      post_office_receive_enabled: true,
      bridge_hub_id: "",
    },
  } as unknown as SettingsController;
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
async function render() {
  await act(async () =>
    root.render(createElement(NetworkSettings, { controller })),
  );
}
function scope() {
  return host.querySelector<HTMLSelectElement>("#setting-discovery-scope")!;
}
it.each([true, false])(
  "projects saved physical_lan_only=%s without rewriting preferences",
  async (physical) => {
    controller.settings!.physical_lan_only = physical;
    await render();
    expect(scope()).not.toBeNull();
    expect(scope().value).toBe(physical ? "local" : "routed");
    expect(
      host.querySelector('label[for="setting-discovery-scope"]')?.textContent,
    ).toBe("settings.discoveryScope");
    expect(scope().getAttribute("aria-describedby")).toBe(
      "setting-discovery-scope-help",
    );
    const bridge = host.querySelector("#setting-bridge-discovery")!;
    expect(bridge.getAttribute("aria-checked")).toBe("true");
    expect(bridge.hasAttribute("disabled")).toBe(physical);
    expect(mocks.update).not.toHaveBeenCalled();
  },
);
it("writes only the existing scope field and waits for canonical readback", async () => {
  await render();
  expect(scope()).not.toBeNull();
  await act(async () => {
    scope().value = "local";
    scope().dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { physical_lan_only: true },
    "connection",
  );
  expect(scope().value).toBe("routed");
});
it("restores routed discovery without enabling directory discovery", async () => {
  controller.settings!.physical_lan_only = true;
  controller.settings!.bridge_discovery_enabled = false;
  await render();
  expect(scope()).not.toBeNull();
  await act(async () => {
    scope().value = "routed";
    scope().dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { physical_lan_only: false },
    "connection",
  );
});
it("disables scope changes while saving and hides controls without a snapshot", async () => {
  controller.saving = true;
  await render();
  expect(scope()).not.toBeNull();
  expect(scope().disabled).toBe(true);
  controller.settings = null;
  await render();
  expect(scope()).toBeNull();
});
it("opens the existing manual address flow", async () => {
  await render();
  const button = [...host.querySelectorAll("button")].find(
    (el) => el.textContent === "settings.addDeviceAddress",
  );
  expect(button).toBeDefined();
  await act(async () => button!.click());
  expect(host.querySelector('[data-testid="manual-connect"]')).not.toBeNull();
});

it("shows relay availability without requiring federation configuration", async () => {
  await render();
  expect(
    host.querySelector('[data-testid="post-office-status"]')?.textContent,
  ).toBe("settings.postOfficeStatusUnavailable");
  controller.settings!.post_office_enabled = false;
  await render();
  expect(
    host.querySelector('[data-testid="post-office-status"]')?.textContent,
  ).toBe("settings.postOfficeStatusDisabled");
});

it("keeps origin sharing off until the owner explicitly enables it", async () => {
  await render();
  const sharing = host.querySelector<HTMLButtonElement>(
    "#setting-origin-sharing",
  );
  expect(sharing).not.toBeNull();
  expect(sharing!.getAttribute("aria-checked")).toBe("false");
  await act(async () => sharing!.click());
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { origin_sharing_enabled: true },
    "connection",
  );
  expect(sharing!.getAttribute("aria-checked")).toBe("false");
});

it("prevents enabling origin sharing without directory discovery", async () => {
  controller.settings!.bridge_discovery_enabled = false;
  await render();
  const sharing = host.querySelector<HTMLButtonElement>(
    "#setting-origin-sharing",
  );
  expect(sharing).not.toBeNull();
  expect(sharing!.disabled).toBe(true);
});

it("allows withdrawing origin sharing when discovery dependencies are off", async () => {
  controller.settings!.bridge_discovery_enabled = false;
  controller.settings!.post_office_enabled = false;
  controller.settings!.physical_lan_only = true;
  controller.settings!.origin_sharing_enabled = true;
  await render();
  const sharing = host.querySelector<HTMLButtonElement>(
    "#setting-origin-sharing",
  );
  expect(sharing).not.toBeNull();
  expect(sharing!.disabled).toBe(false);
  await act(async () => sharing!.click());
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { origin_sharing_enabled: false },
    "connection",
  );
});

it("groups discovery, network visibility and delivery without duplicating controls", async () => {
  await render();
  const section = (key: string) =>
    [...host.querySelectorAll("section")].find(
      (node) =>
        node.querySelector("h3")?.textContent === `settings.sections.${key}`,
    )!;
  expect(
    section("deviceDiscovery").querySelector("#setting-discovery-scope"),
  ).not.toBeNull();
  expect(
    section("crossNetwork").querySelector("#setting-bridge-discovery"),
  ).not.toBeNull();
  expect(
    section("crossNetwork").querySelector("#setting-origin-sharing"),
  ).not.toBeNull();
  expect(
    section("offlineDelivery").querySelector("#setting-post-office"),
  ).not.toBeNull();
  expect(
    section("offlineDelivery").querySelector("#setting-post-office-send"),
  ).not.toBeNull();
  expect(host.querySelectorAll("#setting-post-office")).toHaveLength(1);
});

it("locks the discovery port until editing and submits only a changed valid port", async () => {
  await render();
  const input = host.querySelector<HTMLInputElement>(
    "#setting-discovery-port",
  )!;
  const button = (key: string) =>
    [...host.querySelectorAll("button")].find(
      (node) => node.textContent === key,
    )!;
  const change = (value: string) => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  };
  expect(input.value).toBe("47474");
  expect(input.disabled).toBe(true);
  expect(button("common.save")).toBeUndefined();
  await act(async () => button("settings.editDiscoveryPort").click());
  expect(input.disabled).toBe(false);
  expect(button("common.save").disabled).toBe(true);
  await act(async () => change("65536"));
  expect(button("common.save").disabled).toBe(true);
  await act(async () => change("51000"));
  await act(async () => button("common.cancel").click());
  expect(input.value).toBe("47474");
  expect(input.disabled).toBe(true);
  expect(mocks.update).not.toHaveBeenCalled();

  await act(async () => button("settings.editDiscoveryPort").click());
  await act(async () => change("51000"));
  expect(button("common.save").disabled).toBe(false);
  mocks.update.mockResolvedValue(true);
  await act(async () =>
    input.form!.dispatchEvent(
      new Event("submit", { bubbles: true, cancelable: true }),
    ),
  );
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { discovery_port: 51000 },
    "connection",
  );
  expect(input.disabled).toBe(true);
});

it("defaults to off and saves each explicit voice forwarding choice", async () => {
  controller.settings!.calls_enabled = true;
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const select = host.querySelector<HTMLSelectElement>("#setting-voice-relay")!;
  expect(select.value).toBe("off");
  for (const value of ["auto", "always", "off"]) {
    await act(async () => {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.update).toHaveBeenLastCalledWith(
      { voice_relay: value },
      "assistance",
    );
  }
});

it("pauses uploads without resetting saved choices or incoming help", async () => {
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>("#setting-assistance-enabled")!
      .click(),
  );
  const [patch, page] = mocks.update.mock.calls[0];
  expect(page).toBe("assistance");
  expect(patch.assistance).toEqual({
    enabled: false,
    messages: true,
    files: true,
    metered_files: false,
    sharers_only: false,
    receive_messages: true,
    receive_files: true,
    receive_calls: true,
  });
  Object.assign(controller.settings!, patch);
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(
    host.querySelector<HTMLSelectElement>("#setting-assistance-files")!
      .disabled,
  ).toBe(true);
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  expect(
    host.querySelector<HTMLButtonElement>("#setting-assistance-receive_files")!
      .disabled,
  ).toBe(false);
  expect(host.querySelector("#setting-assistance-enabled")).toBeNull();
  expect(host.querySelector("details")!.open).toBe(false);
});

it("refreshes cost after a stale temporary exception without granting on another network", async () => {
  mocks.status.mockResolvedValueOnce({
    network_cost: "restricted",
    paused: true,
    override_enabled: false,
  });
  mocks.override.mockRejectedValueOnce(new Error("network changed"));
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const button = (label: string) =>
    Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === label,
    )!;
  await act(async () => button("members.fileSharingAllow").click());
  expect(mocks.override).toHaveBeenCalledWith("alice", "restricted", true);
  await act(async () => button("common.retry").click());
  expect(mocks.status).toHaveBeenCalledTimes(2);
  expect(mocks.override).toHaveBeenCalledTimes(1);
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(button("members.fileSharingAllow")).toBeUndefined();
});

it("keeps mailbox send, receive and hosting independent and unselected by default", async () => {
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  const toggle = (key: string) =>
    host.querySelector<HTMLButtonElement>("#setting-mailbox-" + key)!;
  expect(toggle("send").getAttribute("aria-checked")).toBe("false");
  expect(toggle("receive").getAttribute("aria-checked")).toBe("false");
  expect(toggle("host")).toBeNull();
  await act(async () => toggle("receive").click());
  expect(mocks.update).toHaveBeenCalledWith(
    {
      peer_mailbox: {
        send: false,
        receive: true,
        host: false,
        helper: "",
        clients: [],
        correspondents: [],
      },
    },
    "delivery",
  );
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(toggle("host").getAttribute("aria-checked")).toBe("false");
  await act(async () => toggle("host").click());
  expect(mocks.update).toHaveBeenCalledWith(
    {
      peer_mailbox: expect.objectContaining({
        host: true,
        send: false,
        receive: false,
      }),
    },
    "assistance",
  );
});

it("requires explicit confirmation before clearing hosted messages", async () => {
  controller.settings!.peer_mailbox = {
    host: true,
    send: false,
    receive: false,
    helper: "",
    clients: [],
    correspondents: [],
  };
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const toggle = host.querySelector<HTMLButtonElement>(
    "#setting-mailbox-host",
  )!;
  const pressDialog = async (label: string) =>
    act(async () =>
      Array.from(
        document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button'),
      )
        .find((b) => b.textContent === label)!
        .click(),
    );
  await act(async () => toggle.click());
  expect(mocks.update).not.toHaveBeenCalled();
  await pressDialog("common.cancel");
  expect(mocks.update).not.toHaveBeenCalled();
  await act(async () => toggle.click());
  await pressDialog("settings.stopHosting");
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { peer_mailbox: expect.objectContaining({ host: false }) },
    "assistance",
  );
});

it("pins previously chosen devices and offers only live LAN clients for new grants", async () => {
  const id = "a".repeat(32),
    other = "b".repeat(32);
  const peer = {
    name: "Desk",
    user_id: id,
    discovered_on_lan: true,
    online: true,
    post_office: false,
  };
  mocks.peers = [
    peer,
    { ...peer, user_id: "c".repeat(32), post_office: true },
    { ...peer, user_id: "d".repeat(32), online: false },
    { ...peer, user_id: "e".repeat(32), discovered_on_lan: false },
  ];
  const policy = {
    send: true,
    receive: false,
    helper: "f".repeat(32),
    host: false,
    clients: [],
    correspondents: [other],
  };
  controller.settings!.peer_mailbox = policy;
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  const helper = host.querySelector<HTMLSelectElement>(
    "#setting-mailbox-helper",
  )!;
  expect(Array.from(helper.options, (o) => o.value)).toEqual([
    "",
    policy.helper,
    id,
  ]);
  expect(helper.value).toBe(policy.helper);
  expect(helper.selectedOptions[0].disabled).toBe(true);
  expect(host.textContent).toContain("settings.mailbox.unavailable");
  await act(async () => {
    helper.value = id;
    helper.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledWith(
    { peer_mailbox: { ...policy, helper: id } },
    "delivery",
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[title="' + other + '"]')!
      .click(),
  );
  expect(mocks.update).toHaveBeenCalledWith(
    { peer_mailbox: { ...policy, correspondents: [] } },
    "delivery",
  );
});

it("limits cached attachments to declared sharers only when explicitly selected", async () => {
  const renderAssistance = async () =>
    act(async () =>
      root.render(createElement(AssistanceSettings, { controller })),
    );
  const toggle = () =>
    host.querySelector<HTMLButtonElement>("#setting-assistance-sharers-only")!;
  await renderAssistance();
  expect(toggle().getAttribute("aria-checked")).toBe("false");
  await act(async () => toggle().click());
  const [patch, category] = mocks.update.mock.calls[0];
  expect(category).toBe("assistance");
  expect(patch.assistance).toMatchObject({
    sharers_only: true,
    files: true,
    receive_files: true,
  });
  controller.settings!.assistance = { ...patch.assistance, files: false };
  await renderAssistance();
  expect(toggle().disabled).toBe(true);
  expect(toggle().getAttribute("aria-checked")).toBe("true");
});

it("edits discovery and delivery independently, including an unavailable preferred office", async () => {
  mocks.peers = [
    {
      user_id: "office",
      name: "LAN office",
      post_office: true,
      discovered_on_lan: true,
      online: true,
    },
  ];
  controller.settings!.bridge_hub_id = "away";
  const toggle = async (id: string) =>
    act(async () =>
      host.querySelector<HTMLButtonElement>("#setting-" + id)!.click(),
    );
  await act(async () =>
    root.render(createElement(DiscoverySettings, { controller })),
  );
  await toggle("bridge-discovery");
  expect(mocks.update).toHaveBeenLastCalledWith(
    { bridge_discovery_enabled: false },
    "connection",
  );
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  for (const option of [
    "post-office-send",
    "post-office-receive",
    "post-office",
  ]) {
    await toggle(option);
    expect(mocks.update).toHaveBeenLastCalledWith(
      { [option.replace(/-/g, "_") + "_enabled"]: false },
      "delivery",
    );
  }
  const hub = host.querySelector<HTMLSelectElement>("#setting-bridge-hub")!;
  const issuer = host.querySelector<HTMLSelectElement>(
    "#setting-call-turn-office",
  )!;
  expect(issuer.value).toBe("");
  expect(issuer.disabled).toBe(false);
  for (const field of [
    "calls_enabled",
    "post_office_send_enabled",
    "post_office_enabled",
    "physical_lan_only",
  ] as const) {
    const saved = controller.settings![field];
    controller.settings![field] = !saved;
    await act(async () =>
      root.render(createElement(DeliverySettings, { controller })),
    );
    expect(issuer.disabled).toBe(true);
    controller.settings![field] = saved;
  }
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  expect(issuer.disabled).toBe(false);
  for (const value of ["office", ""]) {
    act(() => {
      issuer.value = value;
      issuer.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.update).toHaveBeenLastCalledWith(
      { call_turn_office: value },
      "delivery",
    );
  }
  expect(host.querySelector("#setting-alternate-turn-office")).toBeNull();
  controller.settings!.call_turn_office = "other";
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  const alternate = host.querySelector<HTMLSelectElement>(
    "#setting-alternate-turn-office",
  )!;
  act(() => {
    alternate.value = "office";
    alternate.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenLastCalledWith(
    { alternate_turn_office: "office" },
    "delivery",
  );
  expect(hub.value).toBe("away");
  expect(hub.selectedOptions[0].disabled).toBe(true);
  act(() => {
    hub.value = "office";
    hub.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenLastCalledWith(
    { bridge_hub_id: "office" },
    "delivery",
  );
});

it("keeps file upload policy separate from temporary cost exceptions", async () => {
  mocks.status
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValueOnce({
      network_cost: "restricted",
      paused: true,
      override_enabled: false,
    });
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  const click = async (label: string) =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === label)!
        .click(),
    );
  await click("common.retry");
  await click("members.fileSharingAllow");
  expect(mocks.override).toHaveBeenCalledWith("alice", "restricted", true);
  expect(mocks.status).toHaveBeenCalledTimes(3);
  expect(mocks.update).not.toHaveBeenCalled();
  const files = host.querySelector<HTMLSelectElement>(
    "#setting-assistance-files",
  )!;
  for (const value of ["off", "always", "auto"]) {
    act(() => {
      files.value = value;
      files.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.update).toHaveBeenLastCalledWith(
      {
        assistance: expect.objectContaining({
          files: value !== "off",
          metered_files: value === "always",
          receive_files: true,
        }),
      },
      "assistance",
    );
  }
});

it("adds a live device to mailbox correspondents without granting hosting", async () => {
  const id = "a".repeat(32);
  mocks.peers = [
    {
      name: "Desk",
      user_id: id,
      discovered_on_lan: true,
      online: true,
      post_office: false,
    },
  ];
  const policy = {
    send: true,
    receive: false,
    helper: "b".repeat(32),
    host: false,
    clients: [],
    correspondents: [],
  };
  controller.settings!.peer_mailbox = policy;
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  const add = host.querySelector<HTMLSelectElement>(
    "#setting-mailbox-correspondents",
  )!;
  act(() => {
    add.value = id;
    add.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledWith(
    { peer_mailbox: { ...policy, correspondents: [id] } },
    "delivery",
  );
});

it.each(["error", "paused"])(
  "ignores a late %s sharing result after an owner change",
  async (result) => {
    let finish!: () => void;
    mocks.status.mockReturnValueOnce(
      new Promise((resolve, reject) => {
        finish = () =>
          result === "error"
            ? reject(new Error("previous owner"))
            : resolve({
                paused: true,
                network_cost: "restricted",
                override_enabled: false,
              });
      }),
    );
    await act(async () =>
      root.render(createElement(AssistanceSettings, { controller })),
    );
    await act(async () =>
      root.render(
        createElement(AssistanceSettings, {
          controller: { ...controller, owner: "bob" },
        }),
      ),
    );
    expect(mocks.status).toHaveBeenLastCalledWith("bob");
    await act(async () => finish());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.textContent).not.toContain("members.fileSharingAllow");
  },
);

it("rejects an unknown upload or call policy", async () => {
  controller.settings!.calls_enabled = true;
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  for (const id of ["setting-assistance-files", "setting-voice-relay"]) {
    const select = host.querySelector<HTMLSelectElement>("#" + id)!;
    act(() => {
      select.value = "unknown";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }
  expect(mocks.update).not.toHaveBeenCalled();
});

it("shows session totals while paused and refreshes without changing saved permissions", async () => {
  mocks.status.mockResolvedValueOnce({
    network_cost: "restricted",
    paused: true,
    activity: {
      history: 17,
      files: 2048,
      calls: 30,
      mailbox: 50,
      pause_until: Date.now() / 1000 + 3600,
    },
  });
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(host.textContent).toContain("settings.assist.until");
  expect(host.textContent).toContain("settings.assist.uploaded 3 KB");
  expect(host.textContent).toContain("17 B");
  expect(host.textContent).toContain("2 KB");
  expect(host.textContent).not.toContain("members.fileSharingAllow");
  await act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === "settings.assist.refresh")!
      .click(),
  );
  expect(mocks.status).toHaveBeenCalledTimes(2);
  expect(host.textContent).not.toContain("settings.assist.until");
  expect(mocks.update).not.toHaveBeenCalled();
});

it("distinguishes a verified outgoing grant from a missing custody confirmation", async () => {
  controller.settings!.peer_mailbox = {
    send: true,
    host: false,
    receive: false,
    helper: "",
    clients: [],
    correspondents: [],
  };
  mocks.status.mockResolvedValueOnce({
    activity: { grant: 1700000000, held: 0 },
  });
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  expect(host.textContent).toContain(new Date(1700000000000).toLocaleString());
  expect(host.textContent).toContain("settings.assist.none");
  expect(host.textContent).toContain("settings.assist.deliveryHint");
});

it("refreshes on a tray change and releases the listener on leaving assistance", async () => {
  const stop = vi.fn();
  mocks.listen.mockResolvedValueOnce(stop);
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(mocks.listen).toHaveBeenCalledWith(
    "assistance-pause-changed",
    expect.any(Function),
  );
  const invalidate = mocks.listen.mock.calls[0][1];
  await act(async () => invalidate());
  expect(mocks.status).toHaveBeenCalledTimes(2);
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  expect(stop).toHaveBeenCalledTimes(1);
  await act(async () => invalidate());
  expect(mocks.status).toHaveBeenCalledTimes(2);
});

const activity = {
  history: 11,
  files: 12,
  calls: 13,
  mailbox: 14,
  pause_until: 0,
  grant: 0,
  held: 0,
};

it("includes all four uploads after automatic resume without enabling a metered override", async () => {
  mocks.status.mockResolvedValueOnce({
    network_cost: "restricted",
    paused: true,
    override_enabled: false,
    activity: { ...activity, pause_until: 1 },
  });
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(host.textContent).toContain("settings.assist.uploaded 50 B");
  expect(
    Array.from(host.querySelectorAll("dd"), (el) => el.textContent),
  ).toEqual(["11 B", "12 B", "13 B", "14 B"]);
  expect(host.textContent).not.toContain("settings.assist.until");
  expect(host.textContent).toContain("members.fileSharingAllow");
  expect(mocks.override).not.toHaveBeenCalled();
});

it("keeps a later tray observation when a manual refresh finishes out of order", async () => {
  let finish!: (value: unknown) => void;
  mocks.status
    .mockResolvedValueOnce({ activity })
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    )
    .mockResolvedValueOnce({
      activity: {
        ...activity,
        history: 111,
        pause_until: Date.now() / 1000 + 3600,
      },
    });
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const refresh = Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === "settings.assist.refresh",
  )!;
  await act(async () => refresh.click());
  expect(refresh.disabled).toBe(true);
  await act(async () => mocks.listen.mock.calls[0][1]());
  await act(async () => finish({ activity }));
  expect(host.textContent).toContain("settings.assist.uploaded 150 B");
  expect(host.textContent).toContain("settings.assist.until");
  expect(refresh.disabled).toBe(false);
});

it("removes outgoing confirmations on account change and ignores a late reply", async () => {
  controller.settings!.peer_mailbox = {
    send: true,
    host: false,
    receive: false,
    helper: "",
    clients: [],
    correspondents: [],
  };
  let finish!: (value: unknown) => void;
  const held = 1700000080;
  const grant = 1700000090;
  mocks.status
    .mockResolvedValueOnce({ activity: { ...activity, grant, held } })
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    )
    .mockResolvedValueOnce({ activity });
  await act(async () =>
    root.render(createElement(DeliverySettings, { controller })),
  );
  expect(
    Array.from(host.querySelectorAll("dd"), (el) => el.textContent),
  ).toEqual(
    [grant, held].map((seconds) => new Date(seconds * 1000).toLocaleString()),
  );
  await act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === "settings.assist.refresh")!
      .click(),
  );
  await act(async () =>
    root.render(
      createElement(DeliverySettings, {
        controller: { ...controller, owner: "bob" },
      }),
    ),
  );
  await act(async () => finish({ activity: { ...activity, grant, held } }));
  expect(mocks.status).toHaveBeenLastCalledWith("bob");
  expect(
    Array.from(host.querySelectorAll("dd"), (el) => el.textContent),
  ).toEqual(["settings.assist.none", "settings.assist.none"]);
  expect(mocks.listen).not.toHaveBeenCalled();
});

it("allows manual refresh when tray listener registration fails", async () => {
  mocks.listen.mockRejectedValueOnce(new Error("unavailable"));
  mocks.status
    .mockResolvedValueOnce({ activity })
    .mockRejectedValueOnce(new Error("locked"))
    .mockResolvedValueOnce({ activity: { ...activity, files: 22 } });
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const click = async (label: string) =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === label)!
        .click(),
    );
  await click("settings.assist.refresh");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).not.toContain("settings.assist.uploaded");
  await click("common.retry");
  expect(host.textContent).toContain("settings.assist.uploaded 60 B");
  expect(mocks.update).not.toHaveBeenCalled();
});

it("keeps session uploads visible when restoring protection on an unknown network", async () => {
  const snapshot = {
    network_cost: "unknown",
    paused: true,
    override_enabled: false,
    activity,
  };
  mocks.status
    .mockResolvedValueOnce({
      ...snapshot,
      paused: false,
      override_enabled: true,
    })
    .mockResolvedValueOnce(snapshot);
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  expect(host.textContent).toContain("members.fileSharingAllowed");
  await act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === "members.fileSharingProtect")!
      .click(),
  );
  expect(mocks.override).toHaveBeenCalledWith("alice", "unknown", false);
  expect(host.textContent).toContain("members.fileSharingUnknown");
  expect(host.textContent).toContain("settings.assist.uploaded 50 B");
  expect(mocks.update).not.toHaveBeenCalled();
});

it("saves a daily preset independently and validates custom MiB before saving", async () => {
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const select = host.querySelector<HTMLSelectElement>(
    "#setting-assistance-daily",
  )!;
  expect(select.value).toBe("0");
  const choose = async (value: string) =>
    act(async () => {
      select.value = value;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
  await choose("1024");
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    {
      assistance: expect.objectContaining({
        daily_limit_mib: 1024,
        receive_files: true,
      }),
    },
    "assistance",
  );
  expect(select.value).toBe("0");
  await choose("custom");
  const input = host.querySelector<HTMLInputElement>('input[type="number"]')!;
  const change = async (value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const save = Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === "common.save",
  )!;
  for (const value of ["0", "1.5", "1048577", ""]) {
    await change(value);
    expect(save.disabled).toBe(true);
  }
  await change("71");
  await act(async () => save.click());
  expect(mocks.update).toHaveBeenLastCalledWith(
    { assistance: expect.objectContaining({ daily_limit_mib: 71 }) },
    "assistance",
  );
});

it("keeps the saved daily limit when a custom edit is cancelled or unchanged", async () => {
  controller.settings!.assistance = {
    enabled: true,
    messages: true,
    files: true,
    metered_files: false,
    receive_messages: true,
    receive_files: true,
    receive_calls: true,
    daily_limit_mib: 71,
  };
  await act(async () =>
    root.render(createElement(AssistanceSettings, { controller })),
  );
  const select = host.querySelector<HTMLSelectElement>(
    "#setting-assistance-daily",
  )!;
  const custom = async () => {
    await act(async () => {
      select.value = "custom";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const input = host.querySelector<HTMLInputElement>(
      'input[aria-label="settings.assist.daily (MiB)"]',
    )!;
    expect(input.value).toBe("71");
    return input;
  };
  const click = async (key: string) =>
    act(async () => {
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === key)!
        .click();
    });
  const input = await custom();
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "123");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(input.value).toBe("123");
  await click("common.cancel");
  expect(select.value).toBe("71");
  await custom();
  await click("common.save");
  expect(select.value).toBe("71");
  expect(mocks.update).not.toHaveBeenCalled();
});

it("shows exhausted daily credit separately and grants extra only until the native reset", async () => {
  const reset = Math.floor(Date.now() / 1000) + 1800;
  const policy = {
    enabled: true,
    messages: false,
    files: true,
    metered_files: false,
    receive_messages: true,
    receive_files: true,
    receive_calls: false,
    daily_limit_mib: 1,
  };
  controller.settings!.assistance = policy;
  mocks.status.mockResolvedValue({
    activity: {
      history: 7,
      files: 0,
      calls: 0,
      mailbox: 0,
      pause_until: 0,
      daily_limit: 1048576,
      daily_used: 1048576,
      daily_reset: reset,
    },
  });
  const renderPanel = async () =>
    act(async () =>
      root.render(createElement(AssistanceSettings, { controller })),
    );
  await renderPanel();
  expect(host.textContent).toContain("settings.assist.uploaded 7 B");
  expect(host.textContent).toContain("settings.assist.remaining 0 B");
  expect(host.textContent).toContain("settings.assist.exhausted");
  const extra = () =>
    Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "settings.assist.extra",
    );
  // A panel can remain open across midnight before the native refresh arrives.
  const clock = vi.spyOn(Date, "now").mockReturnValue(reset * 1000);
  try {
    await act(async () => extra()!.click());
    expect(mocks.update).not.toHaveBeenCalled();
  } finally {
    clock.mockRestore();
  }
  await act(async () => extra()!.click());
  const assistance = { ...policy, daily_extra_until: reset };
  expect(mocks.update).toHaveBeenCalledExactlyOnceWith(
    { assistance },
    "assistance",
  );
  controller.settings!.assistance = assistance;
  await renderPanel();
  expect(extra()).toBeUndefined();
  expect(host.textContent).toContain("settings.assist.added");
});
