// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import * as pairing from "@/lib/linkedDevices/pairingCode";
import { DeviceEnrollmentDialog } from "./DeviceEnrollmentDialog";

const native = vi.hoisted(() => ({
  beginDeviceEnrollment: vi.fn(),
  probeDeviceEnrollment: vi.fn(),
  completeDeviceEnrollment: vi.fn(),
  cancelDeviceEnrollment: vi.fn(),
}));
vi.mock("@/lib/api/auth", () => ({ auth: native }));
const source = {
  id: "source-ticket",
  device_id: "device-fingerprint",
  account_id: "kept-account",
  nickname: "Kept nickname",
  addresses: ["192.0.2.4:47475"],
};
let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  useAuth.setState({
    user: null,
    generation: 1,
    operation: 1,
    booting: false,
    loading: false,
    error: null,
  });
  native.beginDeviceEnrollment.mockReset().mockResolvedValue({ id: "attempt" });
  native.probeDeviceEnrollment.mockReset().mockResolvedValue([source]);
  native.completeDeviceEnrollment.mockReset().mockResolvedValue({
    success: true,
    user: {
      id: "local-device-user",
      username: "kept-login",
      display_name: "Kept nickname",
    },
  });
  native.cancelDeviceEnrollment.mockReset().mockResolvedValue(undefined);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
const dialog = () =>
  document.querySelector<HTMLElement>(
    '[data-testid="device-enrollment-dialog"]',
  );
async function open(onSignIn?: (name?: string) => void) {
  await act(async () =>
    root.render(createElement(DeviceEnrollmentDialog, { onSignIn })),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="login-link-device"]')!
      .click(),
  );
}
async function input(selector: string, value: string) {
  const node = dialog()!.querySelector<HTMLInputElement>(selector)!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(node, value);
    node.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
async function prepare() {
  await act(async () => {
    const select =
      dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!;
    select.value = source.id;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  await input("#enrollment-code", "aaaa aaaa aaaa aaaa aaaa aaaa aaaa aaaa");
  await act(async () =>
    dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.click(),
  );
}
function submit() {
  return dialog()!.querySelector<HTMLButtonElement>(
    '[data-testid="enrollment-submit"]',
  )!;
}
async function close() {
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="enrollment-cancel"]')!
      .click(),
  );
}

it.each(["local-alias", null])(
  "requires source approval for a known account and never chooses an ambiguous login (%s)",
  async (name) => {
    const onSignIn = vi.fn();
    native.probeDeviceEnrollment.mockResolvedValue([
      source,
      {
        ...source,
        id: "local",
        device_id: "second-device",
        account_id: "existing-account",
        local_login: { name },
      },
    ]);
    await open(onSignIn);
    expect(dialog()!.textContent).toContain("Select the other computer first");
    await prepare();
    const select =
      dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!;
    const choose = async (id: string) =>
      act(async () => {
        select.value = id;
        select.dispatchEvent(new Event("change", { bubbles: true }));
      });
    await choose("local");
    expect(dialog()!.querySelector("#enrollment-history")).toBeNull();
    if (name) {
      expect(dialog()!.textContent).toContain("without typing your password");
      expect(dialog()!.textContent).toContain("second-device");
      expect(dialog()!.querySelector('input[type="password"]')).toBeNull();
      expect(submit().disabled).toBe(true);
    } else {
      expect(dialog()!.querySelector("#enrollment-code")).toBeNull();
      expect(submit()).toBeNull();
    }
    expect(onSignIn).not.toHaveBeenCalled();
    await choose(source.id);
    expect(dialog()!.textContent).not.toContain("local-alias");
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
    ).toBe("");
    expect(submit().disabled).toBe(true);
    await choose("local");
    if (name) {
      await input("#enrollment-code", "a".repeat(32));
      expect(submit().disabled).toBe(true);
      await act(async () =>
        dialog()!
          .querySelector<HTMLInputElement>("#enrollment-consent")!
          .click(),
      );
      await act(async () => submit().click());
      expect(native.completeDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
        "attempt",
        "local",
        "a".repeat(32),
        false,
      );
      expect(onSignIn).not.toHaveBeenCalled();
      expect(useAuth.getState().user?.id).toBe("local-device-user");
      expect(dialog()).toBeNull();
      return;
    }
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>('[data-testid="enrollment-sign-in"]')!
        .click(),
    );
    expect(onSignIn).toHaveBeenCalledExactlyOnceWith(name ?? undefined);
    expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
      "attempt",
    );
    expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
    expect(useAuth.getState().user).toBeNull();
  },
);

it("clears the local sign-in suggestion after a rescan or dismissal", async () => {
  const onSignIn = vi.fn();
  native.probeDeviceEnrollment.mockResolvedValueOnce([
    { ...source, local_login: { name: "previous-alias" } },
  ]);
  await open(onSignIn);
  expect(
    dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!.value,
  ).toBe(source.id);
  expect(onSignIn).not.toHaveBeenCalled();
  expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
  expect(dialog()!.textContent).toContain("previous-alias");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="enrollment-scan"]')!
      .click(),
  );
  expect(dialog()!.textContent).not.toContain("previous-alias");
  expect(
    dialog()!.querySelector('[data-testid="enrollment-sign-in"]'),
  ).toBeNull();
  await close();
  expect(onSignIn).not.toHaveBeenCalled();
});

it("links from the signed-out screen with explicit source consent and the normal authenticated session", async () => {
  await open();
  expect(native.beginDeviceEnrollment).toHaveBeenCalledOnce();
  expect(native.probeDeviceEnrollment).toHaveBeenCalledWith("attempt", []);
  expect(dialog()!.textContent).toContain("same login name and password");
  expect(dialog()!.querySelector('input[type="password"]')).toBeNull();
  expect(submit().disabled).toBe(true);
  expect(
    dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!.value,
  ).toBe("");
  await prepare();
  expect(dialog()!.textContent).toContain("Kept nickname");
  expect(dialog()!.textContent).toContain("kept-account");
  expect(submit().disabled).toBe(false);
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-history")!.checked,
  ).toBe(false);
  await act(async () => submit().click());
  expect(native.completeDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "attempt",
    source.id,
    "a".repeat(32),
    false,
  );
  expect(useAuth.getState().user?.username).toBe("kept-login");
});

