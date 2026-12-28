// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, afterEach } from "vitest";
import { accountDocuments } from "@/lib/api/accountDocuments";
import { chat } from "@/lib/api/chat";
import { heads, persist, loadNotes, type Draft } from "./notebook";
import { Editor } from "./Editor";
import i18n, { i18nReady } from "@/lib/i18n";
vi.mock("@/lib/api/chat", () => ({ chat: { enqueueText: vi.fn() } }));
const scope = {
  owner: "alice",
  account: "a".repeat(32),
  device: "1".repeat(32),
};
const sibling = { ...scope, device: "2".repeat(32) };
const id = "c".repeat(32);
const draft: Draft = {
  title: "Test",
  body: "# Private",
  state: "active",
  pinned: false,
};
afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});
function store() {
  return vi
    .spyOn(accountDocuments, "put")
    .mockImplementation(async (_owner, _account, key, bytes, expected) => {
      if (key.kind !== "private_note") throw Error();
      return {
        key,
        revision: (expected?.revision ?? 0) + 1,
        writer_device: key.source_device,
        content_len: bytes.length,
        content_hash: [1],
        tombstone: false,
      };
    });
}
it("retains concurrent edits and the concurrent deletion until resolved explicitly", async () => {
  const put = store();
  const first = await persist(scope, [], id, draft);
  const a = await persist(scope, first, id, { ...draft, body: "offline" });
  const b = await persist(sibling, first, id, { ...draft, state: "deleted" });
  expect(heads(b).map((n) => n.state)).toEqual(["deleted"]);
  expect(
    JSON.parse(new TextDecoder().decode(put.mock.calls[2][3])),
  ).toMatchObject({ title: "", body: "", clock: { [scope.device]: 1 } });
  const both = [a[0], b[1]];
  expect(heads(both)).toHaveLength(2);
  const merged = await persist(scope, both, id, a[0]);
  expect(heads(merged).map((n) => n.body)).toEqual(["offline"]);
  expect(put.mock.calls[3][4]?.revision).toBe(2);
});
it("leaves the saved version intact after stale writes and oversized edits", async () => {
  const put = store();
  const rows = await persist(scope, [], id, draft);
  put.mockRejectedValueOnce(Error("stale"));
  await expect(persist(scope, rows, id, draft)).rejects.toThrow("stale");
  await expect(
    persist(scope, rows, id, { ...draft, body: "字".repeat(30000) }),
  ).rejects.toThrow(RangeError);
  expect(put).toHaveBeenCalledTimes(2);
  expect(rows[0].meta.revision).toBe(1);
});
it("reuses exact versions and stops reads after close", async () => {
  store();
  const rows = await persist(scope, [], id, draft);
  const list = vi
    .spyOn(accountDocuments, "list")
    .mockResolvedValue({ items: [rows[0].meta], digest: [], next: null });
  const read = vi.spyOn(accountDocuments, "read");
  const controller = new AbortController();
  expect(await loadNotes(scope, controller.signal, rows)).toEqual(rows);
  controller.abort();
  await expect(loadNotes(scope, controller.signal)).rejects.toThrow();
  expect(read).not.toHaveBeenCalled();
  expect(list).toHaveBeenCalledTimes(1);
});
it("renders safe Markdown, autosaves locally and sends only the chosen static text", async () => {
  await i18nReady;
  await i18n.changeLanguage("en");
  vi.useFakeTimers();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store();
  const container = document.createElement("div");
  const root = createRoot(container);
  const text =
    "# Test\n- [x] Done\n- [ ] Open\n\n![image](https://example.com/1)\n<script>alert(1)</script>";
  const target = "b".repeat(32);
  const click = async (label: string) =>
    act(async () => {
      Array.from(container.querySelectorAll("button"))
        .find((b) => b.textContent === label)!
        .click();
    });
  const renderContacts = (available: boolean) =>
    act(async () =>
      root.render(
        createElement(Editor, {
          ...scope,
          id,
          initial: [],
          draft: { ...draft, body: text },
          imported: true,
          conflict: false,
          lock: vi.fn(),
          back: vi.fn(),
          accounts: available
            ? [{ account_id: target, names: ["Bob"], device_count: 1 }]
            : [],
        }),
      ),
    );
  try {
    await renderContacts(true);
    await act(async () => vi.advanceTimersByTimeAsync(701));
    expect(put).toHaveBeenCalledTimes(1);
    await click("Preview");
    expect(container.querySelector("h1")?.textContent).toBe("Test");
    expect(container.querySelector("img,script")).toBeNull();
    expect(container.querySelector("li")?.textContent).toContain("☑ Done");
    expect(container.querySelectorAll("li")[1].textContent).toContain("☐ Open");
    await click("Share");
    await click("Share");
    expect(container.querySelector("select")).toBeNull();
    await click("Share");
    expect(chat.enqueueText).not.toHaveBeenCalled();
    const select = container.querySelector("select")!;
    await act(async () => {
      select.value = target;
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await renderContacts(false);
    await renderContacts(true);
    const restored = container.querySelector("select")!;
    expect(restored.value).toBe("");
    await click("Send copy");
    expect(chat.enqueueText).not.toHaveBeenCalled();
    await act(async () => {
      restored.value = target;
      restored.dispatchEvent(new Event("change", { bubbles: true }));
    });
    vi.mocked(chat.enqueueText).mockRejectedValueOnce(new Error("offline"));
    await click("Send copy");
    expect(container.textContent).toContain(i18n.t("notes.shareError"));
    expect(restored.value).toBe(target);
    await click("Send copy");
    expect(chat.enqueueText).toHaveBeenCalledWith(
      "alice",
      target,
      "Test\n\n" + text,
      null,
    );
  } finally {
    await act(async () => root.unmount());
  }
});

it("reopens Markdown, finds body text and requires confirmation before removing trash", async () => {
  const { default: NotesContents } = await import("./NotesContents");
  const { Dialog } = await import("@/components/ui/dialog");
  await i18nReady;
  await i18n.changeLanguage("en");
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store();
  const latest = () => put.mock.results[put.mock.results.length - 1]?.value;
  vi.spyOn(accountDocuments, "list").mockImplementation(async () => ({
    items: latest() ? [await latest()] : [],
    next: null,
    digest: [],
  }));
  vi.spyOn(accountDocuments, "read").mockImplementation(
    async () =>
      Uint8Array.from(put.mock.calls[put.mock.calls.length - 1][3]).buffer,
  );
  const root = createRoot(document.createElement("div"));
  const click = async (text: string) =>
    act(async () => {
      const button = Array.from(document.querySelectorAll("button")).find((b) =>
        b.textContent?.includes(text),
      );
      expect(button, text).toBeTruthy();
      button!.click();
    });
  async function type(selector: string, value: string) {
    await act(async () => {
      const field = document.querySelector(selector)!;
      Object.getOwnPropertyDescriptor(
        Object.getPrototypeOf(field),
        "value",
      )!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  try {
    await act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(NotesContents, {
            ...scope,
            accounts: [],
            lock: vi.fn(),
          }),
        ),
      ),
    );
    const input = document.querySelector('input[type="file"]')!;
    const selectFile = (file: Partial<File>) =>
      act(async () => {
        Object.defineProperty(input, "files", {
          configurable: true,
          value: [file],
        });
        input.dispatchEvent(new Event("change", { bubbles: true }));
      });
    let finish!: (data: ArrayBuffer) => void;
    const pending = new Promise<ArrayBuffer>((resolve) => {
      finish = resolve;
    });
    await selectFile({ name: "first.md", size: 2, arrayBuffer: () => pending });
    await selectFile({ name: "second.md", size: 65537 });
    await act(async () => finish(new ArrayBuffer(2)));
    expect(document.body.textContent).toContain(i18n.t("notes.importError"));
    expect(document.querySelector("textarea")).toBeNull();
    expect(put).not.toHaveBeenCalled();
    await click("New note");
    await type("textarea", "secret ingredient");
    await click("Save");
    await click("All notes");
    await type("input[type=search]", "missing");
    expect(document.body.textContent).toContain("No matching notes");
    await type("input[type=search]", "ingredient");
    await click("secret ingredient");
    const prior = await latest();
    vi.mocked(accountDocuments.list).mockResolvedValueOnce({
      items: [prior],
      next: null,
      digest: [],
    });
    put.mockRejectedValueOnce(Error("move failed"));
    await click("Move to trash");
    expect(document.body.textContent).toContain(i18n.t("notes.moveError"));
    expect(document.body.textContent).not.toContain(i18n.t("notes.saved"));
    expect(document.body.textContent).not.toContain(i18n.t("notes.copy"));
    await click("Move to trash");
    expect(put.mock.calls[2][2]).toEqual(put.mock.calls[0][2]);
    await click("Trash");
    await click("secret ingredient");
    await click("Restore");
    await click("All notes");
    await click("secret ingredient");
    await click("Move to trash");
    await click("Trash");
    await click("secret ingredient");
    await click("Delete permanently");
    expect(put).toHaveBeenCalledTimes(5);
    await click("Delete permanently");
    expect(document.activeElement?.textContent).toBe(i18n.t("common.cancel"));
    await click(i18n.t("common.cancel"));
    expect(document.activeElement?.textContent).toBe(i18n.t("notes.delete"));
    await click("Delete permanently");
    await click("Confirm permanent deletion");
    expect(document.body.textContent).toContain("Trash is empty");
    expect(put).toHaveBeenCalledTimes(6);
  } finally {
    await act(async () => root.unmount());
  }
});

it("recovers only the unfinished draft for the same owner, account and device, ignoring late saves", async () => {
  const { stageDraft, retireDraft, unfinished } = await import("./notebook");
  const newer = { ...draft, body: "uncommitted update" };
  stageDraft(scope, draft);
  stageDraft(scope, newer);
  retireDraft(scope, draft);
  expect(unfinished(scope)).toBe(newer);
  expect(unfinished(sibling)).toBeUndefined();
  expect(unfinished({ ...scope, owner: "bob" })).toBeUndefined();
  expect(unfinished({ ...scope, account: "9".repeat(32) })).toBeUndefined();
  retireDraft(scope, newer);
  expect(unfinished(scope)).toBeUndefined();
});
it("exposes deletion conflicts, allows reviewing either branch and requires a separate destructive confirmation", async () => {
  await i18nReady;
  await i18n.changeLanguage("en");
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store();
  const edits = await persist(scope, [], id, draft);
  const deleted = await persist(sibling, [], id, {
    ...draft,
    state: "deleted",
  });
  const container = document.createElement("div");
  const root = createRoot(container);
  const back = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(Editor, {
          ...scope,
          id,
          initial: [...edits, ...deleted],
          draft: edits[0],
          conflict: true,
          lock: vi.fn(),
          back,
          accounts: [],
        }),
      ),
    );
    const select = container.querySelector("select")!;
    expect(select.options).toHaveLength(2);
    await act(async () => {
      select.selectedIndex = Array.from(select.options).findIndex((o) =>
        o.text.includes("Deleted version"),
      );
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const click = async (label: string) =>
      act(async () => {
        Array.from(container.querySelectorAll("button"))
          .find((b) => b.textContent === label)!
          .click();
      });
    await click("Delete permanently");
    expect(put).toHaveBeenCalledTimes(2);
    await click("Confirm permanent deletion");
    expect(put).toHaveBeenCalledTimes(3);
    expect(back).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});
it("preserves the open text and blocks stale shares after failed reads or newer local and sibling revisions", async () => {
  await i18nReady;
  await i18n.changeLanguage("en");
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store();
  const first = await persist(scope, [], id, draft);
  const container = document.createElement("div");
  document.body.append(container);
  const root = createRoot(container);
  const retry = vi.fn();
  const render = (initial: typeof first, readFailed = false) =>
    act(async () =>
      root.render(
        createElement(Editor, {
          ...scope,
          id,
          initial,
          draft: first[0],
          conflict: false,
          lock: vi.fn(),
          back: vi.fn(),
          accounts: [],
          readFailed,
          retry,
        }),
      ),
    );
  const button = (name: string) =>
    Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === name,
    )!;
  try {
    await render(first, true);
    expect(button("Share").disabled).toBe(true);
    button(i18n.t("notes.retry")).click();
    expect(retry).toHaveBeenCalledOnce();
    await render(structuredClone(first));
    expect(button("Share").disabled).toBe(false);
    await act(async () => button("Share").click());
    expect(container.textContent).toContain(i18n.t("notes.noContacts"));
    await render(first, true);
    await act(async () => button("Cancel").click());
    expect(document.activeElement?.textContent).toContain(i18n.t("notes.back"));
    for (const writer of [scope, sibling]) {
      await render(
        await persist(writer, first, id, {
          ...draft,
          body: "edited elsewhere",
        }),
      );
      expect(button("Share").disabled).toBe(true);
      expect(container.querySelector("textarea")?.value).toBe(draft.body);
      expect(container.querySelector('[role="alert"]')?.textContent).toContain(
        i18n.t("notes.incoming"),
      );
    }
    await render(
      await persist(sibling, first, id, { ...draft, protected: true }),
    );
    await act(async () => button(i18n.t("notes.pin")).click());
    expect(button(i18n.t("notes.save")).disabled).toBe(true);
    await act(async () => button(i18n.t("notes.copy")).click());
    expect(
      JSON.parse(
        new TextDecoder().decode(put.mock.calls[put.mock.calls.length - 1][3]),
      ),
    ).toMatchObject({ protected: true, body: draft.body });
  } finally {
    await act(async () => root.unmount());
    container.remove();
  }
});

it("never puts protected text in the list cache and preserves protection across revisions", async () => {
  const put = store();
  const first = await persist(scope, [], id, { ...draft, protected: true });
  const written = put.mock.calls[0][3];
  expect(JSON.parse(new TextDecoder().decode(written))).toMatchObject({
    protected: true,
    body: draft.body,
  });
  vi.spyOn(accountDocuments, "list").mockResolvedValue({
    items: [first[0].meta],
    digest: [],
    next: null,
  });
  vi.spyOn(accountDocuments, "read").mockResolvedValue(
    Uint8Array.from(written).buffer,
  );
  const loaded = await loadNotes(scope, new AbortController().signal);
  expect(loaded[0]).toMatchObject({ protected: true, title: "", body: "" });
  const trash = await persist(scope, first, id, {
    ...first[0],
    state: "trash",
  });
  expect(trash[0].protected).toBe(true);
  const ordinary = await persist(scope, trash, id, {
    ...trash[0],
    protected: false,
  });
  expect(ordinary[0].protected).toBeUndefined();
  expect(ordinary[0].body).toBe(draft.body);
});

it.each(["Keep this version", "Save as new note"])(
  "keeps verification for an ordinary branch of a protected conflict via %s",
  async (action) => {
    await i18nReady;
    await i18n.changeLanguage("en");
    Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
    const put = store();
    const ordinary = await persist(scope, [], id, draft);
    const protectedRows = await persist(sibling, [], id, {
      ...draft,
      protected: true,
    });
    const container = document.createElement("div");
    const root = createRoot(container);
    try {
      await act(async () =>
        root.render(
          createElement(Editor, {
            ...scope,
            id,
            initial: [...ordinary, ...protectedRows],
            draft: ordinary[0],
            conflict: true,
            back: vi.fn(),
            lock: vi.fn(),
            accounts: [],
          }),
        ),
      );
      await act(async () =>
        Array.from(container.querySelectorAll("button"))
          .find((b) => b.textContent === action)!
          .click(),
      );
      expect(
        JSON.parse(new TextDecoder().decode(put.mock.calls[2][3])),
      ).toMatchObject({ protected: true, body: draft.body });
    } finally {
      await act(async () => root.unmount());
    }
  },
);

it("invalidates an ordinary cached branch when another writer protects the note", async () => {
  store();
  const previous = await persist(scope, [], id, draft);
  const protectedBranch = await persist(sibling, [], id, {
    ...draft,
    protected: true,
  });
  vi.spyOn(accountDocuments, "list").mockResolvedValue({
    items: [previous[0].meta, protectedBranch[0].meta],
    digest: [],
    next: null,
  });
  const read = vi.spyOn(accountDocuments, "read").mockResolvedValue(
    new TextEncoder().encode(
      JSON.stringify({
        protected: true,
        title: "",
        body: "",
        state: "active",
        clock: {},
      }),
    ).buffer,
  );
  const rows = await loadNotes(scope, new AbortController().signal, previous);
  expect(read).toHaveBeenCalledTimes(2);
  expect(rows.every((n) => n.protected && !n.body && !n.title)).toBe(true);
});

it("a rejected protection request on an ordinary recovered draft leaves a protected retry", async () => {
  await i18nReady;
  await i18n.changeLanguage("en");
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store().mockRejectedValueOnce(Error("offline"));
  const container = document.createElement("div");
  const root = createRoot(container);
  const back = vi.fn();
  const button = (name: string) =>
    Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === name,
    );
  const { unfinished } = await import("./notebook");
  try {
    await act(async () =>
      root.render(
        createElement(Editor, {
          ...scope,
          id,
          initial: [],
          draft,
          conflict: false,
          recovered: true,
          lock: vi.fn(),
          back,
          accounts: [],
        }),
      ),
    );
    await act(async () => button("Require verification")!.click());
    expect(button("Remove protection")).toBeUndefined();
    expect(container.querySelector("textarea")?.value).toBe(draft.body);
    expect(unfinished(scope)).toBeUndefined();
    expect(unfinished(scope, id)?.protected).toBe(true);
    await act(async () => button("Require verification")!.click());
    expect(put).toHaveBeenCalledTimes(2);
    expect(unfinished(scope, id)).toBeUndefined();
    expect(back).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});

it("checks sibling protection before resuming an interrupted ordinary edit", async () => {
  const { stageDraft, resumeDraft, unfinished, retireDraft } =
    await import("./notebook");
  store();
  const first = await persist(scope, [], id, draft);
  stageDraft(scope, draft, "", id);
  expect(resumeDraft(scope, first)?.draft).toBe(draft);
  const locked = await persist(sibling, first, id, {
    ...draft,
    protected: true,
  });
  expect(resumeDraft(scope, locked)).toBeUndefined();
  expect(unfinished(scope)).toBeUndefined();
  const parked = unfinished(scope, id)!;
  expect(parked).toEqual({ ...draft, protected: true });
  retireDraft(scope, parked, id);
});

it("keeps a recovered copy protected when its source gains protection before Save", async () => {
  await i18nReady;
  await i18n.changeLanguage("en");
  vi.useFakeTimers();
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  const put = store();
  const initial = await persist(scope, [], id, draft);
  const locked = await persist(sibling, initial, id, {
    ...draft,
    protected: true,
  });
  put.mockClear();
  const container = document.createElement("div");
  const root = createRoot(container);
  const back = vi.fn();
  const render = (rows: typeof initial) =>
    root.render(
      createElement(Editor, {
        ...scope,
        id: "f".repeat(32),
        sourceId: id,
        draft,
        initial: rows,
        recovered: true,
        conflict: false,
        accounts: [],
        lock: vi.fn(),
        back,
      }),
    );
  try {
    await act(async () => render(initial));
    await act(async () => render(locked));
    const save = Array.from(container.querySelectorAll("button")).find(
      (b) => b.textContent === "Save",
    )!;
    await act(async () => save.click());
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
    });
    expect(put).toHaveBeenCalledOnce();
    expect(
      JSON.parse(new TextDecoder().decode(put.mock.calls[0][3])),
    ).toMatchObject({ protected: true, body: draft.body });
    expect(back).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
  }
});

