// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, onTestFinished, vi } from "vitest";
import { AccountProfilePanel } from "./AccountProfilePanel";
import { useSettings } from "@/store/settings";
import { useAuth } from "@/store/auth";
import type { AccountProfileView } from "@/lib/api/accountProfile";
const mocks = vi.hoisted(() => ({
  get: vi.fn(),
  saveBio: vi.fn(),
  setStatus: vi.fn(),
}));
vi.mock("@/lib/api/accountProfile", () => ({ accountProfile: mocks }));
let root: Root;
let host: HTMLDivElement;
function card(account: string): AccountProfileView {
  return {
    account_id: account,

    display_name: account,
    bio: account,
    created_at_ms: null,
  };
}
beforeEach(() => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  mocks.get.mockReset();
  mocks.saveBio.mockReset();
  mocks.setStatus.mockReset();
  useAuth.setState({
    user: {
      id: "owner",
      username: "tester",
      display_name: "Tester",
    },
    generation: 1,
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});
it("discards a card response when its contact has changed", async () => {
  let finish!: (value: AccountProfileView) => void;
  mocks.get
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce(card("bob"));
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "alice" })),
  );
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  await act(async () => finish(card("alice")));
  expect(
    host.querySelector('[data-testid="account-profile-details"]')?.textContent,
  ).toContain("bob");
  expect(
    host.querySelector('[data-testid="account-profile-details"]')?.textContent,
  ).not.toContain("alice");
});
it("discards a response after the local session generation retires", async () => {
  let finish!: (value: AccountProfileView) => void;
  mocks.get
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockImplementationOnce(() => new Promise(() => {}));
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "alice" })),
  );
  await act(async () => {
    useAuth.setState({ generation: 2 });
    finish(card("alice"));
  });
  expect(
    host.querySelector('[data-testid="account-profile-details"]'),
  ).toBeNull();
});
it("edits only About and keeps creation metadata read-only", async () => {
  mocks.get.mockResolvedValue({
    ...card("self"),
    created_at_ms: Date.UTC(2026, 0, 1),
  });
  mocks.saveBio.mockResolvedValue(undefined);
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  expect(host.querySelector("input")).toBeNull();
  expect(host.textContent).not.toMatch(
    /signed|witness|introduction|JSON|publish/i,
  );
  const area = host.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(area, "Hello");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const save = Array.from(host.querySelectorAll("button")).find(
    (b) => b.textContent === "Save",
  );
  await act(async () => save!.click());
  expect(mocks.saveBio).toHaveBeenCalledWith("owner", "Hello");
});
it("shows unknown dates without offering to supply one and keeps contacts read-only", async () => {
  mocks.get.mockResolvedValue(card("bob"));
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  expect(host.textContent).toContain("Unknown");
  expect(host.querySelector("textarea,input")).toBeNull();
});
it("does not apply a save response to a replacement contact", async () => {
  let finish!: () => void;
  mocks.get
    .mockResolvedValueOnce(card("alice"))
    .mockResolvedValueOnce(card("bob"));
  mocks.saveBio.mockImplementation(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "alice", own: true }),
    ),
  );
  const area = host.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(area, "Updated Alice");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === "Save")!
      .click(),
  );
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "bob", own: true }),
    ),
  );
  await act(async () => finish());
  expect(host.querySelector("textarea")!.value).toBe("bob");
  expect(host.textContent).not.toContain("About saved");
});
it("keeps a failed save draft editable for correction and retry", async () => {
  mocks.get.mockResolvedValue(card("self"));
  mocks.saveBio.mockRejectedValue(new Error("Could not save"));
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  const area = host.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(area, "New bio");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === "Save")!
      .click(),
  );
  expect(host.querySelector("textarea")!.disabled).toBe(false);
  expect(host.querySelector("textarea")!.value).toBe("New bio");
  expect(
    Array.from(host.querySelectorAll("button")).some(
      (button) => button.textContent === "Retry",
    ),
  ).toBe(false);
});
it("accepts exactly 2048 UTF-8 bytes and explains oversized multilingual bios before saving", async () => {
  mocks.get.mockResolvedValue(card("self"));
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  const area = host.querySelector("textarea")!;
  const change = async (value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )!.set!.call(area, value);
      area.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const save = () =>
    Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "Save",
    )!;
  await change("界".repeat(682) + "ab");
  expect(save().disabled).toBe(false);
  await change("界".repeat(682) + "abc");
  expect(save().disabled).toBe(true);
  expect(area.getAttribute("aria-invalid")).toBe("true");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("2048");
  expect(area.value).toBe("界".repeat(682) + "abc");
});
it("keeps contact details aligned with a newer live profile when the initial read finishes late", async () => {
  const { useAccountProfiles } = await import("@/store/accountProfiles");
  useAccountProfiles.getState().clear();
  let finish!: (value: AccountProfileView) => void;
  mocks.get
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce({ ...card("bob"), bio: "New live bio" });
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  await act(async () => useAccountProfiles.getState().invalidate("bob"));
  await act(async () => finish({ ...card("bob"), bio: "Outdated bio" }));
  expect(host.textContent).toContain("New live bio");
  expect(host.textContent).not.toContain("Outdated bio");
});
it("keeps an unsaved own About draft when a live profile arrives", async () => {
  const { useAccountProfiles } = await import("@/store/accountProfiles");
  useAccountProfiles.getState().clear();
  mocks.get
    .mockResolvedValueOnce(card("self"))
    .mockResolvedValueOnce({ ...card("self"), bio: "Sibling edit" });
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  const area = host.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(area, "Unsaved draft");
    area.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => useAccountProfiles.getState().invalidate("self"));
  mocks.get.mockResolvedValueOnce({ ...card("self"), bio: "Sibling edit" });
  await act(async () => useAccountProfiles.getState().clear());
  expect(host.querySelector("textarea")?.value).toBe("Unsaved draft");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Sibling edit",
  );
  let reject!: () => void;
  mocks.saveBio.mockImplementationOnce(
    () =>
      new Promise<void>((_, fail) => {
        reject = () => fail(new Error("retry"));
      }),
  );
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[aria-label="Save About"]')!.click(),
  );
  expect(
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.disabled,
  ).toBe(true);
  await act(async () => reject());
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
  );
  expect(host.querySelector("textarea")?.value).toBe("Sibling edit");
  mocks.get.mockResolvedValueOnce({ ...card("self"), bio: "Fresh" });
  await act(async () => useAccountProfiles.getState().invalidate("self"));
  expect(host.querySelector("textarea")?.value).toBe("Fresh");
});
it("does not replace a successful live profile with an obsolete request failure", async () => {
  const { useAccountProfiles } = await import("@/store/accountProfiles");
  useAccountProfiles.getState().clear();
  let fail!: (reason: Error) => void;
  mocks.get
    .mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          fail = reject;
        }),
    )
    .mockResolvedValueOnce({ ...card("bob"), bio: "Live bio" });
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  await act(async () => useAccountProfiles.getState().invalidate("bob"));
  await act(async () => fail(new Error("Obsolete network error")));
  expect(host.textContent).toContain("Live bio");
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it("restarts a pending profile load after recovered identity invalidates the cache", async () => {
  const { useAccountProfiles } = await import("@/store/accountProfiles");
  useAccountProfiles.getState().clear();
  let finish!: (value: AccountProfileView) => void;
  mocks.get
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce({ ...card("bob"), bio: "Recovered profile" });
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  await act(async () => {
    useAccountProfiles.getState().clear();
    finish({ ...card("bob"), bio: "Retired profile" });
  });
  expect(mocks.get).toHaveBeenCalledTimes(2);
  expect(host.textContent).toContain("Recovered profile");
  expect(host.textContent).not.toContain("Retired profile");
  expect(
    host.querySelector('[data-testid="account-profile-details"]'),
  ).not.toBeNull();
});

