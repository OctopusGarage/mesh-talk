// @vitest-environment jsdom
import { calls, linkedInput } from "@/lib/api/calls";
import { useSettings } from "@/store/settings";
import {
  LinkedView,
  dispatchLinkedView,
  type ViewState,
} from "@/store/linkedView";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { setLanguage } from "@/lib/i18n";
import {
  chat,
  type DeviceDirectory,
  type DeviceSyncStatus,
} from "@/lib/api/chat";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { usePresence } from "@/store/presence";
import { LinkedViewDialog } from "./LinkedViewDialog";
import { PersonalHeader } from "./ConversationHeaders";

vi.mock("./SettingsDialog", () => ({
  SettingsDialog: ({
    initialTarget,
    onCloseAutoFocus,
    onOpenChange,
  }: {
    initialTarget: { controlId: string };
    onCloseAutoFocus: (event: Event) => void;
    onOpenChange: (open: boolean) => void;
  }) =>
    createElement(
      "button",
      {
        "data-settings": initialTarget.controlId,
        onClick: () => {
          onOpenChange(false);
          onCloseAutoFocus(new Event("close", { cancelable: true }));
        },
      },
      "close settings",
    ),
}));
vi.mock("./LinkDeviceDialog", () => ({
  LinkDeviceDialog: () => createElement("button", null, "Link a device"),
}));
const directory = (names: Record<string, string> = {}): DeviceDirectory => ({
  names,
  info: {},
  phones: [],
  revoked: [],
});
async function detail(panel: HTMLElement, id: string) {
  const row = panel.querySelector<HTMLButtonElement>(
    `button[data-device-id="${id}"]`,
  );
  expect(row).toBeTruthy();
  await act(async () => row!.click());
  return panel.querySelector<HTMLElement>('[data-testid="device-details"]')!;
}
async function back(panel: HTMLElement) {
  await act(async () =>
    panel
      .querySelector<HTMLButtonElement>(
        '[data-testid="device-details"] button',
      )!
      .click(),
  );
}
let host: HTMLDivElement;
let root: Root;
const status = (
  device_id: string,
  phase: DeviceSyncStatus["phase"] = "offline",
): DeviceSyncStatus => ({
  device_id,
  phase,
  pending_attachments: 0,
  error: null,
});
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  setLanguage("en");
  useAuth.setState({
    user: { id: "owner" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
    generation: 1,
  });
  useChat.setState({
    myId: "this-device",
    myAccountId: "our-account",
    peers: [],
    ready: true,
  });
  usePresence.setState({
    map: {},
    unavailable: false,
    deviceHistory: undefined,
  });
  vi.spyOn(chat, "getDeviceSyncStatus").mockResolvedValue([]);
  vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue(directory());
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function render() {
  await act(async () => root.render(createElement(PersonalHeader)));
}
async function open() {
  const button = host.querySelector<HTMLButtonElement>(
    '[data-testid="personal-devices-trigger"]',
  );
  expect(button).not.toBeNull();
  await act(async () => button!.click());
  return document.querySelector<HTMLElement>(
    '[data-testid="personal-devices"]',
  )!;
}
it("keeps device details collapsed by default, with a useful single-device state", async () => {
  await render();
  expect(document.querySelector('[data-testid="personal-devices"]')).toBeNull();
  const panel = await open();
  expect(panel.textContent).toContain("This device");
  expect(panel.textContent).toContain("No other linked devices yet");
  expect(panel.textContent).toContain("Link a device");
});
it("shows offline certified devices and uses device presence independently of sync phase", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    status("online-device", "disabled"),
    status("old-device", "up_to_date"),
  ]);
  useChat.setState({
    peers: [
      {
        user_id: "online-device",
        account_id: "our-account",
        name: "Laptop",
        addr: "",
        post_office: false,
      },
      {
        user_id: "unrelated-device",
        account_id: "other-account",
        name: "Other person",
        addr: "",
        post_office: false,
      },
    ],
  });
  usePresence.setState({
    map: {
      "our-account": {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: "online-device",
            evidence: [
              {
                source: "authenticated",
                last_seen_secs: 0,
                expires_in_secs: 20,
              },
            ],
          },
        ],
      },
    },
  });
  await render();
  const panel = await open();
  expect(panel.textContent).toContain("Laptop");
  expect(panel.textContent).not.toContain("old-device");
  expect(panel.querySelector('[data-device-id="old-device"]')).not.toBeNull();
  expect(panel.textContent).not.toContain("Other person");
  expect(
    panel.querySelector('[data-device-id="online-device"]')?.textContent,
  ).toContain("Online");
  expect(
    panel.querySelector('[data-device-id="old-device"]')?.textContent,
  ).toContain("Offline");
  expect(panel.textContent).not.toContain("Prepare to share");
  const original = useSettings.getState();
  vi.stubGlobal("RTCPeerConnection", class {});
  const previous = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
  const picker = vi.fn();
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: picker },
  });
  try {
    await act(async () =>
      useSettings.setState({ owner: "owner", callsEnabled: true }),
    );
    expect(panel.textContent).not.toContain("Prepare to share");
    expect(panel.querySelector('[data-device-id="old-device"]')).not.toBeNull();
    await act(async () =>
      useSettings.setState({
        owner: "owner",
        local: {
          ...original.local,
          features: { ...original.local.features, remoteControl: true },
        },
        callsEnabled: true,
      }),
    );
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: {},
    });
    await detail(panel, "online-device");
    expect(panel.textContent).toContain(
      "Screen capture is unavailable on this device.",
    );
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getDisplayMedia: picker },
    });
    await act(async () => useSettings.setState({ callsEnabled: false }));
    await act(async () => useSettings.setState({ callsEnabled: true }));
    const buttons = [...panel.querySelectorAll("button")].filter(
      (b) => b.textContent === "Prepare to share",
    );
    expect(panel.querySelector('[data-stage="experimental"]')).not.toBeNull();
    expect(buttons).toHaveLength(1);
    await act(async () => buttons[0].click());
    expect(document.body.textContent).toContain("within one minute");
    expect(document.body.textContent).toContain("Experimental");
    await act(async () => {
      dispatchLinkedView({
        from: "online-device",
        payload:
          'linked-view/1 {"id":"11111111-1111-4111-8111-111111111111","type":"offer","sdp":"offer"}',
      });
    });
    expect(document.body.textContent).toContain("Choose screen or window");
    expect(picker).not.toHaveBeenCalled();
    await act(async () => useSettings.setState({ callsEnabled: false }));
    expect(document.body.textContent).toContain("Session ended");
    expect(document.body.textContent).toContain(
      "Calls are off on this computer",
    );
    await act(async () => useSettings.setState({ callsEnabled: true }));
    expect(document.body.textContent).toContain("Session ended");
    expect(document.body.textContent).not.toContain(
      "Calls are off on this computer",
    );
    expect(picker).not.toHaveBeenCalled();
  } finally {
    await act(async () => useSettings.setState(original));
    if (previous) Object.defineProperty(navigator, "mediaDevices", previous);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});
