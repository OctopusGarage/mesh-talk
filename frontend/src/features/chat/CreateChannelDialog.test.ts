// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import "@/lib/i18n";

const state = vi.hoisted(() => ({
  policy: {
    loaded: true,
    error: null as string | null,
    contacts: {},
    owner: "test",
    load: vi.fn(),
  },
  myAccountId: "duncan",
  peers: [
    {
      user_id: "device-b",
      account_id: "einstein",
      name: "Old name",
      post_office: false,
    },
    {
      user_id: "device-a",
      account_id: "einstein",
      name: "Old name",
      post_office: false,
    },
    {
      user_id: "own-sibling",
      account_id: "duncan",
      name: "Duncan",
      post_office: false,
    },
    {
      user_id: "relay",
      account_id: "relay-account",
      name: "Post office",
      post_office: true,
    },
  ],
  accounts: [{ account_id: "einstein", names: ["爱咪斯坦"], device_count: 2 }],
  favorites: {},
  createChannel: vi.fn(),
  refreshRoster: vi.fn(),
  setCompatibilityNotice: vi.fn(),
  setCompatibilityIssues: vi.fn(),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: typeof state) => unknown) => select(state),
}));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: (select: (s: unknown) => unknown) => select(state.policy),
}));
vi.mock("@/components/ui/dialog", () => {
  const Wrapper = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      open,
      onOpenChange,
    }: {
      children: ReactNode;
      open: boolean;
      onOpenChange: (open: boolean) => void;
    }) =>
      createElement(
        "div",
        null,
        !open &&
          createElement("button", {
            "data-open-form": true,
            onClick: () => onOpenChange(true),
          }),
        children,
      ),
    ...Object.fromEntries(
      [
        "DialogContent",
        "DialogHeader",
        "DialogTitle",
        "DialogDescription",
        "DialogTrigger",
      ].map((key) => [key, Wrapper]),
    ),
  };
});
vi.mock("@/components/identity", () => ({
  IdentityCrest: ({ id, name }: { id: string; name: string }) =>
    createElement("span", { "data-identity": id }, name),
}));

import { CreateChannelDialog } from "./CreateChannelDialog";

async function openForm(
  root: ReturnType<typeof createRoot>,
  host: HTMLElement,
) {
  await act(async () => root.render(createElement(CreateChannelDialog)));
  expect(host.querySelector("[data-identity]")).toBeNull();
  await act(async () =>
    host.querySelector<HTMLButtonElement>("[data-open-form]")!.click(),
  );
}

async function openedMarkup() {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await openForm(root, host);
    return host.innerHTML;
  } finally {
    await act(async () => root.unmount());
  }
}

it("invites an account once, uses its nickname, and excludes our own linked devices", async () => {
  const html = await openedMarkup();
  expect(html.match(/data-identity=/g)).toHaveLength(1);
  expect(html).toContain('data-identity="einstein"');
  expect(html).toContain("爱咪斯坦");
  expect(html).not.toContain("own-sibling");
  expect(html).not.toContain("Each device must accept");
});

it.each([false, true])(
  "keeps account IDs through device changes (temporary: %s)",
  async (temporary) => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const peers = state.peers;
    try {
      state.createChannel.mockResolvedValue(true);
      await openForm(root, host);
      await act(async () => {
        host
          .querySelector<HTMLButtonElement>('button[aria-pressed="false"]')!
          .click();
        const input = host.querySelector("input")!;
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, "Team");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      if (temporary)
        await act(async () =>
          host
            .querySelector<HTMLInputElement>('input[type="checkbox"]')!
            .click(),
        );
      state.peers = peers.filter((peer) => peer.user_id !== "device-a");
      await act(async () => root.render(createElement(CreateChannelDialog)));
      expect(host.querySelectorAll('button[aria-pressed="true"]')).toHaveLength(
        1,
      );
      await act(async () => {
        [...host.querySelectorAll("button")]
          .find((button) => button.textContent === "Create")!
          .click();
      });
      if (temporary)
        expect(state.createChannel).toHaveBeenCalledWith("Team", ["einstein"], {
          mode: "idle",
          duration_ms: 259200000,
        });
      else
        expect(state.createChannel).toHaveBeenCalledWith("Team", ["einstein"]);
    } finally {
      state.peers = peers;
      await act(async () => root.unmount());
      host.remove();
      state.createChannel.mockReset();
    }
  },
);