function enablePersonalStatus() {
  const { local } = useSettings.getState();
  useSettings.setState({
    local: { ...local, features: { ...local.features, status: true } },
  });
  return () => useSettings.setState({ local });
}

const activeStatus = () => ({
  emoji: "😊",
  preset: "happy",
  name: "",
  message: "Hiking",
  expires_at_ms: Date.now() + 60000,
});
async function clickStatusButton(text: string) {
  const button = Array.from(
    document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button'),
  ).find((b) => b.textContent?.includes(text));
  expect(button).toBeDefined();
  await act(async () => button!.click());
}
it("keeps a failed status draft and allows retry, renewal and ending without changing About", async () => {
  onTestFinished(enablePersonalStatus());
  mocks.get.mockResolvedValue(card("self"));
  mocks.setStatus
    .mockRejectedValueOnce(new Error("failed"))
    .mockResolvedValue(undefined);
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  const open = () =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="personal-status-profile"]',
        )!
        .click(),
    );
  await open();
  await clickStatusButton("Happy");
  await clickStatusButton("Set status");
  expect(document.querySelector('[role="alert"]')).toBeTruthy();
  expect(
    document.querySelector('[aria-pressed="true"]')?.textContent,
  ).toContain("Happy");
  mocks.get.mockResolvedValue({ ...card("self"), status: activeStatus() });
  await clickStatusButton("Set status");
  expect(mocks.setStatus).toHaveBeenCalledWith("owner", {
    emoji: "😊",
    preset: "happy",
    name: "",
    message: "",
  });
  await open();
  await clickStatusButton("Renew for 24 hours");
  expect(mocks.setStatus).toHaveBeenLastCalledWith("owner", {
    emoji: "😊",
    preset: "happy",
    name: "",
    message: "Hiking",
  });
  await open();
  mocks.get.mockResolvedValue(card("self"));
  await clickStatusButton("End status");
  expect(mocks.setStatus).toHaveBeenLastCalledWith("owner", null);
  expect(host.textContent).toContain("Set status");
  expect(mocks.saveBio).not.toHaveBeenCalled();
});
it("expires a read-only contact status on resume without refetching", async () => {
  onTestFinished(enablePersonalStatus());
  const status = activeStatus();
  mocks.get.mockResolvedValue({ ...card("bob"), status });
  await act(async () =>
    root.render(createElement(AccountProfilePanel, { accountId: "bob" })),
  );
  expect(host.textContent).toContain("Hiking");
  const reads = mocks.get.mock.calls.length;
  const clock = vi.spyOn(Date, "now").mockReturnValue(status.expires_at_ms);
  try {
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(host.textContent).not.toContain("Hiking");
    expect(host.textContent).toContain("bob");
    expect(mocks.get).toHaveBeenCalledTimes(reads);
  } finally {
    clock.mockRestore();
  }
});

