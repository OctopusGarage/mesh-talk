// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { Composer } from "./Composer";

let root: Root;
let container: HTMLDivElement;

vi.mock("@/lib/motion", () => ({ useMotionOK: () => false }));

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    left: 20,
    top: 20,
    width: 320,
    height: 80,
    right: 340,
    bottom: 100,
    x: 20,
    y: 20,
    toJSON() {},
  } as DOMRect);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

it("shows a selection action button and applies replacement text", async () => {
  await act(async () =>
    root.render(
      createElement(
        StrictMode,
        null,
        createElement(Composer, {
          onSend: () => true,
          placeholder: "Message",
          mentionNames: [],
          initialDraft: "abcdef",
        }),
      ),
    ),
  );
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  await act(async () => input.focus());
  await act(async () => {
    input.setSelectionRange(1, 4);
    input.dispatchEvent(new Event("select", { bubbles: true }));
    input.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    input.dispatchEvent(
      new KeyboardEvent("keyup", { key: "ArrowRight", bubbles: true }),
    );
  });
  const action = container.querySelector<HTMLButtonElement>(
    '[data-testid="composer-selection-action"]',
  );
  expect(action).not.toBeNull();

  await act(async () => action!.click());
  const panel = container.querySelector(
    '[data-testid="composer-selection-panel"]',
  );
  expect(panel).not.toBeNull();
  await act(async () =>
    Array.from(panel!.querySelectorAll("button"))
      .find((button) => button.textContent === "Explain")!
      .click(),
  );
  await act(async () =>
    Array.from(panel!.querySelectorAll("button"))
      .find((button) => button.textContent === "Apply")!
      .click(),
  );
  expect(input.value).toBe("aExplanation:\nbcdef");
});