it("cancels a late native enrollment ticket after its dialog has already closed", async () => {
  let finish!: (value: { id: string }) => void;
  native.beginDeviceEnrollment.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await open();
  await close();
  await act(async () => finish({ id: "late-attempt" }));
  expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "late-attempt",
  );
  expect(native.probeDeviceEnrollment).not.toHaveBeenCalled();
  expect(dialog()).toBeNull();
});

it("blocks close and mutable inputs while native enrollment publishes the account", async () => {
  let fail!: (reason: Error) => void;
  native.completeDeviceEnrollment.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  await open();
  await prepare();
  await act(async () => submit().click());
  expect(
    dialog()!.querySelector<HTMLButtonElement>(
      '[data-testid="enrollment-cancel"]',
    )!.disabled,
  ).toBe(true);
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.disabled,
  ).toBe(true);
  await act(async () =>
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    ),
  );
  expect(dialog()).not.toBeNull();
  expect(native.cancelDeviceEnrollment).not.toHaveBeenCalled();
  await act(async () =>
    fail(new Error("Source connection interrupted; use a fresh code")),
  );
  expect(useAuth.getState().user).toBeNull();
  expect(document.activeElement).toBe(
    dialog()!.querySelector("#enrollment-code"),
  );
  expect(dialog()!.querySelector('[role="alert"]')?.textContent).toContain(
    "fresh code",
  );
  await close();
  expect(native.cancelDeviceEnrollment).toHaveBeenCalledWith("attempt");
});

it("probes optional direct addresses and requires fresh consent after choosing a different source", async () => {
  native.probeDeviceEnrollment.mockResolvedValue([
    source,
    {
      ...source,
      id: "second-source",
      device_id: "second-device",
      account_id: "second-account",
      nickname: "Other account",
    },
  ]);
  await open();
  await input("#enrollment-targets", "192.0.2.4:47474, 192.0.2.5:47474");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="enrollment-scan"]')!
      .click(),
  );
  expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith("attempt", [
    "192.0.2.4:47474",
    "192.0.2.5:47474",
  ]);
  await prepare();
  await act(async () => {
    const select =
      dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!;
    select.value = "second-source";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
  ).toBe(false);
  expect(submit().disabled).toBe(true);
  expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
});

it("serializes late begins but a delayed cancellation cannot block or cancel the new ticket", async () => {
  let finishBegin!: (value: { id: string }) => void;
  let finishCancel!: () => void;
  native.beginDeviceEnrollment
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishBegin = resolve;
        }),
    )
    .mockResolvedValue({ id: "new-attempt" });
  native.cancelDeviceEnrollment.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finishCancel = resolve;
      }),
  );
  await open();
  await close();
  await open();
  expect(native.beginDeviceEnrollment).toHaveBeenCalledTimes(1);
  await act(async () => finishBegin({ id: "old-attempt" }));
  expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "old-attempt",
  );
  expect(native.beginDeviceEnrollment).toHaveBeenCalledTimes(2);
  await prepare();
  await act(async () => finishCancel());
  expect(submit().disabled).toBe(false);
  expect(native.beginDeviceEnrollment).toHaveBeenCalledTimes(2);
  expect(native.probeDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "new-attempt",
    [],
  );
});

it("ignores an old probe response after a replacement enrollment has found its source", async () => {
  let finish!: (value: (typeof source)[]) => void;
  native.probeDeviceEnrollment.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await open();
  await close();
  native.beginDeviceEnrollment.mockResolvedValue({ id: "new-attempt" });
  native.probeDeviceEnrollment.mockResolvedValue([
    { ...source, id: "new-source", nickname: "Current source" },
  ]);
  await open();
  await act(async () => finish([{ ...source, nickname: "Retired source" }]));
  expect(dialog()!.textContent).toContain("Current source");
  expect(dialog()!.textContent).not.toContain("Retired source");
});

it("restarts a failed ticket with the entered addresses and requires renewed consent after rejection", async () => {
  native.beginDeviceEnrollment.mockRejectedValueOnce(new Error("offline"));
  await open();
  expect(dialog()!.textContent).toContain("Couldn’t search");
  expect(dialog()!.textContent).not.toContain("offline");
  expect(dialog()!.textContent).not.toContain("No devices found");
  await input("#enrollment-targets", "192.0.2.5:47474");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
      .click(),
  );
  expect(native.probeDeviceEnrollment).toHaveBeenCalledWith("attempt", [
    "192.0.2.5:47474",
  ]);
  await prepare();
  native.completeDeviceEnrollment.mockRejectedValueOnce(new Error("denied"));
  await act(async () => submit().click());
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
  ).toBe("");
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
  ).toBe(false);
  expect(submit().disabled).toBe(true);
});

it.each([true, false])(
  "retires completion UI when signed-out enrollment unmounts (accepted=%s)",
  async (accepted) => {
    let settle!: (result: boolean) => void;
    const enroll = vi
      .spyOn(useAuth.getState(), "enrollDevice")
      .mockReturnValueOnce(
        new Promise((resolve) => {
          settle = resolve;
        }),
      );
    try {
      await open();
      await prepare();
      await act(async () => submit().click());
      await act(async () => root.render(null));
      await act(async () => settle(accepted));
      expect(dialog()).toBeNull();
      expect(enroll).toHaveBeenCalledOnce();
    } finally {
      enroll.mockRestore();
    }
  },
);

