// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import i18n from "@/lib/i18n";
const m = vi.hoisted(() => ({
  status: vi.fn(),
  saveRecovery: vi.fn(),
  begin: vi.fn(),
  confirm: vi.fn(),
  disable: vi.fn(),
  cancel: vi.fn(),
  retry: vi.fn(),
  current: true,
  owner: "alice" as string | null,
}));
vi.mock("@/lib/api/accountTotp", () => ({ accountTotp: m }));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({ owner: m.owner, current: () => m.current }),
}));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (s: unknown) => unknown) =>
    select({ user: { id: "alice" }, generation: 1 }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: unknown) => unknown) =>
    select({ runEpoch: 1, identityEpoch: 1 }),
}));
import { AccountTotpSettings } from "./AccountTotpSettings";
let host: HTMLDivElement, root: Root;
async function click(text: string) {
  await act(async () => {
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === text)!
      .click();
  });
}
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.clearAllMocks();
  m.current = true;
  m.owner = "alice";
  await i18n.changeLanguage("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});
async function mount() {
  await act(async () => root.render(createElement(AccountTotpSettings)));
}
it("does not present unknown status as off or allow enrollment", async () => {
  m.status.mockReturnValue(new Promise(() => {}));
  await mount();
  expect(host.textContent).not.toContain("Set up");
  expect(host.textContent).not.toContain("Enabled locally");
});
it("shows real disabled status, local QR and recovery acknowledgement, and clears on cancel", async () => {
  m.status.mockResolvedValue({
    enabled: false,
    generation: 0,
    recovery_remaining: 0,
  });
  const recoveryCodes = Array.from({ length: 10 }, (_, i) =>
    i.toString(16).padStart(64, "0"),
  );
  m.begin.mockResolvedValue({
    manual_seed: "SECRET",
    otpauth_uri: "otpauth://totp/test?secret=SECRET",
    recovery_codes: recoveryCodes,
  });
  await mount();
  await click("Set up");
  expect(host.querySelector('svg[width="160"]')).not.toBeNull();
  expect(host.textContent).not.toContain(recoveryCodes[0]);
  await click("Continue");
  expect(
    Array.from(host.querySelectorAll("ul li"), (row) => row.textContent),
  ).toEqual(recoveryCodes);
  await click("Back");
  expect(host.textContent).not.toContain(recoveryCodes[0]);
  await click("Continue");
  m.saveRecovery.mockRejectedValueOnce(new Error("private failure"));
  await click("Download codes (.txt)");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).not.toContain("private failure");
  m.saveRecovery.mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  await click("Download codes (.txt)");
  expect(host.textContent).not.toContain("Recovery codes saved.");
  await click("Download codes (.txt)");
  expect(m.saveRecovery).toHaveBeenCalledWith("alice");
  expect(host.textContent).toContain("Recovery codes saved.");
  await click("Cancel");
  expect(host.textContent).not.toContain("SECRET");
  expect(m.cancel).toHaveBeenCalledWith("alice");
});
it("discards a stale owner completion", async () => {
  let resolve!: (value: unknown) => void;
  m.status.mockReturnValue(
    new Promise((r) => {
      resolve = r;
    }),
  );
  await mount();
  m.current = false;
  await act(async () => resolve({ enabled: true }));
  expect(host.textContent).not.toContain("Enabled locally");
});
it("keeps status failure unknown and offers retry", async () => {
  m.status.mockRejectedValue(new Error("private details"));
  await mount();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.textContent).not.toContain("private details");
  expect(host.textContent).not.toContain("Set up");
});

async function prepareConfirmation() {
  m.status.mockResolvedValue({
    enabled: false,
    generation: 0,
    recovery_remaining: 0,
  });
  m.begin.mockResolvedValue({
    manual_seed: "SECRET",
    otpauth_uri: "otpauth://totp/test?secret=SECRET",
    recovery_codes: ["RECOVERY"],
  });
  await mount();
  await click("Set up");
  await click("Continue");
  await click("I have saved my recovery codes.");
  await enterCode("123456");
}