it("does not present sync status as a computer when the grant inventory is unavailable", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    status("unknown-link", "disabled"),
  ]);
  vi.mocked(chat.getDeviceDirectory).mockRejectedValue(
    new Error("unavailable"),
  );
  await render();
  const panel = await open();
  expect(panel.querySelector('[data-device-id="unknown-link"]')).toBeNull();
  expect(panel.textContent).toContain("Could not load linked devices");
});

it("reports roster errors without claiming there are no other linked devices", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockRejectedValue(
    new Error("unavailable"),
  );
  await render();
  const panel = await open();
  expect(panel.textContent).toContain("Could not load linked devices");
  expect(panel.textContent).not.toContain("No other linked devices yet");
});
it("retires a pending roster request when the account changes", async () => {
  let resolve!: (value: DeviceSyncStatus[]) => void;
  vi.mocked(chat.getDeviceSyncStatus).mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  await render();
  await act(async () =>
    useChat.setState({ myAccountId: "new-account", myId: "new-device" }),
  );
  await act(async () => resolve([status("previous-owner-device")]));
  const panel = await open();
  await detail(panel, "new-device");
  expect(panel.textContent).toContain("new-device");
  expect(panel.textContent).not.toContain("previous-owner-device");
});

it("removes account device details immediately on logout", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    status("private-device"),
  ]);
  await render();
  await open();
  await act(async () => useAuth.setState({ user: null, generation: 2 }));
  expect(
    host.querySelector('[data-testid="personal-devices-trigger"]'),
  ).toBeNull();
  expect(document.querySelector('[data-testid="personal-devices"]')).toBeNull();
});

it("scopes linked-device status reads to the originating desktop owner", async () => {
  await render();
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledWith("owner");
});

it("shows private hostnames for this device and offline linked devices", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("old-device")]);
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue(
    directory({
      "this-device": "Kingson-MacBook",
      "old-device": "Office-PC",
      "unrelated-device": "Private-other-host",
    }),
  );
  await render();
  const panel = await open();
  expect(
    panel.querySelector('[data-device-id="this-device"]')?.textContent,
  ).toContain("Kingson-MacBook");
  expect(
    panel.querySelector('[data-device-id="this-device"]')?.textContent,
  ).toContain("This device");
  expect(
    panel.querySelector('[data-device-id="old-device"]')?.textContent,
  ).toContain("Office-PC");
  expect(panel.textContent).not.toContain("Private-other-host");
  expect(chat.getDeviceDirectory).toHaveBeenCalledWith("owner", "our-account");
});

it("discards a pending private hostname read after account replacement", async () => {
  let resolve!: (value: DeviceDirectory) => void;
  vi.mocked(chat.getDeviceDirectory).mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  await render();
  await act(async () =>
    useChat.setState({ myAccountId: "new-account", myId: "new-device" }),
  );
  await act(async () =>
    resolve(directory({ "new-device": "Previous-account-private-host" })),
  );
  const panel = await open();
  expect(panel.textContent).not.toContain("Previous-account-private-host");
  expect(panel.textContent).toContain("This device");
});

