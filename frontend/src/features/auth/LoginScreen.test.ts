// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { renderToStaticMarkup } from "react-dom/server";
import { afterEach, expect, it, vi } from "vitest";
import i18n, { SUPPORTED_LANGUAGES } from "@/lib/i18n";
import { LoginScreen } from "./LoginScreen";

const { authState } = vi.hoisted(() => ({
  authState: {
    savedLoginPrompt: null as null | "retry" | "code",
    tryAutoLogin: vi.fn(),
    login: vi.fn(),
    register: vi.fn(),
    clearError: vi.fn(),
    loading: false,
    error: null as string | null,
  },
}));

vi.mock("@/store/auth", () => ({ useAuth: () => authState }));
vi.mock("@/lib/api", () => ({
  settings: {
    get: vi.fn().mockResolvedValue({ stay_signed_in: true }),
    update: vi.fn().mockResolvedValue(undefined),
  },
}));
vi.mock("./RestoreBackup", () => ({ RestoreBackup: () => null }));
vi.mock("@/features/help/HelpDialog", () => ({ HelpDialog: () => null }));

function alertText() {
  const html = renderToStaticMarkup(createElement(LoginScreen));
  return html.match(/<p role="alert"[^>]*>(.*?)<\/p>/)?.[1] ?? null;
}

afterEach(async () => {
  authState.error = null;
  authState.savedLoginPrompt = null;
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
    } finally {
      await act(async () => root.unmount());
      host.remove();
      vi.unstubAllGlobals();
    }
  },
);
