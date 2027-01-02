// @vitest-environment jsdom
import { act, createElement, Profiler, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import "@/lib/i18n";

const { state, dialog, input, api } = vi.hoisted(() => ({
  state: {
    hidden: {} as Record<string, unknown>,
    peers: [] as { user_id: string; account_id: string }[],
    channels: [] as { channel_id: string }[],
    ownerCurrent: true,
    open: vi.fn(),
  },
  dialog: {
    restore: null as null | ((event: Event) => void),
    onOpenChange: null as null | ((open: boolean) => void),
  },
  input: {
    onChange: null as null | ((event: { target: { value: string } }) => void),
  },
  api: {
    searchRecent: vi.fn(async () => ({
      hits: ["alice", "bob", "carol"].map((id) => ({
        is_channel: false,
        account_id: id as string | null,
        target: id,
        label: id,
        from_me: false,
        who: id,
        text: "term",
        wall_clock: 1,
        reference: { kind: "account", target: id, message_id: id },
      })),
      coverage: {
        scope: "recent-window",
        per_conversation_limit: 500,
        result_limit: 200,
        truncated: false,
      },
    })),
    searchContext: vi.fn(),
  },
}));

vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({
    owner: "host",
    current: () => state.ownerCurrent,
  }),
}));
vi.mock("@/lib/api", () => ({ chat: api }));
vi.mock("@/store/chat", () => ({
  useChat: (
    selector: (s: {
      channels: typeof state.channels;
      peers: unknown[];
      ready: boolean;
      open: typeof state.open;
    }) => unknown,
  ) =>
    selector({
      channels: state.channels,
      peers: state.peers,
      ready: true,
      open: state.open,
    }),
}));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: (
    selector: (s: {
      contacts: Record<string, unknown>;
      loaded: boolean;
    }) => unknown,
  ) => selector({ contacts: state.hidden, loaded: true }),
}));
vi.mock("@/components/ui/dialog", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange: (open: boolean) => void;
    }) => {
      dialog.onOpenChange = onOpenChange;
      return createElement("div", null, children);
    },
    DialogContent: ({
      children,
      onCloseAutoFocus,
    }: {
      children: ReactNode;
      onCloseAutoFocus: (event: Event) => void;
    }) => {
      dialog.restore = onCloseAutoFocus;
      return createElement(Wrap, null, children);
    },
    DialogHeader: Wrap,
    DialogTitle: Wrap,
    DialogTrigger: Wrap,
  };
});
vi.mock("@/components/ui/input", () => ({
  Input: ({ onChange, ...props }: { onChange: typeof input.onChange }) => {
    input.onChange = onChange;
    return createElement("input", { ...props, onChange: () => {} });
  },
}));

import { SearchDialog } from "./SearchDialog";

it("keeps keyboard selection inside results after contact visibility changes", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(createElement(SearchDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "term" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    const rows = container.querySelectorAll<HTMLElement>(
      '[data-testid="search-result"]',
    );
    expect(rows).toHaveLength(3);
    const field = container.querySelector('[role="combobox"]')!;
    await act(async () => {
      field.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "ArrowDown",
          bubbles: true,
          isComposing: true,
        }),
      );
    });
    expect(field.getAttribute("aria-activedescendant")).toBe("search-result-0");
    await act(async () => {
      field.dispatchEvent(
        new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true }),
      );
    });
    expect(field.getAttribute("aria-activedescendant")).toBe("search-result-1");
    await act(async () =>
      rows[2].dispatchEvent(new MouseEvent("mouseover", { bubbles: true })),
    );
    expect(
      container
        .querySelector('[role="combobox"]')
        ?.getAttribute("aria-activedescendant"),
    ).toBe("search-result-2");

    state.hidden = { bob: {}, carol: {} };
    await act(async () => root.render(createElement(SearchDialog)));
    expect(
      container.querySelectorAll('[data-testid="search-result"]'),
    ).toHaveLength(1);
    expect(
      container
        .querySelector('[role="combobox"]')
        ?.getAttribute("aria-activedescendant"),
    ).toBe("search-result-0");
    expect(
      container
        .querySelector('[data-testid="search-result"]')
        ?.getAttribute("aria-selected"),
    ).toBe("true");
  } finally {
    await act(async () => root.unmount());
    vi.useRealTimers();
    state.hidden = {};
  }
});