async function protectedNotebook(
  run: (
    submit: (secret: string) => Promise<void>,
    clickRow: () => Promise<void>,
  ) => Promise<void>,
  recovered = false,
) {
  const { default: NotesContents } = await import("./NotesContents");
  const { Dialog } = await import("@/components/ui/dialog");
  const { stageDraft, protectedDrafts, retireDraft } =
    await import("./notebook");
  const local = { ...scope, owner: "challenge" };
  await i18nReady;
  await i18n.changeLanguage("en");
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const put = store();
  const [row] = await persist(local, [], id, { ...draft, protected: true });
  if (recovered) stageDraft(local, { ...draft, protected: true }, id, id);
  vi.spyOn(accountDocuments, "list").mockResolvedValue({
    items: recovered ? [] : [row.meta],
    next: null,
    digest: [],
  });
  vi.spyOn(accountDocuments, "read").mockResolvedValue(
    Uint8Array.from(put.mock.calls[0][3]).buffer,
  );
  const root = createRoot(document.createElement("div"));
  async function clickRow() {
    await act(async () =>
      document.querySelector<HTMLButtonElement>("[data-note-row]")!.click(),
    );
  }
  async function submit(secret: string) {
    const input = document.querySelector<HTMLInputElement>(
      "input[type=password]",
    )!;
    input.value = secret;
    await act(async () => input.form!.requestSubmit());
    expect(input.value).toBe("");
  }
  try {
    await act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(NotesContents, {
            ...local,
            accounts: [],
            lock: vi.fn(),
          }),
        ),
      ),
    );
    expect(document.body.textContent).not.toContain(draft.body);
    await clickRow();
    await run(submit, clickRow);
  } finally {
    act(() => root.unmount());
    for (const [slot, item] of protectedDrafts(local))
      retireDraft(local, item.draft, slot);
    vi.unstubAllGlobals();
  }
}
it("refuses stale protected versions, reloads and verifies only the current family", async () => {
  const reveal = vi
    .spyOn(accountDocuments, "revealNote")
    .mockRejectedValueOnce({ kind: "authentication" })
    .mockResolvedValueOnce([])
    .mockResolvedValueOnce([draft]);
  await protectedNotebook(async (submit, clickRow) => {
    await submit("wrong");
    expect(document.activeElement).toBe(
      document.querySelector("input[type=password]"),
    );
    expect(document.querySelector("[role=alert]")).toBeTruthy();
    await submit("stale");
    expect(document.body.textContent).toContain(i18n.t("notes.stale"));
    expect(document.querySelector("textarea")).toBeNull();
    await act(async () =>
      document.querySelector<HTMLButtonElement>("form button")!.click(),
    );
    expect(accountDocuments.list).toHaveBeenCalledTimes(2);
    expect(document.activeElement).toBe(
      document.querySelector("[data-note-row]"),
    );
    await clickRow();
    await submit("current");
    expect(reveal).toHaveBeenLastCalledWith(
      "challenge",
      scope.account,
      id,
      [expect.objectContaining({ revision: 1 })],
      [expect.objectContaining({ revision: 1 })],
      "current",
    );
    expect(document.querySelector("textarea")?.value).toBe(draft.body);
  });
});
it("cancels protected draft authentication without losing the pending copy", async () => {
  const reveal = vi.spyOn(accountDocuments, "revealNote").mockResolvedValue([]);
  await protectedNotebook(async (submit, clickRow) => {
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(document.activeElement).toBe(
      document.querySelector("[data-note-row]"),
    );
    expect(reveal).not.toHaveBeenCalled();
    await clickRow();
    await submit("resume");
    expect(reveal).toHaveBeenCalledWith(
      "challenge",
      scope.account,
      id,
      [],
      [],
      "resume",
    );
    expect(document.querySelector("textarea")?.value).toBe(draft.body);
    expect(document.body.textContent).toContain(i18n.t("notes.recovered"));
  }, true);
});