it("accepts a single compound emoji and limits custom text by Unicode code point", async () => {
  onTestFinished(enablePersonalStatus());
  mocks.get.mockResolvedValue(card("self"));
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        '[data-testid="personal-status-profile"]',
      )!
      .click(),
  );
  await clickStatusButton("Custom status");
  const [emoji, name, message] = document.querySelectorAll<HTMLInputElement>(
    '[role="dialog"] input',
  );
  const type = async (input: HTMLInputElement, value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, value);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  await type(name, "🌱".repeat(14));
  await type(message, "好".repeat(41));
  await act(async () => emoji.focus());
  expect(emoji.selectionEnd).toBe(emoji.value.length);
  await type(emoji, "xy");
  expect(
    document.querySelector<HTMLButtonElement>('form button[type="submit"]')
      ?.disabled,
  ).toBe(true);
  await type(emoji, "👩‍💻");
  const { useAccountProfiles } = await import("@/store/accountProfiles");
  await act(async () => useAccountProfiles.getState().clear());
  expect(document.body.contains(name)).toBe(true);
  expect(name.value).toBe("🌱".repeat(12));
  expect(emoji.value).toBe("👩‍💻");
  expect(message.value).toBe("好".repeat(40));
  await act(async () => {
    name.dispatchEvent(
      new CompositionEvent("compositionstart", { bubbles: true }),
    );
    const enter = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
    });
    name.dispatchEvent(enter);
    expect(enter.defaultPrevented).toBe(true);
    name.form!.requestSubmit();
    name.dispatchEvent(
      new CompositionEvent("compositionend", { bubbles: true }),
    );
  });
  expect(mocks.setStatus).not.toHaveBeenCalled();
  await clickStatusButton("Happy");
  await clickStatusButton("Custom status");
  expect(mocks.setStatus).not.toHaveBeenCalled();
  await clickStatusButton("Set status");
  expect(mocks.setStatus).toHaveBeenCalledWith("owner", {
    emoji: "👩‍💻",
    preset: null,
    name: "🌱".repeat(12),
    message: "好".repeat(40),
  });
});