it("discards a previous code and consent on rescan even if a source is still present", async () => {
  await open();
  await prepare();
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
      .click(),
  );
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
  ).toBe("");
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
  ).toBe(false);
  expect(submit().disabled).toBe(true);
  expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
});

it("distinguishes a failed scan from no results, and recovers from failed cancellation on a fresh attempt", async () => {
  native.probeDeviceEnrollment
    .mockRejectedValueOnce(new Error("probe failed"))
    .mockResolvedValueOnce([]);
  await open();
  expect(dialog()!.textContent).toContain("Couldn’t search");
  expect(dialog()!.textContent).not.toContain("probe failed");
  expect(dialog()!.textContent).not.toContain("No devices found");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
      .click(),
  );
  expect(dialog()!.textContent).toContain("No devices found");
  native.cancelDeviceEnrollment.mockRejectedValueOnce(new Error("unavailable"));
  await close();
  expect(host.querySelector("[role=alert]")?.textContent).toContain(
    "cancellation",
  );
  native.beginDeviceEnrollment.mockResolvedValueOnce({ id: "fresh" });
  await open();
  expect(host.querySelector("[role=alert]")).toBeNull();
  expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith("fresh", []);
});

it.each(["link-login-conflict", "link-sign-in-required", "link-already-local"])(
  "returns to sign-in instead of retrying enrollment after %s",
  async (kind) => {
    native.completeDeviceEnrollment.mockRejectedValueOnce({
      kind,
      message: "private host error",
    });
    await open();
    await prepare();
    await act(async () => submit().click());
    expect(dialog()!.textContent).toContain(
      kind === "link-login-conflict"
        ? "No local account was replaced"
        : kind === "link-already-local"
          ? "This account is on this computer"
          : "Account saved",
    );
    expect(dialog()!.textContent).not.toContain("private host error");
    expect(dialog()!.querySelector("#enrollment-code")).toBeNull();
    expect(document.activeElement?.textContent).toBe("Back to sign-in");
    await act(async () =>
      (document.activeElement as HTMLButtonElement).click(),
    );
    expect(dialog()).toBeNull();
    expect(useAuth.getState().error).toBeNull();
    expect(native.cancelDeviceEnrollment).toHaveBeenCalledTimes(
      kind === "link-sign-in-required" ? 0 : 1,
    );
    expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
  },
);
it("keeps malformed codes local, resets consent on edits, and requires a new code after a timeout", async () => {
  await open();
  await prepare();
  for (const value of ["0123", "0".repeat(31) + "g", "a".repeat(33)]) {
    await input("#enrollment-code", value);
    expect(submit().disabled).toBe(true);
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
    ).toBe(false);
  }
  expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
  await prepare();
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-timeout",
    message: "details",
  });
  await act(async () => submit().click());
  expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
    "didn’t answer in time",
  );
  expect(
    dialog()!.querySelector<HTMLDetailsElement>("[role=alert] details")?.open,
  ).toBe(false);
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
  ).toBe("");
  expect(submit().disabled).toBe(true);
  expect(useAuth.getState().error).toBeNull();
});

it.each(["link-no-direct-route", "link-connection"])(
  "guides a failed direct connection to network help and requires fresh consent (%s)",
  async (kind) => {
    native.completeDeviceEnrollment.mockRejectedValueOnce({
      kind,
      message: "details",
    });
    await open();
    await prepare();
    const history = dialog()!.querySelector<HTMLInputElement>(
      "#enrollment-history",
    )!;
    await act(async () => history.click());
    submit().focus();
    await act(async () => submit().click());
    const network = dialog()!.querySelector<HTMLDetailsElement>("details")!;
    expect(network.open).toBe(true);
    expect(document.activeElement).toBe(network.querySelector("summary"));
    expect(history.checked).toBe(true);
    if (kind === "link-no-direct-route") {
      expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
        "LAN or VPN",
      );
      expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
        "Connection tips",
      );
    }
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
    ).toBe("");
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
    ).toBe(false);
    expect(submit().disabled).toBe(true);
  },
);

it("requests a fresh code and fresh consent after a rejected exchange", async () => {
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-rejected",
    message: "details",
  });
  await open();
  await prepare();
  await act(async () => submit().click());
  expect(
    dialog()!.querySelector("#enrollment-feedback p")!.textContent,
  ).toContain("fresh code");
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
  ).toBe(false);
  expect(submit().disabled).toBe(true);
});

it("offers a fresh code before an upgrade when the host cannot distinguish a bad proof from an old peer", async () => {
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-upgrade-required",
    message: "incompatible",
  });
  await open();
  await prepare();
  await act(async () => submit().click());
  expect(
    dialog()!.querySelector("#enrollment-feedback p")!.textContent,
  ).toMatch(/fresh code.*update/);
  expect(submit().disabled).toBe(true);
});

