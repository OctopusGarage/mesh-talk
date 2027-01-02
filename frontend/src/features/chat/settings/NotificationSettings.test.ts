// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useNotificationPermission } from "@/lib/notify";
import { isLinuxDesktop, supportsLinkedInputHost } from "@/lib/platform";
import { NotificationSettings } from "./NotificationSettings";
import type { SettingsController } from "./useSettingsController";

const mocks = vi.hoisted(() => ({
  check: vi.fn(),
  request: vi.fn(),
  update: vi.fn(),
  preview: vi.fn(),
  messagePlay: vi.fn(),
  messageStop: vi.fn(),
  importTone: vi.fn(),
}));
vi.mock("@/lib/api/notifications", () => ({ notifications: mocks }));
vi.mock("@/lib/platform", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/lib/platform")>();
  return {
    ...actual,
    isLinuxDesktop: vi.fn(actual.isLinuxDesktop),
    supportsLinkedInputHost: vi.fn(actual.supportsLinkedInputHost),
  };
});
vi.mock("@/lib/ringtones", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/ringtones")>()),
  createMessageAlert: () => ({
    play: mocks.messagePlay,
    stop: mocks.messageStop,
  }),
  asRingtoneId: (id: string) => id,
  previewRingtone: mocks.preview,
  importMessageTone: mocks.importTone,
  RINGTONE_IDS: ["classic", "digital"],
}));
const prompt = { status: "prompt", platform: "macos", can_open_settings: true };
let root: Root;
let host: HTMLDivElement;
let controller: SettingsController;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  await i18n.changeLanguage("en");
  mocks.check.mockResolvedValue(prompt);
  mocks.request.mockResolvedValue({ ...prompt, status: "denied" });
  mocks.update.mockResolvedValue(true);
  useNotificationPermission.setState({
    permission: null,
    checking: false,
    requesting: false,
  });
  controller = {
    identity: "alice:1",
    settings: {
      notifications: false,
      notification_preview: true,
      calls_enabled: false,
      ringtone: "classic",
    },
    saving: false,
    update: mocks.update,
  } as unknown as SettingsController;
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
async function render() {
  await act(async () =>
    root.render(createElement(NotificationSettings, { controller })),
  );
}
async function toggle(id = "setting-notifications") {
  await act(async () =>
    host.querySelector<HTMLButtonElement>(`#${id}`)!.click(),
  );
}
function defer<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}

it("requests OS permission only after the notification preference save is acknowledged", async () => {
  const write = defer<boolean>();
  mocks.update.mockReturnValue(write.promise);
  await render();
  expect(mocks.check).not.toHaveBeenCalled();
  await toggle();
  expect(mocks.update).toHaveBeenCalledWith(
    { notifications: true },
    "notifications",
  );
  expect(mocks.request).not.toHaveBeenCalled();
  await act(async () => {
    write.resolve(true);
    await write.promise;
  });
  expect(mocks.request).toHaveBeenCalledOnce();
  expect(
    host.querySelector("#setting-notifications")?.getAttribute("aria-checked"),
  ).toBe("false");
  controller = {
    ...controller,
    settings: { ...controller.settings!, notifications: true },
  };
  await render();
  expect(host.textContent).toContain("Allow notifications on this device");
});
it("keeps the existing preference and never prompts after a rejected save", async () => {
  mocks.update.mockResolvedValue(false);
  await render();
  await toggle();
  expect(mocks.request).not.toHaveBeenCalled();
  expect(mocks.check).not.toHaveBeenCalled();
  expect(
    host.querySelector("#setting-notifications")?.getAttribute("aria-checked"),
  ).toBe("false");
});
it("does not prompt after a delayed save finishes in a retired settings view", async () => {
  const write = defer<boolean>();
  mocks.update.mockReturnValue(write.promise);
  await render();
  await toggle();
  await act(async () => root.render(null));
  await act(async () => {
    write.resolve(true);
    await write.promise;
  });
  expect(mocks.request).not.toHaveBeenCalled();
  expect(mocks.check).not.toHaveBeenCalled();
});
it("does not carry a delayed enable across account replacement", async () => {
  const write = defer<boolean>();
  mocks.update.mockReturnValue(write.promise);
  await render();
  await toggle();
  controller = { ...controller, identity: "bob:2" };
  await render();
  await act(async () => {
    write.resolve(true);
    await write.promise;
  });
  expect(mocks.request).not.toHaveBeenCalled();
});
it("turns off the saved preference without asking the system or changing previews", async () => {
  controller.settings!.notifications = true;
  mocks.check.mockResolvedValue({ ...prompt, status: "granted" });
  await render();
  await toggle();
  expect(mocks.update).toHaveBeenCalledWith(
    { notifications: false },
    "notifications",
  );
  expect(mocks.request).not.toHaveBeenCalled();
  expect(
    host
      .querySelector("#setting-notification-preview")
      ?.getAttribute("aria-checked"),
  ).toBe("true");
});
it("retains disabled previews and saves preview changes as the custom privacy preference", async () => {
  await render();
  expect(
    host.querySelector<HTMLButtonElement>("#setting-notification-preview")!
      .disabled,
  ).toBe(true);
  controller.settings!.notifications = true;
  await render();
  await toggle("setting-notification-preview");
  expect(mocks.update).toHaveBeenCalledWith(
    { privacy_level: "custom", notification_preview: false },
    "notifications",
  );
});
it("keeps notification edits disabled during saves and system authorization", async () => {
  controller.saving = true;
  await render();
  expect(
    host.querySelector<HTMLButtonElement>("#setting-notifications")!.disabled,
  ).toBe(true);
  controller.saving = false;
  useNotificationPermission.setState({ requesting: true });
  await render();
  expect(
    host.querySelector<HTMLButtonElement>("#setting-notifications")!.disabled,
  ).toBe(true);
});
it("defaults to automatic Opus and lets users restore it after choosing PCMU", async () => {
  await render();
  const opus = () =>
    host.querySelector<HTMLButtonElement>("#setting-group-voice-opus")!;
  expect(opus().getAttribute("aria-checked")).toBe("true");
  await toggle("setting-group-voice-opus");
  expect(mocks.update).toHaveBeenCalledWith(
    { group_voice_opus: false },
    "notifications",
  );
  controller.settings!.group_voice_opus = false;
  controller.saving = true;
  await render();
  expect(opus().disabled).toBe(true);
  controller.saving = false;
  await render();
  expect(opus().getAttribute("aria-checked")).toBe("false");
  await toggle("setting-group-voice-opus");
  expect(mocks.update).toHaveBeenLastCalledWith(
    { group_voice_opus: true },
    "notifications",
  );
});
it("preserves call and ringtone controls in the notification page", async () => {
  controller.settings!.calls_enabled = true;
  await render();
  expect(host.textContent).not.toContain("Experimental");
  await toggle("setting-calls");
  expect(mocks.update).toHaveBeenCalledWith(
    { calls_enabled: false },
    "notifications",
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="Preview"]')!
      .click(),
  );
  expect(mocks.preview).toHaveBeenCalledWith("classic");
  const select = host.querySelector<HTMLSelectElement>("#setting-ringtone")!;
  await act(async () => {
    select.value = "digital";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledWith(
    { ringtone: "digital" },
    "notifications",
  );
  expect(mocks.preview).toHaveBeenLastCalledWith("digital");
});

it("does not restart preview after Stop while a ringtone save is pending", async () => {
  controller.settings!.calls_enabled = true;
  const save = defer<boolean>();
  mocks.update.mockReturnValueOnce(save.promise);
  await render();
  const select = host.querySelector<HTMLSelectElement>("#setting-ringtone")!;
  await act(async () => {
    select.value = "digital";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await act(async () =>
    select
      .parentElement!.querySelector<HTMLButtonElement>(
        'button[aria-label="Stop preview"]',
      )!
      .click(),
  );
  await act(async () => save.resolve(true));
  expect(mocks.preview).not.toHaveBeenCalled();
});

it("updates keep-awake and workday schedule preferences from remote access settings", async () => {
  vi.mocked(isLinuxDesktop).mockReturnValue(false);
  vi.mocked(supportsLinkedInputHost).mockReturnValue(true);
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const { useSettings } = await import("@/store/settings");
  const { useChat } = await import("@/store/chat");
  const update = vi.fn().mockResolvedValue(true);
  const old = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: vi.fn() },
  });
  vi.stubGlobal("RTCPeerConnection", class {});
  const previous = useSettings.getState();
  const before = useChat.getState();
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    await act(async () =>
      root.render(
        createElement(PreparedViewSettings, {
          owner: "alice",
          controller: {
            ...controller,
            settings: {
              ...controller.settings!,
              keep_awake_remote_access: true,
              remote_access_wake_enabled: false,
              remote_access_wake_lead_minutes: 5,
              remote_access_schedule: {
                enabled: false,
                workday_start_minutes: 540,
                workday_end_minutes: 1080,
                active_weekdays: [false, true, true, true, true, true, false],
              },
            },
            saving: false,
            update,
          },
        }),
      ),
    );
    const toggle = host.querySelector<HTMLButtonElement>(
      "#setting-remote-keep-awake",
    );
    expect(toggle).not.toBeNull();
    await act(async () => toggle!.click());
    expect(update).toHaveBeenCalledWith(
      { keep_awake_remote_access: false },
      "notifications",
    );
    const scheduleToggle = host.querySelector<HTMLButtonElement>(
      "#setting-remote-workday-schedule",
    );
    expect(scheduleToggle).not.toBeNull();
    expect(host.querySelector("#setting-remote-wake-schedule")).toBeNull();
    await act(async () => scheduleToggle!.click());
    expect(update).toHaveBeenLastCalledWith(
      {
        remote_access_schedule: {
          enabled: true,
          workday_start_minutes: 540,
          workday_end_minutes: 1080,
          active_weekdays: [false, true, true, true, true, true, false],
        },
      },
      "notifications",
    );
  } finally {
    useSettings.setState(previous);
    useChat.setState(before);
    if (old) Object.defineProperty(navigator, "mediaDevices", old);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});

