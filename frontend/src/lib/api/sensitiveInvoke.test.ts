import { afterEach, beforeEach, expect, it, vi } from "vitest";

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({
  invoke,
  Channel: class {
    onmessage: (authorized: boolean) => void;
    constructor(handler: () => void) {
      this.onmessage = handler;
    }
  },
}));
import {
  invokeSensitive,
  registerSensitiveVerification,
} from "./sensitiveInvoke";

import { auth } from "./auth";
import { chat } from "./chat";
import { linkedInput } from "./calls";

const required = {
  kind: "authentication-required",
  message: "Verify identity",
};
let unregister: (() => void) | undefined;
beforeEach(() => invoke.mockReset());
afterEach(() => unregister?.());

it("runs ordinary changes without requesting a password", async () => {
  const prompt = vi.fn();
  unregister = registerSensitiveVerification(prompt);
  invoke.mockResolvedValueOnce("saved");
  expect(
    await invokeSensitive("set_app_settings", {
      patch: { notifications: false },
    }),
  ).toBe("saved");
  expect(prompt).not.toHaveBeenCalled();
});

it("retries only the captured operation after backend requests fresh authentication", async () => {
  const args = { destinations: [{ kind: "channel", id: "one" }] };
  const prompt = vi.fn(async () => {
    args.destinations[0].id = "changed";
    return { password: "secret", current: () => true };
  });
  unregister = registerSensitiveVerification(prompt);
  invoke.mockRejectedValueOnce(required).mockResolvedValueOnce("accepted");
  expect(await invokeSensitive("set_local_agent_access", args)).toBe(
    "accepted",
  );
  expect(invoke).toHaveBeenLastCalledWith("set_local_agent_access", {
    destinations: [{ kind: "channel", id: "one" }],
    password: "secret",
  });
  expect(prompt).toHaveBeenCalledWith("set_local_agent_access");
});