it("retries listing, exports imported Markdown under a safe name and confirms discarding edits", async () => {
  const { default: NotesContents } = await import("./NotesContents");
  const { Dialog } = await import("@/components/ui/dialog");
  const put = store();
  vi.spyOn(accountDocuments, "list")
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue({ items: [], next: null, digest: [] });
  const root = createRoot(document.createElement("div"));
  const find = (text: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (b) => b.textContent === text,
    )!;
  const click = (text: string) => act(async () => find(text).click());
  const revoke = vi.fn();
  const download = vi
    .spyOn(HTMLAnchorElement.prototype, "click")
    .mockImplementation(() => {});
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = () => "blob:example";
      static revokeObjectURL = revoke;
    },
  );
  vi.useFakeTimers();
  try {
    await act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(NotesContents, {
            ...scope,
            accounts: [],
            lock: vi.fn(),
          }),
        ),
      ),
    );
    expect(document.body.textContent).toContain(i18n.t("notes.failed"));
    await click(i18n.t("notes.retry"));
    const input = document.querySelector<HTMLInputElement>("input[type=file]")!;
    const open = vi.spyOn(input, "click").mockImplementation(() => {});
    await click(i18n.t("notes.import"));
    expect(open).toHaveBeenCalledOnce();
    const bytes = new TextEncoder().encode("# Imported");
    Object.defineProperty(input, "files", {
      value: [
        {
          name: "Draft.Markdown",
          size: bytes.length,
          arrayBuffer: async () => bytes.buffer,
        },
      ],
    });
    await act(async () => {
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.querySelector("textarea")?.value).toBe("# Imported");
    const title = document.querySelector<HTMLInputElement>(
      'input[aria-label="' + i18n.t("notes.untitled") + '"]',
    )!;
    expect(title.value).toBe("Draft");
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(title, "A/B?");
      title.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await click(i18n.t("notes.export"));
    expect(download.mock.contexts[0]).toMatchObject({ download: "A_B_.md" });
    await click(i18n.t("notes.discard"));
    await act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(document.activeElement).toBe(find(i18n.t("notes.discard")));
    expect(title.value).toBe("A/B?");
    await click(i18n.t("notes.discard"));
    await click(i18n.t("notes.discard"));
    expect(document.querySelector("textarea")).toBeNull();
    expect(revoke).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(revoke).toHaveBeenCalledWith("blob:example");
    expect(put).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("coalesces invalidations during a private notebook read and blocks authentication of a retired draft", async () => {
  const { notifySyncInvalidation } = await import("@/lib/syncInvalidation");
  const { protectedDrafts, retireDraft } = await import("./notebook");
  const reveal = vi.spyOn(accountDocuments, "revealNote").mockResolvedValue([]);
  await protectedNotebook(async (submit) => {
    const local = { ...scope, owner: "challenge" };
    const list = vi.mocked(accountDocuments.list);
    const response = { items: [], next: null, digest: [] };
    let finish!: () => void;
    list.mockClear().mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = () => resolve(response);
        }),
    );
    await act(async () => {
      for (let i = 0; i < 3; i++)
        notifySyncInvalidation({
          owner: local.owner,
          kind: "state",
          scope: "documents",
        });
    });
    expect(list).toHaveBeenCalledTimes(1);
    await act(async () => finish());
    expect(list).toHaveBeenCalledTimes(2);
    for (const [slot, item] of protectedDrafts(local))
      retireDraft(local, item.draft, slot);
    await submit("expired");
    expect(reveal).not.toHaveBeenCalled();
    expect(document.querySelector("textarea")).toBeNull();
  }, true);
});

