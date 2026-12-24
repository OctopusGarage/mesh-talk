// @vitest-environment jsdom
import { act, createElement, useRef } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { animateIndicator, useMotionOK, useNavigationMarker } from "./motion";

let root: Root;
let container: HTMLDivElement;
let reduced: boolean;
let listeners: Set<() => void>;

function Probe() {
  return createElement("span", null, String(useMotionOK()));
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  reduced = false;
  listeners = new Set();
  vi.stubGlobal(
    "matchMedia",
    vi.fn(() => ({
      get matches() {
        return reduced;
      },
      addEventListener: (_event: string, listener: () => void) =>
        listeners.add(listener),
      removeEventListener: (_event: string, listener: () => void) =>
        listeners.delete(listener),
    })),
  );
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.unstubAllGlobals();
});

it("observes the initial reduced-motion preference before allowing animation", async () => {
  reduced = true;
  await act(async () => root.render(createElement(Probe)));
  expect(container.textContent).toBe("false");
});

it("updates mounted consumers when the operating system preference changes", async () => {
  await act(async () => root.render(createElement(Probe)));
  expect(container.textContent).toBe("true");
  await act(async () => {
    reduced = true;
    listeners.forEach((notify) => notify());
  });
  expect(container.textContent).toBe("false");
  await act(async () => {
    reduced = false;
    listeners.forEach((notify) => notify());
  });
  expect(container.textContent).toBe("true");
});

it("releases preference listeners on unmount", async () => {
  await act(async () => root.render(createElement(Probe)));
  expect(listeners.size).toBeGreaterThan(0);
  await act(async () => root.render(null));
  expect(listeners.size).toBe(0);
});

it("disables animation when preference observation is unavailable", async () => {
  vi.stubGlobal("matchMedia", undefined);
  await act(async () => root.render(createElement(Probe)));
  expect(container.textContent).toBe("false");
});

it("settles live indicators immediately and releases idle listeners", async () => {
  const cancel = vi.fn();
  const animate = vi.fn(() => ({ cancel, finished: Promise.resolve() }));
  Object.assign(container, { animate });
  animateIndicator(container, [], { duration: 150 });
  expect(listeners.size).toBe(1);
  reduced = true;
  listeners.forEach((notify) => notify());
  expect(cancel).toHaveBeenCalledOnce();
  expect(listeners.size).toBe(0);
  animateIndicator(container, [], { duration: 160 });
  expect(animate).toHaveBeenCalledOnce();
  reduced = false;
  animateIndicator(container, [], { duration: 160 });
  await Promise.resolve();
  expect(listeners.size).toBe(0);
});

it("moves only between visible page markers and clears the offset on retirement", () => {
  function Navigation({ active }: { active: string | null }) {
    const host = useRef<HTMLElement>(null);
    useNavigationMarker(host, active);
    return createElement(
      "nav",
      { ref: host },
      ...["a", "b"].map((id) =>
        createElement(
          "button",
          { key: id, "aria-current": active === id ? "page" : undefined },
          id,
        ),
      ),
    );
  }
  const select = (active: string | null) =>
    act(() => root.render(createElement(Navigation, { active })));
  select("a");
  const nav = container.querySelector("nav")!;
  Object.defineProperties(nav, {
    clientHeight: { value: 100 },
    clientWidth: { value: 90 },
  });
  const [a, b] = container.querySelectorAll("button");
  vi.spyOn(a, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 50, 20),
  );
  const rect = vi
    .spyOn(b, "getBoundingClientRect")
    .mockReturnValue(new DOMRect(5, 24, 50, 20));
  select("b");
  expect(b.style.getPropertyValue("--marker-from")).toBe("-5px -24px");
  expect(b.hasAttribute("data-marker-move")).toBe(true);
  rect.mockReturnValue(new DOMRect(5, 150, 50, 20));
  select("a");
  expect(b.style.getPropertyValue("--marker-from")).toBe("");
  expect(nav.querySelector("[data-marker-move]")).toBeNull();
  rect.mockReturnValue(new DOMRect(95, 0, 50, 20));
  select("b");
  expect(nav.querySelector("[data-marker-move]")).toBeNull();
  select(null);
});