it.each([false, true])(
  "preserves selection through a failed handshake and retry (multiple: %s)",
  async (multiple) => {
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const peers = state.peers;
    if (multiple)
      state.peers = [
        ...peers,
        { ...peers[0], user_id: "second", account_id: "second" },
      ];
    state.setCompatibilityIssues.mockClear();
    try {
      state.createChannel
        .mockRejectedValueOnce({
          kind: "compatibility",
          message: "account invitation compatibility: verification unavailable",
        })
        .mockResolvedValueOnce(true);
      await openForm(root, host);
      await act(async () => {
        host
          .querySelectorAll<HTMLButtonElement>('button[aria-pressed="false"]')
          .forEach((button) => button.click());
        const input = host.querySelector("input")!;
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, "Team");
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      const submit = () =>
        act(async () => {
          [...host.querySelectorAll("button")]
            .find((button) => button.textContent === "Create")!
            .click();
        });
      await submit();
      expect(state.createChannel).toHaveBeenCalledOnce();
      expect(host.querySelector('[role="alert"]')?.textContent).toContain(
        "could not be confirmed",
      );
      expect(host.querySelector('[role="alert"]')?.textContent).not.toMatch(
        /update|older client/i,
      );
      expect(state.setCompatibilityNotice).not.toHaveBeenCalled();
      if (multiple) expect(state.setCompatibilityIssues).not.toHaveBeenCalled();
      else
        expect(state.setCompatibilityIssues).toHaveBeenCalledWith(
          ["einstein"],
          expect.objectContaining({ reason: "temporarily_unavailable" }),
        );
      const [refresh, choose] = host.querySelectorAll<HTMLButtonElement>(
        '[data-testid="compatibility-notice"] button',
      );
      state.refreshRoster.mockClear();
      await act(async () => refresh.click());
      expect(state.refreshRoster).toHaveBeenCalledOnce();
      await act(async () => choose.click());
      expect(host.querySelector('[role="alert"]')).toBeNull();
      expect(host.contains(document.activeElement)).toBe(true);
      await submit();
      expect(state.createChannel).toHaveBeenCalledTimes(2);
      expect(state.createChannel.mock.calls[1]).toEqual(
        state.createChannel.mock.calls[0],
      );
      expect(state.setCompatibilityIssues).toHaveBeenLastCalledWith(
        state.createChannel.mock.calls[0][1],
        null,
      );
      expect(host.querySelector('[role="alert"]')).toBeNull();
    } finally {
      state.peers = peers;
      await act(async () => root.unmount());
      host.remove();
      state.createChannel.mockReset();
    }
  },
);

it("does not merge different accounts just because their nicknames match", async () => {
  const peers = state.peers;
  try {
    state.peers = [
      ...peers,
      {
        user_id: "other",
        account_id: "other-account",
        name: "爱咪斯坦",
        post_office: false,
      },
    ];
    const html = await openedMarkup();
    expect(html.match(/data-identity=/g)).toHaveLength(2);
    expect(html).toContain('data-identity="other-account"');
  } finally {
    state.peers = peers;
  }
});

it("keeps early closure visible and validates the inactivity cap before creating", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await openForm(root, host);
    await act(async () =>
      host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
    );
    expect(host.textContent).toContain("creator can end");
    const toggle = host.querySelectorAll<HTMLInputElement>(
      'input[type="checkbox"]',
    )[1];
    await act(async () => toggle.click());
    const cap = host.querySelectorAll("select")[2];
    await act(async () => {
      cap.value = "60";
      cap.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    await act(async () => toggle.click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    const mode = host.querySelector("select")!;
    await act(async () => {
      mode.value = "until";
      mode.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.querySelector('input[type="datetime-local"]')).not.toBeNull();
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
  }
});

it("submits custom hours as a fixed duration and prevents zero-length chats", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const select = async (element: HTMLSelectElement, value: string) => {
    await act(async () => {
      element.value = value;
      element.dispatchEvent(new Event("change", { bubbles: true }));
    });
  };
  const fill = async (element: HTMLInputElement, value: string) => {
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(element, value);
      element.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  try {
    state.createChannel.mockResolvedValue(true);
    await openForm(root, host);
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('button[aria-pressed="false"]')!
        .click(),
    );
    await fill(host.querySelector("input")!, "Short chat");
    await act(async () =>
      host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
    );
    await select(host.querySelector("select")!, "duration");
    await select(host.querySelectorAll("select")[1], "custom");
    const amount = host.querySelector<HTMLInputElement>(
      'input[type="number"]',
    )!;
    const submit = [...host.querySelectorAll("button")].find(
      (b) => b.textContent === "Create",
    )!;
    await fill(amount, "");
    expect(submit.disabled).toBe(true);
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    await fill(amount, "2");
    await select(host.querySelectorAll("select")[2], "60");
    expect(submit.disabled).toBe(false);
    await act(async () => submit.click());
    expect(state.createChannel).toHaveBeenCalledWith(
      "Short chat",
      ["einstein"],
      {
        mode: "duration",
        duration_ms: 7_200_000,
      },
    );
  } finally {
    await act(async () => root.unmount());
    host.remove();
    state.createChannel.mockReset();
  }
});

it("filters large invite lists without clearing selected accounts", async () => {
  const rootHost = document.createElement("div");
  const root = createRoot(rootHost);
  const original = state.peers;
  try {
    state.peers = Array.from({ length: 12 }, (_, i) => ({
      user_id: "device" + i,
      account_id: "account" + i,
      name: "Person " + i,
      post_office: false,
    }));
    await openForm(root, rootHost);
    const filter = rootHost.querySelector<HTMLInputElement>(
      'input[type="search"]',
    )!;
    const fill = (value: string) =>
      act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(filter, value);
        filter.dispatchEvent(new Event("input", { bubbles: true }));
      });
    await fill(" PERSON １１ ");
    const button = () =>
      rootHost.querySelector<HTMLButtonElement>("button[aria-pressed]")!;
    expect(button().textContent).toContain("Person 11");
    await act(async () => button().click());
    await fill("absent");
    expect(rootHost.querySelector('[role="status"]')).not.toBeNull();
    await fill("account11");
    expect(button().getAttribute("aria-pressed")).toBe("true");
  } finally {
    state.peers = original;
    await act(async () => root.unmount());
  }
});

