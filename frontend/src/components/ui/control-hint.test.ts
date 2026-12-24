// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { ControlHint } from "./control-hint";

it("keeps the tooltip open in the hover corridor and dismisses a jump beyond both bounds", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(ControlHint, {
          content: "Destination",
          children: createElement("button", null, "Open"),
        }),
      ),
    );
    const button = host.querySelector("button")!;
    button.getBoundingClientRect = () => new DOMRect(20, 40, 80, 24);
    await act(async () => button.focus());
    const tip = document.querySelector<HTMLElement>(
      "[data-radix-popper-content-wrapper] > div",
    )!;
    tip.getBoundingClientRect = () => new DOMRect(10, 10, 100, 26);
    const leave = (x: number, y: number, pointerType = "mouse") =>
      act(async () => {
        button.dispatchEvent(
          new PointerEvent("pointerout", {
            bubbles: true,
            clientX: x,
            clientY: y,
            pointerType,
            relatedTarget: document.body,
          }),
        );
      });
    await leave(250, 250, "touch");
    expect(tip.isConnected).toBe(true);
    await leave(50, 38);
    expect(tip.isConnected).toBe(true);
    await leave(250, 250);
    expect(tip.isConnected).toBe(false);
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