it("updates selected schedule weekdays from remote access settings", async () => {
  vi.mocked(isLinuxDesktop).mockReturnValue(false);
  vi.mocked(supportsLinkedInputHost).mockReturnValue(true);
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const { useSettings } = await import("@/store/settings");
  const { useChat } = await import("@/store/chat");
  const update = vi.fn().mockResolvedValue(true);
  const old = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: vi.fn() },
  });
  vi.stubGlobal("RTCPeerConnection", class {});
  const previous = useSettings.getState();
  const before = useChat.getState();
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    await act(async () =>
      root.render(
        createElement(PreparedViewSettings, {
          owner: "alice",
          controller: {
            ...controller,
            settings: {
              ...controller.settings!,
              keep_awake_remote_access: true,
              remote_access_wake_enabled: false,
              remote_access_wake_lead_minutes: 5,
              remote_access_schedule: {
                enabled: true,
                workday_start_minutes: 540,
                workday_end_minutes: 1080,
                active_weekdays: [false, true, true, true, true, true, false],
              },
            },
            saving: false,
            update,
          },
        }),
      ),
    );
    const saturday = host.querySelector<HTMLInputElement>(
      "#setting-remote-schedule-day-6",
    );
    expect(saturday?.closest("label")?.textContent).toContain("Sat");
    const start = host.querySelector<HTMLInputElement>(
      "#setting-remote-schedule-start",
    )!;
    update.mockClear();
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(start, "20:00");
      start.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(update).not.toHaveBeenCalled();
    expect(host.textContent).toContain("Start must be earlier");

    const end = host.querySelector<HTMLInputElement>(
      "#setting-remote-schedule-end",
    )!;
    async function enter(field: HTMLInputElement, value: string) {
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(field, value);
        field.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }
    await enter(end, "");
    expect(update).not.toHaveBeenCalled();
    await enter(end, "08:00");
    expect(update).not.toHaveBeenCalled();
    await enter(end, "19:30");
    expect(update).toHaveBeenLastCalledWith(
      {
        remote_access_schedule: expect.objectContaining({
          workday_end_minutes: 1170,
        }),
      },
      "notifications",
    );
    await enter(start, "08:15");
    expect(update).toHaveBeenLastCalledWith(
      {
        remote_access_schedule: expect.objectContaining({
          workday_start_minutes: 495,
        }),
      },
      "notifications",
    );
    await act(async () => saturday!.click());
    expect(update).toHaveBeenLastCalledWith(
      {
        remote_access_schedule: {
          enabled: true,
          workday_start_minutes: 540,
          workday_end_minutes: 1080,
          active_weekdays: [false, true, true, true, true, true, true],
        },
      },
      "notifications",
    );
    update.mockClear();
    const schedule = {
      enabled: true,
      workday_start_minutes: 540,
      workday_end_minutes: 1080,
    };
    for (const days of [undefined, [true]]) {
      const remote_access_schedule = {
        ...schedule,
        active_weekdays: days,
      } as NonNullable<typeof controller.settings>["remote_access_schedule"];
      await act(async () =>
        root.render(
          createElement(PreparedViewSettings, {
            owner: "alice",
            controller: {
              ...controller,
              settings: { ...controller.settings!, remote_access_schedule },
              update,
            },
          }),
        ),
      );
    }
    const only = host.querySelector<HTMLInputElement>(
      "#setting-remote-schedule-day-0",
    )!;
    expect(only.checked).toBe(true);
    await act(async () => only.click());
    expect(update).not.toHaveBeenCalled();
    expect(host.textContent).toContain(i18n.t("linkedView.scheduleDayError"));
  } finally {
    useSettings.setState(previous);
    useChat.setState(before);
    if (old) Object.defineProperty(navigator, "mediaDevices", old);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});