it("resumes the local user's unfinished note through the notebook shortcut", async () => {
  const { NotesDialog } = await import("./NotesDialog");
  const { useChat } = await import("@/store/chat");
  const { stageDraft, unfinished, retireDraft } = await import("./notebook");
  const before = useChat.getState();
  const local = { ...scope, owner: "resumed" };
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const put = store();
  vi.spyOn(accountDocuments, "list").mockResolvedValue({
    items: [],
    next: null,
    digest: [],
  });
  try {
    stageDraft(local, draft);
    useChat.setState({
      ready: false,
      myAccountId: scope.account,
      myId: scope.device,
    });
    await act(async () =>
      root.render(
        createElement(NotesDialog, { owner: local.owner, accounts: [] }),
      ),
    );
    const trigger = host.querySelector("button")!;
    expect(trigger.disabled).toBe(true);
    await act(async () => useChat.setState({ ready: true }));
    await act(async () => {
      trigger.click();
      await import("./NotesContents");
    });
    expect(document.querySelector("textarea")?.value).toBe(draft.body);
    expect(document.body.textContent).toContain(i18n.t("notes.recovered"));
    expect(put).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useChat.setState(before, true);
    const pending = unfinished(local);
    if (pending) retireDraft(local, pending);
    vi.unstubAllGlobals();
  }
});

