// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
const { loaded, requests, controller } = vi.hoisted(() => ({
  loaded: [] as string[],
  requests: [] as string[],
  controller: {
    identity: "owner:1",
    settings: {},
    saving: false,
    savedCategory: null,
    loadError: null,
    errors: {},
    reload: () => {},
    clearError: () => {},
  },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./settings/useSettingsController", () => ({
  useSettingsController: () => controller,
}));
vi.mock("./settings/GeneralSettings", () => {
  loaded.push("GeneralSettings");
  return {
    GeneralSettings: () =>
      createElement(
        "div",
        { "data-testid": "GeneralSettings" },
        createElement("input", { id: "setting-launch-at-login" }),
        createElement("h3", { id: "setting-early-access", tabIndex: -1 }),
        createElement("li", { id: "setting-early-access-forum", tabIndex: -1 }),
        createElement("li", { id: "setting-early-access-drive", tabIndex: -1 }),
        createElement("li", {
          id: "setting-early-access-remoteControl",
          tabIndex: -1,
        }),
      ),
  };
});
vi.mock("./settings/AppearanceSettings", () => {
  loaded.push("AppearanceSettings");
  return {
    AppearanceSettings: () =>
      createElement("input", {
        "data-testid": "AppearanceSettings",
        id: "setting-launch-at-login",
      }),
  };
});
vi.mock("./settings/ScreenshotShortcutSettings", () => {
  loaded.push("ScreenshotShortcutSettings");
  return {
    ScreenshotShortcutSettings: () =>
      createElement("input", {
        "data-testid": "ScreenshotShortcutSettings",
        id: "setting-launch-at-login",
      }),
  };
});
vi.mock("./settings/NotificationSettings", () => {
  loaded.push("NotificationSettings");
  return {
    NotificationSettings: () =>
      createElement(
        "div",
        null,
        createElement("input", {
          "data-testid": "NotificationSettings",
          id: "setting-calls",
        }),
        createElement("select", { id: "setting-ringtone" }),
        createElement("button", {
          id: "setting-media-device-check",
          disabled: true,
        }),
      ),
  };
});
vi.mock("./settings/NetworkSettings", () => {
  loaded.push("NetworkSettings");
  return {
    AssistanceSettings: () =>
      createElement("input", {
        "data-testid": "AssistanceSettings",
        id: "setting-assistance-enabled",
      }),
    DiscoverySettings: () =>
      createElement("input", { id: "setting-discovery-scope" }),
    DeliverySettings: () =>
      createElement(
        "details",
        {},
        createElement("input", { id: "setting-mailbox-send" }),
      ),
  };
});
vi.mock("./settings/SecuritySettings", () => {
  loaded.push("SecuritySettings");
  return {
    SecuritySettings: ({
      onDraftChange,
      presetDraft,
      onVisibility,
    }: import("./settings/loadSettingsPage").SettingsPageProps) =>
      createElement(
        "div",
        {},
        createElement("input", {
          "data-testid": "SecuritySettings",
          id: "setting-launch-at-login",
        }),
        createElement(
          "button",
          { id: "change-preset", onClick: () => onDraftChange("strict") },
          presetDraft ?? "none",
        ),
        createElement("button", {
          id: "open-visibility",
          onClick: onVisibility,
        }),
      ),
  };
});
vi.mock("./settings/LocalAgentSettings", () => {
  loaded.push("LocalAgentSettings");
  return {
    LocalAgentSettings: () =>
      createElement("input", {
        "data-testid": "LocalAgentSettings",
        id: "setting-launch-at-login",
      }),
  };
});
vi.mock("./settings/FileSettings", () => {
  loaded.push("FileSettings");
  return {
    FileSettings: ({
      onLimitDraft,
      onLimitSaving,
    }: import("./settings/loadSettingsPage").SettingsPageProps) =>
      createElement(
        "div",
        { "data-testid": "FileSettings" },
        createElement("input", { id: "setting-launch-at-login" }),
        createElement("button", {
          id: "setting-attachment-receive",
          disabled: true,
          "aria-busy": "true",
        }),
        createElement("button", {
          id: "setting-attachment-limit",
          disabled: true,
          "aria-busy": "true",
        }),
        createElement("button", { id: "setting-download-folder" }),
        createElement("button", {
          id: "limit-saving",
          onClick: () => onLimitSaving?.(true),
        }),
        createElement("button", {
          id: "limit-idle",
          onClick: () => onLimitSaving?.(false),
        }),
        createElement("button", {
          id: "edit-limit",
          onClick: () => onLimitDraft?.("42"),
        }),
      ),
  };
});
vi.mock("./settings/HistorySettings", () => {
  loaded.push("HistorySettings");
  return {
    HistorySettings: () =>
      createElement("input", {
        "data-testid": "HistorySettings",
        id: "setting-launch-at-login",
      }),
  };
});
vi.mock("./settings/loadSettingsPage", async (importOriginal) => {
  const original =
    await importOriginal<typeof import("./settings/loadSettingsPage")>();
  return {
    ...original,
    loadSettingsPage: (
      category: Parameters<typeof original.loadSettingsPage>[0],
    ) => {
      requests.push(category);
      return original.loadSettingsPage(category);
    },
  };
});
import { SettingsDialog } from "./SettingsDialog";
it("warms a focused settings category but mounts it only after selection", async () => {
  expect(loaded).toEqual([]);
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  Element.prototype.scrollIntoView = vi.fn();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () => {
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open: false },
        ),
      );
    });
    expect(loaded).toEqual([]);
    await act(async () => {
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open: true },
        ),
      );
    });
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-testid="GeneralSettings"]'),
      ).not.toBeNull(),
    );
    expect(loaded).toEqual(["GeneralSettings"]);
    const appearance = document.querySelector<HTMLButtonElement>(
      '[data-testid="settings-nav-appearance"]',
    )!;
    await act(async () => appearance.focus());
    await vi.waitFor(() => expect(loaded).toContain("AppearanceSettings"));
    expect(
      document.querySelector('[data-testid="AppearanceSettings"]'),
    ).toBeNull();
    const nav = appearance.closest("nav")!;
    const buttons = Array.from(nav.querySelectorAll("button[aria-controls]"));
    async function press(key: string) {
      await act(async () => {
        document.activeElement!.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
    }
    const modified = new KeyboardEvent("keydown", {
      key: "End",
      ctrlKey: true,
      bubbles: true,
      cancelable: true,
    });
    appearance.dispatchEvent(modified);
    expect(document.activeElement).toBe(appearance);
    const icon = document.createElement("span");
    nav.append(icon);
    icon.dispatchEvent(
      new KeyboardEvent("keydown", { key: "End", bubbles: true }),
    );
    const extra = document.createElement("button");
    nav.append(extra);
    extra.dispatchEvent(
      new KeyboardEvent("keydown", { key: "End", bubbles: true }),
    );
    extra.remove();
    icon.remove();
    expect(document.activeElement).toBe(appearance);
    await press("End");
    expect(document.activeElement).toBe(buttons[buttons.length - 1]);
    await press("Home");
    expect(document.activeElement).toBe(buttons[0]);
    for (const [axis, next, prev] of [
      ["column", "ArrowDown", "ArrowUp"],
      ["row", "ArrowRight", "ArrowLeft"],
    ]) {
      nav.style.flexDirection = axis;
      await press(next);
      expect(document.activeElement).toBe(buttons[1]);
      await press(prev);
      expect(document.activeElement).toBe(buttons[0]);
    }
    await press("a");
    expect(document.activeElement).toBe(buttons[0]);
    expect(
      document.querySelector('[data-testid="GeneralSettings"]'),
    ).not.toBeNull();
    await act(async () => appearance.click());
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-testid="AppearanceSettings"]'),
      ).not.toBeNull(),
    );
    expect(loaded).toEqual([
      "GeneralSettings",
      "AppearanceSettings",
      "LocalAgentSettings",
    ]);
    expect(
      document.querySelector('[data-testid="GeneralSettings"]'),
    ).toBeNull();
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("opens and reopens directly at the requested category without importing the previous page", async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  Element.prototype.scrollIntoView = vi.fn();
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const render = async (open: boolean, category: "history" | "privacy") => {
    await act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open, initialTarget: { category } },
        ),
      ),
    );
  };
  try {
    requests.length = 0;
    await render(true, "history");
    expect(requests).toEqual(["history"]);
    await render(false, "history");
    requests.length = 0;
    await render(true, "privacy");
    expect(requests).toEqual(["privacy"]);
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("navigates settings search by keyboard and pointer without applying a value", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const scroll = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = vi.fn();
  try {
    await act(async () => {
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open: true },
        ),
      );
    });
    const search =
      document.querySelector<HTMLInputElement>('[role="combobox"]')!;
    const type = (value: string) =>
      act(() => {
        search.focus();
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(search, value);
        search.dispatchEvent(new Event("input", { bubbles: true }));
      });
    const key = (key: string, isComposing = false) =>
      act(() => {
        search.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            isComposing,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
    const options = () =>
      Array.from(document.querySelectorAll<HTMLElement>('[role="option"]'));
    type("nonexistent-setting");
    expect(options()[0].getAttribute("aria-disabled")).toBe("true");
    key("Enter");
    expect(search.value).toBe("nonexistent-setting");
    key("Escape");
    expect(search.getAttribute("aria-expanded")).toBe("false");
    type("mailbox");
    expect(options()).toHaveLength(3);
    key("ArrowUp");
    expect(search.getAttribute("aria-activedescendant")).toBe(options()[2].id);
    key("ArrowDown");
    expect(search.getAttribute("aria-activedescendant")).toBe(options()[0].id);
    key("Enter", true);
    expect(search.value).toBe("mailbox");
    type("SETTINGS.launchAtLogin");
    key("Enter");
    expect(document.activeElement?.id).toBe("setting-launch-at-login");
    expect(search.value).toBe("");
    for (const [query, title, target] of [
      ["earlyAccess.title", "earlyAccess.title", "setting-early-access"],
      [
        "earlyAccess.experimental",
        "nearby.title",
        "setting-early-access-forum",
      ],
      ["earlyAccess.forumAlias", "nearby.title", "setting-early-access-forum"],
      ["nearby.title", "nearby.title", "setting-early-access-forum"],
      [
        "linkedView.control",
        "linkedView.access",
        "setting-early-access-remoteControl",
      ],
      ["earlyAccess.preview", "meshDrive.title", "setting-early-access-drive"],
      [
        "earlyAccess.driveAlias",
        "meshDrive.title",
        "setting-early-access-drive",
      ],
    ] as const) {
      type(query);
      expect(options()[0].textContent).toContain(title);
      key("Enter");
      expect(document.activeElement?.id).toBe(target);
    }
    type("settings.assist.calls");
    act(() => {
      const item = options()[0];
      expect(
        item.dispatchEvent(
          new MouseEvent("mousedown", { bubbles: true, cancelable: true }),
        ),
      ).toBe(false);
      item.click();
    });
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-testid="NotificationSettings"]'),
      ).not.toBeNull(),
    );
    expect(search.value).toBe("");
    type("settings.categories.assistance");
    key("Enter");
    await vi.waitFor(() =>
      expect(
        document.querySelector('[data-testid="AssistanceSettings"]'),
      ).not.toBeNull(),
    );
    type("settings.mailbox.send");
    key("Enter");
    await vi.waitFor(() =>
      expect(document.activeElement?.id).toBe("setting-mailbox-send"),
    );
    expect(document.activeElement?.closest("details")?.open).toBe(true);
    type("settings.discoveryScope");
    key("Enter");
    await vi.waitFor(() =>
      expect(document.activeElement?.id).toBe("setting-discovery-scope"),
    );
    type("mailbox");
    act(() => search.blur());
    expect(options()).toHaveLength(0);
  } finally {
    await act(async () => root.unmount());
    container.remove();
    Element.prototype.scrollIntoView = scroll;
    vi.unstubAllGlobals();
  }
});