it("starts a preselected temporary chat without sharing a local nickname", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const close = vi.fn();
  state.createChannel.mockClear().mockResolvedValue(true);
  try {
    await act(async () =>
      root.render(
        createElement(CreateChannelDialog, {
          initialAccount: "einstein",
          closeTemporary: close,
        }),
      ),
    );
    expect(
      host.querySelector('select[aria-label="Temporary chat"]'),
    ).toBeTruthy();
    expect(host.querySelectorAll('input[type="checkbox"]')).toHaveLength(1);
    const input = host.querySelector("input")!;
    const generated = input.value;
    expect(generated).toMatch(/^Temporary chat · .+/);
    expect(generated).not.toContain("爱咪斯坦");
    for (const title of ["Planning", "  "]) {
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, title);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
      await act(async () => {
        input.dispatchEvent(new FocusEvent("focusout", { bubbles: true }));
      });
      expect(input.value).toBe(title.trim() || generated);
    }
    await act(async () => {
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === "Create")!
        .click();
    });
    expect(state.createChannel).toHaveBeenCalledWith(generated, ["einstein"], {
      mode: "idle",
      duration_ms: 259200000,
    });
    expect(close).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});

it("preserves edits on cancel and clears them together on confirmed discard", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await openForm(root, host);
    await act(async () => {
      host
        .querySelector<HTMLButtonElement>('button[aria-pressed="false"]')!
        .click();
      const input = host.querySelector("input")!;
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "Private");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click();
    });
    await act(async () => {
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === "Cancel")!
        .click();
    });
    expect(host.querySelector("input")!.value).toBe("Private");
    const cancels = () =>
      [...host.querySelectorAll("button")].filter(
        (b) => b.textContent === "Cancel",
      );
    await act(async () => cancels()[1].click());
    expect(cancels()).toHaveLength(1);
    expect(host.querySelector("input")!.value).toBe("Private");
    await act(async () => cancels()[0].click());
    await act(async () => {
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === "Discard changes")!
        .click();
    });
    expect(host.querySelector("input")!.value).toBe("");
    expect(host.querySelector('button[aria-pressed="true"]')).toBeNull();
    expect(
      host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.checked,
    ).toBe(false);
  } finally {
    await act(async () => root.unmount());
  }
});