it.each(["rescan", "close", "hide", "deadline"])(
  "retires a QR read on %s and ignores late results",
  async (reason) => {
    await open();
    await prepare();
    const field =
      dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!;
    const picker =
      dialog()!.querySelector<HTMLInputElement>('input[type="file"]')!;
    const file = new File(["synthetic"], "code.png", { type: "image/png" });
    const terminate = vi.fn();
    let deliver!: (code: string) => void;
    vi.stubGlobal(
      "Worker",
      class {
        terminate = terminate;
        onmessage?: (message: { data: string }) => void;
        postMessage() {
          deliver = (code) => this.onmessage?.({ data: code });
        }
      },
    );
    const decode = vi.spyOn(pairing, "pairingPixels").mockResolvedValue({
      data: new Uint8ClampedArray(4),
      width: 1,
      height: 1,
      colorSpace: "srgb",
    } as ImageData);
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    vi.useFakeTimers();
    try {
      Object.defineProperty(picker, "files", { value: [file] });
      await act(async () => {
        picker.dispatchEvent(new Event("change", { bubbles: true }));
      });
      expect(decode).toHaveBeenCalledOnce();
      expect(field.value).toBe("a".repeat(32));
      expect(submit().disabled).toBe(true);
      if (reason === "close") await close();
      if (reason === "rescan")
        await act(async () =>
          dialog()!
            .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
            .click(),
        );
      if (reason === "hide")
        await act(async () => {
          hidden.mockReturnValue(true);
          document.dispatchEvent(new Event("visibilitychange"));
        });
      if (reason === "deadline") {
        const history = dialog()!.querySelector<HTMLInputElement>(
          "#enrollment-history",
        )!;
        history.focus();
        await act(async () => vi.advanceTimersByTimeAsync(5000));
        expect(document.activeElement).toBe(history);
        expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
          "timed out",
        );
      }
      expect(terminate).toHaveBeenCalledOnce();
      expect(decode.mock.calls[0][1].aborted).toBe(true);
      await act(async () => deliver("b".repeat(32)));
      if (reason === "rescan")
        expect(
          dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
        ).toBe("");
      if (reason === "deadline" || reason === "hide") {
        expect(field.value).toBe("a".repeat(32));
        expect(submit().disabled).toBe(true);
      }
      if (reason === "hide") {
        hidden.mockReturnValue(false);
        await act(async () => {
          document.dispatchEvent(new Event("visibilitychange"));
        });
        expect(dialog()!.textContent).toContain("Reading the QR image stopped");
      }
      expect(native.completeDeviceEnrollment).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
      hidden.mockRestore();
      decode.mockRestore();
    }
  },
);

it("rejects browser links, oversized inputs and oversized PNG dimensions before bitmap allocation", async () => {
  expect(
    pairing.pairingCode("https://example.invalid/#link=" + "a".repeat(32)),
  ).toBeNull();
  const oversized = {
    size: 4 * 1024 * 1024 + 1,
    type: "image/png",
    arrayBuffer: vi.fn(),
  };
  const signal = new AbortController().signal;
  expect(
    await pairing.pairingPixels(oversized as unknown as File, signal),
  ).toBeUndefined();
  expect(oversized.arrayBuffer).not.toHaveBeenCalled();
  const raster = new Uint8Array([
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 16, 1,
    0, 0, 0, 128,
  ]);
  const png = {
    size: raster.length,
    type: "image/png",
    arrayBuffer: async () => raster.buffer,
  };
  const bitmap = vi.fn();
  vi.stubGlobal("createImageBitmap", bitmap);
  expect(await pairing.pairingPixels(png as File, signal)).toBeUndefined();
  expect(bitmap).not.toHaveBeenCalled();
});

it.each([false, true])(
  "keeps history=%s across failed proof and rescan, and never renders the native diagnostic",
  async (enabled) => {
    native.completeDeviceEnrollment.mockRejectedValueOnce({
      kind: "link-timeout",
      message: "secret 0123456789abcdef0123456789abcdef data:image/png",
    });
    await open();
    await prepare();
    if (enabled)
      await act(async () =>
        dialog()!
          .querySelector<HTMLInputElement>("#enrollment-history")!
          .click(),
      );
    await act(async () => submit().click());
    expect(
      dialog()!.querySelector("#enrollment-feedback details")?.textContent,
    ).toContain("link-timeout");
    expect(dialog()!.textContent).not.toMatch(/secret|01234567|data:image/);
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
        .click(),
    );
    await prepare();
    await act(async () => submit().click());
    expect(
      native.completeDeviceEnrollment.mock.calls.map((args) => args[3]),
    ).toEqual([enabled, enabled]);
  },
);

it("explains both an unreadable image and the retained incomplete code", async () => {
  await open();
  await prepare();
  await input("#enrollment-code", "ab12");
  const picker =
    dialog()!.querySelector<HTMLInputElement>('input[type="file"]')!;
  Object.defineProperty(picker, "files", {
    value: [new File(["invalid"], "code.txt", { type: "text/plain" })],
  });
  await act(async () => {
    picker.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
  ).toBe("ab12");
  const message = dialog()!.querySelector("[role=alert]")?.textContent;
  expect(message).toContain("PNG or JPEG");
  expect(message).toContain("32 characters");
  expect(submit().disabled).toBe(true);
});

it("revokes consent but preserves the previous edit when a replacement image is unreadable or ambiguous", async () => {
  await open();
  await prepare();
  const picker =
    dialog()!.querySelector<HTMLInputElement>('input[type="file"]')!;
  const file = new File(["invalid"], "code.txt", { type: "text/plain" });
  const png = new File(["fixture"], "code.png", { type: "image/png" });
  for (const files of [[file], [png, png]]) {
    Object.defineProperty(picker, "files", {
      value: files,
      configurable: true,
    });
    await act(async () => {
      picker.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
    ).toBe("a".repeat(32));
    expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
      files.length === 1 ? "PNG or JPEG" : "just one PNG or JPEG",
    );
    expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
      "previous entry",
    );
    expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
      "One use within two minutes",
    );
    expect(submit().disabled).toBe(true);
    await act(async () =>
      dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.click(),
    );
    expect(submit().disabled).toBe(false);
  }
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-timeout",
    message: "timeout",
  });
  await act(async () => submit().click());
  expect(dialog()!.textContent).not.toContain("PNG or JPEG");
  expect(dialog()!.textContent).toContain("didn’t answer in time");
});

