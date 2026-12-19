// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { DriveDialog } from "./DriveDialog";

beforeEach(() => {
  useSettings.getState().installLocal({});
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
});
afterEach(() => {
  vi.unstubAllGlobals();
});
const bridge = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => bridge);
it("opens on demand and never shows stale personal entries over a remote listing", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const page = (name: string) => ({
    entries: [
      { id: name, name, revision: 1, size: 1, modified: 100, folder: false },
    ],
    more: false,
    bytes: 1,
  });
  let resolve!: (result: ReturnType<typeof page>) => void;
  const local = new Promise<ReturnType<typeof page>>((done) => {
    resolve = done;
  });
  bridge.invoke.mockImplementation((command) =>
    command === "owner_drive" ? local : Promise.resolve(page("shared.pdf")),
  );
  useChat.setState({
    ready: true,
    peers: [
      {
        user_id: "device",
        account_id: "account",
        name: "Bob",
        post_office: false,
        addr: "127.0.0.1",
      },
    ],
  });
  try {
    await act(async () =>
      root.render(
        createElement(DriveDialog, {
          owner: "me",
          accounts: [],
          channels: [
            {
              channel_id: "a".repeat(64),
              name: "Design",
              member_count: 2,
              owner: "device",
            },
          ],
        }),
      ),
    );
    expect(bridge.invoke).not.toHaveBeenCalled();
    expect(host.querySelector("button")?.getAttribute("aria-description")).toBe(
      i18n.t("earlyAccess.preview"),
    );
    expect(i18n.exists("meshDrive.title")).toBe(true);
    expect(host.querySelector("button")?.getAttribute("aria-label")).toBe(
      i18n.t("meshDrive.title"),
    );
    expect(host.textContent).toContain(i18n.t("sidebar.driveShortcut"));
    await act(async () => {
      host.querySelector("button")!.click();
      await import("./DriveContents");
    });
    expect(bridge.invoke).toHaveBeenCalledWith(
      "owner_drive",
      expect.objectContaining({ owner: "me" }),
    );
    const stage = i18n.t("earlyAccess.preview");
    expect(host.querySelector("button")?.textContent).not.toContain(stage);
    expect(
      document.querySelector('[role="dialog"] h2 svg[data-stage="preview"]'),
    ).not.toBeNull();
    const dialog = document.querySelector('[role="dialog"]');
    expect(dialog).not.toBeNull();
    expect(dialog?.querySelector("h2")?.textContent).not.toContain(stage);
    const select = document.querySelector("select")!;
    await act(async () => {
      select.value = "account/device";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
      owner: "me",
      source: "account",
      device: "device",
      action: { op: "list", offset: 0 },
    });
    const groups = document.querySelectorAll("select")[1]!;
    await act(async () => {
      groups.value = "a".repeat(64);
      groups.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
      owner: "me",
      source: "account",
      device: "device",
      action: { op: "list", offset: 0, group: "a".repeat(64) },
    });
    await act(async () => resolve(page("secret.txt")));
    expect(document.body.textContent).toContain("shared.pdf");
    expect(document.body.textContent).not.toContain("secret.txt");
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("button[aria-pressed]")!
        .click(),
    );
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((el) => el.textContent === i18n.t("meshDrive.saveIn"))!
        .click(),
    );
    expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
      owner: "me",
      source: "account",
      device: "device",
      action: { op: "save", id: "shared.pdf", revision: 1, name: "shared.pdf" },
    });
    const click = async (key: string) =>
      act(async () =>
        Array.from(document.querySelectorAll("button"))
          .find((el) => el.textContent === i18n.t(key))!
          .click(),
      );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("button[aria-pressed]")!
        .click(),
    );
    const summary = Array.from(document.querySelectorAll("summary")).find(
      (el) => el.textContent?.includes(i18n.t("meshDrive.pin")),
    )!;
    expect(summary.textContent).toContain("Design");
    const calls = bridge.invoke.mock.calls.length;
    await act(async () => summary.click());
    await act(async () => summary.click());
    expect(bridge.invoke).toHaveBeenCalledTimes(calls);
    await act(async () => summary.click());
    const confirm = summary.parentElement!.querySelector("button")!;
    expect(confirm.textContent).toContain("Design");
    await act(async () => confirm.click());
    expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
      owner: "me",
      source: "account",
      device: "device",
      action: {
        op: "save",
        id: "shared.pdf",
        revision: 1,
        name: "shared.pdf",
        group: "a".repeat(64),
      },
    });
    await click("meshDrive.archive");
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
      owner: "me",
      action: { op: "archiveList", group: "", offset: 0 },
    });
    expect(document.body.textContent).not.toContain(
      i18n.t("meshDrive.publish"),
    );
    const localGroups = document.querySelector("select")!;
    await act(async () => {
      localGroups.value = "a".repeat(64);
      localGroups.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(document.body.textContent).toContain(i18n.t("meshDrive.publish"));
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("grants only the selected account the requested duration and revision", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  bridge.invoke.mockReset().mockResolvedValue({
    entries: [
      { id: "item", name: "proposal", revision: 6, size: 1, folder: false },
    ],
    more: false,
    bytes: 1,
  });
  useChat.setState({ ready: true, peers: [] });
  const grant = () =>
    Array.from(document.querySelectorAll("button"))
      .find((el) => el.textContent === i18n.t("meshDrive.grant"))!
      .click();
  try {
    await act(async () => {
      root.render(
        createElement(DriveDialog, {
          owner: "me",
          accounts: [{ account_id: "bob", names: ["Bob"], device_count: 1 }],
          channels: [],
        }),
      );
    });
    await act(async () => {
      host.querySelector("button")!.click();
      await import("./DriveContents");
    });
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("button[aria-pressed]")!
        .click(),
    );
    await act(async () => grant());
    const duration = document.querySelector<HTMLSelectElement>("form select")!;
    expect(duration.value).toBe("7");
    const start = Date.now();
    await act(async () => {
      document
        .querySelector<HTMLInputElement>('input[value="account/bob"]')!
        .click();
      duration.value = "30";
      duration.dispatchEvent(new Event("change", { bubbles: true }));
    });
    await act(async () => grant());
    const call = bridge.invoke.mock.calls.find(
      ([, payload]) => payload.action.op === "grant",
    );
    expect(call?.[1].action).toMatchObject({
      id: "item",
      revision: 6,
      account: "bob",
    });
    expect(call?.[1].action.expires).toBeGreaterThanOrEqual(
      start + 30 * 86400000,
    );
    expect(call?.[1].action.expires).toBeLessThanOrEqual(
      Date.now() + 30 * 86400000,
    );
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("requires a second click to forget a trashed file's receipt without sending an office request", async () => {
  const { DriveAccess } = await import("./DriveAccess");
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const changed = vi.fn();
  bridge.invoke.mockReset().mockResolvedValue({
    access: [
      ["office-id", Number.MAX_SAFE_INTEGER],
      ["office-id", null],
    ],
    more: false,
  });
  try {
    await act(async () =>
      root.render(
        createElement(DriveAccess, {
          owner: "me",
          entry: { id: "doc", revision: 4 },
          trash: true,
          targets: [],
          working: vi.fn(),
          onChange: changed,
          onClose: vi.fn(),
        }),
      ),
    );
    const forget = () =>
      Array.from(host.querySelectorAll("button"))
        .find((el) => el.textContent === i18n.t("meshDrive.forget"))!
        .click();
    await act(async () => forget());
    expect(host.textContent).toContain(i18n.t("meshDrive.forgetWarning"));
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    bridge.invoke.mockRejectedValueOnce(new Error("Save failed"));
    await act(async () =>
      Array.from(
        host.querySelectorAll<HTMLButtonElement>('[role="alert"] button'),
      )
        .find((b) => b.textContent === i18n.t("common.remove"))!
        .click(),
    );
    expect(changed).not.toHaveBeenCalled();
    const retry = Array.from(host.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t("common.retry"),
    )!;
    await act(async () => {
      retry.click();
      retry.click();
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(3);
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
      owner: "me",
      action: {
        op: "forgetReplica",
        id: "doc",
        revision: 4,
        office: "office-id",
      },
    });
    expect(changed).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("requires confirmation and keeps the current revision separate from the selected historical object", async () => {
  const { DriveVersions } = await import("./DriveVersions");
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const changed = vi.fn();
  bridge.invoke.mockReset().mockResolvedValue({
    entries: [{ id: "prior", revision: 1, size: 8, modified: 100 }],
  });
  try {
    await act(async () =>
      root.render(
        createElement(DriveVersions, {
          owner: "me",
          entry: { name: "draft", id: "head", revision: 4 },
          working: vi.fn(),
          onChange: changed,
          onClose: vi.fn(),
        }),
      ),
    );
    const restore = () =>
      Array.from(host.querySelectorAll("button"))
        .find((el) => el.textContent === i18n.t("meshDrive.restoreVersion"))!
        .click();
    await act(async () => restore());
    expect(host.textContent).toContain(i18n.t("meshDrive.versionWarning"));
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    await act(async () => restore());
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
      owner: "me",
      action: { op: "restoreVersion", id: "head", revision: 4, old: "prior" },
    });
    expect(changed).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("keeps the recovery key out of persistent UI storage and requires a saved-key confirmation", async () => {
  const { DriveBackup } = await import("./DriveBackup");
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const key = "a".repeat(64);
  bridge.invoke.mockReset().mockResolvedValue({ recovery_key: key });
  try {
    await act(async () =>
      root.render(
        createElement(DriveBackup, {
          owner: "me",
          working: vi.fn(),
          onClose: vi.fn(),
          onDone: vi.fn(),
        }),
      ),
    );
    const backup = () =>
      Array.from(host.querySelectorAll("button")).find(
        (el) => el.textContent === i18n.t("meshDrive.backup"),
      )!;
    await act(async () => backup().click());
    expect(bridge.invoke).toHaveBeenCalledWith("owner_drive", {
      owner: "me",
      action: { op: "generateKey" },
    });
    expect(host.textContent).toContain(key);
    expect(backup().disabled).toBe(true);
    await act(async () =>
      host.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
    );
    expect(backup().disabled).toBe(false);
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(window.localStorage)).not.toContain(key);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

it("offers explicit page sync for an online sibling outside the contact list", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const initial = useChat.getState();
  useChat.setState({
    ready: true,
    myAccountId: "me",
    myId: "here",
    peers: [
      {
        user_id: "there",
        name: "Laptop",
        account_id: "me",
        post_office: false,
        addr: "127.0.0.1",
      },
    ],
  });
  bridge.invoke.mockReset().mockResolvedValue({
    entries: [
      { id: "source", name: "note.txt", revision: 2, size: 5, folder: false },
    ],
    more: false,
    bytes: 5,
  });
  try {
    await act(async () =>
      root.render(
        createElement(DriveDialog, {
          owner: "profile",
          accounts: [],
          channels: [],
        }),
      ),
    );
    await act(async () => {
      host.querySelector("button")!.click();
      await import("./DriveContents");
    });
    const select = document.querySelector("select")!;
    await act(async () => {
      select.value = "me/there";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((el) => el.textContent === i18n.t("meshDrive.sync"))!
        .click(),
    );
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
      owner: "profile",
      source: "me",
      device: "there",
      action: {
        op: "save",
        sync: true,
        id: "source",
        revision: 2,
        name: "note.txt",
      },
    });
  } finally {
    await act(async () => root.unmount());
    host.remove();
    useChat.setState(initial);
  }
});

it("issues a single-use link for the selected recipient and clears it on close", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const secret = "meshdrive://publisher/file#sensitive";
  bridge.invoke
    .mockResolvedValueOnce({
      access: [["public:lan", Number.MAX_SAFE_INTEGER]],
      more: false,
    })
    .mockResolvedValue({ link: secret });
  const { DriveLinks } = await import("./DriveLinks");
  const { Dialog } = await import("@/components/ui/dialog");
  try {
    await act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(DriveLinks, {
            owner: "me",
            entry: { id: "file", name: "file.txt", revision: 4 },
            targets: [
              { id: "account/bob", label: "Bob" },
              { id: "group/id", label: "Group" },
            ],
            close: () => {},
          }),
        ),
      ),
    );
    expect(document.querySelectorAll("input[type=radio]")).toHaveLength(2);
    const search = document.querySelector<HTMLInputElement>(
      'input[type="search"]',
    )!;
    expect(document.body.textContent).toContain(i18n.t("meshDrive.publicLan"));
    for (const isComposing of [true, false]) {
      expect(
        search.dispatchEvent(
          new KeyboardEvent("keydown", {
            key: "Enter",
            isComposing,
            bubbles: true,
            cancelable: true,
          }),
        ),
      ).toBe(isComposing);
    }
    await act(async () => {
      document
        .querySelector<HTMLInputElement>('input[value="account/bob"]')!
        .click();
    });
    await act(async () =>
      Array.from(document.querySelectorAll("button"))
        .find((e) => e.textContent === i18n.t("meshDrive.createLink"))!
        .click(),
    );
    expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
      owner: "me",
      action: {
        op: "createLink",
        id: "file",
        revision: 4,
        recipient: "bob",
        once: true,
        expires: expect.any(Number),
      },
    });
    expect(
      document.querySelector<HTMLInputElement>("input[readonly]")?.value,
    ).toBe(secret);
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
  expect(document.querySelector("input[readonly]")).toBeNull();
});

it("rotates past failed placements, permits browsing, and retires superseded pages", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const initial = useChat.getState();
  useChat.setState({ ready: true, peers: [] });
  const attempts: string[] = [];
  let finish!: () => void;
  const held = new Promise<void>((resolve) => {
    finish = resolve;
  });
  const entries = ["a", "b", "c", "d", "e", "f"].map((id) => ({
    id,
    name: id + ".pdf",
    revision: 1,
    size: 1,
    modified: 100,
    folder: false,
  }));
  bridge.invoke.mockReset().mockImplementation(async (_cmd, { action }) => {
    if (action.op === "place") {
      attempts.push(action.id);
      if (attempts.length === 5) await held;
      throw new Error("offline");
    }
    if (action.trash) return { entries: [], bytes: 0, more: false };
    return {
      entries,
      bytes: 6,
      more: false,
      protection: entries.map((e) => [e.id, 0]),
    };
  });
  const click = (key: string) =>
    act(async () => {
      const button = Array.from(document.querySelectorAll("button")).find(
        (b) => b.textContent === i18n.t("meshDrive." + key),
      )!;
      expect(button.disabled).toBe(false);
      button.click();
    });
  try {
    await act(async () =>
      root.render(
        createElement(DriveDialog, { owner: "me", accounts: [], channels: [] }),
      ),
    );
    await act(async () => {
      host.querySelector("button")!.click();
      await import("./DriveContents");
    });
    expect(attempts).toEqual(["a", "b", "c", "d"]);
    await click("files");
    expect(attempts[attempts.length - 1]).toBe("e");
    await click("bin");
    await click("files");
    expect(attempts).toHaveLength(5);
    await click("bin");
    await act(async () => finish());
    expect(attempts).toHaveLength(5);
    expect(document.body.textContent).not.toContain("offline");
    expect(document.body.textContent).not.toContain("a.pdf");
    await click("files");
    expect(attempts.slice(5)).toEqual(["f", "a", "b", "c"]);
  } finally {
    finish();
    await act(async () => root.unmount());
    useChat.setState(initial);
    host.remove();
  }
});

it("keeps storage node addresses distinct from group hosting in every language", () => {
  const locales = import.meta.glob<{ meshDrive: Record<string, string> }>(
    "../../../locales/*.json",
    { eager: true },
  );
  expect(Object.keys(locales).length).toBeGreaterThan(0);
  for (const { meshDrive } of Object.values(locales)) {
    expect(meshDrive.storeAddress).toContain("@");
    expect(meshDrive.pin).not.toBe(meshDrive.storeAddress);
  }
});

it("retains a pending move through a failed listing and only moves the selected revision on confirmation", async () => {
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const source = {
    id: "original",
    revision: 7,
    name: "note.txt",
    size: 9,
    folder: false,
  };
  const page = { entries: [source], more: false, bytes: 9 };
  bridge.invoke.mockReset().mockResolvedValue(page);
  const button = (label: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (b) => b.textContent === label,
    )!;
  try {
    await act(async () =>
      root.render(
        createElement(DriveDialog, {
          owner: "profile",
          accounts: [],
          channels: [],
        }),
      ),
    );
    await act(async () => {
      host.querySelector("button")!.click();
      await import("./DriveContents");
    });
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("button[aria-pressed]")!
        .click(),
    );
    bridge.invoke.mockRejectedValueOnce(new Error("listing interrupted"));
    await act(async () => button(i18n.t("meshDrive.move")).click());
    expect(document.body.textContent).toContain("listing interrupted");
    vi.useFakeTimers();
    try {
      let finish!: (result: typeof page) => void;
      bridge.invoke.mockReturnValueOnce(
        new Promise<typeof page>((resolve) => {
          finish = resolve;
        }),
      );
      await act(async () => button(i18n.t("common.retry")).click());
      await act(async () => {
        await vi.advanceTimersByTimeAsync(10001);
      });
      expect(button(i18n.t("common.retry"))).toBeDefined();
      await act(async () => button(i18n.t("common.retry")).click());
      await act(async () =>
        finish({ ...page, entries: [{ ...source, name: "stale.txt" }] }),
      );
      expect(document.body.textContent).not.toContain("stale.txt");
    } finally {
      vi.useRealTimers();
    }
    const moves = () =>
      bridge.invoke.mock.calls.filter(([, p]) => p.action.op === "move");
    expect(moves()).toHaveLength(0);
    await act(async () => button(i18n.t("meshDrive.here")).click());
    expect(moves()).toHaveLength(1);
    expect(moves()[0][1].action).toMatchObject({ id: "original", revision: 7 });
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
