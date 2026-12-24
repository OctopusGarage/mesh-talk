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
import { chat, type DeviceSyncStatus } from "@/lib/api/chat";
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
  vi.spyOn(chat, "getDeviceHostnames").mockResolvedValue({});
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
  expect(panel.textContent).toContain("old-device");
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
    await act(async () => useSettings.setState({ callsEnabled: true }));
    expect(document.body.textContent).toContain("Session ended");
  } finally {
    await act(async () => useSettings.setState(original));
    if (previous) Object.defineProperty(navigator, "mediaDevices", previous);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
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
  vi.mocked(chat.getDeviceHostnames).mockResolvedValue({
    "this-device": "Kingson-MacBook",
    "old-device": "Office-PC",
    "unrelated-device": "Private-other-host",
  });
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
  expect(chat.getDeviceHostnames).toHaveBeenCalledWith("owner", "our-account");
});

it("discards a pending private hostname read after account replacement", async () => {
  let resolve!: (value: Record<string, string>) => void;
  vi.mocked(chat.getDeviceHostnames).mockReturnValueOnce(
    new Promise((done) => {
      resolve = done;
    }),
  );
  await render();
  await act(async () =>
    useChat.setState({ myAccountId: "new-account", myId: "new-device" }),
  );
  await act(async () =>
    resolve({ "new-device": "Previous-account-private-host" }),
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
  const names = vi.mocked(chat.getDeviceHostnames).mock.calls.length;
  await act(async () =>
    notifySyncInvalidation({
      owner: "owner",
      kind: "state",
      scope: "sync_status",
    }),
  );
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(statuses + 1);
  expect(chat.getDeviceHostnames).toHaveBeenCalledTimes(names);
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
  expect(chat.getDeviceHostnames).toHaveBeenCalledTimes(names + 2);
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(statuses + 2);
});

it("loads this device safety number only on demand", async () => {
  const safety = vi
    .spyOn(chat, "safetyNumber")
    .mockResolvedValue({ grouped: "this- device", words: ["amber", "basil"] });
  await render();
  const panel = await open();
  expect(safety).not.toHaveBeenCalled();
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
    const row = (id: string) =>
      panel.querySelector('[data-device-id="' + id + '"]')!;
    const view = (id: string) =>
      [...row(id).querySelectorAll("button")].find(
        (b) => b.textContent === "View screen",
      );
    expect(row("relay").textContent).toContain("Offline");
    expect(row("relay").textContent).toContain("2m ago");
    expect(view("direct")).toBeDefined();
    expect(row("relay").textContent).not.toContain("No known route");
    expect(row("none").textContent).toContain("Online");
    expect(row("none").textContent).toContain("No known route");
    expect(row("wrong").textContent).toContain("No known route");
    expect(view("none")).toBeUndefined();
    expect(view("wrong")).toBeUndefined();
    expect(ice).not.toHaveBeenCalled();
    await act(async () => view("relay")!.click());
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
    (b) => b.textContent === "Retry",
  )!;
  await act(async () => retry.click());
  await size(640, 360);
  expect(document.body.textContent).not.toContain(message);
  expect(document.body.textContent).not.toContain("640 × 360");
}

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

it("requires a host gesture to approve sharing and keeps the current display when a change is cancelled", async () => {
  const platform = await import("@/lib/platform");
  vi.spyOn(platform, "supportsLinkedInputHost").mockReturnValue(true);
  let publish!: (state: ViewState) => void;
  vi.spyOn(LinkedView.prototype, "start").mockImplementation(function (
    this: LinkedView,
  ) {
    publish = (this as unknown as { update: typeof publish }).update;
    return true;
  });
  const approve = vi.spyOn(LinkedView.prototype, "approve").mockResolvedValue();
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
  expect(approve).not.toHaveBeenCalled();
  await click("Allow keyboard and mouse");
  expect(approve).toHaveBeenCalledWith(true);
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
  await click("Stop sharing");
  expect(close).toHaveBeenCalledOnce();
  expect(dismiss).toHaveBeenCalledOnce();
});
