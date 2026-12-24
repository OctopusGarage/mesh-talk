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
    "# Test\n- [x] Done\n\n![image](https://example.com/1)\n<script>alert(1)</script>";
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
