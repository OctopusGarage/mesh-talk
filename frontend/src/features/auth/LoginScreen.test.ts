// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import i18n, { SUPPORTED_LANGUAGES } from "@/lib/i18n";
import { useAppBrand } from "@/lib/appIconTheme";
import { auth } from "@/lib/api/auth";
import { LoginScreen } from "./LoginScreen";

const { authState, trayListen } = vi.hoisted(() => ({
  authState: {
    savedLoginPrompt: null as null | "retry" | "code",
    tryAutoLogin: vi.fn(),
    login: vi.fn(),
    createdUsername: null as string | null,
    register: vi.fn(),
    clearError: vi.fn(),
    loading: false,
    error: null as string | null,
  },
  trayListen: {
    handlers: [] as Array<(event: { payload: string }) => void>,
    unlisten: vi.fn(),
    pending: null as Promise<() => void> | null,
  },
}));

vi.mock("@/store/auth", () => ({
  useAuth: Object.assign(() => authState, { getState: () => authState }),
}));
vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(
    (event: string, handler: (event: { payload: string }) => void) => {
      if (event === "tray-navigate") trayListen.handlers.push(handler);
      return trayListen.pending ?? Promise.resolve(trayListen.unlisten);
    },
  ),
}));
vi.mock("@/lib/api", () => ({
  settings: {
    get: vi.fn().mockResolvedValue({ stay_signed_in: true }),
    update: vi.fn().mockResolvedValue(undefined),
  },
}));
vi.mock("./RestoreBackup", () => ({
  RestoreBackup: ({
    onRestored,
    onStartFresh,
  }: {
    onRestored: (user: string) => void;
    onStartFresh: () => void;
  }) =>
    createElement(
      "div",
      null,
      createElement(
        "button",
        { id: "fresh-test", onClick: onStartFresh },
        "Start fresh",
      ),
      createElement(
        "button",
        { id: "restore-test", onClick: () => onRestored("restored") },
        "Restore",
      ),
    ),
}));
vi.mock("@/features/help/HelpDialog", () => ({
  HelpDialog: ({ open }: { open?: boolean }) =>
    open ? createElement("div", { "data-testid": "login-help-dialog" }) : null,
}));

function alertText() {
  const html = renderToStaticMarkup(createElement(LoginScreen));
  return (
    new DOMParser()
      .parseFromString(html, "text/html")
      .querySelector('[role="alert"]')?.textContent ?? null
  );
}

afterEach(async () => {
  authState.createdUsername = null;
  authState.error = null;
  authState.savedLoginPrompt = null;
  trayListen.handlers = [];
  trayListen.pending = null;
  trayListen.unlisten.mockClear();
  useAppBrand.setState({ text: null, brandSrc: null, imageWait: null });
  vi.clearAllMocks();
  await i18n.changeLanguage("en");
});

it.each([
  ["en", "Invalid username or password"],
  ["es", "Nombre de usuario o contraseña incorrectos"],
  ["ja", "ユーザー名またはパスワードが正しくありません"],
  ["zh-Hans", "用户名或密码错误"],
  ["zh-Hant", "使用者名稱或密碼錯誤"],
  ["yue", "用戶名或密碼錯誤"],
  ["pt-BR", "Nome de usuário ou senha inválidos"],
  ["ko", "사용자 이름 또는 비밀번호가 올바르지 않습니다"],
])("renders the generic credential error in %s", async (language, expected) => {
  authState.error = "Invalid username or password";
  await i18n.changeLanguage(language);

  expect(alertText()).toBe(expected);
});

it("uses the current locale when presenting an existing credential failure", async () => {
  authState.error = "Invalid username or password";
  await i18n.changeLanguage("en");
  expect(alertText()).toBe("Invalid username or password");

  await i18n.changeLanguage("zh-Hans");
  expect(alertText()).toBe("用户名或密码错误");
});

it.each(SUPPORTED_LANGUAGES)(
  "preserves unknown error details in %s",
  async (language) => {
    authState.error = "Unable to open encrypted identity store";
    await i18n.changeLanguage(language);

    expect(alertText()).toBe(authState.error);
  },
);

it.each(SUPPORTED_LANGUAGES)(
  "explains incomplete sign-out cleanup in %s",
  async (language) => {
    await i18n.changeLanguage(language);
    authState.error = "SAVED_LOGIN_CLEANUP_FAILED";
    expect(alertText()).toBe(i18n.t("login.cleanupFailed"));
  },
);

it("renders no error alert before a failure", () => {
  expect(alertText()).toBeNull();
});

it.each(SUPPORTED_LANGUAGES)(
  "never makes an empty password look prefilled in %s",
  async (language) => {
    await i18n.changeLanguage(language);
    const html = renderToStaticMarkup(createElement(LoginScreen));
    expect(html).not.toContain('placeholder="••••••••"');
    expect(html).toContain('autoComplete="current-password"');
  },
);