it("retains profile retry after copying the account ID", async () => {
  mocks.get
    .mockRejectedValueOnce(new Error("Unavailable"))
    .mockResolvedValueOnce(card("self"));
  const original = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText: vi.fn().mockResolvedValue(undefined) },
  });
  try {
    await act(async () =>
      root.render(
        createElement(AccountProfilePanel, { accountId: "self", own: true }),
      ),
    );
    const click = async (text: string) =>
      act(async () =>
        Array.from(host.querySelectorAll("button"))
          .find((b) => b.textContent === text)!
          .click(),
      );
    await click("Copy account ID");
    expect(host.textContent).toContain("Account ID copied");
    expect(host.textContent).toContain("Unavailable");
    await click("Retry");
    expect(host.querySelector("textarea")?.disabled).toBe(false);
  } finally {
    if (original) Object.defineProperty(navigator, "clipboard", original);
    else Reflect.deleteProperty(navigator, "clipboard");
  }
});

it("can resume or discard an edited status without changing the saved profile", async () => {
  onTestFinished(enablePersonalStatus());
  mocks.get.mockResolvedValue({ ...card("self"), status: activeStatus() });
  await act(async () =>
    root.render(
      createElement(AccountProfilePanel, { accountId: "self", own: true }),
    ),
  );
  const open = () =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="personal-status-profile"]',
        )!
        .click(),
    );
  await open();
  await clickStatusButton("Edit");
  await clickStatusButton("Coffee");
  await clickStatusButton("Cancel");
  const confirm = async (label: string) => {
    const dialog = [...document.querySelectorAll('[role="dialog"]')].find((d) =>
      d.textContent?.includes("Discard unsaved profile changes?"),
    );
    expect(dialog).toBeDefined();
    await act(async () =>
      [...dialog!.querySelectorAll("button")]
        .find((b) => b.textContent === label)!
        .click(),
    );
  };
  await confirm("Cancel");
  expect(
    document.querySelector('[aria-pressed="true"]')?.textContent,
  ).toContain("Coffee");
  await clickStatusButton("Cancel");
  await confirm("Discard");
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  await open();
  expect(document.body.textContent).toContain("Hiking");
  expect(mocks.setStatus).not.toHaveBeenCalled();
});

it.each(["save", "failure", "refresh"])(
  "ignores a status %s completed after the owner generation changes",
  async (phase) => {
    onTestFinished(enablePersonalStatus());
    let finish!: () => void;
    const pending = new Promise((resolve, reject) => {
      finish = () =>
        phase === "failure"
          ? reject(new Error("retired"))
          : resolve(card("self"));
    });
    mocks.get.mockResolvedValue(card("self"));
    await act(async () =>
      root.render(
        createElement(AccountProfilePanel, { accountId: "self", own: true }),
      ),
    );
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="personal-status-profile"]',
        )!
        .click(),
    );
    await clickStatusButton("Coffee");
    if (phase === "refresh") mocks.get.mockReturnValueOnce(pending);
    else mocks.setStatus.mockReturnValueOnce(pending);
    await clickStatusButton("Set status");
    expect(mocks.setStatus).toHaveBeenCalledOnce();
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(document.querySelector('[role="dialog"]')).toBeTruthy();
    await act(async () => {
      useAuth.setState({ generation: 2 });
    });
    const before = mocks.get.mock.calls.length;
    await act(async () => finish());
    expect(mocks.get).toHaveBeenCalledTimes(before);
    expect(document.querySelector('[role="alert"]')).toBeNull();
  },
);

it.each([true, false])(
  "reconciles a missing profile without overwriting a dirty About field (dirty=%s)",
  async (dirty) => {
    const { useAccountProfiles } = await import("@/store/accountProfiles");
    useAccountProfiles.getState().clear();
    mocks.get.mockResolvedValue(card("self"));
    await act(async () =>
      root.render(
        createElement(AccountProfilePanel, { accountId: "self", own: true }),
      ),
    );
    const area = host.querySelector("textarea")!;
    if (dirty)
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLTextAreaElement.prototype,
          "value",
        )!.set!.call(area, "Draft");
        area.dispatchEvent(new Event("input", { bubbles: true }));
      });
    mocks.get.mockResolvedValue(null);
    await act(async () => useAccountProfiles.getState().invalidate("self"));
    if (dirty) {
      expect(area.value).toBe("Draft");
      await act(async () =>
        host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
      );
    }
    expect(area.value).toBe("");
    expect(mocks.saveBio).not.toHaveBeenCalled();
  },
);
