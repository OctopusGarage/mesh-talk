// @vitest-environment jsdom
import { act, createElement, Profiler } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;
const owner = vi.hoisted(() => ({
  current: true,
  save: vi.fn(),
  edit: vi.fn(),
  invoke: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: owner.invoke }));
beforeEach(() => {
  owner.current = true;
});
vi.mock("@/store/ownership", () => ({
  currentRuntimeAccountId: () => null,
  registerRuntimeSnapshot: vi.fn(),
  captureRuntimeOwner: () => ({ owner: "alice", current: () => owner.current }),
}));
vi.mock("@/store/packs", () => ({
  usePacks: (select: (state: { packs: never[] }) => unknown) =>
    select({ packs: [] }),
}));
vi.mock("@/store/messageFavorites", () => ({
  useMessageFavorites: {
    getState: () => ({ edit: owner.edit, save: owner.save }),
  },
}));
import { FavoriteEditor, type FavoriteDraft } from "./FavoriteEditor";
const draft: FavoriteDraft = {
  source: { kind: "account", target: "alice", message_ids: ["m1"] },
  messages: [
    { id: "m1", who: "Alice", text: "short-lived secret", wallClock: 1 },
  ],
};
afterEach(() => vi.useRealTimers());
it("describes a legacy sticker without its pack instead of treating its emoji fallback as text", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            messages: [
              { ...draft.messages[0], text: "🙂", sticker: "unknown" },
            ],
          },
          onClose: () => {},
        }),
      ),
    );
    expect(document.body.textContent).toContain("[Sticker]");
  } finally {
    await act(async () => root.unmount());
  }
});
it("explains which attachment contents will be backed up before saving", async () => {
  const root = createRoot(document.createElement("div"));
  const render = (value: FavoriteDraft) =>
    act(async () =>
      root.render(
        createElement(FavoriteEditor, { draft: value, onClose: () => {} }),
      ),
    );
  try {
    await render(draft);
    expect(document.body.textContent).not.toContain("8 GiB");
    const attachment = {
      ...draft.messages[0],
      file: {
        name: "archive.tar",
        size: 50 * 1024 ** 3,
        mime: "application/x-tar",
        media: false,
        fileConv: "archive",
      },
    };
    for (const expiresAtMs of [undefined, Date.now() + 60_000]) {
      await render({ ...draft, messages: [{ ...attachment, expiresAtMs }] });
      expect(document.body.textContent).toContain("8 GiB");
    }
    await render({ ...draft, messages: [{ ...attachment, expiresAtMs: 1 }] });
    expect(document.body.textContent).not.toContain("8 GiB");
  } finally {
    await act(async () => root.unmount());
  }
});
it("withholds original content when its explicit deadline passes in an open editor", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            messages: [{ ...draft.messages[0], expiresAtMs: 10_500 }],
          },
          onClose: () => {},
        }),
      ),
    );
    expect(document.body.textContent).toContain("short-lived secret");
    await act(async () => vi.advanceTimersByTime(1000));
    expect(document.body.textContent).not.toContain("short-lived secret");
    expect(document.body.textContent).toContain(
      "Message content is no longer available",
    );
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});
it("restores the save action after a rejected write", async () => {
  const root = createRoot(document.createElement("div"));
  owner.save.mockRejectedValueOnce(new Error("save unavailable"));
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            source: { ...draft.source, message_ids: ["m1", "m2"] },
            messages: [
              ...draft.messages,
              { ...draft.messages[0], id: "m2", text: "second" },
            ],
          },
          onClose: vi.fn(),
        }),
      ),
    );
    const notes = Array.from(
      document.querySelectorAll<HTMLTextAreaElement>(
        '[data-testid^="favorite-note-"]',
      ),
    );
    expect(notes).toHaveLength(2);
    for (const [i, note] of notes.entries()) {
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLTextAreaElement.prototype,
          "value",
        )!.set!.call(note, "note " + i);
        note.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }
    const save = document.querySelector<HTMLButtonElement>(
      '[data-testid="favorite-save"]',
    )!;
    await act(async () => {
      save.focus();
      save.click();
    });
    expect(document.body.textContent).toContain("save unavailable");
    expect(document.activeElement).toBe(save);
    expect(
      Array.from(
        document.querySelectorAll<HTMLTextAreaElement>(
          '[data-testid^="favorite-note-"]',
        ),
        (note) => note.value,
      ),
    ).toEqual(["note 0", "note 1"]);
    expect(save.disabled).toBe(false);
  } finally {
    await act(async () => root.unmount());
  }
});
it("requires explicit replacement after finding different notes at save time", async () => {
  const root = createRoot(document.createElement("div"));
  const saved = {
    metadata: {
      title: "Existing title",
      description: "Saved description",
      notes: { m1: "Existing remark" },
    },
    revision: 7,
  };
  owner.save.mockResolvedValueOnce(saved);
  try {
    await act(async () =>
      root.render(createElement(FavoriteEditor, { draft, onClose: vi.fn() })),
    );
    const button = document.querySelector<HTMLButtonElement>(
      '[data-testid="favorite-save"]',
    )!;
    const input = document.querySelector<HTMLInputElement>(
      '[data-testid="favorite-title"]',
    )!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "My new title");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () => button.click());
    expect(button.disabled).toBe(true);
    expect(input.value).toBe("My new title");
    expect(document.body.textContent).toContain("Existing remark");
    expect(document.body.textContent).toContain("Saved description");
    await act(async () =>
      input.form!.dispatchEvent(
        new Event("submit", { bubbles: true, cancelable: true }),
      ),
    );
    expect(owner.edit).not.toHaveBeenCalled();
    await act(async () =>
      input
        .form!.querySelector<HTMLInputElement>('input[type="checkbox"]')!
        .click(),
    );
    await act(async () => button.click());
    expect(owner.edit).toHaveBeenCalledWith(
      saved,
      expect.objectContaining({ title: "My new title" }),
    );
  } finally {
    await act(async () => root.unmount());
  }
});
it("prefills overall and per-message remarks when editing an existing exact selection", async () => {
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            existing: {
              id: "f",
              source: draft.source,
              source_label: "Alice",
              messages: [],
              saved_at_ms: 1,
              revision: 2,
              device_id: "d",
              metadata: {
                title: "Runbook",
                description: "Existing explanation",
                notes: { m1: "Critical step" },
              },
            },
          },
          onClose: () => {},
        }),
      ),
    );
    expect(
      (
        document.querySelector(
          '[data-testid="favorite-title"]',
        ) as HTMLInputElement
      ).value,
    ).toBe("Runbook");
    expect(
      (
        document.querySelector(
          '[data-testid="favorite-description"]',
        ) as HTMLTextAreaElement
      ).value,
    ).toBe("Existing explanation");
    expect(
      (
        document.querySelector(
          '[data-testid="favorite-note-0"]',
        ) as HTMLTextAreaElement
      ).value,
    ).toBe("Critical step");
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("does not commit one-second renders for a mounted non-expiring editor", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(new Date(2026, 0, 2, 12));
  const root = createRoot(document.createElement("div"));
  const commits = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "editor", onRender: commits },
          createElement(FavoriteEditor, { draft, onClose: () => {} }),
        ),
      ),
    );
    await act(async () => vi.advanceTimersByTime(0));
    commits.mockClear();
    await act(async () => vi.advanceTimersByTime(5_000));
    expect(commits).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});