async function enterCode(code: string) {
  await act(async () => {
    const input = host.querySelector("input")!;
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, code);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("retains enrollment after an invalid confirmation for retry", async () => {
  m.confirm.mockRejectedValue({
    kind: "invalid-enrollment-code",
    message: "Invalid code",
  });
  await prepareConfirmation();
  await click("Confirm enrollment");
  expect(m.confirm).toHaveBeenCalledWith("alice", "123456");
  expect(host.textContent).not.toContain("SECRET");
  expect(host.textContent).toContain("Confirm enrollment");
  expect(host.textContent).toContain("Incorrect verification code");
  await enterCode("654321");
  expect(host.querySelector('[role="alert"]')).toBeNull();
});
it("reports local enable separately from pending sync and explicitly retries publication", async () => {
  m.confirm.mockImplementation(async () => {
    m.status.mockResolvedValue({
      enabled: true,
      generation: 1,
      recovery_remaining: 8,
    });
    return { sync_pending: true };
  });
  m.retry.mockResolvedValue({ sync_pending: false });
  await prepareConfirmation();
  await click("Confirm enrollment");
  expect(host.textContent).toContain("Enabled locally");
  expect(host.textContent).toContain("synchronization is pending");
  expect(host.textContent).not.toContain("SECRET");
  await click("Retry");
  expect(m.retry).toHaveBeenCalledWith("alice");
  expect(host.textContent).not.toContain("synchronization is pending");
});

it("disables only with a supplied factor and reads the resulting policy", async () => {
  m.status.mockResolvedValue({
    enabled: true,
    generation: 1,
    recovery_remaining: 8,
  });
  m.disable.mockImplementation(async () => {
    m.status.mockResolvedValue({
      enabled: false,
      generation: 2,
      recovery_remaining: 0,
    });
    return { sync_pending: false };
  });
  await mount();
  expect(host.querySelector("input")).toBeNull();
  await click("Disable");
  expect(
    Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === "Disable",
    )!.disabled,
  ).toBe(true);
  await enterCode("RECOVERY");
  await click("Disable");
  expect(m.disable).toHaveBeenCalledWith("alice", "RECOVERY");
  expect(host.textContent).toContain("Set up");
});

it("does not export without a current owner or report stale picker failures", async () => {
  await prepareConfirmation();
  await click("Back");
  m.owner = null;
  await click("Download codes (.txt)");
  expect(m.saveRecovery).not.toHaveBeenCalled();
  m.owner = "alice";
  let reject!: (reason: Error) => void;
  m.saveRecovery.mockReturnValueOnce(
    new Promise((_, fail) => {
      reject = fail;
    }),
  );
  await click("Download codes (.txt)");
  expect(m.saveRecovery).toHaveBeenCalledOnce();
  m.current = false;
  await act(async () => reject(new Error("retired save")));
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.textContent).not.toContain("Recovery codes saved.");
});

it("retries password verification and enters setup after a rejected password", async () => {
  m.status.mockResolvedValue({ enabled: false });
  m.begin
    .mockRejectedValueOnce({ kind: "auth", message: "Invalid password" })
    .mockResolvedValueOnce({
      manual_seed: "TEST",
      otpauth_uri: "otpauth://totp/test?secret=TEST",
      recovery_codes: [],
    });
  await mount();
  await click("Set up");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "password",
  );
  await click("Re-enter password");
  expect(m.begin).toHaveBeenCalledTimes(2);
  expect(m.status).toHaveBeenCalledTimes(1);
  expect(host.querySelector('svg[width="160"]')).not.toBeNull();
});

it("restarts an expired setup with a new enrollment", async () => {
  m.confirm.mockRejectedValueOnce({
    kind: "enrollment-expired",
    message: "Enrollment expired",
  });
  await prepareConfirmation();
  await click("Confirm enrollment");
  expect(host.textContent).toContain("Setup expired");
  expect(host.textContent).not.toContain("Confirm enrollment");
  await click("Set up");
  expect(host.querySelector('svg[width="160"]')).not.toBeNull();
});

it("closes pending setup when a linked device enables the account policy", async () => {
  await prepareConfirmation();
  m.status.mockResolvedValue({
    enabled: true,
    generation: 1,
    recovery_remaining: 10,
  });
  await act(async () =>
    notifySyncInvalidation({ kind: "account_profile", owner: "alice" }),
  );
  expect(host.textContent).toContain("Use the same authenticator");
  expect(host.querySelector("input")).toBeNull();
  expect(host.textContent).not.toContain("Set up");
});