it.each(["probe", "transfer"])(
  "starts a fresh ticket after authorization expires during %s",
  async (stage) => {
    await open();
    await prepare();
    const scan = () =>
      act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
          .click(),
      );
    await input("#enrollment-targets", "192.0.2.4:47474");
    await act(async () =>
      dialog()!.querySelector<HTMLInputElement>("#enrollment-history")!.click(),
    );
    const expired = { kind: "authorization", message: "private" };
    if (stage === "probe") {
      native.probeDeviceEnrollment.mockRejectedValueOnce(expired);
      await scan();
    } else {
      native.completeDeviceEnrollment.mockRejectedValueOnce(expired);
      await act(async () => submit().click());
    }
    expect(
      dialog()!.querySelector("#enrollment-feedback")!.textContent,
    ).toContain("Find devices");
    expect(document.activeElement).toBe(
      dialog()!.querySelector("[data-testid=enrollment-scan]"),
    );
    native.beginDeviceEnrollment.mockResolvedValueOnce({ id: "replacement" });
    await scan();
    expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith(
      "replacement",
      ["192.0.2.4:47474"],
    );
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
    ).toBe("");
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.checked,
    ).toBe(false);
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-history")!
        .disabled,
    ).toBe(true);
    expect(submit().disabled).toBe(true);
    await prepare();
    expect(
      dialog()!.querySelector<HTMLInputElement>("#enrollment-history")!.checked,
    ).toBe(true);
  },
);

it.each(["invalid-input", "authorization"])(
  "preserves focus on Cancel after a delayed %s search error",
  async (kind) => {
    await open();
    let reject!: (reason: unknown) => void;
    native.probeDeviceEnrollment.mockReturnValueOnce(
      new Promise((_, fail) => {
        reject = fail;
      }),
    );
    const scan = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=enrollment-scan]",
    )!;
    scan.focus();
    await act(async () => scan.click());
    const cancel = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=enrollment-cancel]",
    )!;
    cancel.focus();
    await act(async () => reject({ kind, message: "private" }));
    expect(document.activeElement).toBe(cancel);
    expect(dialog()!.querySelector("#enrollment-feedback")).not.toBeNull();
  },
);

it("keeps the entered addresses and explains the probe limit after an oversized search", async () => {
  await open();
  await prepare();
  const addresses = Array(65).fill("192.0.2.5:47474").join(",");
  await input("#enrollment-targets", addresses);
  native.probeDeviceEnrollment.mockRejectedValueOnce({
    kind: "invalid-input",
    message: "private diagnostic",
  });
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=enrollment-scan]")!
      .click(),
  );
  expect(
    dialog()!.querySelector("#enrollment-feedback")?.textContent,
  ).toContain("64");
  expect(document.activeElement?.id).toBe("enrollment-targets");
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-targets")!.value,
  ).toBe(addresses);
  expect(
    dialog()!.querySelector<HTMLInputElement>("#enrollment-code")!.value,
  ).toBe("");
  expect(submit().disabled).toBe(true);
});

it.each(["authorization", "offline"])(
  "keeps Cancel focused when initial discovery fails with %s",
  async (kind) => {
    let reject!: (reason: unknown) => void;
    native.probeDeviceEnrollment.mockReturnValueOnce(
      new Promise((_, fail) => {
        reject = fail;
      }),
    );
    await open();
    const cancel = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=enrollment-cancel]",
    )!;
    cancel.focus();
    await act(async () => reject({ kind }));
    expect(document.activeElement).toBe(cancel);
    expect(dialog()!.querySelector("#enrollment-feedback")).not.toBeNull();
  },
);

it.each([true, false])(
  "only releases a stalled transfer on native confirmation (stopped=%s)",
  async (stopped) => {
    let finish!: (value: unknown) => void;
    native.completeDeviceEnrollment.mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    );
    let confirmStop!: (value: boolean) => void;
    native.cancelDeviceEnrollment.mockReturnValueOnce(
      new Promise<boolean>((resolve) => {
        confirmStop = resolve;
      }),
    );
    const signIn = vi.fn();
    await open(signIn);
    await prepare();
    vi.useFakeTimers();
    try {
      await act(async () => submit().click());
      await act(async () => vi.advanceTimersByTimeAsync(30000));
      expect(native.cancelDeviceEnrollment).not.toHaveBeenCalled();
      const action = [...dialog()!.querySelectorAll("button")].find(
        (b) => b.textContent === "Stop setup here",
      )!;
      await act(async () => action.click());
      expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
        "attempt",
      );
      expect(action.disabled).toBe(true);
      expect(submit().disabled).toBe(true);
      expect(dialog()!.textContent).toContain(
        "Checking whether setup can stop",
      );
      expect(dialog()!.textContent).not.toContain("Saving or sign-in");
      expect(useAuth.getState().loading).toBe(true);
      expect(signIn).not.toHaveBeenCalled();
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      expect(dialog()!.textContent).toContain("Saving or sign-in");
      expect(submit().disabled).toBe(true);
      expect(dialog()!.textContent).not.toContain("Stop setup here");
      expect(useAuth.getState().loading).toBe(true);
      expect(signIn).not.toHaveBeenCalled();
      await act(async () => confirmStop(stopped));
      expect(signIn).toHaveBeenCalledTimes(stopped ? 1 : 0);
      expect(useAuth.getState().loading).toBe(!stopped);
      if (stopped) expect(dialog()).toBeNull();
      else {
        expect(dialog()?.textContent).toContain("Saving or sign-in");
        expect(submit().disabled).toBe(true);
      }
      await act(async () =>
        finish({ success: true, user: { id: "enrolled", username: "login" } }),
      );
      expect(useAuth.getState().user?.id).toBe(
        stopped ? undefined : "enrolled",
      );
      expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
      expect(native.cancelDeviceEnrollment).toHaveBeenCalledOnce();
    } finally {
      vi.useRealTimers();
    }
  },
);