it("pure sync status refreshes device status without rereading hostnames", async () => {
  const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
  await render();
  await open();
  const statuses = vi.mocked(chat.getDeviceSyncStatus).mock.calls.length;
  const names = vi.mocked(chat.getDeviceDirectory).mock.calls.length;
  await act(async () =>
    notifySyncInvalidation({
      owner: "owner",
      kind: "state",
      scope: "sync_status",
    }),
  );
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(statuses + 1);
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(names);
  await act(async () =>
    notifySyncInvalidation({
      owner: "other",
      kind: "state",
      scope: "sync_status",
    }),
  );
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(statuses + 1);
  for (const scope of ["documents", "read_receipts", undefined] as const) {
    await act(async () =>
      notifySyncInvalidation({ owner: "owner", kind: "state", scope }),
    );
  }
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(names + 2);
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(statuses + 2);
});

it("loads this device safety number only on demand", async () => {
  const safety = vi
    .spyOn(chat, "safetyNumber")
    .mockResolvedValue({ grouped: "this- device", words: ["amber", "basil"] });
  await render();
  const panel = await open();
  expect(safety).not.toHaveBeenCalled();
  await detail(panel, "this-device");
  const trigger = Array.from(panel.querySelectorAll("button")).find(
    (b) => b.textContent === "View my safety number",
  );
  expect(trigger).toBeDefined();
  await act(async () => trigger!.click());
  expect(safety).toHaveBeenCalledWith("this-device");
  expect(panel.textContent).toContain("this- device");
  expect(panel.textContent).toContain("amber");
  expect(panel.textContent).toContain("basil");
});

it("can retry a failed safety-number read by reopening the disclosure", async () => {
  const safety = vi
    .spyOn(chat, "safetyNumber")
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValueOnce({ grouped: "recovered", words: ["amber"] });
  await render();
  const panel = await open();
  await detail(panel, "this-device");
  const trigger = Array.from(panel.querySelectorAll("button")).find(
    (b) => b.textContent === "View my safety number",
  )!;
  await act(async () => trigger.click());
  expect(panel.querySelector('[data-testid="safety-number"]')).toBeNull();
  await act(async () => trigger.click());
  await act(async () => trigger.click());
  expect(safety).toHaveBeenCalledTimes(2);
  expect(panel.textContent).toContain("recovered");
});

it("hides only offline siblings at 72 hours, without implying unlinking", async () => {
  const now = 1900000000;
  vi.spyOn(Date, "now").mockReturnValue(now * 1000);
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    status("a"),
    status("b"),
  ]);
  const entries = new Map([
    ["a", now - 259200],
    ["b", now - 259199],
  ]);
  const history = { owner: "owner", account: "our-account", entries };
  usePresence.setState({ deviceHistory: history });
  await render();
  const panel = await open();
  expect(panel.querySelector('[data-device-id="a"]')).toBeNull();
  expect(panel.querySelector('[data-device-id="b"]')).not.toBeNull();
  vi.mocked(Date.now).mockReturnValue((now + 1) * 1000);
  await act(async () => {
    usePresence.setState({ deviceHistory: { ...history } });
  });
  expect(panel.querySelector('[data-device-id="b"]')).toBeNull();
  expect(panel.textContent).not.toContain("No other linked devices yet");
  expect(panel.textContent).toContain("This device");
  await act(async () => {
    usePresence.setState({
      map: {
        "our-account": {
          online: true,
          last_seen_secs: 0,
          devices: [
            {
              user_id: "a",
              evidence: [
                {
                  source: "authenticated",
                  expires_in_secs: 10,
                  last_seen_secs: 0,
                },
              ],
            },
          ],
        },
      },
    });
  });
  expect(panel.querySelector('[data-device-id="a"]')?.textContent).toContain(
    "Online",
  );
  await act(async () => {
    usePresence.setState({ deviceHistory: { ...history, owner: "different" } });
  });
  expect(panel.querySelector('[data-device-id="b"]')).not.toBeNull();
});