it("cancels without issuing a second native command", async () => {
  unregister = registerSensitiveVerification(async () => null);
  invoke.mockRejectedValueOnce(required);
  await expect(invokeSensitive("create_backup", {})).rejects.toMatchObject({
    kind: "authentication-canceled",
  });
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("rejects a replaced session before resubmitting a password", async () => {
  unregister = registerSensitiveVerification(async () => ({
    password: "secret",
    current: () => false,
  }));
  invoke.mockRejectedValueOnce(required);
  await expect(invokeSensitive("start_linking", {})).rejects.toMatchObject({
    kind: "authentication-canceled",
  });
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("does not retry invalid credentials or unrelated failures", async () => {
  const prompt = vi.fn(async () => ({
    password: "wrong",
    current: () => true,
  }));
  unregister = registerSensitiveVerification(prompt);
  invoke
    .mockRejectedValueOnce(required)
    .mockRejectedValueOnce({ kind: "auth", message: "Invalid password" });
  await expect(invokeSensitive("start_linking", {})).rejects.toMatchObject({
    kind: "auth",
  });
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(prompt).toHaveBeenCalledTimes(1);
  invoke.mockRejectedValueOnce({ kind: "io", message: "Failed" });
  await expect(invokeSensitive("create_backup", {})).rejects.toMatchObject({
    kind: "io",
  });
  expect(prompt).toHaveBeenCalledTimes(1);
});

it("does not transfer an old challenge to a replacement prompt host", async () => {
  let reject!: (error: unknown) => void;
  unregister = registerSensitiveVerification(vi.fn());
  invoke.mockReturnValueOnce(
    new Promise((_resolve, fail) => {
      reject = fail;
    }),
  );
  const operation = invokeSensitive("start_linking", {});
  unregister();
  const replacement = vi.fn();
  unregister = registerSensitiveVerification(replacement);
  reject(required);
  await expect(operation).rejects.toMatchObject({
    kind: "authentication-canceled",
  });
  expect(replacement).not.toHaveBeenCalled();
});

it("binds controller verification to the selected desktop and sends credentials only to local verification", async () => {
  const prompt = vi.fn(async () => ({
    password: "local-only",
    current: () => true,
  }));
  unregister = registerSensitiveVerification(prompt);
  invoke.mockRejectedValueOnce(required).mockResolvedValueOnce(undefined);
  await linkedInput.verifyController("owner", "home-pc");
  expect(prompt).toHaveBeenCalledExactlyOnceWith("verify_linked_controller");
  expect(invoke.mock.calls).toEqual([
    ["verify_linked_controller", { owner: "owner", peer: "home-pc" }],
    [
      "verify_linked_controller",
      { owner: "owner", peer: "home-pc", password: "local-only" },
    ],
  ]);
});

it("preserves the host capture generation across local password verification", async () => {
  const prompt = vi.fn(async () => ({
    password: "local-only",
    current: () => true,
  }));
  unregister = registerSensitiveVerification(prompt);
  invoke.mockRejectedValueOnce(required).mockResolvedValueOnce("token");
  await expect(linkedInput.authorize("owner", "viewer", 42)).resolves.toBe(
    "token",
  );
  const args = { owner: "owner", peer: "viewer", host: true, generation: 42 };
  expect(invoke.mock.calls).toEqual([
    ["authorize_linked_input", args],
    ["authorize_linked_input", { ...args, password: "local-only" }],
  ]);
});

it("binds a new receipt channel to the verified retry without cloning the callback", async () => {
  const consumed = vi.fn();
  unregister = registerSensitiveVerification(async () => ({
    password: "secret",
    current: () => true,
  }));
  invoke.mockRejectedValueOnce(required).mockResolvedValueOnce("invitation");
  await invokeSensitive("start_linking", { syncAll: false }, consumed);
  const [initial, retry] = invoke.mock.calls.map(([, args]) => args);
  expect(initial).not.toHaveProperty("password");
  expect(retry).toMatchObject({ syncAll: false, password: "secret" });
  expect(initial.onInvitationEnd).not.toBe(retry.onInvitationEnd);
  expect(consumed).not.toHaveBeenCalled();
  retry.onInvitationEnd.onmessage(true);
  expect(consumed).toHaveBeenCalledOnce();
});

it.each([true, false])(
  "answers the verified preparation request once (ready %s)",
  async (ready) => {
    const failure = new Error("snapshot unavailable");
    const prepare = vi.fn(async () => {
      if (!ready) throw failure;
    });
    unregister = registerSensitiveVerification(async () => ({
      password: "local",
      current: () => true,
    }));
    invoke
      .mockRejectedValueOnce(required)
      .mockImplementationOnce(async (_, args) => {
        await invoke.mock.calls[0][1].onPrepare.onmessage(1);
        expect(prepare).not.toHaveBeenCalled();
        await args.onPrepare.onmessage(2);
        if (!ready) throw new Error("host refused");
        return "issued";
      })
      .mockResolvedValueOnce(true);
    const result = invokeSensitive(
      "start_linking",
      { syncAll: true },
      vi.fn(),
      prepare,
    );
    if (ready) await expect(result).resolves.toBe("issued");
    else await expect(result).rejects.toBe(failure);
    expect(prepare).toHaveBeenCalledOnce();
    expect(invoke).toHaveBeenCalledTimes(3);
    expect(invoke).toHaveBeenLastCalledWith("finish_linking_preparation", {
      request: 2,
      ready,
    });
  },
);

it("keeps enrollment reminders scoped to the login and preserves withdrawal results", async () => {
  invoke
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(undefined);
  await expect(auth.enrollmentRegistrationNotice("owner", false)).resolves.toBe(
    true,
  );
  await expect(chat.stopLinking()).resolves.toBe(false);
  await expect(chat.stopLinking()).resolves.toBeUndefined();
  expect(invoke.mock.calls).toEqual([
    ["enrollment_registration_notice", { owner: "owner", dismiss: false }],
    ["stop_linking"],
    ["stop_linking"],
  ]);
});

it("propagates a lost preparation acknowledgement to the issuer", async () => {
  const failure = new Error("acknowledgement failed");
  invoke
    .mockImplementationOnce(async (_, args) => {
      await args.onPrepare.onmessage(1);
      throw new Error("host closed");
    })
    .mockRejectedValueOnce(failure);
  await expect(chat.startLinking(true, vi.fn(), async () => {})).rejects.toBe(
    failure,
  );
  expect(invoke).toHaveBeenLastCalledWith("finish_linking_preparation", {
    request: 1,
    ready: true,
  });
});

it("never acknowledges a snapshot that finished after its pairing request closed", async () => {
  let release!: () => void;
  const snapshot = new Promise<void>((resolve) => {
    release = resolve;
  });
  let pending!: Promise<void>;
  invoke.mockImplementationOnce(async (_, args) => {
    pending = args.onPrepare.onmessage(2);
    throw new Error("retired");
  });
  await expect(
    chat.startLinking(true, vi.fn(), () => snapshot),
  ).rejects.toThrow("retired");
  release();
  await pending;
  expect(invoke).toHaveBeenCalledOnce();
});