it("reopens the Markdown editor on an oversized preview and refocuses Save after a storage failure", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const local = { ...scope, owner: "size-limit" };
  const { unfinished, retireDraft } = await import("./notebook");
  const retry = vi.fn();
  const put = store().mockRejectedValueOnce(Error("disk full"));
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const click = (label: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((b) => b.textContent === label)!
        .click(),
    );
  const change = async (value: string) =>
    act(async () => {
      const field = host.querySelector("textarea")!;
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
  try {
    await act(async () =>
      root.render(
        createElement(Editor, {
          ...local,
          id,
          initial: [],
          draft: { ...draft, body: "a".repeat(65536) },
          imported: true,
          conflict: false,
          retry,
          lock: vi.fn(),
          back: vi.fn(),
          accounts: [],
        }),
      ),
    );
    expect(host.textContent).toContain(i18n.t("notes.large"));
    await change("b".repeat(65536));
    await click("Preview");
    await click("Save");
    expect(host.querySelector("article")).toBeNull();
    expect(document.activeElement).toBe(host.querySelector("textarea"));
    expect(put).not.toHaveBeenCalled();
    expect(retry).not.toHaveBeenCalled();
    await change("short");
    host.querySelector("textarea")!.blur();
    await click("Save");
    expect(retry).toHaveBeenCalledOnce();
    expect(document.activeElement?.textContent).toBe("Save");
    expect(host.querySelector("textarea")?.value).toBe("short");
    await click("Save");
    expect(put).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    const pending = unfinished(local);
    if (pending) retireDraft(local, pending);
    vi.unstubAllGlobals();
  }
});

it("uses the native verification prompt on macOS and refuses a stale protected copy", async () => {
  const platform = await import("@/lib/platform");
  vi.spyOn(platform, "isMacOverlay").mockReturnValue(true);
  const reveal = vi
    .spyOn(accountDocuments, "revealNote")
    .mockRejectedValueOnce({
      kind: "authentication-canceled",
      message: "cancelled",
    })
    .mockRejectedValueOnce({ kind: "invalid-input", message: "outdated" });
  await protectedNotebook(async () => {
    const submit = document.querySelector<HTMLButtonElement>(
      'form button[type="submit"]',
    )!;
    expect(document.querySelector("input[type=password]")).toBeNull();
    await act(async () => submit.click());
    expect(document.activeElement).toBe(submit);
    expect(document.body.textContent).toContain(i18n.t("notes.verifyFailed"));
    await act(async () => submit.click());
    expect(document.body.textContent).toContain(i18n.t("notes.stale"));
    expect(reveal.mock.calls[1][5]).toBeUndefined();
  });
});

it.each(["revealed", "rejected"])(
  "ignores a late %s response after cancelling protected note verification",
  async (result) => {
    let finish!: () => void;
    const reveal = vi
      .spyOn(accountDocuments, "revealNote")
      .mockImplementationOnce(
        () =>
          new Promise((resolve, reject) => {
            finish = () =>
              result === "revealed"
                ? resolve([draft])
                : reject(Error("late failure"));
          }),
      );
    await protectedNotebook(async (submit) => {
      await submit("pending");
      expect(reveal).toHaveBeenCalledOnce();
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>("form button[type=button]")!
          .click(),
      );
      await act(async () => finish());
      expect(document.querySelector("[data-note-row]")).toBeTruthy();
      expect(document.querySelector("textarea")).toBeNull();
      expect(document.body.textContent).not.toContain(draft.body);
      expect(document.body.textContent).not.toContain(
        i18n.t("notes.verifyUnavailable"),
      );
    });
  },
);