it("never reveals a hidden device hit when closing releases the roster", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  const frames: string[] = [];
  const render = () =>
    root.render(
      createElement(
        Profiler,
        {
          id: "search",
          onRender: () => {
            frames.push(container.textContent ?? "");
          },
        },
        createElement(SearchDialog),
      ),
    );
  state.peers = [{ user_id: "device", account_id: "alice" }];
  try {
    api.searchRecent.mockResolvedValueOnce({
      hits: [
        {
          is_channel: false,
          account_id: null,
          target: "device",
          label: "Alice",
          from_me: false,
          who: "Alice",
          text: "private",
          wall_clock: 1,
          reference: {
            kind: "legacy-device",
            target: "device",
            message_id: "m",
          },
        },
      ],
      coverage: {
        scope: "recent-window",
        per_conversation_limit: 500,
        result_limit: 200,
        truncated: false,
      },
    });
    await act(async () => render());
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "private" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    expect(container.textContent).toContain("private");
    state.hidden = { alice: {} };
    await act(async () => render());
    expect(container.textContent).not.toContain("private");

    // The portal stays mounted during exit, including the commit before effects.
    frames.length = 0;
    await act(async () => dialog.onOpenChange?.(false));
    expect(frames.length).toBeGreaterThan(0);
    expect(frames.join("")).not.toContain("private");
  } finally {
    await act(async () => root.unmount());
    state.peers = [];
    state.hidden = {};
    vi.useRealTimers();
  }
});

it("opens duplicate results with exact references and refuses unavailable context", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    api.searchRecent.mockResolvedValueOnce({
      hits: ["one", "two"].map((id) => ({
        is_channel: false,
        account_id: "alice",
        target: "alice",
        label: "Alice",
        from_me: false,
        who: "Alice",
        text: "same",
        wall_clock: 1,
        reference: { kind: "account", target: "alice", message_id: id },
      })),
      coverage: {
        scope: "recent-window",
        per_conversation_limit: 500,
        result_limit: 200,
        truncated: true,
      },
    });
    api.searchContext.mockResolvedValueOnce({
      status: "found",
      reference: { kind: "account", target: "alice", message_id: "two" },
      messages: [
        {
          id: "two",
          text: "same",
          wall_clock: 1,
          from_me: false,
          who: "Alice",
        },
      ],
    });
    state.open.mockClear();
    await act(async () => root.render(createElement(SearchDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "same" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    expect(api.searchRecent).toHaveBeenCalledWith("host", "same");
    await act(async () =>
      container
        .querySelectorAll<HTMLElement>('[data-testid="search-result"]')[1]
        .click(),
    );
    expect(api.searchContext).toHaveBeenLastCalledWith("host", {
      kind: "account",
      target: "alice",
      message_id: "two",
    });
    expect(state.open).toHaveBeenCalledWith(
      { kind: "account", id: "alice", name: "Alice" },
      expect.objectContaining({
        reference: { kind: "account", target: "alice", message_id: "two" },
      }),
    );

    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    api.searchContext.mockResolvedValueOnce({
      status: "unavailable",
      messages: [],
    });
    state.open.mockClear();
    await act(async () =>
      container
        .querySelector<HTMLElement>('[data-testid="search-result"]')
        ?.click(),
    );
    expect(state.open).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')).not.toBeNull();
  } finally {
    await act(async () => root.unmount());
    vi.useRealTimers();
  }
});

it.each(["retired-owner", "closed-dialog", "hidden-contact"])(
  "discards a context response after %s",
  async (retirement) => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    const root = createRoot(container);
    let resolveContext!: (value: unknown) => void;
    api.searchContext.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveContext = resolve;
        }),
    );
    state.open.mockClear();
    try {
      await act(async () => root.render(createElement(SearchDialog)));
      await act(async () => dialog.onOpenChange?.(true));
      await act(async () => input.onChange?.({ target: { value: "term" } }));
      await act(async () => vi.advanceTimersByTimeAsync(250));
      await act(async () =>
        container
          .querySelector<HTMLElement>('[data-testid="search-result"]')
          ?.click(),
      );
      if (retirement === "retired-owner") state.ownerCurrent = false;
      else if (retirement === "closed-dialog")
        await act(async () => dialog.onOpenChange?.(false));
      else {
        state.hidden = { alice: {} };
        await act(async () => root.render(createElement(SearchDialog)));
      }
      await act(async () =>
        resolveContext({
          status: "found",
          reference: { kind: "account", target: "alice", message_id: "alice" },
          messages: [
            { id: "alice", text: "term", from_me: false, wall_clock: 1 },
          ],
        }),
      );
      expect(state.open).not.toHaveBeenCalled();
    } finally {
      state.ownerCurrent = true;
      state.hidden = {};
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  },
);

