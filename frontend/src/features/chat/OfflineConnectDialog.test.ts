// @vitest-environment jsdom
import { act, createElement, type ChangeEvent } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

beforeEach(() => vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true));
afterEach(() => vi.unstubAllGlobals());

const mocks = vi.hoisted(() => ({
  probe: vi.fn(),
  rescan: vi.fn(),
  t: vi.fn((key: string) => key),
}));
let changeEndpoint:
  ((event: ChangeEvent<HTMLInputElement>) => void) | undefined;
vi.mock("@/lib/api", () => ({
  diag: { probeEndpoint: mocks.probe, rescan: mocks.rescan },
}));
vi.mock("@/lib/motion", () => ({ useMotionOK: () => false }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: mocks.t }),
}));
vi.mock("@/components/ui/dialog", async () => {
  const { createElement } = await import("react");
  const wrap = ({ children }: { children: React.ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      open,
      children,
    }: {
      open: boolean;
      children: React.ReactNode;
    }) => (open ? createElement("div", null, children) : null),
    DialogContent: wrap,
    DialogHeader: wrap,
    DialogTitle: wrap,
    DialogDescription: wrap,
  };
});
vi.mock("@/components/ui/button", async () => {
  const { createElement } = await import("react");
  return {
    Button: ({
      children,
      variant: _variant,
      size: _size,
      ...props
    }: React.ButtonHTMLAttributes<HTMLButtonElement> & {
      variant?: string;
      size?: string;
    }) => createElement("button", props, children),
  };
});
vi.mock("@/components/ui/input", async () => {
  const { createElement } = await import("react");
  return {
    Input: ({
      onChange,
      ...props
    }: React.InputHTMLAttributes<HTMLInputElement>) => {
      changeEndpoint = onChange;
      return createElement("input", { onChange, ...props });
    },
  };
});

import { OfflineConnectDialog } from "./OfflineConnectDialog";

it("does not evaluate translation keys while the dialog is closed", async () => {
  const container = document.createElement("div");
  const root = createRoot(container);
  mocks.t.mockClear();
  try {
    await act(async () =>
      root.render(
        createElement(OfflineConnectDialog, {
          open: false,
          onOpenChange: () => {},
        }),
      ),
    );
    expect(mocks.t).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
  }
});

it("clears a pending probe when its controlled dialog closes externally", async () => {
  let finish!: () => void;
  mocks.probe.mockReturnValue(
    new Promise<void>((resolve) => {
      finish = resolve;
    }),
  );
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = async (open: boolean) => {
    await act(async () =>
      root.render(
        createElement(OfflineConnectDialog, {
          open,
          onOpenChange: () => {},
        }),
      ),
    );
  };
  try {
    await render(true);
    await act(async () =>
      changeEndpoint?.({
        target: { value: "192.0.2.1:47474" },
      } as ChangeEvent<HTMLInputElement>),
    );
    await act(async () =>
      container
        .querySelector("form")
        ?.dispatchEvent(
          new Event("submit", { bubbles: true, cancelable: true }),
        ),
    );
    expect(mocks.probe).toHaveBeenCalledWith("192.0.2.1:47474");
    expect(container.querySelector("input")?.readOnly).toBe(true);
    await render(false);
    await act(async () => finish());
    await render(true);
    expect(container.textContent).not.toContain("offlineConnect.manualSent");
    for (const [message, key] of [
      ["routed discovery is disabled", "probeBlocked"],
      ["invalid input", "probeInvalid"],
      ["timed out", "probeFailed"],
    ]) {
      mocks.probe.mockRejectedValueOnce(new Error(message));
      await act(async () =>
        changeEndpoint?.({
          target: { value: "host.example" },
        } as ChangeEvent<HTMLInputElement>),
      );
      await act(async () =>
        container
          .querySelector("form")
          ?.dispatchEvent(
            new Event("submit", { bubbles: true, cancelable: true }),
          ),
      );
      expect(container.textContent).toContain("offlineConnect." + key);
      expect(container.querySelector("input")?.readOnly).toBe(false);
    }
  } finally {
    await act(async () => root.unmount());
  }
});

it("reveals hotspot guidance and can trigger shared-network actions", async () => {
  mocks.rescan.mockResolvedValue(undefined);
  const onOpenChange = vi.fn();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () =>
      root.render(
        createElement(OfflineConnectDialog, {
          open: true,
          includeSharedNetwork: true,
          onOpenChange,
        }),
      ),
    );
    expect(container.textContent).toContain("redesign.noSharedNetwork");
    expect(container.textContent).not.toContain("offlineConnect.hostTitle");
    const toggle = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "offlineConnect.trigger",
    );
    expect(toggle).toBeDefined();
    await act(async () => toggle!.click());
    expect(container.textContent).toContain("offlineConnect.hostTitle");
    const announce = container.querySelector<HTMLButtonElement>(
      '[data-testid="connect-announce"]',
    );
    expect(announce).not.toBeNull();
    await act(async () => announce!.click());
    expect(mocks.rescan).toHaveBeenCalledTimes(1);
    const close = Array.from(container.querySelectorAll("button")).find(
      (button) => button.textContent === "offlineConnect.gotIt",
    );
    expect(close).toBeDefined();
    await act(async () => close!.click());
    expect(onOpenChange).toHaveBeenCalledWith(false);
  } finally {
    await act(async () => root.unmount());
  }
});