it("counts each writer and deletion marker but permits a replacement when full", async () => {
  store();
  const base = await persist(scope, [], id, draft);
  const family = await persist(sibling, base, id, {
    ...draft,
    state: "deleted",
  });
  const rows = [
    ...family,
    ...Array.from({ length: 254 }, (_, i) => ({ ...base[0], id: String(i) })),
  ];
  const { notebookUsage, needsNewRecord } = await import("./notebook");
  expect(notebookUsage(rows)).toEqual({
    used: 256,
    bytes: rows.reduce((n, r) => n + r.meta.content_len, 0),
    full: true,
    near: true,
  });
  expect(notebookUsage(rows.slice(0, 230)).near).toBe(false);
  expect(notebookUsage(rows.slice(0, 231)).near).toBe(true);
  expect(needsNewRecord(rows, scope.device, id)).toBe(false);
  expect(needsNewRecord(rows, "3".repeat(32), id)).toBe(true);
  expect(needsNewRecord(rows, scope.device, "new")).toBe(true);
  expect(await persist(scope, rows, id, draft)).toHaveLength(256);
});

it("accounts for the exact UTF-8 write including escapes, protection and sibling revisions", async () => {
  const put = store();
  const rows = await persist(sibling, [], id, draft);
  const value = { ...draft, protected: true, body: '字\n😀"\\' };
  const { remainingBytes } = await import("./notebook");
  const remaining = remainingBytes(rows, scope.device, id, value);
  await persist(scope, rows, id, value);
  expect(remaining).toBe(65536 - put.mock.calls[1][3].length);
  const exact = { ...value, body: value.body + "x".repeat(remaining) };
  expect(remainingBytes(rows, scope.device, id, exact)).toBe(0);
  await persist(scope, rows, id, exact);
  expect(
    remainingBytes(rows, scope.device, id, {
      ...exact,
      body: exact.body + "字",
    }),
  ).toBe(-3);
});

