import { afterEach, expect, it, vi } from "vitest";
import {
  applyPlatformClass,
  isMacOverlay,
  isFindShortcut,
  isLinuxDesktop,
  needsCustomWindowControls,
  supportsLinkedInputHost,
} from "./platform";

afterEach(() => vi.unstubAllGlobals());

it.each([
  { agent: "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)", expected: "macos" },
  { agent: "Mozilla/5.0 (Windows NT 10.0)", expected: "frameless" },
  { agent: "Mozilla/5.0 (X11; Linux x86_64)", expected: "frameless" },
])(
  "selects $expected chrome inside the desktop webview",
  ({ agent, expected }) => {
    const setAttribute = vi.fn();
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.stubGlobal("navigator", { userAgent: agent });
    vi.stubGlobal("document", { documentElement: { setAttribute } });

    applyPlatformClass();
    const find = {
      key: "f",
      metaKey: expected === "macos",
      ctrlKey: expected !== "macos",
    } as KeyboardEvent;
    expect(isFindShortcut(find)).toBe(true);
    expect(
      isFindShortcut({
        ...find,
        ctrlKey: !find.ctrlKey,
        metaKey: !find.metaKey,
      }),
    ).toBe(false);
    expect(isFindShortcut({ ...find, isComposing: true })).toBe(false);
    expect(isFindShortcut({ ...find, keyCode: 229 })).toBe(false);
    expect(isFindShortcut({ ...find, shiftKey: true })).toBe(false);

    expect(setAttribute).toHaveBeenCalledWith("data-os", expected);
    expect(isMacOverlay()).toBe(expected === "macos");
    expect(needsCustomWindowControls()).toBe(expected === "frameless");
  },
);

it("keeps browser preview free of native window insets", () => {
  const setAttribute = vi.fn();
  vi.stubGlobal("window", {});
  vi.stubGlobal("navigator", { userAgent: "Macintosh" });
  vi.stubGlobal("document", { documentElement: { setAttribute } });

  applyPlatformClass();

  expect(setAttribute).not.toHaveBeenCalled();
  expect(isMacOverlay()).toBe(false);
  expect(needsCustomWindowControls()).toBe(false);
});

it.each([
  ["Mozilla/5.0 (X11; Linux x86_64)", true],
  ["Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)", false],
  ["Mozilla/5.0 (Windows NT 10.0)", false],
])("detects the Linux portal host for %s", (agent, expected) => {
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  vi.stubGlobal("navigator", { userAgent: agent });
  expect(isLinuxDesktop()).toBe(expected);
});

// Windows font selection also applies to browser previews; native chrome stays separate.
it.each([
  ["Mozilla/5.0 (Windows NT 10.0; Win64; x64)", true],
  ["Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0)", false],
  ["Mozilla/5.0 (X11; Linux x86_64)", false],
])("selects country flag fallback for %s", (agent, windows) => {
  const setAttribute = vi.fn();
  vi.stubGlobal("window", {});
  vi.stubGlobal("navigator", { userAgent: agent });
  vi.stubGlobal("document", { documentElement: { setAttribute } });
  applyPlatformClass();
  if (windows) {
    expect(setAttribute).toHaveBeenCalledWith("data-windows-emoji", "true");
  } else {
    expect(setAttribute).not.toHaveBeenCalledWith("data-windows-emoji", "true");
  }
});

it.each([
  ["Windows NT 10.0", true],
  ["Macintosh", true],
  ["X11; Linux x86_64", false],
  ["Android", false],
])("requires a native input adapter for %s", (userAgent, supported) => {
  vi.stubGlobal("navigator", { userAgent });
  vi.stubGlobal("window", {});
  expect(supportsLinkedInputHost()).toBe(false);
  vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  expect(supportsLinkedInputHost()).toBe(supported);
});