it("withholds editor content exactly at its fractional-second expiry", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            messages: [{ ...draft.messages[0], expiresAtMs: 10_500 }],
          },
          onClose: () => {},
        }),
      ),
    );
    await act(async () => vi.advanceTimersByTime(499));
    expect(document.body.textContent).toContain("short-lived secret");
    await act(async () => vi.advanceTimersByTime(1));
    expect(document.body.textContent).not.toContain("short-lived secret");
  } finally {
    await act(async () => root.unmount());
  }
});
it("never resurrects expired editor text after wall-clock rollback", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            messages: [{ ...draft.messages[0], expiresAtMs: 10_500 }],
          },
          onClose: () => {},
        }),
      ),
    );
    await act(async () => vi.advanceTimersByTime(1_000));
    expect(document.body.textContent).not.toContain("short-lived secret");
    vi.setSystemTime(8_000);
    await act(async () => vi.advanceTimersByTime(1_000));
    expect(document.body.textContent).not.toContain("short-lived secret");
  } finally {
    await act(async () => root.unmount());
  }
});
it("updates the local calendar label at midnight without a one-second delay", async () => {
  vi.useFakeTimers();
  const wall = new Date(2026, 0, 2, 23, 59, 59, 500).getTime();
  vi.setSystemTime(wall);
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: {
            ...draft,
            messages: [{ ...draft.messages[0], wallClock: wall }],
          },
          onClose: () => {},
        }),
      ),
    );
    const before = document.querySelector("time")?.textContent;
    await act(async () => vi.advanceTimersByTime(500));
    expect(document.querySelector("time")?.textContent).not.toBe(before);
  } finally {
    await act(async () => root.unmount());
  }
});
it("refreshes editor expiry on focus while refusing retired-owner clock publications", async () => {
  vi.useFakeTimers();
  vi.setSystemTime(10_000);
  const root = createRoot(document.createElement("div"));
  const commits = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(
          Profiler,
          { id: "editor", onRender: commits },
          createElement(FavoriteEditor, {
            draft: {
              ...draft,
              messages: [{ ...draft.messages[0], expiresAtMs: 20_000 }],
            },
            onClose: () => {},
          }),
        ),
      ),
    );
    vi.setSystemTime(21_000);
    await act(async () => window.dispatchEvent(new Event("focus")));
    expect(document.body.textContent).not.toContain("short-lived secret");
    owner.current = false;
    commits.mockClear();
    await act(async () => vi.advanceTimersByTime(1_000));
    expect(commits).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("reports card-only acceptance separately from retained bytes", async () => {
  const root = createRoot(document.createElement("div"));
  const onClose = vi.fn();
  const file = {
    name: "archive.zip",
    fileConv: "original",
    size: 20,
    mime: "application/zip",
    media: false,
  };
  owner.save.mockResolvedValueOnce({
    metadata: { title: "", description: "", notes: {} },
    messages: [{ id: "m1", file: { ...file, file_conv: "original" } }],
  });
  owner.invoke.mockImplementation(async (command) =>
    command === "owner_favorite_file_status" ? "card_only" : null,
  );
  try {
    await act(async () =>
      root.render(
        createElement(FavoriteEditor, {
          draft: { ...draft, messages: [{ ...draft.messages[0], file }] },
          onClose,
        }),
      ),
    );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="favorite-save"]')!
        .click(),
    );
    const receipt = document.querySelector('[data-testid="favorite-receipt"]')!;
    expect(receipt.textContent).toContain("File card only");
    expect(receipt.textContent).not.toContain("Retained on this device");
    expect(onClose).not.toHaveBeenCalled();
    await act(async () =>
      [...receipt.querySelectorAll("button")]
        .find((button) => button.textContent === "Done")!
        .click(),
    );
    expect(onClose).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});