it("allows a routed sibling without fresh presence and revalidates membership on explicit retry", async () => {
  const original = useSettings.getState();
  const roster = [
    status("relay"),
    status("direct"),
    status("none"),
    status("wrong"),
  ];
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue(roster);
  vi.stubGlobal("RTCPeerConnection", class {});
  const ice = vi
    .spyOn(calls, "iceServers")
    .mockRejectedValue(new Error("offline"));
  const signal = vi.spyOn(calls, "signal").mockResolvedValue();
  useSettings.setState({
    owner: "owner",
    local: {
      ...original.local,
      features: { ...original.local.features, remoteControl: true },
    },
    callsEnabled: true,
  });
  useChat.setState({
    peers: roster.map(({ device_id }) => ({
      user_id: device_id,
      name: "Home PC",
      addr: "",
      post_office: false,
      account_id: device_id === "wrong" ? "other-account" : "our-account",
      directly_reachable: device_id === "direct",
      relay_call_available: device_id === "relay" || device_id === "wrong",
    })),
  });
  usePresence.setState({
    deviceHistory: {
      owner: "owner",
      account: "our-account",
      entries: new Map([["relay", Math.floor(Date.now() / 1000) - 120]]),
    },
    map: {
      "our-account": {
        online: true,
        last_seen_secs: 0,
        devices: ["none", "wrong"].map((user_id) => ({
          user_id,
          evidence: [
            {
              source: "authenticated" as const,
              last_seen_secs: 0,
              expires_in_secs: 20,
            },
          ],
        })),
      },
    },
  });
  try {
    await render();
    const panel = await open();
    const view = () =>
      [...panel.querySelectorAll("button")].find(
        (b) => b.textContent === "View screen",
      );
    await detail(panel, "direct");
    expect(view()).toBeDefined();
    await back(panel);
    for (const id of ["none", "wrong"]) {
      const row = await detail(panel, id);
      expect(row.textContent).toContain("Online");
      expect(row.textContent).toContain("No known route");
      expect(view()).toBeUndefined();
      await back(panel);
    }
    const relay = await detail(panel, "relay");
    expect(relay.textContent).toContain("Offline");
    expect(relay.textContent).toContain("2m ago");
    expect(relay.textContent).not.toContain("No known route");
    expect(ice).not.toHaveBeenCalled();
    await act(async () => view()!.click());
    expect(document.body.textContent).toContain("Home PC");
    expect(ice).toHaveBeenCalledTimes(1);
    const retry = [...document.querySelectorAll("button")].find(
      (b) => b.textContent === "Retry",
    )!;
    const before = vi.mocked(chat.getDeviceSyncStatus).mock.calls.length;
    vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([]);
    await act(async () => retry.click());
    expect(
      vi.mocked(chat.getDeviceSyncStatus).mock.calls.length,
    ).toBeGreaterThan(before);
    const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
    const refresh = () =>
      act(async () =>
        notifySyncInvalidation({
          owner: "owner",
          kind: "state",
          scope: "sync_status",
        }),
      );
    await refresh();
    expect(document.body.textContent).toContain(
      "This device is no longer available",
    );
    vi.mocked(chat.getDeviceSyncStatus).mockRejectedValueOnce(
      new Error("offline"),
    );
    await refresh();
    expect(document.body.textContent).toContain(
      "Could not confirm linked devices",
    );
    vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue(roster);
    await refresh();
    expect(document.body.textContent).toContain("Session ended");
    expect(document.body.textContent).not.toContain(
      "Could not confirm linked devices",
    );
    expect(ice).toHaveBeenCalledTimes(1);
    expect(
      signal.mock.calls.some(([, payload]) => payload.includes('"offer"')),
    ).toBe(false);
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((b) => b.textContent === "Close")!
        .click(),
    );
    expect(document.activeElement).toBe(
      host.querySelector("[data-testid=personal-devices-trigger]"),
    );
  } finally {
    await act(async () => useSettings.setState(original));
  }
});

it.each(["Windows NT 10.0", "X11; Linux x86_64"])(
  "offers controller verification without enabling host input on %s",
  async (userAgent) => {
    const original = useSettings.getState();
    vi.stubGlobal("isTauri", true);
    vi.stubGlobal("RTCPeerConnection", class {});
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(userAgent);
    vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("host")]);
    useChat.setState({
      peers: [
        {
          user_id: "host",
          account_id: "our-account",
          post_office: false,
          addr: "",
          name: "Home Mac",
          directly_reachable: true,
        },
      ],
    });
    useSettings.setState({
      owner: "owner",
      local: {
        ...original.local,
        features: { ...original.local.features, remoteControl: true },
      },
      callsEnabled: true,
    });
    const verify = vi
      .spyOn(linkedInput, "verifyController")
      .mockRejectedValue(new Error("canceled"));
    const grant = vi.spyOn(linkedInput, "authorize");
    const signal = vi.spyOn(calls, "signal").mockResolvedValue();
    try {
      await render();
      const panel = await open();
      const control = (container: ParentNode) =>
        [...container.querySelectorAll("button")].find(
          (b) => b.textContent === "Remote control",
        )!;
      await detail(panel, "host");
      await act(async () => control(panel).click());
      expect(document.body.textContent).toContain("Home Mac");
      expect(verify).not.toHaveBeenCalled();
      await act(async () => control(document).click());
      expect(verify).toHaveBeenCalledExactlyOnceWith("owner", "host");
      expect(document.body.textContent).toContain(
        "Verification did not finish on this PC",
      );
      expect(document.body.textContent).not.toContain("Check connectivity");
      expect(grant).not.toHaveBeenCalled();
      expect(signal).not.toHaveBeenCalled();
      expect(document.body.textContent).toContain("Retry");
    } finally {
      await act(async () => useSettings.setState(original));
    }
  },
);

it.each(["playback", "disconnect"] as const)(
  "clears dimensions and offers an explicit retry after %s failure",
  (failure) => checkViewerRetry(failure),
);

it.each(["recover", "hide", "offline", "expired", "unlinked"] as const)(
  "bounds foreground recovery on %s",
  async (mode) => {
    vi.useFakeTimers();
    try {
      await checkViewerRetry("disconnect", mode);
    } finally {
      vi.useRealTimers();
    }
  },
);