it("exports active saved Markdown with safe unique names and omits entire conflict families", async () => {
  store();
  const first = await persist(scope, [], id, {
    ...draft,
    title: "../同名",
    body: "one",
  });
  const second = await persist(scope, first, "b", {
    ...draft,
    title: "../同名",
    body: "二",
  });
  const rows = [
    ...second,
    { ...first[0], id: "c", protected: true },
    { ...first[0], id: "d", state: "trash" as const },
    { ...first[0], id: "e", state: "deleted" as const },
    ...(await persist(scope, [], "f", draft)),
    ...(await persist(sibling, [], "f", { ...draft, protected: true })),
    ...(await persist(scope, [], "g", draft)),
    ...(await persist(sibling, [], "g", draft)),
  ];
  const { exportableNotes, noteArchive } = await import("./noteExport");
  const { unzipSync, strFromU8 } = await import("fflate");
  const selected = exportableNotes(heads(rows));
  expect(selected).toHaveLength(2);
  const files = unzipSync(noteArchive(selected));
  expect(Object.keys(files)).toHaveLength(2);
  for (const name of Object.keys(files))
    expect(name).toMatch(/^[^./\\]+同名\.md$/);
  expect(
    Object.values(files)
      .map((bytes) => strFromU8(bytes))
      .sort(),
  ).toEqual(["one", "二"]);
});