it.each(["TOTP_REQUIRED", "TOTP_INVALID"])(
  "localizes %s inline",
  async (error) => {
    authState.error = error;
    await i18n.changeLanguage("en");
    expect(alertText()).toBe(
      i18n.t(error === "TOTP_REQUIRED" ? "totp.required" : "totp.invalid"),
    );
  },
);

it.each(["code", "retry"] as const)(
  "submits the saved %s prompt and can return to manual sign-in",
  async (prompt) => {
    authState.savedLoginPrompt = prompt;
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal(
      "ResizeObserver",
      class {
        observe() {}
        disconnect() {}
      },
    );
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    const input = async (id: string, value: string) => {
      const element = host.querySelector<HTMLInputElement>(id)!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(element, value);
        element.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    try {
      await act(async () => root.render(createElement(LoginScreen)));
      const submit = host.querySelector<HTMLButtonElement>(
        'button[type="submit"]',
      )!;
      expect(host.querySelector("#password")).toBeNull();
      expect(submit.disabled).toBe(prompt === "code");
      if (prompt === "code") await input("#totp", "123456");
      await act(async () => submit.click());
      expect(authState.tryAutoLogin).toHaveBeenCalledExactlyOnceWith(
        prompt === "code" ? "123456" : undefined,
      );
      const manual = [...host.querySelectorAll("button")].find(
        (b) => b.textContent === i18n.t("login.manual"),
      )!;
      await act(async () => manual.click());
      expect(host.querySelector<HTMLInputElement>("#totp")!.value).toBe("");
      await input("#username", " alice ");
      await input("#password", " raw password ");
      const reveal = host.querySelector<HTMLButtonElement>(
        "button[aria-pressed]",
      )!;
      await act(async () => reveal.click());
      expect(host.querySelector<HTMLInputElement>("#password")!.type).toBe(
        "text",
      );
      const stay = host.querySelector<HTMLInputElement>(
        '[data-testid="login-stay-signed-in"]',
      )!;
      await act(async () => stay.click());
      expect(stay.checked).toBe(false);
      await act(async () => submit.click());
      expect(authState.login).toHaveBeenCalledExactlyOnceWith(
        "alice",
        " raw password ",
        undefined,
      );
      await input("#totp", "123456");
      await act(async () =>
        host.querySelector<HTMLButtonElement>("#restore-test")!.click(),
      );
      expect(host.querySelector<HTMLInputElement>("#username")!.value).toBe(
        "restored",
      );
      expect(host.querySelector<HTMLInputElement>("#password")!.value).toBe("");
      expect(host.querySelector<HTMLInputElement>("#password")!.type).toBe(
        "password",
      );
      expect(host.querySelector<HTMLInputElement>("#totp")!.value).toBe("");
    } finally {
      await act(async () => root.unmount());
      host.remove();
      vi.unstubAllGlobals();
    }
  },
);

it("responds to tray help/about navigation, reflects brand text, and retires late listeners", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => {
      useAppBrand.setState({ text: "Ball Talk" });
      root.render(createElement(LoginScreen));
    });
    expect(host.querySelector("h1")?.textContent).toBe("Ball Talk");
    const emitTray = (payload: string) =>
      act(async () => {
        for (const handler of trayListen.handlers) handler({ payload });
      });
    await emitTray("other");
    expect(host.querySelector('[data-testid="login-help-dialog"]')).toBeNull();
    await emitTray("help");
    expect(
      host.querySelector('[data-testid="login-help-dialog"]'),
    ).not.toBeNull();
    await emitTray("about");
    expect(host.querySelector('[data-testid="login-help-dialog"]')).toBeNull();
    await act(async () => root.unmount());
    expect(trayListen.unlisten).toHaveBeenCalledTimes(1);

    let resolveLate!: (stop: () => void) => void;
    trayListen.handlers = [];
    trayListen.pending = new Promise((resolve) => {
      resolveLate = resolve;
    });
    const lateStop = vi.fn();
    const lateRoot = createRoot(host);
    await act(async () => lateRoot.render(createElement(LoginScreen)));
    await act(async () => lateRoot.unmount());
    await act(async () => resolveLate(lateStop));
    expect(lateStop).toHaveBeenCalledTimes(1);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("ignores a stale device preference after a newer read and save", async () => {
  const { settings } = await import("@/lib/api");
  const read = vi.mocked(settings.get);
  let settle!: (value: Awaited<ReturnType<typeof settings.get>>) => void;
  read.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        settle = resolve;
      }),
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  try {
    await act(async () => root.render(createElement(LoginScreen)));
    const stay = host.querySelector<HTMLInputElement>(
      '[data-testid="login-stay-signed-in"]',
    )!;
    expect(stay.indeterminate).toBe(true);
    await act(async () => {
      await i18n.changeLanguage("es");
    });
    expect(stay.checked).toBe(true);
    await act(async () => stay.click());
    await act(async () =>
      settle({ stay_signed_in: true } as Awaited<
        ReturnType<typeof settings.get>
      >),
    );
    expect(stay.checked).toBe(false);
    expect(stay.disabled).toBe(false);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("retries a preference load and keeps the saved preference after a rejected change", async () => {
  const { settings } = await import("@/lib/api");
  vi.mocked(settings.get).mockRejectedValueOnce(new Error("unreadable"));
  vi.mocked(settings.update).mockRejectedValueOnce(new Error("unsaved"));
  const host = document.createElement("div");
  const root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  try {
    await act(async () => root.render(createElement(LoginScreen)));
    const alert = () =>
      host.querySelector<HTMLButtonElement>("[role=alert] button")!;
    const stay = host.querySelector<HTMLInputElement>(
      "[data-testid=login-stay-signed-in]",
    )!;
    expect(host.textContent).toContain("unreadable");
    await act(async () => alert().click());
    expect(stay.checked).toBe(true);
    await act(async () => stay.click());
    expect(host.textContent).toContain("unsaved");
    expect(stay.checked).toBe(true);
    await act(async () => alert().click());
    expect(host.textContent).not.toContain("unsaved");
    expect(stay.disabled).toBe(false);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("returns to manual sign-in instead of repeating a successful registration after entry failed", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  try {
    await act(async () => root.render(createElement(LoginScreen)));
    await act(async () =>
      host.querySelector<HTMLButtonElement>("#fresh-test")!.click(),
    );
    for (const [id, value] of [
      ["username", "alice"],
      ["password", "password-example"],
    ]) {
      const input = host.querySelector<HTMLInputElement>("#" + id)!;
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, value);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    }
    authState.createdUsername = "alice";
    const submit = () =>
      act(async () => {
        host
          .querySelector("form")!
          .dispatchEvent(
            new Event("submit", { bubbles: true, cancelable: true }),
          );
      });
    await submit();
    expect(host.textContent).toContain(i18n.t("login.createdEntryFailed"));
    await submit();
    expect(authState.register).toHaveBeenCalledOnce();
    expect(authState.login).toHaveBeenCalledWith(
      "alice",
      "password-example",
      undefined,
    );
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("focuses only the rejected credential and ignores a stale preference error with managed tray navigation", async () => {
  const { settings } = await import("@/lib/api");
  let fail!: (e: Error) => void;
  vi.mocked(settings.get).mockReturnValueOnce(
    new Promise((_, reject) => {
      fail = reject;
    }),
  );
  const host = document.body.appendChild(document.createElement("div")),
    root = createRoot(host);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const render = () =>
    act(async () =>
      root.render(
        createElement<NonNullable<Parameters<typeof LoginScreen>[0]>>(
          LoginScreen,
          { trayManaged: true },
        ),
      ),
    );
  try {
    authState.error = "Invalid username or password";
    await render();
    expect(document.activeElement?.id).toBe("password");
    authState.error = "TOTP_REQUIRED";
    await render();
    expect(document.activeElement?.id).toBe("totp");
    await act(async () => {
      await i18n.changeLanguage("es");
    });
    await act(async () => fail(new Error("obsolete")));
    expect(host.textContent).not.toContain("obsolete");
    expect(trayListen.handlers).toHaveLength(0);
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("returns from ambiguous enrollment to manual sign-in without choosing an alias", async () => {
  authState.savedLoginPrompt = "retry";
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const begin = vi
    .spyOn(auth, "beginDeviceEnrollment")
    .mockResolvedValue({ id: "attempt" });
  const probe = vi.spyOn(auth, "probeDeviceEnrollment").mockResolvedValue([
    {
      id: "source",
      device_id: "desktop",
      account_id: "existing",
      nickname: "Other desktop",
      addresses: [],
      local_login: { name: null },
    },
  ]);
  const cancel = vi
    .spyOn(auth, "cancelDeviceEnrollment")
    .mockResolvedValue(true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(LoginScreen)));
    expect(host.querySelector("#password")).toBeNull();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="login-link-device"]')!
        .click(),
    );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="enrollment-sign-in"]')!
        .click(),
    );
    expect(host.querySelector<HTMLInputElement>("#username")!.value).toBe("");
    expect(host.querySelector<HTMLInputElement>("#password")!.value).toBe("");
    expect(cancel).toHaveBeenCalledExactlyOnceWith("attempt");
    expect(authState.login).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    begin.mockRestore();
    probe.mockRestore();
    cancel.mockRestore();
    vi.unstubAllGlobals();
  }
});
