// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { DisclosureSummary } from "./disclosure-summary";
it.each(["ltr", "rtl"])(
  "uses logical expansion arrows while preserving modified keys and repeats in %s",
  (dir) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const details = document.body.appendChild(
      document.createElement("details"),
    );
    details.dir = dir;
    const root = createRoot(details);
    try {
      act(() => root.render(createElement(DisclosureSummary, null, "Actions")));
      const summary = details.querySelector("summary")!;
      const key = (key: string, options: KeyboardEventInit = {}) =>
        summary.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            bubbles: true,
            cancelable: true,
            ...options,
          }),
        );
      const expand = dir === "ltr" ? "ArrowRight" : "ArrowLeft",
        collapse = dir === "ltr" ? "ArrowLeft" : "ArrowRight";
      expect(key(expand, { ctrlKey: true })).toBe(true);
      expect(details.open).toBe(false);
      expect(key(expand)).toBe(false);
      expect(details.open).toBe(true);
      key(collapse, { repeat: true });
      expect(details.open).toBe(true);
      key(collapse);
      expect(details.open).toBe(false);
    } finally {
      act(() => root.unmount());
      details.remove();
      vi.unstubAllGlobals();
    }
  },
);