it.each(["monitor", "retry"])(
  "keeps a downgraded visit view-only on %s",
  async (mode) => {
    const requests: boolean[] = [];
    let publish!: (state: ViewState) => void;
    const start = vi
      .spyOn(LinkedView.prototype, "start")
      .mockImplementation(function (this: LinkedView) {
        const visit = this as unknown as {
          requestInput: boolean;
          update: (state: ViewState) => void;
        };
        requests.push(visit.requestInput);
        publish = visit.update;
        return true;
      });
    const close = vi
      .spyOn(LinkedView.prototype, "close")
      .mockImplementation(() => {});
    try {
      await act(async () =>
        root.render(
          createElement(LinkedViewDialog, {
            owner: "owner",
            peer: "host",
            host: false,
            allowed: true,
            requestInput: true,
            dismiss: vi.fn(),
          }),
        ),
      );
      const localId = document.querySelector("[data-requester-id]")!;
      await act(async () =>
        localId.closest("details")!.querySelector("summary")!.click(),
      );
      expect(localId.textContent).toBe("this-device");
      expect(localId.closest("details")!.open).toBe(true);
      await act(async () =>
        publish({ phase: "viewing", control: true, monitors: 2 }),
      );
      await act(async () =>
        publish({ phase: "viewing", control: false, monitors: 2 }),
      );
      if (mode === "monitor") {
        const selector = document.querySelector("select")!;
        await act(async () => {
          selector.value = "1";
          selector.dispatchEvent(new Event("change", { bubbles: true }));
        });
      } else {
        await act(async () => publish({ phase: "failed" }));
        expect(document.body.textContent).not.toContain(
          "Control allows clicks",
        );
        await act(async () =>
          Array.from(document.querySelectorAll("button"))
            .find((button) => button.textContent === "Retry")!
            .click(),
        );
      }
      expect(requests).toEqual([true, false]);
    } finally {
      await act(async () => root.render(null));
      start.mockRestore();
      close.mockRestore();
    }
  },
);
async function checkViewerRetry(
  failure: "playback" | "disconnect",
  mode?: "recover" | "hide" | "offline" | "expired" | "unlinked",
) {
  vi.spyOn(calls, "iceServers").mockResolvedValue([]);
  vi.spyOn(calls, "signal").mockResolvedValue();
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("host")]);
  vi.stubGlobal("MediaStream", class {});
  const track = {
    kind: "video",
    readyState: "live",
    muted: false,
    stop: vi.fn(),
  };
  const connection = {
    addTransceiver: vi.fn(),
    createOffer: () => new Promise(() => {}),
    connectionState: "connected",
    onconnectionstatechange: undefined as undefined | (() => void),
    close: vi.fn(),
    ontrack: undefined as
      undefined | ((event: { track: typeof track }) => void),
  };
  vi.stubGlobal("RTCPeerConnection", function () {
    return connection;
  });
  await act(async () => {
    root.render(
      createElement(LinkedViewDialog, {
        owner: "owner",
        peer: "host",
        host: false,
        allowed: true,
        dismiss: vi.fn(),
      }),
    );
  });
  await act(async () => connection.ontrack!({ track }));
  const player = document.querySelector("video")!;
  const size = async (width: number, height: number) => {
    Object.defineProperties(player, {
      videoWidth: { configurable: true, value: width },
      videoHeight: { configurable: true, value: height },
    });
    await act(async () => {
      player.dispatchEvent(new Event("resize"));
    });
  };
  await size(1920, 1080);
  await act(async () => {
    player.dispatchEvent(new Event("loadeddata"));
  });
  expect(document.body.textContent).toContain("1920 × 1080");
  await size(1280, 720);
  expect(document.body.textContent).toContain("1280 × 720");
  await act(async () => {
    if (failure === "playback") player.dispatchEvent(new Event("error"));
    else {
      connection.connectionState = "disconnected";
      connection.onconnectionstatechange!();
    }
  });
  const message =
    failure === "playback" ? "Screen updates stopped" : "Connection lost";
  expect(document.body.textContent).toContain(message);
  expect(document.body.textContent).not.toContain("1280 × 720");
  expect(track.stop).toHaveBeenCalledOnce();
  if (mode) {
    expect(document.body.textContent).toContain("Reconnecting");
    expect(document.body.textContent).toContain("Retry now");
    if (mode === "hide")
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
    if (mode === "unlinked")
      vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([]);
    if (mode === "offline" || mode === "expired")
      vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(mode === "expired" ? 31000 : 2600);
    });
    if (mode === "offline") {
      expect(connection.addTransceiver).toHaveBeenCalledTimes(1);
      vi.spyOn(navigator, "onLine", "get").mockReturnValue(true);
      await act(async () => {
        window.dispatchEvent(new Event("online"));
      });
    }
    expect(connection.addTransceiver).toHaveBeenCalledTimes(
      mode === "recover" || mode === "offline" ? 2 : 1,
    );
    await act(async () => {
      window.dispatchEvent(new Event("online"));
    });
    expect(connection.addTransceiver).toHaveBeenCalledTimes(
      mode === "recover" || mode === "offline" ? 2 : 1,
    );
    if (mode === "recover") {
      for (const delay of [5000, 10000, 20000]) {
        connection.connectionState = "connected";
        await act(async () => connection.ontrack!({ track }));
        await act(async () => {
          document
            .querySelector("video")!
            .dispatchEvent(new Event("loadeddata"));
        });
        const attempts = connection.addTransceiver.mock.calls.length;
        await act(async () => {
          connection.connectionState = "disconnected";
          connection.onconnectionstatechange!();
        });
        await act(async () => {
          await vi.advanceTimersByTimeAsync(delay - 1);
        });
        expect(connection.addTransceiver).toHaveBeenCalledTimes(attempts);
        await act(async () => {
          await vi.advanceTimersByTimeAsync(1);
        });
        expect(connection.addTransceiver).toHaveBeenCalledTimes(
          Math.min(4, attempts + 1),
        );
      }
    }
    return;
  }
  const retry = [...document.querySelectorAll("button")].find(
    (b) => b.textContent === (failure === "disconnect" ? "Retry now" : "Retry"),
  )!;
  await act(async () => retry.click());
  await act(async () => {
    window.dispatchEvent(new Event("online"));
  });
  expect(connection.addTransceiver).toHaveBeenCalledTimes(2);
  await size(640, 360);
  expect(document.body.textContent).not.toContain(message);
  expect(document.body.textContent).not.toContain("640 × 360");
}

