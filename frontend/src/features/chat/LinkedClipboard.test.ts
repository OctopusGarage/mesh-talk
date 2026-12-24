// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { LinkedClipboard } from "./LinkedClipboard";
import { useVisitClipboard as store } from "@/store/linkedControl";
const copy = vi.hoisted(() => vi.fn());
vi.mock("@/lib/sensitiveClipboard", () => ({ copySensitiveText: copy }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (s: string) => s }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const readText = vi.fn(),
  send = vi.fn(),
  valid = vi.fn();
const offer = { text: "shared", received: { wall: 1, elapsed: 1 }, valid };
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("navigator", { clipboard: { readText } });
  document.body.append(host);
  root = createRoot(host);
  valid.mockReturnValue(true);
  store.setState({ send, offer });
  act(() => root.render(createElement(LinkedClipboard)));
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  store.setState({}, true);
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});
async function click(index: number) {
  await act(async () => host.querySelectorAll("button")[index].click());
}
it("never transfers a late clipboard read to a replacement visit", async () => {
  const next = vi.fn();
  readText.mockImplementationOnce(async () => {
    store.setState({ send: next });
    return "old";
  });
  await click(0);
  expect(send).not.toHaveBeenCalled();
  expect(next).not.toHaveBeenCalled();
  readText.mockResolvedValue("new");
  next.mockReturnValue(false);
  await click(0);
  expect(next).toHaveBeenCalledWith("new");
  expect(host.querySelector("[role=alert]")).not.toBeNull();
  readText.mockRejectedValueOnce(Error("denied"));
  await click(0);
  expect(next).toHaveBeenCalledOnce();
  expect(host.querySelector("[role=alert]")).not.toBeNull();
});
it("retains the offer on failed copy and preserves a newer offer arriving during confirmation", async () => {
  copy.mockRejectedValueOnce(Error("denied")).mockResolvedValueOnce(false);
  await click(1);
  expect(host.querySelector("[role=alert]")).not.toBeNull();
  await click(1);
  expect(store.getState().offer).toBe(offer);
  const next = { ...offer, text: "replacement" };
  copy.mockImplementationOnce(async () => {
    store.setState({ offer: next });
    return true;
  });
  await click(1);
  expect(store.getState().offer).toBe(next);
  copy.mockResolvedValueOnce(true);
  await click(1);
  expect(store.getState().offer).toBeUndefined();
});
it("discards expired text before prompting", async () => {
  valid.mockReturnValue(false);
  await click(1);
  expect(copy).not.toHaveBeenCalled();
  expect(store.getState().offer).toBeUndefined();
});