it("updates wake schedule preferences from remote access settings", async () => {
  vi.mocked(isLinuxDesktop).mockReturnValue(true);
  vi.mocked(supportsLinkedInputHost).mockReturnValue(false);
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const { useSettings } = await import("@/store/settings");
  const { useChat } = await import("@/store/chat");
  const update = vi.fn().mockResolvedValue(true);
  const old = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: vi.fn() },
  });
  vi.stubGlobal("RTCPeerConnection", class {});
  const previous = useSettings.getState();
  const before = useChat.getState();
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    await act(async () =>
      root.render(
        createElement(PreparedViewSettings, {
          owner: "alice",
          controller: {
            ...controller,
            settings: {
              ...controller.settings!,
              keep_awake_remote_access: true,
              remote_access_wake_enabled: true,
              remote_access_wake_lead_minutes: 5,
              remote_access_schedule: {
                enabled: true,
                workday_start_minutes: 540,
                workday_end_minutes: 1080,
                active_weekdays: [false, true, true, true, true, true, false],
              },
            },
            saving: false,
            update,
          },
        }),
      ),
    );
    const wakeToggle = host.querySelector<HTMLButtonElement>(
      "#setting-remote-wake-schedule",
    );
    expect(wakeToggle).not.toBeNull();
    expect(host.querySelector("#setting-remote-keep-awake")).toBeNull();
    expect(host.querySelector("#setting-remote-workday-schedule")).toBeNull();
    const lead = host.querySelector<HTMLSelectElement>(
      "#setting-remote-wake-lead",
    )!;
    await act(async () => {
      lead.value = "15";
      lead.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(update).toHaveBeenCalledWith(
      { remote_access_wake_lead_minutes: 15 },
      "notifications",
    );
    await act(async () => wakeToggle!.click());
    expect(update).toHaveBeenLastCalledWith(
      { remote_access_wake_enabled: false },
      "notifications",
    );
  } finally {
    useSettings.setState(previous);
    useChat.setState(before);
    if (old) Object.defineProperty(navigator, "mediaDevices", old);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});

it("renders no controls until account settings are known", async () => {
  controller.settings = null;
  await render();
  expect(host.textContent).toBe("");
  expect(mocks.check).not.toHaveBeenCalled();
});

it("stops ringtone preview without modifying the saved preference", async () => {
  controller.settings!.calls_enabled = true;
  const stop = vi.fn();
  mocks.preview.mockReturnValueOnce(stop);
  await render();
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="Preview"]')!
      .click(),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="Stop preview"]')!
      .click(),
  );
  expect(stop).toHaveBeenCalledOnce();
  expect(controller.update).not.toHaveBeenCalled();
});

it("stops a previous ringtone preview on replay and retires it on account change", async () => {
  controller.settings!.calls_enabled = true;
  const stopFirst = vi.fn();
  const stopSecond = vi.fn();
  mocks.preview.mockReturnValueOnce(stopFirst).mockReturnValueOnce(stopSecond);
  await render();
  const preview = host.querySelector<HTMLButtonElement>(
    'button[aria-label="Preview"]',
  )!;
  await act(async () => preview.click());
  expect(stopFirst).not.toHaveBeenCalled();
  await act(async () => preview.click());
  expect(stopFirst).toHaveBeenCalledOnce();
  expect(stopSecond).not.toHaveBeenCalled();

  controller = { ...controller, identity: "bob:2" };
  await render();
  expect(stopSecond).toHaveBeenCalledOnce();
});

