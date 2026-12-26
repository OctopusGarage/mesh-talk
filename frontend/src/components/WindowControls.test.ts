// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { WindowControls } from "./WindowControls";

const native = vi.hoisted(() => ({
  isMaximized: vi.fn(),
  toggleMaximize: vi.fn(),
  close: vi.fn(),
  minimize: vi.fn(),
  custom: true,
}));
vi.mock("@tauri-apps/api/window", () => ({ getCurrentWindow: () => native }));
vi.mock("@/lib/platform", () => ({
  needsCustomWindowControls: () => native.custom,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  document.body.append(host);
  root = createRoot(host);
  vi.resetAllMocks();
  native.custom = true;
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
async function render() {
  await act(async () => root.render(createElement(WindowControls)));
}
function button(s: string) {
  return host.querySelector<HTMLButtonElement>(`button[aria-label="${s}"]`)!;
}
it("keeps native decorations untouched when custom buttons are disabled", async () => {
  native.custom = false;
  await render();
  expect(host.childElementCount).toBe(0);
  expect(native.isMaximized).not.toHaveBeenCalled();
});
it("coalesces resize during a read and rechecks the native state after toggling", async () => {
  let finish!: (value: boolean) => void;
  native.isMaximized
    .mockReturnValueOnce(
      new Promise<boolean>((resolve) => {
        finish = resolve;
      }),
    )
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  await render();
  expect(button("windowControls.maximize")).toBeTruthy();
  for (let n = 0; n < 3; n++) window.dispatchEvent(new Event("resize"));
  expect(native.isMaximized).toHaveBeenCalledTimes(1);
  await act(async () => finish(true));
  expect(native.isMaximized).toHaveBeenCalledTimes(2);
  await act(async () => button("windowControls.expand").click());
  expect(native.toggleMaximize).toHaveBeenCalledOnce();
  expect(button("windowControls.restore")).toBeTruthy();
  act(() => root.render(null));
  window.dispatchEvent(new Event("resize"));
  expect(native.isMaximized).toHaveBeenCalledTimes(3);
});
it("dismisses the latest failure back to its opener and ignores an older rejection", async () => {
  native.isMaximized.mockRejectedValue(new Error("unavailable"));
  let reject!: (error: Error) => void;
  native.minimize.mockReturnValueOnce(
    new Promise((_, fail) => {
      reject = fail;
    }),
  );
  native.close.mockRejectedValueOnce(new Error("close failed"));
  await render();
  expect(button("windowControls.maximize")).toBeTruthy();
  act(() => button("windowControls.minimize").click());
  const close = button("common.close");
  await act(async () => close.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "windowControls.failed",
  );
  act(() =>
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
  );
  expect(document.activeElement).toBe(close);
  await act(async () => reject(new Error("late")));
  expect(host.querySelector('[role="alert"]')).toBeNull();
});