it("limits status requests to the visible files of a large selection", async () => {
  const root = createRoot(document.createElement("div"));
  owner.invoke.mockClear().mockImplementation(async () => "pending");
  const messages = Array.from({ length: 100 }, (_, i) => ({
    id: String(i),
    file: {
      name: "file-" + i + ".zip",
      file_conv: "id-" + i,
      size: 100,
      mime: "application/zip",
      media: false,
    },
  }));
  owner.save.mockResolvedValueOnce({
    metadata: { title: "", description: "", notes: {} },
    messages,
  });
  try {
    await act(async () =>
      root.render(createElement(FavoriteEditor, { draft, onClose: () => {} })),
    );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="favorite-save"]')!
        .click(),
    );
    const receipt = document.querySelector('[data-testid="favorite-receipt"]')!;
    expect(owner.invoke).toHaveBeenCalledTimes(20);
    expect(receipt.textContent).toContain("file-0.zip");
    expect(receipt.textContent).not.toContain("file-99.zip");
    await act(async () =>
      [...receipt.querySelectorAll("button")]
        .find((button) => button.textContent === "5")!
        .click(),
    );
    expect(owner.invoke).toHaveBeenCalledTimes(40);
    expect(receipt.textContent).toContain("file-99.zip");
    expect(receipt.textContent).not.toContain("file-0.zip");
  } finally {
    await act(async () => root.unmount());
  }
});

it("requires confirmation for unsaved metadata and restores edits after cancelling discard", async () => {
  const root = createRoot(document.createElement("div"));
  const onClose = vi.fn();
  const click = (text: string) =>
    act(async () =>
      [...document.querySelectorAll("button")]
        .reverse()
        .find((b) => b.textContent === text)!
        .click(),
    );
  try {
    await act(async () =>
      root.render(createElement(FavoriteEditor, { draft, onClose })),
    );
    const title = document.querySelector<HTMLInputElement>("form input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(title, "edited");
      title.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(i18n.t("common.cancel"));
    expect(onClose).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain(i18n.t("notes.discardPrompt"));
    await click(i18n.t("common.cancel"));
    expect(title.value).toBe("edited");
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    await click(i18n.t("notes.discard"));
    expect(onClose).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});

it("returns focus to Save on a rejected write and closes an unchanged form without a discard prompt", async () => {
  owner.save.mockRejectedValueOnce(Error("write unavailable"));
  const root = createRoot(document.createElement("div"));
  const onClose = vi.fn();
  try {
    await act(async () =>
      root.render(createElement(FavoriteEditor, { draft, onClose })),
    );
    const save = document.querySelector<HTMLButtonElement>(
      '[data-testid="favorite-save"]',
    )!;
    await act(async () => {
      (document.activeElement as HTMLElement)?.blur();
      save.click();
    });
    expect(document.body.textContent).toContain("write unavailable");
    expect(document.activeElement).toBe(save);
    await act(async () =>
      [...document.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("common.cancel"))!
        .click(),
    );
    expect(onClose).toHaveBeenCalledOnce();
    expect(document.body.textContent).not.toContain(
      i18n.t("notes.discardPrompt"),
    );
  } finally {
    await act(async () => root.unmount());
  }
});