it("does not play a saved ringtone after calls are disabled while saving", async () => {
  controller.settings!.calls_enabled = true;
  const write = defer<boolean>();
  mocks.update.mockReturnValue(write.promise);
  await render();
  const select = host.querySelector<HTMLSelectElement>("#setting-ringtone")!;
  await act(async () => {
    select.value = "digital";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenCalledWith(
    { ringtone: "digital" },
    "notifications",
  );
  controller = {
    ...controller,
    settings: { ...controller.settings!, calls_enabled: false },
  };
  await render();
  await act(async () => write.resolve(true));
  expect(mocks.preview).not.toHaveBeenCalled();
});

it("keeps the local sound toggle independent of previews, OS prompts and call tones", async () => {
  await render();
  const sound = () =>
    host.querySelector<HTMLButtonElement>("#setting-message-sound")!;
  expect(sound().disabled).toBe(true);
  controller.settings!.notifications = true;
  await render();
  expect(sound().getAttribute("aria-checked")).toBe("true");
  await toggle("setting-message-sound");
  expect(mocks.update).toHaveBeenCalledWith(
    { message_sound: false },
    "notifications",
  );
  expect(mocks.request).not.toHaveBeenCalled();
  controller.settings!.message_sound = false;
  await render();
  expect(host.querySelector('input[type="file"]')).toBeNull();
});

it("selects a built-in message tone and maps the original chime to the legacy empty setting", async () => {
  controller.settings!.notifications = true;
  await render();
  const select = host.querySelector<HTMLSelectElement>(
    "#setting-message-tone",
  )!;
  expect(select.options).toHaveLength(9);
  expect(select.value).toBe("");
  controller.settings!.message_tone = "data:audio/wav;base64,UklGRg==";
  await render();
  expect(select.value).toBe("custom");
  for (const id of ["glass", ""]) {
    await act(async () => {
      select.value = id;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.update).toHaveBeenLastCalledWith(
      { message_tone: id },
      "notifications",
    );
    expect(mocks.messagePlay).toHaveBeenLastCalledWith(id, false);
    controller.settings!.message_tone = id;
    await render();
    expect(select.value).toBe(id);
    expect(select.options).toHaveLength(9);
  }
});

it("switches local profiles without replacing an imported clip or changing calls", async () => {
  const s = controller.settings!;
  s.notifications = true;
  s.sound_profile = "original";
  await render();
  expect(host.querySelector("#send_sound")).not.toBeNull();
  const select = host.querySelector<HTMLSelectElement>(
    "#setting-sound-profile",
  )!;
  await act(async () => {
    select.value = "quiet";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenLastCalledWith(
    { sound_profile: "quiet", message_tone: "felt" },
    "notifications",
  );
  s.sound_profile = "quiet";
  s.message_tone = "data:audio/wav;base64,UklGRg==";
  await render();
  expect(host.querySelector("#send_sound")).toBeNull();
  await act(async () => {
    select.value = "classic";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.update).toHaveBeenLastCalledWith(
    { sound_profile: "classic" },
    "notifications",
  );
});

async function chooseToneFile(file: File) {
  const input = host.querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(input, "files", { configurable: true, value: [file] });
  await act(async () =>
    input.dispatchEvent(new Event("change", { bubbles: true })),
  );
  return input;
}

it("recovers from an invalid alert file and saves a valid replacement", async () => {
  controller.settings!.notifications = true;
  await render();
  const file = new File(["audio"], "alert.wav");
  mocks.importTone.mockRejectedValueOnce(new Error("Invalid duration"));
  const input = await chooseToneFile(file);
  expect(host.querySelector('[role="alert"]')?.textContent).toBe(
    i18n.t("settings.invalidTone"),
  );
  expect(mocks.update).not.toHaveBeenCalled();
  expect(input.disabled).toBe(false);

  const decoded = defer<string>();
  mocks.importTone.mockReturnValueOnce(decoded.promise);
  await chooseToneFile(file);
  expect(input.disabled).toBe(true);
  expect(host.querySelector('[role="alert"]')).toBeNull();
  const tone = "data:audio/wav;base64,UklGRg==";
  await act(async () => decoded.resolve(tone));
  expect(mocks.update).toHaveBeenCalledWith(
    { message_tone: tone },
    "notifications",
  );
  expect(input.disabled).toBe(false);
  controller.settings!.message_tone = tone;
  await render();
  const reset = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === i18n.t("settings.resetTone"),
  )!;
  await act(async () => reset.click());
  expect(mocks.update).toHaveBeenLastCalledWith(
    { message_tone: "" },
    "notifications",
  );
});

it("discards a tone import that finishes after the account changes", async () => {
  controller.settings!.notifications = true;
  const decoded = defer<string>();
  mocks.importTone.mockReturnValueOnce(decoded.promise);
  await render();
  await chooseToneFile(new File(["audio"], "alert.mp3"));
  controller = { ...controller, identity: "bob:2" };
  await render();
  await act(async () => decoded.resolve("data:audio/mpeg;base64,AQID"));
  expect(mocks.update).not.toHaveBeenCalled();
});

it("shows completed visits only to their owner and clears them from settings", async () => {
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const { useChat } = await import("@/store/chat");
  const { useSettings } = await import("@/store/settings");
  const { useLinkedActivity } = await import("@/store/linkedView");
  const previous = useSettings.getState(),
    before = useChat.getState();
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    useLinkedActivity.setState({
      owner: "bob",
      visits: [
        {
          peer: "peer-id",
          host: true,
          control: true,
          route: "turn",
          startedAt: 1,
          endedAt: 2,
          outcome: "peerEnded",
        },
      ],
    });
    await act(async () =>
      root.render(createElement(PreparedViewSettings, { owner: "alice" })),
    );
    expect(host.textContent).not.toContain("peer-id");
    await act(async () => useLinkedActivity.setState({ owner: "alice" }));
    const details = host.querySelector("details")!;
    await act(async () => details.querySelector("summary")!.click());
    expect(details.textContent).toContain("peer-id");
    expect(details.textContent).toContain("Remote control · TURN");
    expect(details.textContent).toContain(i18n.t("linkedView.peerEnded"));
    await act(async () => details.querySelector("button")!.click());
    expect(host.querySelector("details")).toBeNull();
    expect(useLinkedActivity.getState().visits).toEqual([]);
  } finally {
    await act(async () => root.render(null));
    useLinkedActivity.setState({ owner: undefined, visits: [] });
    useSettings.setState(previous);
    useChat.setState(before);
  }
});

it("explains a window-only selection and clears the alert on explicit retry", async () => {
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const { useChat } = await import("@/store/chat");
  const { useSettings } = await import("@/store/settings");
  const { chat } = await import("@/lib/api/chat");
  const { linkedInput } = await import("@/lib/api/calls");
  const previous = useSettings.getState(),
    before = useChat.getState();
  const devices = vi.spyOn(chat, "getDeviceSyncStatus").mockResolvedValue([
    {
      device_id: "other",
      phase: "offline",
      pending_attachments: 0,
      error: null,
    },
  ]);
  const names = vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue({
    names: { other: "Laptop" },
    phones: [],
    revoked: [],
    info: {},
  });
  const stop = vi.fn(),
    release = vi.fn();
  const track = {
    readyState: "live",
    stop,
    getSettings: () => ({ displaySurface: "window" }),
  };
  const picker = vi.fn().mockResolvedValue({
    getTracks: () => [track],
    getVideoTracks: () => [track],
  });
  const observer = vi
    .spyOn(linkedInput, "watch")
    .mockResolvedValue({ generation: 1, release });
  const authorize = vi.spyOn(linkedInput, "authorize");
  vi.stubGlobal("RTCPeerConnection", class {});
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("navigator", {
    userAgent: "Windows NT 10.0",
    mediaDevices: { getDisplayMedia: picker },
  });
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    await act(async () =>
      root.render(createElement(PreparedViewSettings, { owner: "alice" })),
    );
    await act(async () => host.querySelector("button")!.click());
    const select = host.querySelector("select")!;
    await act(async () => {
      select.value = "other";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const [, windowSelect, visitSelect] = host.querySelectorAll("select");
    expect(windowSelect.value).toBe("8");
    const duration = host.querySelectorAll("select")[1]!;
    const remember = Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "Allow control after restart",
    )!;
    const [displays, consent] = host.querySelectorAll<HTMLInputElement>(
      'input[type="checkbox"]',
    );
    const setWindow = async (value: string) =>
      act(async () => {
        duration.value = value;
        duration.dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect(consent.disabled).toBe(true);
    expect(remember.disabled).toBe(true);
    await setWindow("0");
    expect(remember.disabled).toBe(true);
    expect(consent.disabled).toBe(true);
    await act(async () => displays.click());
    expect(remember.disabled).toBe(true);
    expect(consent.disabled).toBe(false);
    await act(async () => consent.click());
    expect(remember.disabled).toBe(false);
    await setWindow("24");
    expect(displays.checked).toBe(false);
    expect(consent.checked).toBe(false);
    expect(remember.disabled).toBe(true);

    expect(visitSelect.value).toBe("10");
    await act(async () => {
      windowSelect.value = "24";
      windowSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      visitSelect.value = "60";
      visitSelect.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const control = Array.from(host.querySelectorAll("button")).find(
      (button) => button.textContent === "Allow control for 24 hours",
    )!;
    await act(async () => control.click());
    expect(observer).toHaveBeenCalledWith("alice", expect.any(Function), {
      windowHours: 24,
      visitMinutes: 60,
    });
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(
      "Select the entire screen",
    );
    expect(authorize).not.toHaveBeenCalled();
    expect(stop).toHaveBeenCalledOnce();
    expect(release).toHaveBeenCalledOnce();
    expect(host.querySelector("select")).toBeNull();
    await act(async () => host.querySelector("button")!.click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(host.querySelector("select")!.value).toBe("");
    expect(picker).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.render(null));
    for (const mock of [devices, names, observer, authorize])
      mock.mockRestore();
    useSettings.setState(previous);
    useChat.setState(before);
  }
});

it("keeps a selected screen available after leaving settings and explicitly revokes it", async () => {
  const { prepareIncomingView } = await import("@/store/preparedView");
  const { dispatchLinkedView } = await import("@/store/linkedView");
  const { calls } = await import("@/lib/api/calls");
  const signal = vi.spyOn(calls, "signal").mockResolvedValue();
  const { PreparedViewBanner, PreparedViewSettings } =
    await import("./PreparedViewSettings");
  const { useChat } = await import("@/store/chat");
  const { useSettings } = await import("@/store/settings");
  const { chat } = await import("@/lib/api/chat");
  const prev = useSettings.getState(),
    before = useChat.getState();
  const devices = vi.spyOn(chat, "getDeviceSyncStatus").mockResolvedValue([
    {
      device_id: "other",
      phase: "disabled",
      pending_attachments: 0,
      error: null,
    },
  ]);
  const names = vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue({
    names: { other: "Laptop" },
    phones: [],
    revoked: [],
    info: {},
  });
  const stop = vi.fn();
  const stopVisit = vi.fn();
  const track = {
    clone: () => ({ readyState: "live", stop: stopVisit }),
    readyState: "live",
    getSettings: () => ({ displaySurface: "window" }),
    stop,
  };
  const picker = vi.fn().mockResolvedValue({
    getTracks: () => [track],
    getVideoTracks: () => [track],
  });
  const old = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getDisplayMedia: picker },
  });
  vi.stubGlobal("RTCPeerConnection", class {});
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    const banner = createElement(PreparedViewBanner, {
      key: "banner",
      owner: "alice",
    });
    await act(async () =>
      root.render([
        banner,
        createElement(PreparedViewSettings, {
          key: "settings",
          owner: "alice",
        }),
      ]),
    );
    expect(host.querySelector('[data-stage="experimental"]')).not.toBeNull();
    expect(devices).not.toHaveBeenCalled();
    host.querySelector("button")!.focus();
    await act(async () => host.querySelector("button")!.click());
    const select = host.querySelector("select")!;
    expect(document.activeElement).toBe(select);
    expect(select.textContent).toContain("Laptop");
    expect(host.querySelector("button")!.disabled).toBe(true);
    await act(async () => {
      select.value = "other";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(picker).not.toHaveBeenCalled();
    await act(async () => host.querySelector("button")!.click());
    await act(async () => root.render([banner]));
    expect(host.textContent).toContain("Viewing allowed until");
    expect(host.textContent).toContain("Laptop");
    expect(host.textContent).toContain("other");
    expect(host.textContent).not.toContain("End session");
    expect(picker).toHaveBeenCalledOnce();
    expect(stop).not.toHaveBeenCalled();
    const pending =
      defer<Awaited<ReturnType<typeof chat.getDeviceSyncStatus>>>();
    devices.mockReturnValueOnce(pending.promise);
    const event = {
      from: "other",
      payload:
        'linked-view/1 {"id":"11111111-1111-4111-8111-111111111111","type":"offer","sdp":"offer"}',
    };
    await act(async () => {
      prepareIncomingView(event);
      dispatchLinkedView(event);
    });
    const button = (name: string) =>
      [...host.querySelectorAll("button")].find((b) => b.textContent === name)!;
    expect(host.textContent).toContain("Laptop");
    expect(host.textContent).toContain("Viewing allowed until");
    await act(async () => button("End session").click());
    expect(stopVisit).toHaveBeenCalledOnce();
    expect(stop).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("End session");
    expect(host.textContent).toContain("Viewing allowed until");
    await act(async () =>
      pending.resolve([
        {
          device_id: "other",
          phase: "disabled",
          pending_attachments: 0,
          error: null,
        },
      ]),
    );
    expect(signal).toHaveBeenCalledExactlyOnceWith(
      "other",
      expect.stringContaining('"type":"stop"'),
    );
    expect(names).toHaveBeenCalledOnce();
    await act(async () => button("Revoke access").click());
    expect(stop).toHaveBeenCalledOnce();
    expect(host.textContent).toBe("");
    await act(async () =>
      root.render([
        banner,
        createElement(PreparedViewSettings, {
          key: "settings",
          owner: "alice",
        }),
      ]),
    );
    await act(async () => host.querySelector("button")!.click());
    const fresh = host.querySelector("select")!;
    await act(async () => {
      fresh.value = "other";
      fresh.dispatchEvent(new Event("change", { bubbles: true }));
    });
    picker.mockRejectedValueOnce(new DOMException("cancel", "AbortError"));
    await act(async () => host.querySelector("button")!.click());
    expect(host.textContent).toContain("Window sharing didn’t start");
    expect(host.querySelector("select")).toBeNull();
    expect(document.activeElement).toBe(host.querySelector("button"));
    await act(async () => host.querySelector("button")!.click());
    const retry = host.querySelector("select")!;
    await act(async () => {
      retry.value = "other";
      retry.dispatchEvent(new Event("change", { bubbles: true }));
    });
    picker.mockRejectedValueOnce(
      new DOMException("not allowed", "NotAllowedError"),
    );
    await act(async () => host.querySelector("button")!.click());
    expect(host.querySelector("select")).toBeNull();
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(document.activeElement).toBe(host.querySelector("button"));
  } finally {
    await act(async () => root.render(null));
    signal.mockRestore();
    devices.mockRestore();
    names.mockRestore();
    useSettings.setState(prev);
    useChat.setState(before);
    if (old) Object.defineProperty(navigator, "mediaDevices", old);
    else Reflect.deleteProperty(navigator, "mediaDevices");
  }
});

it.each([
  "account",
  "runtime",
  "local device",
  "calls",
  "membership",
  "name",
  "pending",
  "timeout",
  "overdue",
  "suspend",
])(
  "discards stale remote access choices after a change to %s",
  async (cause) => {
    const { PreparedViewSettings } = await import("./PreparedViewSettings");
    const { useChat } = await import("@/store/chat");
    const { useSettings } = await import("@/store/settings");
    const { chat } = await import("@/lib/api/chat");
    const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
    const previous = useSettings.getState();
    const before = useChat.getState();
    const rows = [
      {
        device_id: "other",
        phase: "offline" as const,
        pending_attachments: 0,
        error: null,
      },
    ];
    const pending = defer<typeof rows>();
    const devices = vi
      .spyOn(chat, "getDeviceSyncStatus")
      .mockResolvedValue(rows);
    const names = vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue({
      names: { other: "First PC" },
      phones: [],
      revoked: [],
      info: {},
    });
    const picker = vi.fn().mockRejectedValue(new Error("Unexpected capture"));
    const old = Object.getOwnPropertyDescriptor(navigator, "mediaDevices");
    Object.defineProperty(navigator, "mediaDevices", {
      configurable: true,
      value: { getDisplayMedia: picker },
    });
    vi.stubGlobal("RTCPeerConnection", class {});
    const load = async () =>
      act(async () => host.querySelector("button")!.click());
    try {
      const waiting = ["pending", "timeout", "overdue", "suspend"].includes(
        cause,
      );
      if (waiting) devices.mockReturnValueOnce(pending.promise);
      if (waiting) vi.useFakeTimers();
      useSettings.setState({ owner: "alice", callsEnabled: true });
      useChat.setState({ myId: "here", myAccountId: "account", ready: true });
      await act(async () =>
        root.render(createElement(PreparedViewSettings, { owner: "alice" })),
      );
      expect(devices).not.toHaveBeenCalled();
      await load();
      if (waiting) {
        expect(host.querySelector("button")?.getAttribute("aria-busy")).toBe(
          "true",
        );
        expect(host.querySelector('[role="status"]')?.textContent).toMatch(
          /Loading/i,
        );
      }
      if (!waiting) {
        const select = host.querySelector("select")!;
        await act(async () => {
          select.value = "other";
          select.dispatchEvent(new Event("change", { bubbles: true }));
          notifySyncInvalidation({
            owner: "alice",
            kind: "state",
            origin: "favorites-store",
          });
          notifySyncInvalidation({
            owner: "bob",
            kind: "state",
            scope: "sync_status",
          });
          notifySyncInvalidation({
            owner: "alice",
            kind: "state",
            scope: "read_receipts",
          });
        });
        expect(select.value).toBe("other");
        expect(host.querySelector("button")!.disabled).toBe(false);
      }
      const otherField = document.createElement("input");
      if (cause === "membership") {
        document.body.append(otherField);
        otherField.focus();
      }
      await act(async () => {
        if (cause === "account") useChat.setState({ myAccountId: "second" });
        else if (cause === "runtime")
          useChat.setState({ runEpoch: before.runEpoch + 1 });
        else if (cause === "local device")
          useChat.setState({ myId: "replacement" });
        else if (cause === "calls")
          useSettings.setState({ callsEnabled: false });
        else if (cause === "timeout") await vi.advanceTimersByTimeAsync(10001);
        else if (cause === "suspend") {
          vi.setSystemTime(Date.now() + 10001);
          pending.resolve(rows);
        } else if (cause === "overdue") {
          vi.spyOn(performance, "now").mockReturnValue(10001);
          pending.resolve(rows);
        } else {
          notifySyncInvalidation({
            owner: "alice",
            kind: "state",
            scope: cause === "name" ? "documents" : "sync_status",
          });
        }
        // A stale rendered button may fire before the store change commits.
        if (!waiting) host.querySelector("button")!.click();
      });
      if (cause === "membership") {
        const retained = document.activeElement === otherField;
        otherField.remove();
        expect(retained).toBe(true);
      }
      if (cause === "calls")
        await act(async () => useSettings.setState({ callsEnabled: true }));
      expect(picker).not.toHaveBeenCalled();
      expect(host.querySelector("select")).toBeNull();
      expect(host.querySelector("button")!.disabled).toBe(false);
      expect(devices).toHaveBeenCalledOnce();
      if (["timeout", "overdue", "suspend"].includes(cause))
        expect(host.querySelector('[role="alert"]')?.textContent).toContain(
          "linked devices",
        );
      names.mockResolvedValue({
        names: { other: "Second PC" },
        phones: [],
        revoked: [],
        info: {},
      });
      await load();
      await act(async () => pending.resolve(rows));
      expect(host.querySelector('[role="alert"]')).toBeNull();
      expect(host.querySelector("select")!.textContent).toContain("Second PC");
      expect(host.querySelector("select")!.value).toBe("");
      expect(host.querySelector("button")!.disabled).toBe(true);
      expect(devices).toHaveBeenCalledTimes(2);
    } finally {
      await act(async () => {
        pending.resolve(rows);
        root.render(null);
      });
      devices.mockRestore();
      names.mockRestore();
      if (cause === "overdue") vi.mocked(performance.now).mockRestore();
      useSettings.setState(previous);
      useChat.setState(before);
      vi.useRealTimers();
      if (old) Object.defineProperty(navigator, "mediaDevices", old);
      else Reflect.deleteProperty(navigator, "mediaDevices");
    }
  },
);

it("never forwards a pending clipboard read into a replacement visit or copies an expired offer", async () => {
  const { LinkedClipboard } = await import("../LinkedClipboard");
  const { useVisitClipboard } = await import("@/store/linkedControl");
  const read = defer<string>();
  const readText = vi.fn(() => read.promise);
  const writeText = vi.fn();
  vi.stubGlobal("navigator", { clipboard: { readText, writeText } });
  const send = vi.fn();
  const replacement = vi.fn();
  useVisitClipboard.setState({ send, offer: undefined });
  try {
    await act(async () => root.render(createElement(LinkedClipboard)));
    expect(readText).not.toHaveBeenCalled();
    await act(async () => host.querySelector("button")!.click());
    expect(readText).toHaveBeenCalledOnce();
    await act(async () => {
      useVisitClipboard.setState({
        send: replacement,
        offer: {
          text: "private",
          received: { wall: 0, elapsed: 0 },
          valid: () => false,
        },
      });
      read.resolve("old clipboard");
    });
    expect(send).not.toHaveBeenCalled();
    expect(replacement).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("private");
    await act(async () => host.querySelectorAll("button")[1].click());
    expect(writeText).not.toHaveBeenCalled();
    expect(useVisitClipboard.getState().offer).toBeUndefined();
  } finally {
    await act(async () =>
      useVisitClipboard.setState({ send: undefined, offer: undefined }),
    );
  }
});

it.each(["ready", "connecting", "sharing"] as const)(
  "keeps keyboard focus after switching to view only during %s",
  async (phase) => {
    const prepared = await import("@/store/preparedView");
    const { PreparedViewBanner } = await import("./PreparedViewSettings");
    const { useSettings } = await import("@/store/settings");
    const { useChat } = await import("@/store/chat");
    const old = prepared.useDesktopPolicy.getState(),
      previous = useSettings.getState(),
      before = useChat.getState();
    const disconnect = phase === "ready" ? undefined : vi.fn();
    const status = {
      activeInput: phase === "sharing",
      controlPending: phase === "connecting",
      phase,
      control: true,
      peer: "viewer",
      until: Date.now() + 60000,
      disconnect,
    };
    const pause = vi
      .spyOn(prepared, "pausePreparedInput")
      .mockImplementation(() =>
        prepared.usePreparedView.setState({
          status: {
            ...status,
            activeInput: false,
            controlPending: false,
            control: false,
          },
        }),
      );
    try {
      useSettings.setState({ owner: "alice", callsEnabled: true });
      useChat.setState({ myId: "here", myAccountId: "account", ready: true });
      prepared.useDesktopPolicy.setState({ owner: "alice" });
      prepared.usePreparedView.setState({ status });
      await act(async () =>
        root.render(createElement(PreparedViewBanner, { owner: "alice" })),
      );
      const button = [...host.querySelectorAll("button")].find(
        (b) => b.textContent === i18n.t("linkedView.pauseInput"),
      )!;
      button.focus();
      await act(async () => button.click());
      expect(pause).toHaveBeenCalledOnce();
      expect(document.activeElement?.getAttribute("role")).toBe("status");
      expect(prepared.usePreparedView.getState().status?.until).toBe(
        status.until,
      );
      expect(prepared.usePreparedView.getState().status?.control).toBe(false);
      if (disconnect) {
        expect(disconnect).not.toHaveBeenCalled();
        await act(async () => {
          const end = [...host.querySelectorAll("button")].find(
            (b) => b.textContent === i18n.t("linkedView.disconnect"),
          )!;
          end.focus();
          end.click();
          prepared.usePreparedView.setState({
            status: {
              ...status,
              activeInput: false,
              controlPending: false,
              control: false,
              phase: "ready",
              disconnect: undefined,
            },
          });
        });
        expect(disconnect).toHaveBeenCalledOnce();
        expect(document.activeElement?.getAttribute("role")).toBe("status");
      }
    } finally {
      await act(async () => root.render(null));
      pause.mockRestore();
      prepared.usePreparedView.setState({ status: null });
      prepared.useDesktopPolicy.setState(old, true);
      useSettings.setState(previous);
      useChat.setState(before);
    }
  },
);

it("offers retry and revocation only for the owner's remembered desktop", async () => {
  const prepared = await import("@/store/preparedView");
  const { PreparedViewSettings, PreparedViewBanner } =
    await import("./PreparedViewSettings");
  const { useSettings } = await import("@/store/settings");
  const { useChat } = await import("@/store/chat");
  const old = prepared.useDesktopPolicy.getState(),
    previous = useSettings.getState(),
    before = useChat.getState();
  const policy = vi.spyOn(prepared, "desktopPolicy").mockResolvedValue();
  vi.mocked(supportsLinkedInputHost).mockReturnValue(true);
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    prepared.useDesktopPolicy.setState({
      owner: "alice",
      saved: { peer: "saved-device", available: false, count: 1, minutes: 30 },
    });
    await act(async () =>
      root.render(createElement(PreparedViewSettings, { owner: "alice" })),
    );
    expect(host.textContent).toContain("saved-device");
    const click = (name: string) =>
      act(async () =>
        [...host.querySelectorAll("button")]
          .find((b) => b.textContent === name)!
          .click(),
      );
    await click(i18n.t("common.retry"));
    expect(policy).toHaveBeenLastCalledWith("alice", "restore");
    await click(i18n.t("linkedView.revoke"));
    expect(policy).toHaveBeenLastCalledWith("alice", "forget");
    await act(async () =>
      root.render(createElement(PreparedViewBanner, { owner: "alice" })),
    );
    expect(policy).toHaveBeenLastCalledWith("alice", "restore");
    await act(async () =>
      prepared.useDesktopPolicy.setState({
        owner: "alice",
        revocation: "pending",
      }),
    );
    expect(host.textContent).toContain(i18n.t("linkedView.revoking"));
    expect(host.textContent).toContain("saved-device");
    expect(host.querySelector("button")).toBeNull();
    await act(async () =>
      prepared.useDesktopPolicy.setState({ revocation: "failed" }),
    );
    expect(host.textContent).toContain(i18n.t("linkedView.revokeFailed"));
    expect(host.textContent).toContain("saved-device");
    await click(i18n.t("linkedView.revoke"));
    expect(policy).toHaveBeenLastCalledWith("alice", "forget");
    await act(async () => prepared.useDesktopPolicy.setState({ owner: "bob" }));
    expect(host.textContent).toBe("");
    await act(async () => {
      prepared.useDesktopPolicy.setState({
        owner: "alice",
        revocation: undefined,
      });
      prepared.usePreparedView.setState({
        status: {
          activeInput: true,
          phase: "sharing",
          control: true,
          saved: true,
          peer: "remote",
          until: Date.now() + 60000,
        },
      });
    });
    expect(host.textContent).toContain(i18n.t("linkedView.controlActive"));
    await click(i18n.t("linkedView.revoke"));
    expect(policy).toHaveBeenLastCalledWith("alice", "forget");
    await act(async () => {
      prepared.usePreparedView.setState({ status: null });
      useSettings.setState({ callsEnabled: false });
    });
    expect(host.textContent).toBe("");
  } finally {
    await act(async () => root.render(null));
    prepared.usePreparedView.setState({ status: null });
    policy.mockRestore();
    prepared.useDesktopPolicy.setState(old, true);
    useSettings.setState(previous);
    useChat.setState(before);
  }
});

it("previews and stops the message tone without saving rejected or unknown profiles", async () => {
  Object.assign(controller.settings!, {
    notifications: true,
    sound_profile: "original",
    send_sound: false,
    save_sound: true,
  });
  await render();
  const button = (key: string) =>
    [...host.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t(key),
    )!;
  await act(async () => button("settings.ringtonePreview").click());
  expect(mocks.messagePlay).toHaveBeenCalledOnce();
  await act(async () => button("settings.stopPreview").click());
  expect(mocks.messageStop).toHaveBeenCalled();
  const profile = host.querySelector<HTMLSelectElement>(
    "#setting-sound-profile",
  )!;
  const change = (id: string) =>
    act(async () => {
      profile.value = id;
      profile.dispatchEvent(new Event("change", { bubbles: true }));
    });
  await change("missing");
  expect(mocks.update).not.toHaveBeenCalled();
  mocks.update.mockResolvedValueOnce(false);
  await change("quiet");
  expect(mocks.messagePlay).toHaveBeenCalledOnce();
  mocks.importTone.mockResolvedValueOnce("data:audio/mpeg;base64,AQID");
  mocks.update.mockResolvedValueOnce(false);
  await chooseToneFile(new File(["music"], "tone.mp3"));
  expect(mocks.messagePlay).toHaveBeenCalledOnce();
  await toggle("send_sound");
  expect(mocks.update).toHaveBeenLastCalledWith(
    { send_sound: true },
    "notifications",
  );
  await toggle("save_sound");
  expect(mocks.update).toHaveBeenLastCalledWith(
    { save_sound: false },
    "notifications",
  );
});

it("allows a new lookup after an empty device list and rejects stale restart approval", async () => {
  const { PreparedViewSettings } = await import("./PreparedViewSettings");
  const prepared = await import("@/store/preparedView");
  const { useChat } = await import("@/store/chat");
  const { useSettings } = await import("@/store/settings");
  const { chat } = await import("@/lib/api/chat");
  const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
  const old = useSettings.getState(),
    before = useChat.getState();
  const policy = vi.spyOn(prepared, "desktopPolicy").mockResolvedValue();
  const devices = vi
    .spyOn(chat, "getDeviceSyncStatus")
    .mockResolvedValueOnce([])
    .mockResolvedValue([
      {
        device_id: "other",
        phase: "offline",
        pending_attachments: 0,
        error: null,
      },
    ]);
  const names = vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue({
    names: { other: "Laptop" },
    phones: [],
    revoked: [],
    info: {},
  });
  vi.stubGlobal("RTCPeerConnection", class {});
  vi.stubGlobal("navigator", {
    userAgent: "Windows NT 10.0",
    mediaDevices: { getDisplayMedia: vi.fn() },
  });
  vi.mocked(supportsLinkedInputHost).mockReturnValue(true);
  try {
    useSettings.setState({ owner: "alice", callsEnabled: true });
    useChat.setState({ myId: "here", myAccountId: "account", ready: true });
    await act(async () =>
      root.render(createElement(PreparedViewSettings, { owner: "alice" })),
    );
    const lookup = () => act(async () => host.querySelector("button")!.click());
    await lookup();
    expect(devices).toHaveBeenCalledOnce();
    const select = async (index: number, value: string) =>
      act(async () => {
        const field = host.querySelectorAll("select")[index];
        field.value = value;
        field.dispatchEvent(new Event("change", { bubbles: true }));
      });
    for (const stale of [true, false]) {
      await lookup();
      await select(0, "other");
      await select(1, "0");
      await select(2, "30");
      for (const check of host.querySelectorAll<HTMLInputElement>(
        "input[type=checkbox]",
      ))
        await act(async () => check.click());
      const remember = [...host.querySelectorAll("button")].find(
        (b) => b.textContent === i18n.t("linkedView.remember"),
      )!;
      expect(remember.disabled).toBe(false);
      await act(async () => {
        if (stale)
          notifySyncInvalidation({
            owner: "alice",
            kind: "state",
            scope: "sync_status",
          });
        remember.click();
      });
      if (stale) expect(policy).not.toHaveBeenCalled();
      else
        expect(policy).toHaveBeenCalledExactlyOnceWith("alice", {
          peer: "other",
          minutes: 30,
        });
    }
  } finally {
    await act(async () => root.render(null));
    for (const mock of [policy, devices, names]) mock.mockRestore();
    useSettings.setState(old);
    useChat.setState(before);
  }
});