it("offers only the local opt-in when remote viewing is off", async () => {
  const original = useSettings.getState();
  vi.stubGlobal("isTauri", true);
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("home")]);
  const signal = vi.spyOn(calls, "signal");
  useSettings.setState({
    owner: "owner",
    local: {
      ...original.local,
      features: { ...original.local.features, remoteControl: false },
    },
    callsEnabled: true,
  });
  try {
    await render();
    const panel = await open();
    await detail(panel, "home");
    expect(panel.textContent).toContain("Remote viewing is off");
    expect(panel.textContent).not.toContain("View screen");
    const lost = [...panel.querySelectorAll("summary")].find((item) =>
      item.textContent?.includes("Lost or compromised device?"),
    )!;
    await act(async () => lost.click());
    expect(lost.closest("details")!.textContent).toContain(
      "You cannot revoke just one linked computer.",
    );
    expect(lost.closest("details")!.textContent).toContain(
      "Sync & security → Re-key",
    );
    expect(panel.querySelector("[data-testid=confirm-rekey]")).toBeNull();
    await act(async () =>
      Array.from(panel.querySelectorAll("button"))
        .find((b) => b.textContent === "Remote access settings")!
        .click(),
    );
    expect(
      document.querySelector(
        '[data-settings="setting-early-access-remoteControl"]',
      ),
    ).toBeTruthy();
    expect(signal).not.toHaveBeenCalled();
    expect(useSettings.getState().local.features.remoteControl).toBe(false);
  } finally {
    await act(async () => useSettings.setState(original));
  }
});
it("distinguishes local call settings, WebRTC support and a missing route without contacting a peer", async () => {
  const original = useSettings.getState();
  vi.stubGlobal("isTauri", true);
  vi.stubGlobal("RTCPeerConnection", class {});
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("home")]);
  const signal = vi.spyOn(calls, "signal");
  const ice = vi.spyOn(calls, "iceServers");
  useSettings.setState({
    owner: "owner",
    local: {
      ...original.local,
      features: { ...original.local.features, remoteControl: true },
    },
    callsEnabled: false,
  });
  try {
    await render();
    const panel = await open();
    await detail(panel, "home");
    expect(panel.textContent).toContain("Remote access settings");
    expect(panel.textContent).toContain("Calls are off on this computer");
    expect(panel.textContent).not.toContain("No known route");
    expect(panel.textContent).not.toContain("View screen");
    vi.stubGlobal("RTCPeerConnection", undefined);
    await act(async () => useSettings.setState({ callsEnabled: true }));
    expect(panel.textContent).toContain("WebRTC");
    expect(panel.textContent).not.toContain("No known route");
    vi.stubGlobal("RTCPeerConnection", class {});
    await act(async () => useChat.setState({ peers: [] }));
    expect(panel.textContent).toContain("No known route");
    expect(panel.textContent).not.toContain("View screen");
    expect(ice).not.toHaveBeenCalled();
    expect(signal).not.toHaveBeenCalled();
    await act(async () =>
      Array.from(panel.querySelectorAll("button"))
        .find((b) => b.textContent === "Remote access settings")!
        .click(),
    );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          '[data-settings="setting-remote-view"]',
        )!
        .click(),
    );
    expect(document.activeElement).toBe(
      host.querySelector("[data-testid=personal-devices-trigger]"),
    );
  } finally {
    await act(async () => useSettings.setState(original));
  }
});

