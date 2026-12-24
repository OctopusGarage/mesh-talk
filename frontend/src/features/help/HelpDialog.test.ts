// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
const work = vi.hoisted(() => ({
  load: vi.fn(() => import("./HelpReader")),
  search: vi.fn(() => []),
  render: vi.fn(() => ""),
}));
vi.mock("../../../../tools/help/search.mjs", () => ({
  searchHelp: work.search,
}));
vi.mock("../../../../tools/help/render.mjs", async (original) => ({
  ...(await original<typeof import("../../../../tools/help/render.mjs")>()),
  renderMarkdown: work.render,
}));
vi.mock("./helpReaderLoader", () => ({ loadHelpReader: work.load }));
vi.mock("./content", () => ({
  HELP_VERSION: "test",
  HELP_LANGUAGE: "en",
  HELP_URL: "https://example.com/",
  helpTopics: [{ id: "first-run", title: "First run", body: "hello" }],
}));
vi.mock("./metadata", () => ({ HELP_VERSION: "test" }));
import { HelpDialog } from "./HelpDialog";
(
  globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
).IS_REACT_ACT_ENVIRONMENT = true;
beforeEach(() => {
  vi.clearAllMocks();
  HTMLElement.prototype.scrollTo = vi.fn();
});
afterEach(() => vi.restoreAllMocks());
it("does no reader search or Markdown preparation before help is opened", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(HelpDialog, { open: false, onOpenChange: vi.fn() }),
    ),
  );
  try {
    expect(work.load).not.toHaveBeenCalled();
    expect(work.search).not.toHaveBeenCalled();
    expect(work.render).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

function mount() {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const render = (open: boolean) =>
    act(async () =>
      root.render(createElement(HelpDialog, { open, onOpenChange: vi.fn() })),
    );
  const close = async () => {
    await act(async () => root.unmount());
    host.remove();
  };
  return { render, close };
}
it("ignores a reader completion after help closes, then opens and focuses on demand", async () => {
  let resolve!: (module: typeof import("./HelpReader")) => void;
  work.load.mockImplementationOnce(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  const ui = mount();
  try {
    await ui.render(true);
    expect(work.load).toHaveBeenCalledOnce();
    await ui.render(false);
    const module = await import("./HelpReader");
    await act(async () => resolve(module));
    expect(work.render).not.toHaveBeenCalled();
    expect(document.querySelector('[data-testid="help-search"]')).toBeNull();
    await ui.render(true);
    expect(document.activeElement).toBe(
      document.querySelector('[data-testid="help-search"]'),
    );
    const input = document.querySelector<HTMLInputElement>(
      '[data-testid="help-search"]',
    )!;
    for (const isComposing of [true, false]) {
      expect(
        input.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "ArrowDown",
            isComposing,
            bubbles: true,
            cancelable: true,
          }),
        ),
      ).toBe(isComposing);
    }
    expect(work.render).toHaveBeenCalled();
  } finally {
    await ui.close();
  }
});
it("keeps import failure local and retries without replacing the dialog surface", async () => {
  work.load.mockRejectedValueOnce(new Error("offline asset unavailable"));
  const ui = mount();
  try {
    await ui.render(true);
    const dialog = document.querySelector('[data-testid="help-dialog"]');
    const retry = document.querySelector<HTMLButtonElement>(
      '[data-testid="help-retry"]',
    )!;
    expect(retry).not.toBeNull();
    await act(async () => retry.click());
    expect(document.querySelector('[data-testid="help-dialog"]')).toBe(dialog);
    expect(document.activeElement).toBe(
      document.querySelector('[data-testid="help-search"]'),
    );
    expect(work.load).toHaveBeenCalledTimes(2);
  } finally {
    await ui.close();
  }
});
it("ignores completion after the owning presentation unmounts", async () => {
  let resolve!: (module: typeof import("./HelpReader")) => void;
  work.load.mockImplementationOnce(
    () =>
      new Promise((done) => {
        resolve = done;
      }),
  );
  const ui = mount();
  await ui.render(true);
  await ui.close();
  await act(async () => resolve(await import("./HelpReader")));
  expect(work.render).not.toHaveBeenCalled();
  expect(document.querySelector('[data-testid="help-dialog"]')).toBeNull();
});

it("distinguishes external destinations while keeping a no-results article keyboard reachable", async () => {
  work.render.mockReturnValueOnce(
    '<a href="first-run.md">Local</a><a href="https://example.org/guide">Guide</a>',
  );
  const ui = mount();
  try {
    await ui.render(true);
    const article = document.querySelector<HTMLElement>(
      '[data-testid="help-article"]',
    )!;
    expect(article.tabIndex).toBe(0);
    const [local, external] = article.querySelectorAll("a");
    expect(local.hasAttribute("aria-description")).toBe(false);
    expect(external.getAttribute("aria-description")).toContain("example.org");
  } finally {
    await ui.close();
  }
});

it("focuses the requested duplicate section without leaving the help dialog", async () => {
  work.render.mockReturnValue(
    '<a href="#setup-2">Jump</a><h2>Setup</h2><h2>Setup</h2>',
  );
  const ui = mount();
  const scrollIntoView = vi.fn();
  try {
    await ui.render(true);
    const section = document.querySelector<HTMLElement>(
      "#help-section-setup-2",
    )!;
    section.scrollIntoView = scrollIntoView;
    await act(async () =>
      document.querySelector<HTMLAnchorElement>('a[href="#setup-2"]')!.click(),
    );
    expect(document.activeElement).toBe(section);
    expect(scrollIntoView).toHaveBeenCalledOnce();
  } finally {
    work.render.mockReturnValue("");
    await ui.close();
  }
});