it("begins a fresh ticket after failure while cancellation of the first transfer is unresolved", async () => {
  let rejectFirst!: (reason: unknown) => void;
  let finishRetry!: (value: unknown) => void;
  let finishStop!: (value: boolean) => void;
  native.completeDeviceEnrollment
    .mockReturnValueOnce(
      new Promise((_, reject) => {
        rejectFirst = reject;
      }),
    )
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finishRetry = resolve;
      }),
    );
  native.cancelDeviceEnrollment.mockReturnValueOnce(
    new Promise((resolve) => {
      finishStop = resolve;
    }),
  );
  await open();
  await prepare();
  vi.useFakeTimers();
  await act(async () => submit().click());
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === "Stop setup here")!
      .click(),
  );
  await act(async () =>
    rejectFirst({ kind: "link-connection", message: "network" }),
  );
  expect(submit().disabled).toBe(true);
  expect(dialog()!.textContent).not.toContain("Kept nickname");
  native.beginDeviceEnrollment.mockResolvedValueOnce({ id: "fresh" });
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="enrollment-scan"]')!
      .click(),
  );
  expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith("fresh", []);
  expect(submit().disabled).toBe(true);
  await prepare();
  await act(async () => submit().click());
  expect(native.completeDeviceEnrollment).toHaveBeenLastCalledWith(
    "fresh",
    source.id,
    "a".repeat(32),
    false,
  );
  await act(async () => finishStop(true));
  expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "attempt",
  );
  expect(useAuth.getState().loading).toBe(true);
  await act(async () =>
    finishRetry({ success: true, user: { id: "retried", username: "login" } }),
  );
  expect(useAuth.getState().user?.id).toBe("retried");
});

it("restores Find devices after an empty rescan without stealing focus", async () => {
  await open();
  native.probeDeviceEnrollment.mockResolvedValueOnce([]);
  const find = dialog()!.querySelector<HTMLButtonElement>(
    '[data-testid="enrollment-scan"]',
  )!;
  find.focus();
  await act(async () => find.click());
  expect(document.activeElement).toBe(find);
});

it.each([true, false])(
  "bounds a recheck to the stalled ticket and accepts either proof of withdrawal (first=%s)",
  async (first) => {
    let release!: (answer: boolean) => void;
    let recheck!: (answer: boolean) => void;
    native.completeDeviceEnrollment.mockReturnValueOnce(new Promise(() => {}));
    native.cancelDeviceEnrollment
      .mockReturnValueOnce(
        new Promise((resolve) => {
          release = resolve;
        }),
      )
      .mockReturnValueOnce(
        new Promise((resolve) => {
          recheck = resolve;
        }),
      );
    const signIn = vi.fn();
    await open(signIn);
    await prepare();
    vi.useFakeTimers();
    await act(async () => submit().click());
    await act(async () => vi.advanceTimersByTimeAsync(30_000));
    const action = (label: string) =>
      [...dialog()!.querySelectorAll("button")].find(
        (b) => b.textContent === label,
      );
    await act(async () => action("Stop setup here")!.click());
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    const check = action("Check stop request again")!;
    check.focus();
    expect(document.activeElement).toBe(check);
    await act(async () => {
      check.click();
      check.click();
    });
    expect(native.cancelDeviceEnrollment.mock.calls).toEqual([
      ["attempt"],
      ["attempt"],
    ]);
    await act(async () => vi.advanceTimersByTimeAsync(10_000));
    expect(action("Check stop request again")).toBeUndefined();
    const recovery = [...dialog()!.querySelectorAll("summary")].find((el) =>
      el.textContent?.includes("How to recover sign-in"),
    )!;
    recovery.focus();
    expect(document.activeElement).toBe(recovery);
    await act(async () => recovery.click());
    expect(recovery.closest("details")?.open).toBe(true);
    expect(recovery.closest("details")?.textContent).toContain(
      "Quit Mesh Talk",
    );
    expect(recovery.closest("details")?.textContent).toContain(
      "Devices and Sync & security on both computers",
    );
    expect(native.cancelDeviceEnrollment).toHaveBeenCalledTimes(2);
    expect(submit().disabled).toBe(true);
    expect(signIn).not.toHaveBeenCalled();
    await act(async () => (first ? recheck(false) : release(false)));
    expect(submit().disabled).toBe(true);
    await act(async () => (first ? release(true) : recheck(true)));
    expect(signIn).toHaveBeenCalledOnce();
    expect(dialog()).toBeNull();
    expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
  },
);

it.each(["link-sign-in-required", "link-login-conflict"])(
  "focuses the terminal sign-in action after %s beats a pending stop",
  async (kind) => {
    let fail!: (reason: unknown) => void;
    let stop!: (value: boolean) => void;
    native.completeDeviceEnrollment.mockReturnValueOnce(
      new Promise((_, reject) => {
        fail = reject;
      }),
    );
    native.cancelDeviceEnrollment.mockReturnValueOnce(
      new Promise((resolve) => {
        stop = resolve;
      }),
    );
    await open();
    await prepare();
    vi.useFakeTimers();
    await act(async () => submit().click());
    await act(async () => vi.advanceTimersByTimeAsync(30000));
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === "Stop setup here")!
        .click(),
    );
    await act(async () => fail({ kind, message: "internal" }));
    expect(document.activeElement?.textContent).toBe("Back to sign-in");
    await act(async () => stop(false));
    expect(document.activeElement?.textContent).toBe("Back to sign-in");
    expect(submit()).toBeNull();
  },
);

it("verifies a returning account without resending the invitation or asking for a password", async () => {
  native.probeDeviceEnrollment.mockResolvedValueOnce([
    { ...source, local_login: { name: "local-alias" } },
  ]);
  native.completeDeviceEnrollment
    .mockRejectedValueOnce({
      kind: "link-verification-required",
      message: "TOTP_REQUIRED",
    })
    .mockRejectedValueOnce({
      kind: "link-verification-invalid",
      message: "TOTP_INVALID",
    });
  await open();
  await prepare();
  await act(async () => submit().click());
  expect(document.activeElement?.id).toBe("enrollment-proof");
  expect(
    dialog()!.querySelector('#enrollment-code,input[type="password"]'),
  ).toBeNull();
  await input("#enrollment-proof", "wrong");
  await act(async () => submit().click());
  expect(dialog()!.textContent).toContain("Invalid or already used code");
  expect(useAuth.getState().user).toBeNull();
  await input("#enrollment-proof", "recovery");
  await act(async () => submit().click());
  expect(native.completeDeviceEnrollment.mock.calls).toEqual([
    ["attempt", source.id, "a".repeat(32), false],
    ["attempt", source.id, "", false, "wrong"],
    ["attempt", source.id, "", false, "recovery"],
  ]);
  expect(native.probeDeviceEnrollment).toHaveBeenCalledOnce();
  expect(useAuth.getState().user?.username).toBe("kept-login");
});

