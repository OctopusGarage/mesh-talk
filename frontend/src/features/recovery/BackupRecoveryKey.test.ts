// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { BackupRecoveryKey } from "./BackupRecoveryKey";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));

it("scopes clipboard feedback to the current reveal and key", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  let finish!: () => void;
  const writeText = vi
    .fn()
    .mockResolvedValueOnce(undefined)
    .mockRejectedValueOnce(new Error("denied"))
    .mockImplementationOnce(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  const show = (recoveryKey: string) =>
    act(async () =>
      root.render(
        createElement(BackupRecoveryKey, {
          recoveryKey,
          confirmed: true,
          disabled: false,
        }),
      ),
    );
  const click = (i: number) =>
    act(async () => host.querySelectorAll("button")[i].click());
  try {
    await show("first");
    await click(0);
    await click(0);
    expect(host.textContent).toContain("recovery.keyCopied");
    await click(0);
    expect(host.textContent).not.toContain("recovery.keyCopied");
    expect(host.textContent).toContain("recovery.keyCopyFailed");
    await click(0);
    await click(1);
    await click(0);
    await act(async () => finish());
    expect(host.textContent).not.toContain("recovery.keyCopied");
    await show("second");
    expect(host.querySelector("code")).toBeNull();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