it("does not reinterpret an unbound legacy device as an account", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  api.searchRecent.mockResolvedValueOnce({
    hits: [
      {
        is_channel: false,
        account_id: null,
        target: "device",
        label: "Legacy",
        from_me: false,
        who: "Legacy",
        text: "term",
        wall_clock: 1,
        reference: {
          kind: "legacy-device",
          target: "device",
          message_id: "id",
        },
      },
    ],
    coverage: {
      scope: "recent-window",
      per_conversation_limit: 500,
      result_limit: 200,
      truncated: false,
    },
  });
  state.open.mockClear();
  try {
    await act(async () => root.render(createElement(SearchDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "term" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    await act(async () =>
      container
        .querySelector<HTMLElement>('[data-testid="search-result"]')
        ?.click(),
    );
    expect(state.open).not.toHaveBeenCalled();
    expect(container.querySelector('[role="alert"]')?.textContent).toContain(
      "legacy conversation",
    );
  } finally {
    await act(async () => root.unmount());
    vi.useRealTimers();
  }
});

it("discards the older result before the latest queued search completes", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  const response = (name: string) => ({
    hits: [
      {
        is_channel: false,
        account_id: name,
        target: name,
        label: name,
        from_me: false,
        who: name,
        text: name,
        wall_clock: 1,
        reference: { kind: "account", target: name, message_id: name },
      },
    ],
    coverage: {
      scope: "recent-window",
      per_conversation_limit: 500,
      result_limit: 200,
      truncated: false,
    },
  });
  let first!: (value: ReturnType<typeof response>) => void;
  let second!: (value: ReturnType<typeof response>) => void;
  api.searchRecent.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        first = resolve;
      }),
  );
  api.searchRecent.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        second = resolve;
      }),
  );
  try {
    await act(async () => root.render(createElement(SearchDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "first" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    await act(async () => input.onChange?.({ target: { value: "second" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    expect(second).toBeUndefined();
    await act(async () => first(response("outdated")));
    expect(container.querySelector('[data-testid="search-result"]')).toBeNull();
    await act(async () => second(response("latest")));
    expect(
      container.querySelector('[data-testid="search-result"]')?.textContent,
    ).toContain("latest");
  } finally {
    await act(async () => root.unmount());
    vi.useRealTimers();
  }
});

it.each(["missing", "recalled", "expired", "wrong-namespace"])(
  "rejects a found context whose exact target is %s",
  async (failure) => {
    vi.useFakeTimers();
    const container = document.createElement("div");
    const root = createRoot(container);
    api.searchContext.mockResolvedValueOnce({
      status: "found",
      reference: {
        kind: failure === "wrong-namespace" ? "legacy-device" : "account",
        target: "alice",
        message_id: "alice",
      },
      messages: [
        {
          id: failure === "missing" ? "other" : "alice",
          text: "term",
          from_me: false,
          wall_clock: 1,
          recalled: failure === "recalled",
          expires_at_ms: failure === "expired" ? 1 : null,
        },
      ],
    });
    state.open.mockClear();
    try {
      await act(async () => root.render(createElement(SearchDialog)));
      await act(async () => dialog.onOpenChange?.(true));
      await act(async () => input.onChange?.({ target: { value: "term" } }));
      await act(async () => vi.advanceTimersByTimeAsync(250));
      await act(async () =>
        container
          .querySelector<HTMLElement>('[data-testid="search-result"]')
          ?.click(),
      );
      expect(state.open).not.toHaveBeenCalled();
      expect(container.querySelector('[role="alert"]')?.textContent).toContain(
        "no longer available",
      );
    } finally {
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  },
);

it.each([false, true])(
  "retains one native search with only the current dialog's latest input (closed: %s)",
  async (close) => {
    vi.useFakeTimers();
    api.searchRecent.mockClear();
    type Response = Awaited<ReturnType<typeof api.searchRecent>>;
    let finish!: (result: Response) => void;
    api.searchRecent.mockReturnValueOnce(
      new Promise<Response>((resolve) => {
        finish = resolve;
      }),
    );
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () => root.render(createElement(SearchDialog)));
      await act(async () => dialog.onOpenChange?.(true));
      for (const value of ["first", "discarded", "latest"]) {
        await act(async () => input.onChange?.({ target: { value } }));
        await act(async () => vi.advanceTimersByTimeAsync(250));
      }
      expect(api.searchRecent.mock.calls).toEqual([["host", "first"]]);

      if (close) await act(async () => dialog.onOpenChange?.(false));
      await act(async () =>
        finish({
          hits: [],
          coverage: {
            scope: "recent-window",
            per_conversation_limit: 500,
            result_limit: 200,
            truncated: false,
          },
        }),
      );
      expect(api.searchRecent.mock.calls).toEqual(
        close
          ? [["host", "first"]]
          : [
              ["host", "first"],
              ["host", "latest"],
            ],
      );
      expect(
        container.querySelectorAll('[data-testid="search-result"]'),
      ).toHaveLength(close ? 0 : 3);
    } finally {
      await act(async () => root.unmount());
      vi.useRealTimers();
    }
  },
);

it("retires an open search hit without message expiry when its temporary channel disappears", async () => {
  vi.useFakeTimers();
  const container = document.createElement("div");
  const root = createRoot(container);
  const target = "4d5454454d503031" + "00".repeat(24);
  state.channels = [{ channel_id: target }];
  try {
    api.searchRecent.mockResolvedValueOnce({
      hits: [target, "ordinary"].map((id) => ({
        is_channel: true,
        account_id: null,
        target: id,
        label: id,
        from_me: false,
        who: "Alice",
        text: id === target ? "term private" : "term ordinary",
        wall_clock: 1,
        reference: { kind: "channel", target: id, message_id: id },
      })),
      coverage: {
        scope: "recent-window",
        per_conversation_limit: 500,
        result_limit: 200,
        truncated: false,
      },
    });
    await act(async () => root.render(createElement(SearchDialog)));
    await act(async () => dialog.onOpenChange?.(true));
    await act(async () => input.onChange?.({ target: { value: "term" } }));
    await act(async () => vi.advanceTimersByTimeAsync(250));
    expect(container.textContent).toContain("term private");
    state.channels = [];
    await act(async () => root.render(createElement(SearchDialog)));
    expect(container.textContent).not.toContain("term private");
    expect(container.textContent).toContain("term ordinary");
  } finally {
    state.channels = [];
    await act(async () => root.unmount());
    vi.useRealTimers();
  }
});

it("reserves Find for the top surface and restores the previous editor", async () => {
  const root = createRoot(document.createElement("div"));
  const editor = document.createElement("textarea");
  const overlay = document.createElement("div");
  document.body.append(editor, overlay);
  const find = () =>
    window.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "f",
        ctrlKey: true,
        cancelable: true,
      }),
    );
  try {
    await act(async () => root.render(createElement(SearchDialog)));
    expect(
      window.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "f",
          ctrlKey: true,
          repeat: true,
          cancelable: true,
        }),
      ),
    ).toBe(true);
    editor.focus();
    overlay.setAttribute("role", "dialog");
    expect(find()).toBe(true);
    overlay.removeAttribute("role");
    await act(async () => {
      expect(find()).toBe(false);
    });
    editor.blur();
    overlay.addEventListener("restore", dialog.restore!, { once: true });
    expect(
      overlay.dispatchEvent(new Event("restore", { cancelable: true })),
    ).toBe(false);
    expect(document.activeElement).toBe(editor);
    await act(async () => dialog.onOpenChange?.(false));
    await act(async () => {
      expect(find()).toBe(false);
    });
    const newer = document.createElement("button");
    document.body.append(newer);
    try {
      newer.focus();
      overlay.addEventListener("restore", dialog.restore!, { once: true });
      overlay.dispatchEvent(new Event("restore", { cancelable: true }));
      expect(document.activeElement).toBe(newer);
      await act(async () => dialog.onOpenChange?.(false));
      await act(async () => {
        expect(find()).toBe(false);
      });
      newer.remove();
      overlay.addEventListener("restore", dialog.restore!, { once: true });
      expect(
        overlay.dispatchEvent(new Event("restore", { cancelable: true })),
      ).toBe(true);
    } finally {
      newer.remove();
    }
  } finally {
    await act(async () => root.unmount());
    editor.remove();
    overlay.remove();
  }
});