it.each(["host", "peer"])(
  "requires a host gesture to approve sharing and keeps the current display when a change is cancelled until the %s ends the visit",
  async (endedBy) => {
    const platform = await import("@/lib/platform");
    vi.spyOn(platform, "supportsLinkedInputHost").mockReturnValue(true);
    let publish!: (state: ViewState) => void;
    vi.spyOn(LinkedView.prototype, "start").mockImplementation(function (
      this: LinkedView,
    ) {
      publish = (this as unknown as { update: typeof publish }).update;
      return true;
    });
    const approve = vi
      .spyOn(LinkedView.prototype, "approve")
      .mockResolvedValue();
    const change = vi
      .spyOn(LinkedView.prototype, "changeDisplay")
      .mockResolvedValueOnce(false)
      .mockResolvedValueOnce(true);
    const pause = vi
      .spyOn(LinkedView.prototype, "pauseInput")
      .mockImplementation(() => {});
    const close = vi
      .spyOn(LinkedView.prototype, "close")
      .mockImplementation(() => {});
    const dismiss = vi.fn();
    const click = async (name: string) =>
      act(async () =>
        Array.from(document.querySelectorAll("button"))
          .find((b) => b.textContent === name)!
          .click(),
      );
    await act(async () =>
      root.render(
        createElement(LinkedViewDialog, {
          owner: "owner",
          peer: "viewer",
          host: true,
          allowed: true,
          dismiss,
        }),
      ),
    );
    act(() => publish({ phase: "approve", requested: true }));
    expect(document.body.textContent).toContain("viewer wants to control");
    expect(document.body.textContent).toContain("Check the full device ID");
    expect(approve).not.toHaveBeenCalled();
    [...document.querySelectorAll("button")]
      .find((b) => b.textContent === "Allow keyboard and mouse")!
      .focus();
    await click("Allow keyboard and mouse");
    expect(approve).toHaveBeenCalledWith(true);
    act(() => publish({ phase: "connecting", choosingDisplay: true }));
    expect(document.activeElement?.textContent).toBe("Cancel");
    act(() => publish({ phase: "sharing", controlPending: true }));
    expect(document.body.textContent).not.toContain("Check the full device ID");
    expect(document.body.textContent).not.toContain("Sharing · View only");
    expect(document.body.textContent).toContain("Switch to view only");
    expect(document.body.textContent).not.toContain("Send clipboard");
    act(() => publish({ phase: "sharing", control: true }));
    await click("Switch to view only");
    expect(pause).toHaveBeenCalledOnce();
    act(() => publish({ phase: "sharing", canChangeDisplay: true }));
    await click("Choose screen or window");
    const warning = "The original display is still being shared.";
    expect(document.body.textContent).toContain(warning);
    expect(close).not.toHaveBeenCalled();
    await click("Choose screen or window");
    expect(change).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).not.toContain(warning);
    if (endedBy === "peer") {
      change.mockResolvedValueOnce(false);
      await click("Choose screen or window");
      expect(document.body.textContent).toContain(warning);
      act(() => publish({ phase: "ended", endReason: "peerEnded" }));
      expect(document.body.textContent).not.toContain(warning);
      expect(document.body.textContent).toContain(
        "The other computer ended the session.",
      );
      await click("Close");
    } else await click("Stop sharing");
    expect(close).toHaveBeenCalledOnce();
    expect(dismiss).toHaveBeenCalledOnce();
  },
);

it("keeps the Windows build in details and preserves names when reports are missing", async () => {
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    ...directory({ "this-device": "windows", old: "Study" }),
    info: {
      "this-device": {
        platform: "windows",
        client: "desktop",
        channel: "nightly",
        version: "1.2.3-nightly.42.1",
        systemVersion: "11 (26100)",
      },
    },
  });
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("old")]);
  await render();
  const panel = await open();
  expect(panel.textContent?.match(/Windows 11/g)).toHaveLength(1);
  expect(panel.textContent).not.toContain("26100");
  expect(panel.textContent).toContain("Nightly");
  const local = await detail(panel, "this-device");
  expect(local.textContent).toContain("Windows 11 (26100)");
  expect(local.textContent).toContain("1.2.3-nightly.42.1");
  await back(panel);
  const legacy = await detail(panel, "old");
  expect(legacy.textContent).toContain("Study");
  expect(legacy.textContent).not.toContain("Windows");
  expect(legacy.textContent).not.toContain("Nightly");
});

