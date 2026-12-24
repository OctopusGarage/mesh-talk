// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { RelayProfiles } from "./RelaySettings";
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const host = document.createElement("fieldset");
let root: ReturnType<typeof createRoot>;
const configure = vi.fn(async () => {});
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  root = createRoot(host);
  configure.mockReset();
  act(() =>
    root.render(
      createElement(RelayProfiles, {
        source: {
          relay: {
            endpoint: "https://example.org/v1",
            model: "small",
            revision: "1",
          },
        },
        selected: "relay",
        configure,
      }),
    ),
  );
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
function button(label: string) {
  const match = Array.from(host.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(label),
  );
  if (!match) throw Error(label);
  return match;
}
async function click(label: string) {
  await act(async () => button(label).click());
}
function type(input: HTMLInputElement, value: string) {
  act(() => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("validates the destination before sending a key and clears submitted secrets on rejection", async () => {
  const [name, url, model, key] = host.querySelectorAll("input");
  type(name, " Nearby ");
  type(url, "http://example.org/unsafe");
  await click("relaySave");
  expect(document.activeElement).toBe(url);
  expect(host.textContent).toContain("relayError_endpoint");
  type(url, "http://localhost:8080/v1");
  await click("relaySave");
  expect(document.activeElement).toBe(key);
  expect(configure).not.toHaveBeenCalled();
  type(key, " sample ");
  configure.mockRejectedValueOnce("model");
  await click("relaySave");
  expect(configure).toHaveBeenCalledWith(
    {
      action: "save",
      name: "Nearby",
      endpoint: url.value,
      model: "small",
      key: "sample",
    },
    "relay",
  );
  expect(key.value).toBe("");
  expect(document.activeElement).toBe(model);
  expect(host.textContent).toContain("relayError_rejectedModel");
  type(model, "new");
  type(key, "replacement");
  await click("relaySave");
  expect(configure).toHaveBeenLastCalledWith(
    expect.objectContaining({ model: "new", key: "replacement" }),
    "relay",
  );
  expect(key.value).toBe("");
});
it("cancels removal with Escape, restores focus and retries failed removal explicitly", async () => {
  await click("common.remove");
  expect(document.activeElement).toBe(button("common.cancel"));
  act(() => {
    button("common.cancel").dispatchEvent(
      new KeyboardEvent("keydown", { bubbles: true, key: "Escape" }),
    );
  });
  expect(document.activeElement).toBe(button("common.remove"));
  expect(configure).not.toHaveBeenCalled();
  configure.mockRejectedValueOnce("storage");
  await click("common.remove");
  await click("common.remove");
  expect(host.textContent).toContain("relayError_storage");
  expect(document.activeElement).toBe(button("common.remove"));
  await click("common.remove");
  await click("common.remove");
  expect(configure).toHaveBeenCalledTimes(2);
  expect(configure).toHaveBeenLastCalledWith({ action: "remove" }, "relay");
});
it("focuses a new profile without changing the original and discards it on cancellation", async () => {
  await click("addProfile");
  expect(document.activeElement).toBe(host.querySelectorAll("input")[4]);
  await click("common.cancel");
  expect(host.querySelectorAll("input")).toHaveLength(4);
  expect(configure).not.toHaveBeenCalled();
});
