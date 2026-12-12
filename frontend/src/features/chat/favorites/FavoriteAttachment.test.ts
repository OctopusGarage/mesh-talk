// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
const bridge = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
import { FavoriteAttachment } from "./FavoriteAttachment";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
const file = {
  file_conv: "retained",
  name: "saved.png",
  size: 1024,
  mime: "image/png",
  media: true,
};
let root: Root, host: HTMLDivElement, mounted: boolean;
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((done) => {
    resolve = done;
  });
  return { promise, resolve };
}
const reads = () =>
  bridge.invoke.mock.calls.filter(
    ([command]) => command === "owner_favorite_file_status",
  ).length;
const saveButton = () =>
  [...host.querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === "Save",
  )!;
async function mount() {
  await act(async () =>
    root.render(createElement(FavoriteAttachment, { file })),
  );
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  bridge.invoke.mockReset();
  bridge.invoke.mockImplementation(async (command) => {
    if (command === "owner_favorite_file_status") return "card_only";
    throw new Error(`Unexpected native command: ${command}`);
  });
  useAuth.setState({
    user: { id: "alice", username: "alice", display_name: "Alice" },
    generation: 3,
  });
  useChat.setState({ ready: true, runEpoch: 1, identityEpoch: 2 });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  mounted = true;
});
afterEach(async () => {
  if (mounted) await act(async () => root.unmount());
  host.remove();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});
it("keeps settled missing-file availability quiet before sparse repair", async () => {
  await mount();
  expect(reads()).toBe(1);
  expect(saveButton().disabled).toBe(true);
  await act(async () => {
    await vi.advanceTimersByTimeAsync(60_000);
  });
  expect(reads()).toBe(1);
});
it.each(["documents", "files", "focus", "visibility"])(
  "refreshes retained-file authority promptly on %s",
  async (kind) => {
    let available = "card_only";
    bridge.invoke.mockImplementation(async () => available);
    await mount();
    expect(saveButton().disabled).toBe(true);
    await act(async () =>
      notifySyncInvalidation({
        owner: "alice",
        kind: "state",
        scope: "sync_status",
      }),
    );
    expect(reads()).toBe(1);
    available = "retained";
    await act(async () => {
      if (kind === "documents")
        notifySyncInvalidation({
          owner: "alice",
          kind: "state",
          scope: "documents",
        });
      else if (kind === "files")
        notifySyncInvalidation({ owner: "alice", kind: "files" });
      else if (kind === "focus") window.dispatchEvent(new Event("focus"));
      else document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(reads()).toBe(2);
    expect(saveButton().disabled).toBe(false);
  },
);
it("coalesces file arrivals during a held authority read without overlapping requests", async () => {
  const held = deferred<string>();
  let requests = 0,
    active = 0,
    peak = 0;
  bridge.invoke.mockImplementation(() => {
    requests++;
    active++;
    peak = Math.max(peak, active);
    return (
      requests === 1 ? held.promise : Promise.resolve("retained")
    ).finally(() => {
      active--;
    });
  });
  await mount();
  expect(reads()).toBe(1);
  expect(saveButton().disabled).toBe(true);
  await act(async () => {
    notifySyncInvalidation({ owner: "alice", kind: "files" });
    notifySyncInvalidation({ owner: "alice", kind: "files" });
  });
  expect(reads()).toBe(1);
  await act(async () => held.resolve("card_only"));
  expect(reads()).toBe(2);
  expect(peak).toBe(1);
  expect(saveButton().disabled).toBe(false);
});
it.each(["owner", "unmount"])(
  "refuses a held availability result after %s retirement",
  async (retire) => {
    const held = deferred<string>();
    bridge.invoke.mockReturnValue(held.promise);
    await mount();
    expect(reads()).toBe(1);
    if (retire === "owner")
      await act(async () => useAuth.setState({ generation: 4 }));
    else {
      await act(async () => root.unmount());
      mounted = false;
    }
    await act(async () => held.resolve("retained"));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(300_001);
    });
    expect(reads()).toBe(1);
    if (retire === "owner") expect(saveButton().disabled).toBe(true);
    else expect(host.children).toHaveLength(0);
  },
);
it("does not enable protected file actions when the authoritative read fails", async () => {
  bridge.invoke.mockRejectedValue(
    new Error("Current favorite permission denied"),
  );
  await mount();
  expect(saveButton().disabled).toBe(true);
  expect(host.textContent).toContain("Current favorite permission denied");
  expect(
    bridge.invoke.mock.calls.every(
      ([command]) => command === "owner_favorite_file_status",
    ),
  ).toBe(true);
});

it("shares a pending retained-file query between visible copies", async () => {
  const held = deferred<string>();
  bridge.invoke.mockReturnValue(held.promise);
  await act(async () =>
    root.render(
      createElement(
        "div",
        null,
        createElement(FavoriteAttachment, { file }),
        createElement(FavoriteAttachment, { file }),
      ),
    ),
  );
  expect(reads()).toBe(1);
  await act(async () => held.resolve("retained"));
  expect(saveButton().disabled).toBe(false);
});