it("separates channels, grant-only phones, duplicate names, revocations and live evidence", async () => {
  const keys = ["phone-aaa111", "phone-bbb222"];
  const info = {
    platform: "iphone",
    client: "pwa",
    channel: "stable",
    version: "1.2.3",
    systemVersion: null,
  } as const;
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    ...directory({ "this-device": "Federer" }),
    phones: keys,
    revoked: ["retired"],
    info: {
      "this-device": {
        platform: "macos",
        client: "desktop",
        systemVersion: "15.5",
        version: "1.0.0",
        channel: "stable",
      },
      [keys[0]]: info,
      [keys[1]]: { ...info, channel: "dev" },
      orphan: { ...info, platform: "android" },
    },
  });
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    status("retired"),
    status(keys[0]),
  ]);
  await render();
  const panel = await open();
  expect(panel.textContent).toContain("macOS 15.5");
  expect(panel.textContent).not.toContain("Android");
  const ids = () =>
    Array.from(panel.querySelectorAll("button[data-device-id]"), (el) =>
      el.getAttribute("data-device-id"),
    );
  expect(ids()).toEqual(["this-device", ...keys]);
  const rows = panel.querySelectorAll<HTMLButtonElement>(
    "button[data-device-id]",
  );
  rows[0].focus();
  for (const [key, index] of [
    ["ArrowDown", 1],
    ["End", 2],
    ["ArrowUp", 1],
    ["Home", 0],
  ] as const) {
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", { key, bubbles: true }),
    );
    expect(document.activeElement).toBe(rows[index]);
  }
  expect(panel.textContent).toContain("Status unknown");
  expect(panel.textContent).toContain("aaa111");
  expect(panel.textContent).toContain("bbb222");
  expect(panel.textContent).toContain("iOS · PWA");
  expect(panel.textContent).toContain("Development");
  expect(panel.textContent).not.toContain(keys[1]);
  await act(async () =>
    usePresence.setState({
      map: {
        "our-account": {
          online: true,
          last_seen_secs: 0,
          devices: [
            {
              user_id: keys[1],
              evidence: [
                {
                  source: "authenticated",
                  last_seen_secs: 0,
                  expires_in_secs: 30,
                },
              ],
            },
          ],
        },
      },
    }),
  );
  expect(ids()).toEqual(["this-device", ...keys]);
  expect(host.textContent).toContain("2 online");
  const details = await detail(panel, keys[1]);
  expect(details.textContent).toContain(keys[1]);
  expect(details.textContent).toContain("PWA · 1.2.3 · Development");
  expect(details.textContent).not.toContain("Remote access");
  const writeText = vi.fn().mockResolvedValue(undefined);
  vi.stubGlobal(
    "navigator",
    Object.assign(Object.create(navigator), { clipboard: { writeText } }),
  );
  await act(async () =>
    details
      .querySelector<HTMLButtonElement>('[aria-label="Copy · Device ID"]')!
      .click(),
  );
  expect(writeText).toHaveBeenCalledWith(keys[1]);
  await back(panel);
  expect(document.activeElement).toBe(
    panel.querySelector('[data-device-id="phone-bbb222"]'),
  );
});

it("uses platform names for unnamed computers and tablets and keeps private names intact", async () => {
  const desktop = {
    client: "desktop",
    channel: "stable",
    version: "1.2.3",
    systemVersion: null,
  } as const;
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    ...directory({
      ubuntu: "linux",
      debian: "linux",
      fedora: "linux",
      laptop: "Kitchen",
    }),
    phones: ["tablet", "browser"],
    info: {
      "this-device": { ...desktop, platform: "macos" },
      tablet: { ...desktop, client: "pwa", platform: "ipad" },
      ubuntu: { ...desktop, platform: "ubuntu" },
      debian: { ...desktop, platform: "debian" },
      fedora: { ...desktop, platform: "fedora" },
      laptop: { ...desktop, platform: "macos" },
    },
  });
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue(
    ["ubuntu", "debian", "fedora", "laptop"].map((id) => status(id)),
  );
  await render();
  const panel = await open();
  for (const [id, label] of Object.entries({
    "this-device": "Mac",
    ubuntu: "Ubuntu",
    debian: "Debian",
    fedora: "Fedora",
    tablet: "iPad",
    browser: "PWA",
    laptop: "Kitchen",
  })) {
    const row = panel.querySelector(`button[data-device-id="${id}"]`)!;
    expect(row.querySelector("bdi")?.textContent).toBe(label);
  }
});

it("lets Escape return to the selected device and leaves unrelated shortcuts to their owner", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status("other")]);
  await render();
  const panel = await open();
  const row = () =>
    panel.querySelector<HTMLButtonElement>('button[data-device-id="other"]')!;
  const list = panel.querySelector("ul")!;
  const key = (target: Element, key: string, flags: KeyboardEventInit = {}) => {
    const event = new KeyboardEvent("keydown", {
      key,
      bubbles: true,
      cancelable: true,
      ...flags,
    });
    target.dispatchEvent(event);
    return event.defaultPrevented;
  };
  row().focus();
  expect(key(row(), "Home", { ctrlKey: true })).toBe(false);
  expect(key(row(), "Home", { metaKey: true })).toBe(false);
  expect(key(row(), "Home", { altKey: true })).toBe(false);
  expect(key(row(), "Tab")).toBe(false);
  expect(key(list, "Home")).toBe(false);
  expect(document.activeElement).toBe(row());
  list.scrollTop = 57;
  const details = await detail(panel, "other");
  expect(details.contains(document.activeElement)).toBe(true);
  await act(async () => {
    expect(key(document.activeElement!, "Escape")).toBe(true);
  });
  expect(panel.querySelector('[data-testid="device-details"]')).toBeNull();
  expect(document.activeElement).toBe(row());
  expect(panel.querySelector("ul")?.scrollTop).toBe(57);
});

it("returns focus to this device when the displayed web grant is revoked", async () => {
  const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    ...directory(),
    phones: ["tablet"],
  });
  await render();
  const panel = await open();
  const details = await detail(panel, "tablet");
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    ...directory(),
    revoked: ["tablet"],
  });
  await act(async () => {
    notifySyncInvalidation({ owner: "owner", kind: "state" });
  });
  expect(details.isConnected).toBe(false);
  expect(panel.querySelector('[data-device-id="tablet"]')).toBeNull();
  expect(document.activeElement).toBe(
    panel.querySelector('button[data-device-id="this-device"]'),
  );
});