it.each(["expired", "cancel", "held", "internal", "return-expired"])(
  "keeps a published account after verification is %s",
  async (outcome) => {
    if (outcome === "return-expired")
      native.probeDeviceEnrollment.mockResolvedValueOnce([
        { ...source, local_login: { name: "local-alias" } },
      ]);
    const onSignIn = vi.fn();
    native.completeDeviceEnrollment.mockRejectedValueOnce({
      kind: "link-verification-required",
      message: "TOTP_REQUIRED",
    });
    await open(onSignIn);
    await prepare();
    await act(async () => submit().click());
    expect(dialog()!.textContent).toContain(
      "two minutes and up to five attempts",
    );
    if (outcome === "cancel") await close();
    else {
      if (outcome === "held") {
        vi.useFakeTimers();
        native.completeDeviceEnrollment.mockReturnValueOnce(
          new Promise(() => {}),
        );
      } else
        native.completeDeviceEnrollment.mockRejectedValueOnce({
          kind: outcome === "internal" ? "internal" : "authorization",
          message: "expired",
        });
      await input("#enrollment-proof", "wrong");
      await act(async () => submit().click());
      if (outcome === "held") {
        await act(async () => vi.advanceTimersByTimeAsync(30_000));
        const help = dialog()!.querySelector("summary")!;
        help.focus();
        expect(document.activeElement).toBe(help);
        expect(help.textContent).toContain("How to recover sign-in");
        expect(submit().disabled).toBe(true);
        expect(useAuth.getState().user).toBeNull();
        return;
      }
    }
    expect(dialog()!.textContent).toContain("Account saved");
    expect(dialog()!.querySelector("#enrollment-code")).toBeNull();
    expect(document.activeElement?.textContent).toContain("Back to sign-in");
    await act(async () =>
      (document.activeElement as HTMLButtonElement).click(),
    );
    expect(onSignIn).toHaveBeenCalledOnce();
    expect(native.probeDeviceEnrollment).toHaveBeenCalledOnce();
    expect(
      native.completeDeviceEnrollment.mock.calls.filter((c) => c[2]),
    ).toHaveLength(1);
  },
);
it("keeps the successful session while flagging an interrupted source receipt", async () => {
  native.completeDeviceEnrollment.mockResolvedValueOnce({
    success: true,
    user: { id: "local", username: "shared", display_name: "Shared" },
    registration_unconfirmed: true,
  });
  await open();
  await prepare();
  await act(async () => submit().click());
  expect(useAuth.getState().user?.id).toBe("local");
  expect(useAuth.getState().registrationUnconfirmed).toBe(true);
  expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
  useAuth.getState().dismissProtection();
  expect(useAuth.getState().registrationUnconfirmed).toBe(false);
});

it("ignores a previous factor cancellation after a new ticket opens", async () => {
  let reject!: (cause: Error) => void;
  native.cancelDeviceEnrollment.mockReturnValueOnce(
    new Promise((_, fail) => {
      reject = fail;
    }),
  );
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-verification-required",
    message: "TOTP_REQUIRED",
  });
  await open();
  await prepare();
  await act(async () => submit().click());
  await close();
  await act(async () => (document.activeElement as HTMLButtonElement).click());
  native.beginDeviceEnrollment.mockResolvedValueOnce({ id: "new" });
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="login-link-device"]')!
      .click(),
  );
  await prepare();
  await act(async () => reject(Error("old stop")));
  expect(dialog()!.querySelector("[role=alert]")).toBeNull();
  expect(submit().disabled).toBe(false);
  expect(native.cancelDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
    "attempt",
  );
});

it.each(["stop-first", "factor-first", "two-pending"])(
  "retires verification after Stop setup here (%s)",
  async (order) => {
    let fail!: (value: unknown) => void;
    let release!: (value: boolean) => void;
    let second!: (value: boolean) => void;
    native.completeDeviceEnrollment.mockReturnValueOnce(
      new Promise((_, reject) => {
        fail = reject;
      }),
    );
    native.cancelDeviceEnrollment.mockReturnValueOnce(
      new Promise<boolean>((resolve) => {
        release = resolve;
      }),
    );
    if (order === "two-pending")
      native.cancelDeviceEnrollment.mockReturnValueOnce(
        new Promise<boolean>((resolve) => {
          second = resolve;
        }),
      );
    await open();
    await prepare();
    vi.useFakeTimers();
    await act(async () => submit().click());
    await act(async () => vi.advanceTimersByTimeAsync(30_000));
    const click = (text: string) =>
      act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === text)!
          .click(),
      );
    await click("Stop setup here");
    if (order === "stop-first") await act(async () => release(false));
    if (order === "two-pending") {
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      await click("Check stop request again");
    }
    await act(async () =>
      fail({ kind: "link-verification-required", message: "TOTP_REQUIRED" }),
    );
    expect(
      dialog()!.querySelector("#enrollment-proof,#enrollment-code"),
    ).toBeNull();
    expect(dialog()!.textContent).toContain("Account saved");
    if (order === "two-pending") {
      expect(native.cancelDeviceEnrollment).toHaveBeenCalledTimes(2);
      await act(async () => second(false));
    }
    if (order !== "stop-first") await act(async () => release(false));
    expect(native.cancelDeviceEnrollment.mock.calls).toEqual(
      Array(order === "two-pending" ? 3 : 2).fill(["attempt"]),
    );
    expect(document.activeElement?.textContent).toBe("Back to sign-in");
    expect(
      dialog()!.querySelector("#enrollment-proof,#enrollment-code"),
    ).toBeNull();
    expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
    expect(useAuth.getState().user).toBeNull();
  },
);
it("announces a rejected factor cancellation on the saved account screen", async () => {
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-verification-required",
    message: "TOTP_REQUIRED",
  });
  native.cancelDeviceEnrollment.mockRejectedValueOnce(Error("sensitive"));
  await open();
  await prepare();
  await act(async () => submit().click());
  await close();
  expect(dialog()!.querySelector("[role=alert]")?.textContent).toContain(
    "expire",
  );
  expect(dialog()!.textContent).not.toContain("sensitive");
  expect(document.activeElement?.textContent).toBe("Back to sign-in");
  expect(
    dialog()!.querySelector("#enrollment-proof,#enrollment-code"),
  ).toBeNull();
});

