// @vitest-environment jsdom
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { useSettings } from "@/store/settings";
import { balancedPrivacy } from "@/store/settings";
import { copySensitiveText } from "./sensitiveClipboard";

const native = vi.hoisted(() => ({ mac: false, invoke: vi.fn() }));
vi.mock("./platform", async (original) => ({
  ...(await original<typeof import("./platform")>()),
  isMacOverlay: () => native.mac,
}));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: native.invoke,
}));
let clipboardValue = "";
const writeText = vi.fn(async (value: string) => {
  clipboardValue = value;
});
const readText = vi.fn(async () => clipboardValue);

beforeEach(() => {
  native.mac = false;
  vi.useFakeTimers();
  clipboardValue = "";
  writeText.mockClear();
  readText.mockClear();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText, readText },
  });
  useSettings.setState({ privacy: balancedPrivacy });
});

afterEach(() => {
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("preserves a newer user copy when the clearing timer fires", async () => {
  useSettings.setState({
    privacy: { ...balancedPrivacy, clipboard_clear_seconds: 30 },
  });
  await copySensitiveText("secret", "confirm");
  clipboardValue = "newer copy";
  await vi.advanceTimersByTimeAsync(30_000);
  expect(clipboardValue).toBe("newer copy");
  expect(writeText).toHaveBeenCalledTimes(1);
});

it("clears its own unchanged copy after the configured delay", async () => {
  useSettings.setState({
    privacy: { ...balancedPrivacy, clipboard_clear_seconds: 30 },
  });
  await copySensitiveText("secret", "confirm");
  await vi.advanceTimersByTimeAsync(30_000);
  expect(clipboardValue).toBe("");
});

it("requires confirmation in Strict mode", async () => {
  useSettings.setState({
    privacy: { ...balancedPrivacy, confirm_sensitive_copy: true },
  });
  vi.spyOn(window, "confirm").mockReturnValue(false);
  expect(await copySensitiveText("secret", "confirm")).toBe(false);
  expect(writeText).not.toHaveBeenCalled();
});

it("supports synchronous native copy-event writes while retaining clipboard clearing", async () => {
  useSettings.setState({
    privacy: { ...balancedPrivacy, clipboard_clear_seconds: 30 },
  });
  const eventWrite = vi.fn((value: string) => {
    clipboardValue = value;
  });
  const copied = copySensitiveText("image text", "confirm", eventWrite);
  // Native event.clipboardData must be populated before its event returns.
  expect(eventWrite).toHaveBeenCalledWith("image text");
  expect(writeText).not.toHaveBeenCalled();
  expect(await copied).toBe(true);
  await vi.advanceTimersByTimeAsync(30_000);
  expect(clipboardValue).toBe("");
});

it("restarts the clearing interval on a second identical copy", async () => {
  useSettings.setState({
    privacy: { ...balancedPrivacy, clipboard_clear_seconds: 30 },
  });
  await copySensitiveText("same", "confirm");
  await vi.advanceTimersByTimeAsync(20000);
  await copySensitiveText("same", "confirm");
  await vi.advanceTimersByTimeAsync(10000);
  expect(clipboardValue).toBe("same");
  await vi.advanceTimersByTimeAsync(20000);
  expect(clipboardValue).toBe("");
});

it("uses one native macOS timed write and never schedules a content-only clear", async () => {
  native.mac = true;
  useSettings.setState({
    privacy: { ...balancedPrivacy, clipboard_clear_seconds: 30 },
  });
  const eventWrite = vi.fn();
  await copySensitiveText("same", "confirm", eventWrite);
  expect(native.invoke).toHaveBeenCalledWith("copy_expiring_text", {
    text: "same",
    seconds: 30,
  });
  await vi.advanceTimersByTimeAsync(30000);
  expect(eventWrite).not.toHaveBeenCalled();
  expect(readText).not.toHaveBeenCalled();
  expect(writeText).not.toHaveBeenCalled();
});

it("checks authorization after confirmation before native clipboard dispatch", async () => {
  native.mac = true;
  native.invoke.mockClear();
  useSettings.setState({
    privacy: {
      ...balancedPrivacy,
      confirm_sensitive_copy: true,
      clipboard_clear_seconds: 30,
    },
  });
  let current = true;
  vi.spyOn(window, "confirm").mockImplementation(() => {
    current = false;
    return true;
  });
  expect(
    await copySensitiveText("expired", "confirm", writeText, () => current),
  ).toBe(false);
  expect(native.invoke).not.toHaveBeenCalled();
  expect(writeText).not.toHaveBeenCalled();
});