it("refreshes a stale disabled view when native setup finds an existing enrollment", async () => {
  m.status
    .mockResolvedValueOnce({ enabled: false, generation: 0 })
    .mockResolvedValueOnce({ enabled: true, generation: 1 });
  m.begin.mockRejectedValueOnce({
    kind: "totp-already-enabled",
    message: "Account two-factor authentication already enabled",
  });
  await mount();
  await click("Set up");
  expect(host.textContent).toContain("Use the same authenticator");
  expect(host.querySelector("details")).toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it("shows the observed disabled policy after an unsuccessful disable response", async () => {
  m.status
    .mockResolvedValueOnce({ enabled: true })
    .mockResolvedValueOnce({ enabled: false });
  m.disable.mockRejectedValueOnce({
    kind: "auth",
    message: "Invalid password",
  });
  await mount();
  await click("Disable");
  await enterCode("RECOVERY");
  await click("Disable");
  expect(host.textContent).toContain("Not enabled");
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.querySelector("input")).toBeNull();
});

it.each([
  ["authorization", "Your session changed"],
  ["service", "Could not start authenticator setup"],
  ["authentication-canceled", null],
])("explains setup rejection %s", async (kind, message) => {
  m.status.mockResolvedValue({ enabled: false });
  m.begin.mockRejectedValueOnce({ kind, message: "native error" });
  await mount();
  await click("Set up");
  const alert = host.querySelector('[role="alert"]');
  if (message) expect(alert?.textContent).toContain(message);
  else expect(alert).toBeNull();
  expect(host.querySelector("details")).toBeNull();
});

it("recovers the disable form when the operation and status read both fail", async () => {
  m.status
    .mockResolvedValue({ enabled: true })
    .mockResolvedValueOnce({ enabled: true })
    .mockRejectedValueOnce(new Error("unavailable"));
  m.disable.mockRejectedValueOnce(new Error("request failed"));
  await mount();
  await click("Disable");
  await enterCode("PROOF");
  await click("Disable");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Could not read",
  );
  expect(host.querySelector("input")).toBeNull();
  await click("Retry");
  await click("Disable");
  expect(host.querySelector("input")?.value).toBe("");
});

it("allows cancellation after a failed disable with the account still enabled", async () => {
  m.status.mockResolvedValue({ enabled: true });
  m.disable.mockRejectedValueOnce(new Error("failed"));
  await mount();
  await click("Disable");
  await enterCode("INVALID");
  await click("Disable");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Unable to complete",
  );
  await click("Cancel");
  expect(host.querySelector("input")).toBeNull();
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.textContent).toContain("Enabled locally");
});

it("clears expired enrollment when saving recovery codes", async () => {
  await prepareConfirmation();
  await click("Back");
  m.saveRecovery.mockRejectedValueOnce({
    kind: "enrollment-expired",
    message: "expired",
  });
  await click("Download codes (.txt)");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Setup expired",
  );
  expect(host.textContent).not.toContain("RECOVERY");
  await click("Set up");
  expect(host.querySelector("details")).not.toBeNull();
});

it.each([true, false])(
  "discards a retired disable status read (success=%s)",
  async (success) => {
    m.status
      .mockResolvedValueOnce({ enabled: true })
      .mockImplementationOnce(async () => {
        m.current = false;
        if (!success) throw new Error("retired read");
        return { enabled: false };
      });
    m.disable.mockRejectedValueOnce(new Error("ambiguous result"));
    await mount();
    await click("Disable");
    await enterCode("RECOVERY");
    await click("Disable");
    expect(host.textContent).toContain("Enabled locally");
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);

it("ignores account profile notifications after the runtime owner is retired", async () => {
  m.status.mockResolvedValue({ enabled: false });
  await mount();
  m.current = false;
  await act(async () =>
    notifySyncInvalidation({ kind: "account_profile", owner: "alice" }),
  );
  expect(m.status).toHaveBeenCalledTimes(1);
});

it("accepts a complete enrollment code once on Enter and ignores composition and repeat events", async () => {
  m.confirm.mockRejectedValueOnce({
    kind: "invalid-enrollment-code",
    message: "Invalid code",
  });
  await prepareConfirmation();
  const press = async (init: KeyboardEventInit) => {
    const event = new KeyboardEvent("keydown", {
      key: "Enter",
      bubbles: true,
      cancelable: true,
      ...init,
    });
    await act(async () => {
      host.querySelector("#account-totp-confirm")!.dispatchEvent(event);
    });
    return event.defaultPrevented;
  };
  expect(await press({ isComposing: true })).toBe(false);
  expect(await press({ repeat: true })).toBe(true);
  await enterCode("12");
  await press({});
  expect(m.confirm).not.toHaveBeenCalled();
  await enterCode("654321");
  expect(await press({})).toBe(true);
  expect(m.confirm).toHaveBeenCalledExactlyOnceWith("alice", "654321");
  expect(host.textContent).toContain("Incorrect verification code");
});
