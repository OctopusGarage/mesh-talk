// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, it, expect, vi } from "vitest";
import i18n from "@/lib/i18n";
import { HistoryStorageSummary } from "./HistoryStorageSummary";
const mocks = vi.hoisted(() => ({ usage: vi.fn() }));
vi.mock("@/lib/api", () => ({ settings: { historyUsage: mocks.usage } }));
let root: Root;
let host: HTMLDivElement;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  await i18n.changeLanguage("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
const render = async (identity: string | null = "alice:1") => {
  await act(async () =>
    root.render(createElement(HistoryStorageSummary, { identity })),
  );
};
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
it("shows storage and a quiet review reminder without changing retention", async () => {
  mocks.usage.mockResolvedValue({ bytes: 2 * 1024 ** 3, complete: true });
  await render();
  expect(host.textContent).toContain("History data");
  expect(host.textContent).toContain(
    "Attachment contents, including favorites, are excluded.",
  );
  expect(host.textContent).toContain("2 GiB");
  expect(host.textContent).toContain("Review your history retention");
  expect(mocks.usage).toHaveBeenCalledOnce();
  await render();
  expect(mocks.usage).toHaveBeenCalledOnce();
});
it("discards a delayed response after the settings owner changes", async () => {
  const old = deferred<{ bytes: number; complete: boolean }>();
  mocks.usage
    .mockReturnValueOnce(old.promise)
    .mockResolvedValueOnce({ bytes: 0, complete: true });
  await render();
  await render("bob:2");
  await act(async () => old.resolve({ bytes: 2 * 1024 ** 3, complete: true }));
  expect(host.textContent).toContain("0 B");
  expect(host.textContent).not.toContain("2 GiB");
});
it("labels partial metadata observations as a lower bound", async () => {
  mocks.usage.mockResolvedValue({ bytes: 1024, complete: false });
  await render();
  expect(host.textContent).toContain("At least 1 KiB");
});
it("retries errors and makes no request for a signed-out view", async () => {
  await render(null);
  expect(mocks.usage).not.toHaveBeenCalled();
  mocks.usage
    .mockRejectedValueOnce(new Error("disk unavailable"))
    .mockResolvedValueOnce({ bytes: 0, complete: true });
  await render();
  expect(host.textContent).toContain("Storage usage is unavailable");
  await act(async () =>
    host.querySelector<HTMLButtonElement>("button")!.click(),
  );
  expect(host.textContent).toContain("0 B");
});

vi.mock("../DataRecoverySettings", () => ({
  DataRecoverySettings: () => null,
  BackupStatusSummary: () => null,
}));
it("confirms a custom seconds window and keeps the one-day preset", async () => {
  const { HistorySettings } = await import("./HistorySettings");
  const update = vi.fn().mockResolvedValue(true);
  mocks.usage.mockResolvedValue({ bytes: 0, complete: true });
  const controller = {
    settings: { retention_days: 0 },
    identity: "alice:1",
    update,
    errors: {},
    saving: false,
  } as unknown as import("./useSettingsController").SettingsController;
  await act(async () =>
    root.render(createElement(HistorySettings, { controller })),
  );
  const select = host.querySelector<HTMLSelectElement>("#setting-retention")!;
  expect(select.querySelector('option[value="1"]')?.textContent).toBe("1 day");
  await act(async () => {
    select.value = "custom";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  const save = [...host.querySelectorAll("button")].find(
    (b) => b.textContent === "Save",
  )!;
  await act(async () => save.click());
  expect(update).not.toHaveBeenCalled();
  expect(document.body.textContent).toContain("30 s");
  const confirm = [...document.querySelectorAll("button")].find(
    (b) => b.textContent === "Delete older history",
  )!;
  await act(async () => confirm.click());
  expect(update).toHaveBeenCalledWith(
    { retention_days: 0, retention_seconds: 30 },
    "history",
  );
});

it("cancels custom edits, rejects out-of-range durations, and saves a longer window without confirmation", async () => {
  const { HistorySettings } = await import("./HistorySettings");
  const update = vi.fn().mockResolvedValue(true);
  mocks.usage.mockResolvedValue({ bytes: 0, complete: true });
  const controller = {
    settings: { retention_seconds: 30 },
    identity: "alice",
    update,
    errors: {},
    saving: false,
  } as unknown as import("./useSettingsController").SettingsController;
  await act(async () =>
    root.render(createElement(HistorySettings, { controller })),
  );
  const select = host.querySelector<HTMLSelectElement>("#setting-retention")!;
  const choose = async (input: HTMLSelectElement, value: string) => {
    await act(async () => {
      input.value = value;
      input.dispatchEvent(new Event("change", { bubbles: true }));
    });
  };
  const button = (label: string) =>
    [...host.querySelectorAll("button")].find((b) => b.textContent === label)!;
  expect(select.value).toBe("saved");
  await choose(select, "custom");
  await act(async () => button("Cancel").click());
  expect(select.value).toBe("saved");
  expect(update).not.toHaveBeenCalled();
  await choose(select, "custom");
  const amount = host.querySelector<HTMLInputElement>('input[type="number"]')!;
  const changeAmount = async (value: string) => {
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(amount, value);
      amount.dispatchEvent(new Event("input", { bubbles: true }));
    });
  };
  await choose(
    host.querySelector<HTMLSelectElement>("select[aria-label]")!,
    "60",
  );
  for (const invalid of ["0", "1.5", "4294967295"]) {
    await changeAmount(invalid);
    expect(button("Save").disabled).toBe(true);
  }
  await changeAmount("3");
  await act(async () => button("Save").click());
  expect(update).toHaveBeenCalledWith(
    { retention_days: 0, retention_seconds: 180 },
    "history",
  );
  await choose(select, "1");
  expect(update).toHaveBeenLastCalledWith(
    { retention_days: 1, retention_seconds: 0 },
    "history",
  );
  expect(document.querySelector('[role="dialog"]')).toBeNull();
});