it("refuses stale exports without reading newly protected content", async () => {
  store();
  const rows = await persist(scope, [], id, draft);
  const meta = rows[0].meta;
  const read = vi.spyOn(accountDocuments, "read");
  const list = vi
    .spyOn(accountDocuments, "list")
    .mockResolvedValue({ items: [meta], next: null, digest: [] });
  const { notesStillCurrent } = await import("./notebook");
  const controller = new AbortController();
  expect(await notesStillCurrent(scope, rows, controller.signal)).toBe(true);
  list.mockResolvedValueOnce({
    items: [{ ...meta, revision: 2 }],
    next: null,
    digest: [],
  });
  expect(await notesStillCurrent(scope, rows, controller.signal)).toBe(false);
  list.mockResolvedValueOnce({ items: [], next: null, digest: [] });
  expect(await notesStillCurrent(scope, rows, controller.signal)).toBe(false);
  controller.abort();
  await expect(
    notesStillCurrent(scope, rows, controller.signal),
  ).rejects.toThrow();
  expect(read).not.toHaveBeenCalled();
});

it("keeps a full notebook draft exportable and only blocks writes requiring another record", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const local = { ...scope, owner: "full-notebook" };
  const put = store();
  const [saved] = await persist(local, [], id, draft);
  const rows = Array.from({ length: 256 }, (_, i) => ({
    ...saved,
    id: String(i),
  }));
  put.mockClear();
  const host = document.createElement("div");
  const root = createRoot(host);
  const { unfinished, retireDraft } = await import("./notebook");
  const render = (noteId: string) =>
    act(async () =>
      root.render(
        createElement(Editor, {
          ...local,
          key: noteId,
          id: noteId,
          initial: rows,
          draft,
          imported: true,
          conflict: false,
          lock: vi.fn(),
          back: vi.fn(),
          accounts: [],
        }),
      ),
    );
  const button = (label: string) =>
    [...host.querySelectorAll("button")].find((b) => b.textContent === label)!;
  try {
    await render("new");
    expect(host.textContent).toContain("No sync records left");
    expect(button("Save").disabled).toBe(true);
    expect(button("Export .md").disabled).toBe(false);
    expect(unfinished(local)).toEqual(draft);
    expect(put).not.toHaveBeenCalled();
    await render("0");
    expect(button("Save").disabled).toBe(false);
    await act(async () => button("Save").click());
    expect(put).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    const pending = unfinished(local);
    if (pending) retireDraft(local, pending);
    vi.unstubAllGlobals();
  }
});

it("cancels a pending ZIP, rejects changed metadata and downloads only after a new confirmation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { NotebookStorage } = await import("./NotebookStorage");
  const { downloadNote } = await import("./noteExport");
  store();
  const rows = await persist(scope, [], id, draft);
  const current = { items: [rows[0].meta], digest: [], next: null };
  let release!: (page: typeof current) => void;
  const list = vi
    .spyOn(accountDocuments, "list")
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          release = resolve;
        }),
    )
    .mockResolvedValueOnce({ ...current, items: [] })
    .mockResolvedValue(current);
  const downloads: string[] = [];
  const click = vi
    .spyOn(HTMLAnchorElement.prototype, "click")
    .mockImplementation(function (this: HTMLAnchorElement) {
      downloads.push(this.download);
    });
  vi.useFakeTimers();
  const previous = URL;
  class TestUrl extends previous {
    static createObjectURL = vi.fn(() => "blob:test");
    static revokeObjectURL = vi.fn();
  }
  vi.stubGlobal("URL", TestUrl);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const press = (label: string) =>
    act(async () =>
      [...document.querySelectorAll("button")]
        .find((b) => b.textContent === label)!
        .click(),
    );
  try {
    await act(async () =>
      root.render(
        createElement(NotebookStorage, {
          rows,
          versions: heads(rows),
          scope,
          showExport: true,
        }),
      ),
    );
    await press("Export notes");
    await press("Download ZIP");
    await press("Cancel");
    await act(async () => release(current));
    expect(click).not.toHaveBeenCalled();
    await press("Export notes");
    await press("Download ZIP");
    expect(document.querySelector('[role="alert"]')?.textContent).toBe(
      i18n.t("notes.exportFailed"),
    );
    expect(click).not.toHaveBeenCalled();
    await press("Cancel");
    await press("Export notes");
    await press("Download ZIP");
    expect(list).toHaveBeenCalledTimes(3);
    expect(downloads).toEqual(["notes.zip"]);
    downloadNote(draft);
    expect(downloads).toEqual(["notes.zip", "Test.md"]);
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(TestUrl.revokeObjectURL).toHaveBeenCalledTimes(2);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