it("holds a timed-out native read across invalidations and clears its error on recovery", async () => {
  const held = deferred<string>();
  bridge.invoke.mockReturnValueOnce(held.promise).mockResolvedValue("retained");
  await mount();
  await act(async () => {
    notifySyncInvalidation({ owner: "alice", kind: "files" });
    await vi.advanceTimersByTimeAsync(10_001);
    notifySyncInvalidation({ owner: "alice", kind: "files" });
  });
  expect(host.textContent).toContain("Native read timed out");
  expect(reads()).toBe(1);
  await act(async () => held.resolve("card_only"));
  expect(reads()).toBe(2);
  expect(saveButton().disabled).toBe(false);
  expect(host.textContent).not.toContain("Native read timed out");
});

it("keeps preview errors visible after a successful availability refresh", async () => {
  bridge.invoke.mockImplementation(async (command) => {
    if (command === "owner_favorite_file_status") return "retained";
    throw new Error("Preview read failed");
  });
  await mount();
  const preview = [...host.querySelectorAll("button")].find(
    (button) => button.textContent?.trim() === "Preview",
  );
  expect(preview).toBeDefined();
  await act(async () => preview!.click());
  await act(async () =>
    notifySyncInvalidation({ owner: "alice", kind: "files" }),
  );
  expect(reads()).toBe(2);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Preview read failed",
  );
});

async function copies(keys: string[], distinct = false) {
  await act(async () =>
    root.render(
      createElement(
        "div",
        null,
        ...keys.map((key) =>
          createElement(FavoriteAttachment, {
            key,
            file: distinct ? { ...file, file_conv: key } : file,
          }),
        ),
      ),
    ),
  );
}
it("refreshes all live copies once when new views join a timed-out read", async () => {
  const held = deferred<string>();
  bridge.invoke.mockReturnValueOnce(held.promise).mockResolvedValue("retained");
  await copies(["a"]);
  await act(async () => vi.advanceTimersByTimeAsync(10_001));
  await copies(["a", "b", "c"]);
  expect(reads()).toBe(1);
  await act(async () => held.resolve("card_only"));
  expect(reads()).toBe(2);
  expect([...host.querySelectorAll("button")].every((b) => !b.disabled)).toBe(
    true,
  );
});
it("parks hidden file invalidations across distinct attachments until restoration", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  try {
    await copies(["a", "b", "c"], true);
    visibility.mockReturnValue("hidden");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      notifySyncInvalidation({ owner: "alice", kind: "files" });
      notifySyncInvalidation({ owner: "alice", kind: "state" });
    });
    expect(reads()).toBe(3);
    visibility.mockReturnValue("visible");
    await act(async () =>
      document.dispatchEvent(new Event("visibilitychange")),
    );
    expect(reads()).toBe(6);
  } finally {
    visibility.mockRestore();
  }
});

it("requires verified import, reports mismatch and recovers on retry", async () => {
  let status = "corrupted";
  bridge.invoke.mockImplementation(async (command, args) => {
    if (command === "owner_favorite_file_status") return status;
    if (command === "owner_retain_favorite_file") {
      if (args.importLocal) throw new Error("Digest mismatch");
      status = "retained";
      return status;
    }
    return null;
  });
  await mount();
  expect(host.textContent).toContain("Damaged copy");
  const click = (text: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((button) => button.textContent === text)!
        .click(),
    );
  await click("Choose matching file");
  expect(bridge.invoke).toHaveBeenCalledWith("owner_retain_favorite_file", {
    owner: "alice",
    fileConv: "retained",
    importLocal: true,
  });
  expect(host.textContent).toContain("Digest mismatch");
  expect(saveButton().disabled).toBe(true);
  await click("Retry");
  expect(host.textContent).not.toContain("Digest mismatch");
  expect(saveButton().disabled).toBe(false);
});

it("cancels an active copy and stops progress reads after settlement", async () => {
  const copy = deferred<string>();
  bridge.invoke.mockImplementation(async (command, args) => {
    if (command === "owner_favorite_file_status") return "card_only";
    if (command === "owner_retain_favorite_file") return copy.promise;
    if (command === "owner_favorite_progress") {
      if (args.cancel) copy.resolve("card_only");
      return 512;
    }
  });
  await mount();
  const click = (text: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((button) => button.textContent === text)!
        .click(),
    );
  await click("Retry");
  expect(host.querySelector("progress")?.value).toBe(512);
  await click("Cancel");
  expect(bridge.invoke).toHaveBeenCalledWith("owner_favorite_progress", {
    owner: "alice",
    fileConv: "retained",
    cancel: true,
  });
  expect(host.querySelector("progress")).toBeNull();
  expect(saveButton().disabled).toBe(true);
  const calls = bridge.invoke.mock.calls.length;
  await act(async () => vi.advanceTimersByTimeAsync(60_000));
  expect(bridge.invoke).toHaveBeenCalledTimes(calls);
});

it("authenticates contents only on demand and offers repair on failure", async () => {
  bridge.invoke.mockImplementation(async (_, args) =>
    args.verify ? "corrupted" : "retained",
  );
  await mount();
  expect(saveButton().disabled).toBe(false);
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent === "Check integrity")!
      .click(),
  );
  expect(host.textContent).toContain("Damaged copy");
  expect(saveButton().disabled).toBe(true);
  expect(host.textContent).toContain("Choose matching file");
});