it("keeps an invitation during contact loading, failure and retry", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const props = { initialAccount: "einstein", closeTemporary: vi.fn() };
  const render = () =>
    act(async () => root.render(createElement(CreateChannelDialog, props)));
  try {
    state.policy.loaded = false;
    await render();
    const title = host.querySelector("input")!.value;
    expect(host.textContent).toContain("Loading");
    expect(host.textContent).not.toContain("unavailable");
    state.policy.error = "load";
    await render();
    expect(host.textContent).toContain("Could not load contact visibility");
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
    expect(state.policy.load).toHaveBeenCalledWith("test");
    state.policy.error = null;
    state.policy.loaded = true;
    await render();
    expect(host.querySelector("input")!.value).toBe(title);
    expect(host.querySelector('[aria-pressed="true"]')).not.toBeNull();
  } finally {
    state.policy.error = null;
    state.policy.loaded = true;
    await act(async () => root.unmount());
  }
});

it("blocks creation if a selected account disappears", async () => {
  const peers = state.peers;
  const props = { initialAccount: "einstein", closeTemporary: vi.fn() };
  const host = document.createElement("div");
  const dialog = createRoot(host);
  try {
    await act(async () =>
      dialog.render(createElement(CreateChannelDialog, props)),
    );
    state.peers = [];
    await act(async () =>
      dialog.render(createElement(CreateChannelDialog, props)),
    );
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(
      "unavailable",
    );
    expect(
      [...host.querySelectorAll("button")].find(
        (b) => b.textContent === "Create",
      )!.disabled,
    ).toBe(true);
  } finally {
    state.peers = peers;
    await act(async () => dialog.unmount());
  }
});

it("removes only unavailable invitations and preserves the temporary title and lifetime", async () => {
  const peers = state.peers;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const props = { initialAccount: "missing", closeTemporary: vi.fn() };
  try {
    state.createChannel.mockResolvedValue(true);
    await act(async () =>
      root.render(createElement(CreateChannelDialog, props)),
    );
    const input = host.querySelector("input")!;
    const title = input.value;
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('button[aria-pressed="false"]')!
        .click(),
    );
    const button = (name: string) =>
      [...host.querySelectorAll("button")].find((b) => b.textContent === name)!;
    expect(button("Create").disabled).toBe(true);
    await act(async () => button("Remove unavailable selections").click());
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(input.value).toBe(title);
    expect(button("Create").disabled).toBe(false);
    await act(async () => button("Create").click());
    expect(state.createChannel).toHaveBeenCalledWith(title, ["einstein"], {
      mode: "idle",
      duration_ms: 259200000,
    });
  } finally {
    state.peers = peers;
    await act(async () => root.unmount());
    host.remove();
    state.createChannel.mockReset();
  }
});

it("rechecks the deadline on submit and never falls back to a permanent group", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const now = vi
    .spyOn(Date, "now")
    .mockReturnValue(new Date(2030, 0, 1, 11, 59).getTime());
  state.createChannel.mockClear();
  try {
    await openForm(root, host);
    const temporary = host.querySelector<HTMLInputElement>(
      'input[type="checkbox"]',
    )!;
    const create = () =>
      [...host.querySelectorAll("button")].find(
        (b) => b.textContent === "Create",
      )!;
    await act(async () => {
      host
        .querySelector<HTMLButtonElement>('button[aria-pressed="false"]')!
        .click();
      temporary.click();
    });
    expect(create().disabled).toBe(false);
    await act(async () => {
      const mode = host.querySelector("select")!;
      mode.value = "until";
      mode.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => {
      const until = host.querySelector<HTMLInputElement>(
        'input[type="datetime-local"]',
      )!;
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(until, "2030-01-01T12:00");
      until.dispatchEvent(new Event("input", { bubbles: true }));
    });
    expect(create().disabled).toBe(false);
    now.mockReturnValue(new Date(2030, 0, 1, 12, 0).getTime());
    await act(async () => create().click());
    expect(state.createChannel).not.toHaveBeenCalled();
    expect(temporary.checked).toBe(true);
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(create().disabled).toBe(true);
    await act(async () => temporary.click());
    expect(host.querySelector('input[type="datetime-local"]')).toBeNull();
    expect(create().disabled).toBe(true);
  } finally {
    now.mockRestore();
    await act(async () => root.unmount());
  }
});
