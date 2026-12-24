// @vitest-environment jsdom
import { act, createElement as h, createRef } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { AppSelect } from "./app-select";

it("keeps the labeled field and only commits a current enabled choice once", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const ref = createRef<HTMLSelectElement>();
  const change = vi.fn();
  function render(last: string, disabled = false) {
    return act(async () =>
      root.render(
        h(
          "label",
          null,
          "Device",
          h(
            AppSelect,
            {
              ref,
              disabled,
              value: "a",
              onChange: (event) => change(event.currentTarget.value),
            },
            h("option", { value: "a" }, "First"),
            h("option", { value: "b", disabled: true }, "Offline"),
            h("option", { value: last }, last),
          ),
        ),
      ),
    );
  }
  const rows = () =>
    document.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
  try {
    await render("old");
    const field = ref.current!;
    expect(field.labels?.[0]).toBe(host.firstChild);
    await act(async () => field.click());
    expect(rows()).toHaveLength(3);
    await act(async () => rows()[1].click());
    expect(change).not.toHaveBeenCalled();
    await render("new");
    expect(rows()[2].textContent).toBe("new");
    await act(async () => rows()[2].click());
    expect(change.mock.calls).toEqual([["new"]]);
    expect(field.value).toBe("a");
    expect(rows()).toHaveLength(0);
    await act(async () => field.click());
    await act(async () => rows()[0].click());
    expect(change).toHaveBeenCalledOnce();
    const key = async (key: string) =>
      act(async () => {
        field.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
    await key("ArrowLeft");
    expect(rows()).toHaveLength(0);
    await key("ArrowUp");
    expect(rows()).toHaveLength(3);
    field.options[2].disabled = true;
    await act(async () => rows()[2].click());
    expect(change).toHaveBeenCalledOnce();
    await act(async () => field.click());
    await render("new", true);
    expect(rows()).toHaveLength(0);
    expect(ref.current).toBe(field);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