it.each(["direct", "rescan", "returning"])(
  "never carries history consent into a different account (%s)",
  async (path) => {
    const other = {
      ...source,
      id: "other",
      account_id: "other-account",
      device_id: "other-device",
    };
    native.probeDeviceEnrollment.mockResolvedValueOnce([source, other]);
    await open();
    const history = () =>
      dialog()!.querySelector<HTMLInputElement>("#enrollment-history");
    expect(history()!.disabled).toBe(true);
    await prepare();
    await act(async () => history()!.click());
    expect(history()!.checked).toBe(true);
    const choose = async (id: string) =>
      act(async () => {
        const field =
          dialog()!.querySelector<HTMLSelectElement>("#enrollment-source")!;
        field.value = id;
        field.dispatchEvent(new Event("change", { bubbles: true }));
      });
    const scan = () =>
      act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>('[data-testid="enrollment-scan"]')!
          .click(),
      );
    if (path === "direct") {
      await choose(other.id);
      expect(history()!.checked).toBe(false);
      await choose(source.id);
      expect(history()!.checked).toBe(false);
      await choose(other.id);
    } else if (path === "rescan") {
      // Reuse the opaque selection ID and nickname for a different signed account.
      native.probeDeviceEnrollment.mockResolvedValueOnce([
        { ...other, id: source.id },
      ]);
      await scan();
      expect(history()!.disabled).toBe(true);
      await choose(source.id);
    } else {
      native.probeDeviceEnrollment.mockResolvedValueOnce([
        { ...other, local_login: { name: "local" } },
      ]);
      await scan();
      expect(history()).toBeNull();
      await scan();
      await choose(source.id);
    }
    expect(history()!.checked).toBe(false);
    expect(submit().disabled).toBe(true);
    await input("#enrollment-code", "b".repeat(32));
    await act(async () =>
      dialog()!.querySelector<HTMLInputElement>("#enrollment-consent")!.click(),
    );
    await act(async () => submit().click());
    expect(native.completeDeviceEnrollment).toHaveBeenCalledExactlyOnceWith(
      "attempt",
      path === "direct" ? other.id : source.id,
      "b".repeat(32),
      false,
    );
  },
);

it("retires a spent authorization if the local login changed and focuses manual sign-in", async () => {
  const username = document.createElement("input");
  username.id = "username";
  document.body.append(username);
  const signIn = vi.fn();
  native.probeDeviceEnrollment.mockResolvedValueOnce([
    { ...source, local_login: { name: "local" } },
  ]);
  native.completeDeviceEnrollment.mockRejectedValueOnce({
    kind: "link-login-changed",
    message: "stale",
  });
  try {
    await open(signIn);
    await prepare();
    await act(async () => submit().click());
    expect(dialog()?.textContent).toContain(
      "couldn’t unlock the local account",
    );
    expect(dialog()?.querySelector("#enrollment-code")).toBeNull();
    expect(document.activeElement?.textContent).toBe("Back to sign-in");
    await act(async () =>
      (document.activeElement as HTMLButtonElement).click(),
    );
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
    expect(signIn).toHaveBeenCalledExactlyOnceWith(undefined);
    expect(document.activeElement).toBe(username);
    expect(native.completeDeviceEnrollment).toHaveBeenCalledOnce();
    expect(native.cancelDeviceEnrollment).not.toHaveBeenCalled();
  } finally {
    username.remove();
  }
});

it("consumes the logout handoff once and ignores both late failures after a manual scan", async () => {
  useAuth.setState({ enrollAfterLogout: true });
  await act(async () => root.render(createElement(DeviceEnrollmentDialog)));
  expect(useAuth.getState().enrollAfterLogout).toBe(false);
  const address = "192.0.2.1:47474";
  await input("#enrollment-targets", address);
  let rejectScan!: (cause: Error) => void;
  let rejectCancel!: (cause: Error) => void;
  native.probeDeviceEnrollment.mockReturnValueOnce(
    new Promise((_, reject) => {
      rejectScan = reject;
    }),
  );
  native.cancelDeviceEnrollment.mockReturnValueOnce(
    new Promise((_, reject) => {
      rejectCancel = reject;
    }),
  );
  const form = dialog()!.querySelector("#enrollment-targets")!.closest("form")!;
  const event = new Event("submit", { bubbles: true, cancelable: true });
  await act(async () => {
    form.dispatchEvent(event);
  });
  expect(event.defaultPrevented).toBe(true);
  expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith("attempt", [
    address,
  ]);
  await close();
  native.beginDeviceEnrollment.mockResolvedValueOnce({ id: "next" });
  await open();
  await act(async () => {
    rejectScan(new Error("old scan"));
    rejectCancel(new Error("old cancel"));
  });
  expect(dialog()?.querySelector('[role="alert"]')).toBeNull();
  await prepare();
  expect(submit().disabled).toBe(false);
  expect(native.probeDeviceEnrollment).toHaveBeenLastCalledWith("next", []);
});
