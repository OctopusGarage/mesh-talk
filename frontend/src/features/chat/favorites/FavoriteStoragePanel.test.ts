// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
const bridge = vi.hoisted(() => ({ invoke: vi.fn(), current: true }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({
    owner: "alice",
    current: () => bridge.current,
  }),
  currentRuntimeAccountId: () => "account",
}));
import { FavoriteStoragePanel } from "./FavoriteStoragePanel";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
let host: HTMLDivElement, root: Root;
const onBack = vi.fn();
const storage = {
  total: 2,
  retained: 1,
  offset: 0,
  bytes: 10,
  available_bytes: 100,
  budget_bytes: null,
  path: "/private",
  online: true,
  files: [
    {
      name: "small.zip",
      size: 1,
      file_conv: "small",
      retained: false,
      observed_replicas: 0,
    },
    {
      name: "large.zip",
      size: 10,
      file_conv: "large",
      retained: true,
      observed_replicas: 2,
    },
    {
      name: "expired.zip",
      size: 100,
      file_conv: "expired",
      retained: true,
      observed_replicas: 0,
      expires_at_ms: 1,
    },
  ],
};
const mount = () =>
  act(async () => root.render(createElement(FavoriteStoragePanel, { onBack })));
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  onBack.mockClear();
  bridge.current = true;
  bridge.invoke.mockReset().mockImplementation(async (command) => {
    if (command === "owner_favorite_storage") return structuredClone(storage);
    if (command === "backup_status")
      return {
        preview: { account_id: "account" },
        covered_favorite_files: ["large"],
      };
    return null;
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
it("distinguishes observed replicas, backup evidence and local bytes in size order", async () => {
  await mount();
  const entries = host.querySelectorAll("li");
  expect(entries.length).toBe(2);
  expect(entries[0].textContent).toContain("large.zip");
  expect(entries[0].textContent).toContain("In last backup");
  expect(entries[0].textContent).toContain(
    "Other copies seen this session · 2",
  );
  expect(entries[1].textContent).toContain("Backup unconfirmed");
  expect(entries[1].textContent).toContain("File card only");
  await act(async () => entries[0].querySelector("button")!.click());
  expect(onBack).toHaveBeenCalledWith("large.zip");
});
it("does not claim coverage on backup failure, or migration after chooser cancellation", async () => {
  bridge.invoke
    .mockResolvedValueOnce(storage)
    .mockRejectedValueOnce(new Error("backup unavailable"))
    .mockResolvedValueOnce(false);
  await mount();
  expect(host.textContent).not.toContain("In last backup");
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((button) => button.textContent === "Move storage…")!
      .click(),
  );
  expect(bridge.invoke).toHaveBeenLastCalledWith(
    "owner_move_favorite_storage",
    { owner: "alice" },
  );
  expect(host.textContent).toContain("/private");
});
it("writes the budget in bytes through the native owner", async () => {
  await mount();
  const input = host.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "12");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => host.querySelector("form")!.requestSubmit());
  expect(bridge.invoke).toHaveBeenCalledWith("owner_set_favorite_budget", {
    owner: "alice",
    budgetBytes: 12 * 1024 ** 2,
  });
});
it("retires the account before reading or publishing coverage", async () => {
  bridge.invoke.mockImplementationOnce(async () => {
    bridge.current = false;
    return storage;
  });
  await mount();
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  expect(host.textContent).not.toContain("/private");
});