it("shares an in-flight category import between navigation and activation", async () => {
  vi.resetModules();
  const { loadSettingsPage } = await vi.importActual<
    typeof import("./settings/loadSettingsPage")
  >("./settings/loadSettingsPage");
  const first = loadSettingsPage("privacy");
  const second = loadSettingsPage("privacy");
  expect(second).toBe(first);
  await first;
});

it("resumes focus on the requested receipt setting only if the loading fallback still owns focus", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const scroll = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = vi.fn();
  const render = (open: boolean, controlId: string) =>
    act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open, initialTarget: { category: "files", controlId } },
        ),
      ),
    );
  try {
    for (const control of [
      "setting-attachment-receive",
      "setting-attachment-limit",
    ]) {
      for (const moved of [false, true]) {
        await render(false, control);
        await render(true, control);
        const target = document.querySelector<HTMLButtonElement>(
          "#" + control,
        )!;
        const other = document.querySelector<HTMLButtonElement>(
          "#setting-download-folder",
        )!;
        expect(target.disabled).toBe(true);
        if (moved) other.focus();
        await act(async () => {
          target.disabled = false;
        });
        expect(document.activeElement).not.toBe(target);
        await act(async () => {
          target.disabled = false;
          target.setAttribute("aria-busy", "false");
        });
        expect(document.activeElement).toBe(moved ? other : target);
      }
    }
    await render(true, "setting-download-folder");
    await render(true, "setting-ringtone");
    expect(document.activeElement?.id).toBe("setting-calls");
    Object.assign(controller, { settings: null });
    await render(true, "setting-media-device-check");
    Object.assign(controller, { settings: { calls_enabled: true } });
    await render(false, "setting-media-device-check");
    await render(true, "setting-media-device-check");
    expect(document.activeElement?.id).toBe("settings-nav-notifications");
    await render(true, "setting-download-folder");
    await render(true, "setting-ringtone");
    expect(document.activeElement?.id).toBe("setting-ringtone");
    Object.assign(controller, { settings: {} });
    await render(true, "setting-download-folder");
    await render(true, "setting-voice-relay");
    expect(document.activeElement?.id).toBe("setting-calls");
  } finally {
    Object.assign(controller, { settings: {} });
    act(() => root.unmount());
    host.remove();
    Element.prototype.scrollIntoView = scroll;
    vi.unstubAllGlobals();
  }
});
it("keeps unsaved file limits when dismissal is canceled and discards only on confirmation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const close = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          {
            open: true,
            onOpenChange: close,
            initialTarget: { category: "files" },
          },
        ),
      ),
    );
    await act(async () =>
      document.querySelector<HTMLButtonElement>("#edit-limit")!.click(),
    );
    const escape = async () =>
      act(async () => {
        document.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Escape",
            bubbles: true,
            cancelable: true,
          }),
        );
      });
    const click = (label: string) =>
      act(async () =>
        Array.from(document.querySelectorAll("button"))
          .find((b) => b.textContent === label)!
          .click(),
      );
    await escape();
    expect(document.body.textContent).toContain("notes.discardPrompt");
    await click("common.cancel");
    expect(close).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("deviceSettings.unsavedLimit");
    await escape();
    await click("notes.discard");
    expect(close).toHaveBeenCalledWith(false);
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
it("returns to the download control after retrying a failed readback", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const scroll = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = vi.fn();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const render = () =>
    act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          { open: true, initialTarget: { category: "files" } },
        ),
      ),
    );
  const initial = controller.settings;
  const retry = vi.spyOn(controller, "reload");
  try {
    await render();
    document.getElementById("settings-category-panel")!.focus();
    Object.assign(controller, {
      settings: null,
      loadError: { kind: "refresh", detail: "offline" },
    });
    await render();
    const button = document.querySelector<HTMLButtonElement>(
      "[data-testid=settings-error] button",
    )!;
    await act(async () => button.click());
    expect(retry).toHaveBeenCalledOnce();
    Object.assign(controller, { settings: {}, loadError: null });
    await render();
    expect(document.activeElement?.id).toBe("setting-download-folder");
    const nav = document.querySelector<HTMLButtonElement>(
      "[data-testid=settings-nav-files]",
    )!;
    nav.focus();
    Object.assign(controller, {
      settings: null,
      loadError: { kind: "refresh", detail: "offline" },
    });
    await render();
    expect(document.activeElement).toBe(nav);
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          "[data-testid=settings-error] button",
        )!
        .click(),
    );
    Object.assign(controller, { settings: {}, loadError: null });
    await render();
    expect(document.activeElement).toBe(nav);
    Object.assign(controller, {
      settings: null,
      loadError: { kind: "load", detail: "offline" },
    });
    await render();
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          "[data-testid=settings-error] button",
        )!
        .click(),
    );
    expect(retry).toHaveBeenCalledTimes(3);
  } finally {
    Object.assign(controller, { settings: initial, loadError: null });
    retry.mockRestore();
    act(() => root.unmount());
    host.remove();
    Element.prototype.scrollIntoView = scroll;
    vi.unstubAllGlobals();
  }
});

