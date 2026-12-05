// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
const m = vi.hoisted(() => ({
  appearance: vi.fn(),
  language: vi.fn(),
  render: vi.fn(),
  lang: null as string | null,
}));
vi.mock("react-dom/client", () => ({
  default: { createRoot: () => ({ render: m.render }) },
}));
vi.mock("./App", () => ({ default: () => null }));
vi.mock("./lib/theme", () => ({
  savedAppearanceValues: () => ({ theme: "light" }),
  applyLinkedAppearance: m.appearance,
  useTheme: { getState: () => ({ refresh: vi.fn() }) },
}));
vi.mock("./lib/i18n", () => ({
  savedLanguage: () => m.lang,
  applyAccountLanguage: m.language,
  i18nReady: Promise.resolve(),
}));
vi.mock("./store/packs", () => ({
  usePacks: { getState: () => ({ load: async () => {} }) },
}));
vi.mock("./lib/platform", () => ({ applyPlatformClass: vi.fn() }));
afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
  vi.clearAllMocks();
});
it.each([null, "ja"])(
  "restores native pre-login language and base theme with legacy language %s",
  async (language) => {
    m.lang = language;
    vi.stubGlobal("isTauri", true);
    const invoke = vi.fn(async () => ({
      values: { language: "ko", theme: "oled" },
      pending: [],
    }));
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke });
    await import("./main");
    await vi.waitFor(() => expect(m.language).toHaveBeenCalledWith("ko"));
    expect(m.appearance).toHaveBeenCalledWith("theme", "oled");
    expect(invoke.mock.calls[0]).toEqual([
      "local_appearance",
      {
        owner: null,
        account: null,
        operation: {
          kind: "import",
          values: language ? { theme: "light", language } : { theme: "light" },
        },
      },
      undefined,
    ]);
    expect(m.render).toHaveBeenCalledOnce();
  },
);