it("updates the path only after a successful move and refresh", async () => {
  const click = () =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((button) => button.textContent === "Move storage…")!
        .click(),
    );
  await mount();
  bridge.invoke.mockRejectedValueOnce(new Error("Disk full"));
  await click();
  expect(host.textContent).toContain("Disk full");
  expect(host.textContent).toContain("/private");
  bridge.invoke
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce({ ...storage, path: "/new" });
  await click();
  expect(host.textContent).not.toContain("Disk full");
  expect(host.textContent).toContain("/new");
});
it("keeps backup evidence scoped to one account and visible page", async () => {
  const files = Array.from({ length: 21 }, (_, i) => ({
    expires_at_ms: null,
    retained: false,
    observed_replicas: 0,
    size: 1,
    file_conv: String(i),
    name: "file-" + i + ".zip",
  }));
  bridge.invoke
    .mockResolvedValueOnce({ ...storage, total: 21, files: files.slice(0, 20) })
    .mockResolvedValueOnce({
      preview: { account_id: "different" },
      covered_favorite_files: ["0"],
    });
  await mount();
  expect(bridge.invoke).toHaveBeenLastCalledWith("backup_status", {
    favoriteFiles: files.slice(0, 20).map((file) => file.file_conv),
  });
  expect(host.textContent).not.toContain("In last backup");
  bridge.invoke.mockResolvedValueOnce({
    ...storage,
    total: 21,
    offset: 20,
    files: files.slice(20),
  });
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((button) => button.textContent === "Next page")!
      .click(),
  );
  expect(bridge.invoke).toHaveBeenLastCalledWith("backup_status", {
    favoriteFiles: ["20"],
  });
  expect(host.querySelectorAll("li")).toHaveLength(1);
});

const clickButton = (label: string) =>
  act(async () =>
    [...host.querySelectorAll("button")]
      .find((button) => button.textContent === label)!
      .click(),
  );

it("allows recovery from a failed storage read and ignores unrelated changes", async () => {
  bridge.invoke.mockRejectedValueOnce(new Error("Drive not mounted"));
  await mount();
  expect(host.textContent).toContain("Drive not mounted");
  await clickButton("Retry");
  expect(host.textContent).toContain("/private");
  expect(host.textContent).not.toContain("Drive not mounted");
  bridge.invoke.mockClear();
  await act(async () => {
    notifySyncInvalidation({ owner: "bob", kind: "files" });
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "sync_status",
    });
  });
  expect(bridge.invoke).not.toHaveBeenCalled();
  await act(async () =>
    notifySyncInvalidation({
      owner: "alice",
      kind: "state",
      scope: "documents",
    }),
  );
  expect(bridge.invoke).toHaveBeenCalledWith("owner_favorite_storage", {
    owner: "alice",
    offset: 0,
  });
  await clickButton("Back");
  expect(onBack).toHaveBeenLastCalledWith();
});

it("restores the first page when paging back and clears the second page evidence", async () => {
  bridge.invoke.mockResolvedValueOnce({ ...storage, total: 21 });
  await mount();
  bridge.invoke.mockResolvedValueOnce({
    ...storage,
    total: 21,
    offset: 20,
    files: [{ ...storage.files[0], name: "last.zip" }],
  });
  await clickButton("Next page");
  expect(host.textContent).toContain("last.zip");
  expect(host.textContent).not.toContain("In last backup");
  bridge.invoke.mockClear();
  const backButtons = [...host.querySelectorAll("button")].filter(
    (b) => b.textContent === "Previous page",
  );
  expect(backButtons).toHaveLength(1);
  await act(async () => backButtons[0].click());
  expect(bridge.invoke).toHaveBeenCalledWith("owner_favorite_storage", {
    owner: "alice",
    offset: 0,
  });
  expect(host.textContent).not.toContain("last.zip");
  expect(host.textContent).toContain("In last backup");
});

it("does not write an unchanged limit or start a migration for a retired owner", async () => {
  await mount();
  bridge.invoke.mockClear();
  await act(async () => host.querySelector("form")!.requestSubmit());
  bridge.current = false;
  await clickButton("Move storage…");
  expect(bridge.invoke).not.toHaveBeenCalled();
});

it.each(["success", "failure"])(
  "does not refresh the replacement account after a late budget %s",
  async (outcome) => {
    bridge.invoke.mockResolvedValueOnce({
      ...storage,
      budget_bytes: 1024 * 1024,
    });
    await mount();
    const input = host.querySelector("input")!;
    expect(input.value).toBe("1");
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, "");
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
    bridge.invoke.mockClear().mockImplementationOnce(async () => {
      bridge.current = false;
      if (outcome === "failure") throw new Error("Private failure");
    });
    await act(async () => host.querySelector("form")!.requestSubmit());
    expect(bridge.invoke).toHaveBeenCalledExactlyOnceWith(
      "owner_set_favorite_budget",
      { owner: "alice", budgetBytes: null },
    );
    expect(host.textContent).not.toContain("Private failure");
  },
);
