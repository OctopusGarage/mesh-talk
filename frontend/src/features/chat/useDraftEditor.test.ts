// @vitest-environment jsdom
import {
  act,
  createElement as h,
  useState,
  type KeyboardEvent as ReactKey,
} from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { useDraftEditor } from "./useDraftEditor";

const translation = vi.hoisted(() => ({
  result: "",
  request: vi.fn(),
  input: "",
  preview: false,
}));
vi.mock("./useConversationTranslation", async () => {
  const { createContext } = await import("react");
  return {
    TranslationContext: createContext({
      scope: "chat",
      provider: "google",
      target: "en",
      manual_draft: true,
      visible: true,
      get preview() {
        return translation.preview;
      },
    }),
    useMessageTranslation: (_id: string, input: string) => {
      translation.input = input;
      return {
        result:
          input && translation.result
            ? { status: 0, text: translation.result }
            : undefined,
        request: translation.request,
      };
    },
  };
});
vi.mock("./ConversationTranslation", () => ({
  DraftTranslation: ({
    unsafe,
    apply,
    tx,
  }: {
    unsafe: boolean;
    apply: () => void;
    tx: { request: (show: boolean) => void };
  }) =>
    h(
      "div",
      {},
      h("button", { id: "apply", disabled: unsafe, onClick: apply }, "apply"),
      h("button", { id: "review", onClick: () => tx.request(true) }, "review"),
    ),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  translation.result = "";
  translation.preview = false;
  translation.request.mockReset();
});
function setup(original: string) {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  root = createRoot(host);
  const editor = { current: null as HTMLTextAreaElement | null },
    revision = { current: 0 };
  let draft!: ReturnType<typeof useDraftEditor>;
  function View() {
    const [text, change] = useState(original);
    draft = useDraftEditor({ editor, revision, text, change, enabled: true });
    return h(
      "div",
      {},
      h("textarea", {
        value: text,
        readOnly: true,
        ref: editor,
        onKeyDown: (e: ReactKey<HTMLTextAreaElement>) => draft.keyDown(e),
        onBlur: draft.blur,
      }),
      draft.button,
      draft.feedback,
    );
  }
  const render = () => act(() => root.render(h(View)));
  render();
  const el = editor.current!;
  el.focus();
  const key = (init: KeyboardEventInit) => {
    const event = new KeyboardEvent("keydown", {
      bubbles: true,
      cancelable: true,
      ...init,
    });
    act(() => {
      el.dispatchEvent(event);
    });
    return event.defaultPrevented;
  };
  const click = (selector = '[data-testid="draft-translate"]') =>
    act(() => host.querySelector<HTMLButtonElement>(selector)!.click());
  const select = (a: number, b: number) =>
    act(() => {
      el.setSelectionRange(a, b);
      draft.selectionChanged(el);
    });
  const complete = (text: string) => {
    translation.result = text;
    render();
  };
  return {
    el,
    key,
    click,
    select,
    complete,
    revision,
    compose: (value: boolean) => act(() => draft.composition(value)),
    get waiting() {
      return draft.waiting;
    },
  };
}
const shortcut = { ctrlKey: true, shiftKey: true, code: "KeyL" };
it("translates the selected range, preserves spaces and restores the original selection once", () => {
  const d = setup("Hello  世界  again");
  d.select(6, 10);
  expect(d.key(shortcut)).toBe(true);
  expect(translation.input).toBe(" 世界 ");
  expect(d.key({ key: "Enter" })).toBe(true);
  d.complete(" world ");
  expect(d.el.value).toBe("Hello  world  again");
  expect(d.el.selectionStart).toBe(13);
  const undo = { ctrlKey: true, code: "KeyZ" };
  expect(d.key(undo)).toBe(true);
  expect(d.el.value).toBe("Hello  世界  again");
  expect([d.el.selectionStart, d.el.selectionEnd]).toEqual([6, 10]);
  expect(d.key(undo)).toBe(false);
});
it.each(["selection", "blur", "revision", "escape", "button"])(
  "retires outstanding work on %s",
  (reason) => {
    const d = setup("bonjour");
    d.click();
    expect(d.waiting).toBe(true);
    if (reason === "selection")
      act(() => {
        d.el.setSelectionRange(0, 1);
        d.el.dispatchEvent(new Event("selectionchange"));
      });
    if (reason === "blur") act(() => d.el.blur());
    if (reason === "revision") d.revision.current++;
    if (reason === "escape") expect(d.key({ key: "Escape" })).toBe(true);
    if (reason === "button") d.click();
    d.complete("hello");
    expect(d.waiting).toBe(false);
    expect(d.el.value).toBe("bonjour");
  },
);
it.each([
  ["hello @world", 8, 10],
  ["hello https://example.org", 14, 19],
  ["abc😀def", 0, 4],
  ["hello 123", 6, 9],
] as const)(
  "rejects partial tokens or non-text in %s",
  (original, start, end) => {
    const d = setup(original);
    d.select(start, end);
    d.key(shortcut);
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    expect(translation.input).toBe("");
    d.select(0, 0);
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);
it("does not accept a translation that merges a mention into the adjacent word", () => {
  const d = setup("hello @bob");
  d.select(0, 6);
  d.click();
  d.complete("hola @other");
  expect(d.el.value).toBe("hello @bob");
  expect(host.querySelector<HTMLButtonElement>("#apply")?.disabled).toBe(true);
});
it("does not translate while composing and requires Tab before applying an automatic preview", () => {
  translation.preview = true;
  const d = setup("bonjour");
  d.compose(true);
  expect(d.key(shortcut)).toBe(false);
  d.compose(false);
  d.click();
  d.complete("hello");
  expect(d.el.value).toBe("bonjour");
  expect(d.key({ key: "Tab" })).toBe(true);
  expect(d.el.value).toBe("hello");
});
it("lets reviewers retry without applying until explicitly accepted", () => {
  const d = setup("bonjour");
  d.click();
  d.complete("bonjour");
  d.click("#review");
  expect(translation.request).toHaveBeenCalledWith(true);
  d.complete("hello");
  expect(d.el.value).toBe("bonjour");
  d.click("#apply");
  expect(d.el.value).toBe("hello");
});

it("rejects a safe fragment if inserting it would extend a mention in the full draft", () => {
  const d = setup("@bob！bonjour");
  d.select(4, d.el.value.length);
  const mouse = new MouseEvent("mousedown", {
    bubbles: true,
    cancelable: true,
  });
  host.querySelector('[data-testid="draft-translate"]')!.dispatchEvent(mouse);
  expect(mouse.defaultPrevented).toBe(true);
  d.click();
  d.complete("hello");
  expect(d.el.value).toBe("@bob！bonjour");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
});

it("accepts an existing preview by shortcut and invalidates undo after a revision change", () => {
  translation.preview = true;
  const d = setup("bonjour");
  d.complete("hello");
  expect(d.key(shortcut)).toBe(true);
  expect(d.el.value).toBe("hello");
  d.revision.current++;
  d.complete("different");
  expect(d.key({ ctrlKey: true, code: "KeyZ" })).toBe(false);
  expect(d.el.value).toBe("hello");
});

it("keeps the selection stable across duplicate events and drops a pending request after a move", () => {
  const d = setup("hello there");
  d.select(0, 5);
  d.select(0, 5);
  d.select(0, 4);
  d.click();
  expect(d.waiting).toBe(true);
  d.key(shortcut);
  d.select(5, 5);
  expect(d.waiting).toBe(false);
  d.complete("bonjour");
  expect(d.el.value).toBe("hello there");
});

it("does not apply a preview over a DOM edit and retries against a fresh full draft", () => {
  translation.preview = true;
  const d = setup("hello");
  d.click("#review");
  expect(translation.request).toHaveBeenCalledWith(true);
  d.click("#apply");
  expect(d.el.value).toBe("hello");
  d.complete("hello");
  d.click("#apply");
  expect(d.el.value).toBe("hello");
  d.complete("bonjour");
  d.el.value = "edited";
  d.click("#apply");
  expect(d.el.value).toBe("edited");
  d.el.value = "hello";
  d.click("#apply");
  expect(d.el.value).toBe("bonjour");
});
it("rejects numeric drafts even without a selection", () => {
  const d = setup("123");
  d.key(shortcut);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(translation.input).toBe("");
});