it("guards pending limit and privacy saves, then dismisses once the preset is acknowledged", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host),
    close = vi.fn();
  const scroll = Element.prototype.scrollIntoView;
  Element.prototype.scrollIntoView = vi.fn();
  const show = (
    category: "privacy" | "files" | "notifications",
    controlId?: string,
  ) =>
    act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof SettingsDialog>[0]>>(
          SettingsDialog,
          {
            open: true,
            onOpenChange: close,
            initialTarget: { category, controlId },
          },
        ),
      ),
    );
  const click = (id: string) =>
    act(async () => document.getElementById(id)!.click());
  const escape = (isComposing = false) =>
    act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
          isComposing,
        }),
      );
    });
  const original = { ...controller };
  try {
    await show("files");
    await click("limit-saving");
    await escape();
    expect(close).not.toHaveBeenCalled();
    await click("limit-idle");
    await escape(true);
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          keyCode: 229,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(close).not.toHaveBeenCalled();
    await show("privacy");
    await click("change-preset");
    expect(document.getElementById("change-preset")!.textContent).toBe(
      "strict",
    );
    Object.assign(controller, { saving: true, savingCategory: "privacy" });
    await show("privacy");
    await escape();
    expect(close).not.toHaveBeenCalled();
    Object.assign(controller, {
      saving: false,
      settings: { privacy_level: "strict" },
    });
    await show("privacy");
    expect(document.getElementById("change-preset")!.textContent).toBe("none");
    await click("open-visibility");
    expect(
      document.querySelector('[data-testid="settings-page-connection"]'),
    ).toBeTruthy();
    await escape();
    expect(close).toHaveBeenCalledWith(false);
  } finally {
    act(() => root.unmount());
    host.remove();
    Object.assign(controller, original);
    Reflect.deleteProperty(controller, "savingCategory");
    Element.prototype.scrollIntoView = scroll;
    vi.unstubAllGlobals();
  }
});
