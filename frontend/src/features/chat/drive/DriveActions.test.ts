// @vitest-environment jsdom
import { act, createElement, Activity } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useAvatars } from "@/store/avatars";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import { DriveDialog } from "./DriveDialog";

const bridge = vi.hoisted(() => ({
  invoke: vi.fn(),
  open: vi.fn(),
  save: vi.fn(),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: bridge.invoke }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: bridge.open,
  save: bridge.save,
}));

const group = "a".repeat(64);
const ref = { id: "report", revision: 7 };
const file = {
  ...ref,
  name: "report.txt",
  size: 42,
  modified: 100,
  shared: true,
  replicas: 1,
  folder: false,
};
const folder = {
  ...file,
  id: "dir",
  name: "Plans",
  folder: true,
  shared: false,
  replicas: 0,
};
const stores = [
  ["east", "east@host:1"],
  ["west", "west@host:2"],
];
const initialLocal = useSettings.getState().local;
const initial = useChat.getState();
const owner = "profile";
let grantExpiry: number;
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const key = (name: string) =>
  i18n.t(name === "done" ? "common.done" : "meshDrive." + name);

function button(name: string) {
  const buttons = Array.from(document.querySelectorAll("button"));
  const b =
    buttons.find(
      (el) => el.type === "submit" && el.textContent === key(name),
    ) ??
    buttons.find((el) => el.textContent === key(name)) ??
    buttons.find((el) => el.ariaLabel === key(name));
  if (!b) throw Error("Missing button " + name);
  return b;
}
async function click(name: string) {
  const b = button(name);
  expect(b.matches(":disabled")).toBe(false);
  await act(async () => b.click());
}
async function pick(index = 0) {
  const row = document.querySelectorAll<HTMLButtonElement>(
    "button[aria-pressed]",
  )[index];
  await act(async () => row.click());
}
async function choose(value: string) {
  const radio = document.querySelector<HTMLInputElement>(
    `input[type=radio][value="${value}"]`,
  )!;
  await act(async () => radio.click());
}
async function change(name: string, value: string) {
  const field = Array.from(
    document.querySelectorAll<HTMLInputElement | HTMLSelectElement>(
      "input,select",
    ),
  ).find((el) => el.ariaLabel === key(name))!;
  await act(async () => {
    if (field instanceof HTMLSelectElement) {
      field.value = value;
      expect(field.value).toBe(value);
      field.dispatchEvent(new Event("change", { bubbles: true }));
    } else {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    }
  });
}
function local(op: string, args: object = {}) {
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive", {
    owner,
    action: expect.objectContaining({ op, ...args }),
  });
}
function office(device: string, action: object) {
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
    owner,
    source: "office",
    device,
    action,
  });
}
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  useSettings.setState({
    local: {
      ...initialLocal,
      features: { ...initialLocal.features, driveSharing: true },
    },
  });
  grantExpiry = Date.now() + 60_000;
  document.body.append(host);
  root = createRoot(host);
  const peer = {
    user_id: "relay",
    account_id: null,
    name: "Office",
    post_office: true,
    addr: "localhost",
  };
  useChat.setState({
    ready: true,
    myAccountId: "self",
    myId: "here",
    peers: [
      peer,
      { ...peer, user_id: "there", account_id: "self", post_office: false },
    ],
  });
  vi.stubGlobal(
    "crypto",
    Object.create(crypto, {
      subtle: {
        value: { digest: async () => new Uint8Array([17, 34]).buffer },
      },
    }),
  );
  const revoked = new Set<string>();
  bridge.invoke.mockImplementation(async (_, { action }) => {
    switch (action?.op) {
      case "list":
        return {
          entries: action.parent || action.offset ? [] : [file, folder],
          bytes: 42,
          more: !action.offset,
          stores,
        };
      case "sharedList":
        return { entries: [file], bytes: 42 };
      case "archiveList":
        return { entries: [{ ...file, parent: group }], bytes: 42 };
      case "generateKey":
        return { recovery_key: "abc" };
      case "createLink":
        return { link: "meshdrive://publisher/report#secret" };
      case "versions":
        return {
          entries: [
            { id: "old", revision: 3, size: 11, modified: 200 },
            { id: "older", revision: 2, size: 9, modified: 100 },
          ],
        };
      case "removeGrant":
        revoked.add(action.account);
        return {};
      case "access":
        return action.offset
          ? { access: [["later", grantExpiry]], more: false }
          : {
              access: [
                ["bob", grantExpiry],
                ["once:*:id", grantExpiry + 1],
                ["once:bob:1122", grantExpiry],
                ["used:bob:id", grantExpiry + 2],
                ["link:unknown:id", grantExpiry + 3],
                ["relay", null],
                ["public:reachable", Number.MAX_SAFE_INTEGER],
              ].filter(([id]) => !revoked.has(String(id))),
              more: true,
            };
      default:
        return {};
    }
  });
  await act(async () =>
    root.render(
      createElement(DriveDialog, {
        owner,
        accounts: [{ account_id: "bob", names: ["Bob"], device_count: 1 }],
        channels: [
          {
            channel_id: group,
            name: "Design",
            member_count: 2,
            owner: "here",
            owner_account_id: "self",
          },
        ],
      }),
    ),
  );
  await act(async () => {
    host.querySelector("button")!.click();
    await import("./DriveContents");
  });
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  useChat.setState(initial);
  useSettings.setState({ local: initialLocal });
  vi.unstubAllGlobals();
});

it("scopes folder moves to the destination and supports cancellation", async () => {
  await pick(1);
  await click("open");
  local("list", { parent: "dir" });
  await click("back");
  await pick();
  await click("move");
  await pick(1);
  await click("here");
  local("move", { ...ref, parent: "dir" });
  await click("files");
  await pick();
  await click("move");
  await click("cancel");
});
it("creates a folder and renames the selected file", async () => {
  await click("folder");
  await change("folder", "Docs");
  await click("folder");
  local("folder", { name: "Docs", parent: "" });
  await pick();
  await click("rename");
  await change("rename", "new.txt");
  await click("rename");
  local("rename", { ...ref, name: "new.txt" });
});
it("keeps the applied search while paging back and forth", async () => {
  await change("search", "  report  ");
  await click("search");
  local("list", { query: "report", offset: 0 });
  await click("next");
  local("list", { query: "report", offset: 100 });
  await click("back");
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
    owner,
    action: {
      op: "list",
      parent: "",
      trash: false,
      query: "report",
      offset: 0,
    },
  });
});
it("honors canceled file pickers and sends explicit file and directory paths", async () => {
  bridge.open
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("/folder")
    .mockResolvedValueOnce("/file");
  await click("import");
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  await click("directory");
  expect(bridge.open).toHaveBeenLastCalledWith({
    multiple: false,
    directory: true,
  });
  local("import", { path: "/folder" });
  await click("import");
  local("import", { path: "/file" });
  await pick();
  bridge.save.mockResolvedValueOnce(null).mockResolvedValueOnce("/out");
  await click("export");
  expect(bridge.save).toHaveBeenCalledWith({ defaultPath: file.name });
  await click("export");
  local("export", { ...ref, path: "/out" });
  expect(document.body.textContent).toContain(
    i18n.t("meshDrive.exportDone", { path: "/out" }),
  );
});
it("keeps grant revocation, trash, restore and confirmed permanent deletion distinct", async () => {
  await pick();
  await click("revoke");
  await click("cancel");
  expect(
    bridge.invoke.mock.calls.some(([, p]) => p.action?.op === "revoke"),
  ).toBe(false);
  await click("revoke");
  await click("revoke");
  local("revoke", ref);
  await pick();
  await click("trash");
  expect(bridge.invoke).not.toHaveBeenCalledWith("owner_drive", {
    owner,
    action: expect.objectContaining({ op: "trash" }),
  });
  await click("trash");
  local("trash", ref);
  await click("bin");
  await pick();
  expect(button("purge").disabled).toBe(true);
  expect(document.body.textContent).toContain(key("purgeCopies"));
  bridge.invoke
    .mockResolvedValueOnce({})
    .mockResolvedValueOnce({ entries: [{ ...file, replicas: 0 }] });
  await click("restore");
  local("restore", ref);
  await pick();
  await click("purge");
  await click("cancel");
  expect(
    bridge.invoke.mock.calls.some(([, p]) => p.action.op === "purge"),
  ).toBe(false);
  await click("purge");
  await click("purge");
  local("purge", ref);
});
it("sends an independent group copy and never offers the local account as a recipient", async () => {
  await pick();
  await click("send");
  expect(document.querySelector('form input[value="account/self"]')).toBeNull();
  await choose("group/" + group);
  await click("send");
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_send_copy", {
    owner,
    ...ref,
    group: true,
    target: group,
  });
  expect(document.body.textContent).toContain(
    i18n.t("meshDrive.queued", {
      file: file.name,
      recipient: i18n.t("meshDrive.group") + " · Design",
    }),
  );
  await act(async () =>
    Array.from(document.querySelectorAll("button"))
      .find((b) => b.textContent === i18n.t("common.dismiss"))!
      .click(),
  );
  expect(document.body.textContent).not.toContain(
    i18n.t("meshDrive.queued", {
      file: file.name,
      recipient: i18n.t("meshDrive.group") + " · Design",
    }),
  );
  await click("grant");
  await choose("group/" + group);
  await click("grant");
  local("grant", { ...ref, name: "group/" + group, account: group });
});
it("grants reachable readers indefinite access and shows the grant in My shares", async () => {
  await pick();
  await click("grant");
  await choose("public/public:reachable");
  await change("duration", "0");
  await click("grant");
  local("grant", {
    ...ref,
    account: "public:reachable",
    expires: Number.MAX_SAFE_INTEGER,
  });
  expect(document.querySelector('span[title="public:reachable"]')).toBeTruthy();
  await click("done");
  await click("myShares");
  local("sharedList", { offset: 0 });
  await pick();
  const row = document.querySelector('span[title="public:reachable"]')!;
  expect(row.textContent).toContain(key("untilRevoked"));
  expect(row.textContent).toContain(key("publicReachable"));
  await act(async () => row.parentElement!.querySelector("button")!.click());
  await confirmRemoval();
  local("removeGrant", {
    ...ref,
    account: "public:reachable",
    expires: Number.MAX_SAFE_INTEGER,
  });
});
it("publishes to the selected group and exports and removes from the owning group", async () => {
  await click("archive");
  await change("group", group);
  bridge.open.mockResolvedValue("/in");
  await click("publish");
  local("archiveImport", { group, path: "/in" });
  await change("group", "");
  expect(document.body.textContent).toContain("Design");
  await pick();
  bridge.save.mockResolvedValue("/out");
  await click("export");
  local("archiveExport", { group, id: ref.id, path: "/out" });
  await pick();
  await click("localOnly");
  expect(document.body.textContent).toContain(key("localWarning"));
  await click("localOnly");
  local("archiveRemove", { group, id: ref.id });
});
it("confirms group withdrawal separately and addresses the selected publication in all groups", async () => {
  await click("archive");
  await pick();
  await click("withdraw");
  expect(document.body.textContent).toContain(key("withdrawWarning"));
  await click("cancel");
  expect(
    bridge.invoke.mock.calls.some(
      ([, args]) => args?.action?.op === "archiveWithdraw",
    ),
  ).toBe(false);
  await click("withdraw");
  await click("withdraw");
  local("archiveWithdraw", { group, id: ref.id });
});
it("refreshes withdrawal receipts only in the selected local group", async () => {
  await click("archive");
  await change("group", group);
  bridge.invoke.mockClear();
  await click("refreshArchive");
  local("archiveList", { group, offset: 0 });
  bridge.invoke.mockClear();
  await act(async () =>
    notifySyncInvalidation({ owner, kind: "archive_receipts" }),
  );
  local("archiveList", { group, offset: 0 });
  expect(
    bridge.invoke.mock.calls.some(([cmd]) => cmd === "owner_drive_remote"),
  ).toBe(false);
});

it("shows outstanding and confirmed devices but never offers a host the publisher action", async () => {
  bridge.invoke.mockResolvedValue({
    entries: [{ ...file, parent: group }],
    bytes: 42,
    archive_links: [file.id],
    archive_waiting: [file.id],
    archive_receipts: [11, 110],
    archive_hosts: [
      { id: file.id, device: "active", withdrawn: false, confirmed: false },
      {
        id: "old",
        device: "waiting",
        via: "middle",
        withdrawn: true,
        confirmed: false,
      },
      { id: "old", device: "done", withdrawn: true, confirmed: true },
    ],
  });
  await click("archive");
  await pick();
  expect(document.body.textContent).toContain(key("registrationPending"));
  expect(document.body.textContent).toContain(key("withdrawPending"));
  expect(document.body.textContent).toContain("waiting ← middle");
  expect(document.body.textContent).toContain(
    key("withdrawPending") + " · 110",
  );
  expect(document.body.textContent).toContain(key("withdrawConfirmed"));
  expect(document.body.textContent).toContain("active");
  expect(
    Array.from(document.querySelectorAll("button")).some(
      (el) => el.textContent === key("withdraw"),
    ),
  ).toBe(false);
});
it("registers a trimmed pin and keeps storage device IDs separate from office downloads", async () => {
  await act(async () => document.querySelector("summary")!.click());
  await change("storeAddress", "  new@host:3  ");
  await click("addStore");
  local("addStore", { pin: "new@host:3" });
  await click("removeStore");
  const confirmStore = [...document.querySelectorAll("button")].find(
    (b) => b.textContent === key("removeStore") + " · east",
  )!;
  await act(async () => confirmStore.click());
  local("removeStore", { device: "east" });
  await change("incoming", "office/west");
  await click("next");
  office("west", { op: "list", offset: 20 });
  await click("back");
  await pick();
  bridge.save.mockResolvedValue("/out");
  await click("export");
  office("west", { op: "download", ...ref, path: "/out" });
});
it("targets replica operations explicitly and resumes across stores without a device selection", async () => {
  for (const operation of ["retain", "repair", "release"]) {
    await pick();
    await click(operation);
    const device = operation === "retain" ? "relay" : "east";
    await change(operation, device);
    await click(operation);
    office(device, { op: "replica", operation, ...ref });
  }
  await pick();
  await click("resume");
  office("", { op: "resume", ...ref });
  await pick();
  await click("protect");
  local("protect", { ...ref, enabled: true });
});
it("stops page sync at the first rejected save and leaves the page usable", async () => {
  await change("incoming", "self/there");
  bridge.invoke.mockClear().mockRejectedValueOnce(new Error("collision"));
  await click("sync");
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "collision",
  );
  await pick();
  await click("saveIn");
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
    owner,
    source: "self",
    device: "there",
    action: { op: "save", ...ref, sync: true, name: file.name },
  });
});

it("ignores stale grants and refreshes once when a live grant expires", async () => {
  await pick();
  vi.useFakeTimers({
    toFake: ["Date", "performance", "setTimeout", "clearTimeout"],
  });
  try {
    const now = Date.now();
    bridge.invoke.mockClear().mockResolvedValue({
      access: [
        ["old", now - 1],
        ["bob", now + 1000],
        ["relay", null],
      ],
      more: false,
    });
    await click("access");
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    expect(document.querySelector('span[title="old"]')).toBeNull();
    expect(document.querySelector('span[title="bob"]')).toBeTruthy();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    expect(document.querySelector('span[title="bob"]')).toBeNull();
    expect(document.querySelector('span[title="relay"]')).toBeTruthy();
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60000);
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
  } finally {
    vi.useRealTimers();
  }
});

it("shows link scopes, pages grants and retries revocation with the displayed expiry", async () => {
  await pick();
  await click("access");
  for (const label of [
    "Bob",
    key("bearer"),
    key("used"),
    key("once"),
    "unknown",
    "Office",
  ])
    expect(document.body.textContent).toContain(label);
  expect(
    document
      .querySelector('span[title="relay"]')
      ?.parentElement?.querySelector("button"),
  ).toBeNull();
  await click("next");
  local("access", { ...ref, offset: 50 });
  expect(document.querySelector('span[title="bob"]')).toBeNull();
  await click("back");
  expect(document.querySelector('span[title="bob"]')).toBeTruthy();
  bridge.invoke.mockRejectedValueOnce(new Error("stale grant"));
  await click("remove");
  await confirmRemoval();
  expect(
    [...document.querySelectorAll('[role="alert"]')].some((el) =>
      el.textContent?.includes("stale grant"),
    ),
  ).toBe(true);
  const refresh = [...document.querySelectorAll('[role="alert"] button')].find(
    (b) => b.textContent === i18n.t("nearby.refresh"),
  ) as HTMLButtonElement;
  await act(async () => refresh.click());
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
    owner,
    action: { op: "access", ...ref, offset: 0 },
  });
  await click("remove");
  await confirmRemoval();
  local("removeGrant", { ...ref, account: "bob", expires: grantExpiry });
  expect(document.querySelector('span[title="bob"]')).toBeNull();
});
it.each(["access", "versions"])(
  "can close %s when the listing fails",
  async (editor) => {
    await pick();
    bridge.invoke.mockRejectedValueOnce(new Error("gone"));
    await click(editor);
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "gone",
    );
    await click(editor === "access" ? "done" : "cancel");
    expect(document.querySelector('[role="alert"]')).toBeNull();
    expect(button(editor)).toBeTruthy();
  },
);
it("distinguishes canceled replacement from confirmed deletion and keeps the old version on failure", async () => {
  await pick();
  await click("versions");
  await click("replace");
  bridge.open.mockResolvedValueOnce(null);
  await click("replace");
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await click("cancel");
  for (const op of ["deleteVersion", "restoreVersion"]) {
    expect(
      Array.from(
        document.querySelectorAll(`[data-operation="${op}"]`),
        (el) => el.ariaLabel,
      ),
    ).toEqual([key(op) + " #3", key(op) + " #2"]);
  }
  await click("deleteVersion");
  expect(document.body.textContent).toContain("#3");
  bridge.invoke.mockRejectedValueOnce(new Error("stale revision"));
  await click("deleteVersion");
  local("deleteVersion", { ...ref, old: "old" });
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "stale revision",
  );
  await click("cancel");
  await click("replace");
  bridge.open.mockResolvedValue("/replacement");
  await click("replace");
  local("replace", { ...ref, path: "/replacement" });
});
it("only backs up to a chosen path after key generation succeeds and the user confirms", async () => {
  await click("backupMenu");
  bridge.invoke.mockRejectedValueOnce(new Error("locked"));
  await click("backup");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "locked",
  );
  await click("backup");
  await act(async () =>
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
  );
  bridge.save.mockResolvedValueOnce(null).mockResolvedValueOnce("/backup");
  await click("backup");
  expect(document.querySelector("code")?.textContent).toBe("abc");
  await click("backup");
  local("backup", { key: "abc", path: "/backup" });
  expect(document.querySelector("code")).toBeNull();
  expect(document.body.textContent).toContain(key("backupDone"));
});
it("requires a recovery key, supports retry after a wrong key and clears the field on exit", async () => {
  await click("backupMenu");
  await click("cancel");
  await click("backupMenu");
  await click("recover");
  expect(button("recover").disabled).toBe(true);
  await change("key", "bad");
  bridge.open.mockResolvedValue("/backup");
  bridge.invoke.mockRejectedValueOnce(new Error("wrong key"));
  await click("recover");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "wrong key",
  );
  await change("key", "correct");
  await click("recover");
  local("recover", { key: "correct", path: "/backup" });
  expect(document.querySelector("input[type=password]")).toBeNull();
});
it("creates a short-lived reusable bearer link only after explicit selection", async () => {
  await pick();
  await click("createLink");
  const duration = document.querySelector("select")!;
  await act(async () => {
    duration.value = "1";
    duration.dispatchEvent(new Event("change", { bubbles: true }));
    document.querySelector<HTMLInputElement>("input[type=checkbox]")!.click();
  });
  await choose("bearer/*");
  const start = Date.now();
  await click("createLink");
  local("createLink", { ...ref, once: false, recipient: null });
  const expiry =
    bridge.invoke.mock.calls[bridge.invoke.mock.calls.length - 1][1].action
      .expires;
  expect(expiry).toBeGreaterThanOrEqual(start + 3600000);
  expect(expiry).toBeLessThanOrEqual(Date.now() + 3600000);
  const input = document.querySelector<HTMLInputElement>("input[readonly]")!;
  await act(async () => input.focus());
  expect(input.selectionEnd).toBe(input.value.length);
  await click("back");
  expect(document.querySelector("input[readonly]")).toBeNull();
});
it("opens trimmed links only after path selection and reports rejected downloads", async () => {
  await click("openLink");
  expect(button("openLink").disabled).toBe(true);
  await change("openLink", "  meshdrive://publisher/report#secret  ");
  bridge.save.mockResolvedValueOnce(null).mockResolvedValue("/out");
  await click("openLink");
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  bridge.invoke.mockRejectedValueOnce(new Error("expired"));
  await click("openLink");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "expired",
  );
  await change("openLink", " meshdrive://fresh ");
  await click("openLink");
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
    owner,
    source: "",
    device: "",
    action: { op: "openLink", link: "meshdrive://fresh", path: "/out" },
  });
  expect(document.body.textContent).toContain(key("saved"));
});

it("retries failed listings and keeps the selected revision available after a rejected mutation", async () => {
  bridge.invoke.mockRejectedValueOnce(new Error("catalog busy"));
  await click("files");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "catalog busy",
  );
  expect(document.querySelector("button[aria-pressed]")).toBeNull();
  for (const op of ["import", "directory", "folder"]) {
    expect(button(op).disabled).toBe(true);
    button(op).click();
  }
  expect(bridge.open).not.toHaveBeenCalled();
  await click("files");
  await pick();
  bridge.invoke.mockRejectedValueOnce(new Error("not authorized"));
  await click("trash");
  await click("trash");
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "not authorized",
  );
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain(file.name);
  await click("trash");
  expect(document.querySelector('[role="alert"]')).toBeNull();
});
it("only opens a folder by double-click outside trash", async () => {
  async function twice(index: number) {
    const row = document.querySelectorAll("button[aria-pressed]")[index];
    await act(async () => {
      row.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
    });
  }
  await twice(0);
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  await twice(1);
  local("list", { parent: "dir" });
  await click("bin");
  bridge.invoke.mockClear();
  await twice(1);
  expect(bridge.invoke).not.toHaveBeenCalled();
});
it("allows disabling completed protection without scheduling uploads and still offers discovered offices", async () => {
  bridge.invoke.mockResolvedValueOnce({
    entries: [file],
    protection: [[ref.id, 2]],
    bytes: 42,
  });
  await click("files");
  await pick();
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await click("retain");
  await change("retain", "relay");
  await click("cancel");
  await click("stopAuto");
  local("protect", { ...ref, enabled: false });
});
it("surfaces failed placement refreshes and does not restart placement until a new visit", async () => {
  bridge.invoke
    .mockResolvedValueOnce({
      entries: [file],
      protection: [[ref.id, 0]],
      bytes: 42,
    })
    .mockResolvedValueOnce({})
    .mockRejectedValueOnce(new Error("refresh failed"));
  await click("files");
  office("", { op: "place", ...ref });
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "refresh failed",
  );
  expect(bridge.invoke).toHaveBeenCalledTimes(4);
  await pick();
  expect(button("resume").disabled).toBe(false);
});
it.each(["access", "versions"])(
  "discards late %s results after closing and reopening",
  async (editor) => {
    let finish!: (page: object) => void;
    const pending = new Promise<object>((resolve) => {
      finish = resolve;
    });
    await pick();
    bridge.invoke.mockReturnValueOnce(pending);
    await click(editor);
    await click(editor === "access" ? "done" : "cancel");
    await click(editor);
    await act(async () => finish({ entries: [], access: [] }));
    expect(document.body.textContent).toContain(
      editor === "access" ? "Bob" : "#3",
    );
  },
);

it("explains denied clipboard access and copies the same restricted link on retry", async () => {
  const writeText = vi
    .fn()
    .mockRejectedValueOnce(Error("denied"))
    .mockResolvedValue(undefined);
  vi.stubGlobal(
    "navigator",
    Object.create(navigator, { clipboard: { value: { writeText } } }),
  );
  await pick();
  await click("createLink");
  await choose("account/bob");
  await choose("bearer/*");
  await choose("account/bob");
  await click("createLink");
  local("createLink", { ...ref, recipient: "bob" });
  const copyButton = () =>
    [...document.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("lanReview.copy"),
    )!;
  await act(async () => copyButton().click());
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    i18n.t("lanReview.copyFailed"),
  );
  await act(async () => copyButton().click());
  expect(writeText.mock.calls).toEqual([
    ["meshdrive://publisher/report#secret"],
    ["meshdrive://publisher/report#secret"],
  ]);
  expect(document.body.textContent).toContain(i18n.t("lanReview.copied"));
  expect(document.querySelector("[role=alert]")).toBeNull();
});

async function confirmRemoval() {
  const button = Array.from(
    document.querySelectorAll<HTMLButtonElement>('[role="alert"] button'),
  ).find((b) => b.textContent === i18n.t("common.remove"));
  expect(button).toBeTruthy();
  await act(async () => button!.click());
}

it("browses discovered sources before continuations and keeps identical file IDs scoped to their device", async () => {
  const calls: string[] = [];
  bridge.invoke.mockImplementation(async (_, { device, action }) => {
    if (action.op !== "list") return {};
    calls.push(device + "/" + action.offset);
    return {
      entries: [
        { ...file, name: action.offset ? "next.pdf" : device + ".txt" },
      ],
      more: device === "relay" && !action.offset,
    };
  });
  await click("network");
  expect(calls).toEqual(["relay/0", "there/0"]);
  expect(document.body.textContent).toContain("relay.txt");
  expect(document.body.textContent).toContain("there.txt");
  await change("findLoaded", "THERE");
  expect(document.body.textContent).not.toContain("relay.txt");
  await click("saveIn");
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
    owner,
    source: "self",
    device: "there",
    action: { op: "save", ...ref, name: "there.txt", sync: true },
  });
  await change("findLoaded", "");
  await click("moreFiles");
  expect(calls).toEqual(["relay/0", "there/0", "relay/20"]);
  await change("types", "pdf");
  expect(document.body.textContent).toContain("next.pdf");
  expect(document.querySelector("ul")?.textContent).toContain("next.pdf");
  expect(document.querySelector("ul")?.textContent).not.toContain("there.txt");
  expect(document.querySelector("[role=status]")?.textContent).toContain(
    "there.txt",
  );
  bridge.save.mockResolvedValue("/tmp/download.pdf");
  await click("export");
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
    owner,
    source: "office",
    device: "relay",
    action: { op: "download", ...ref, path: "/tmp/download.pdf" },
  });
});
it("isolates a failed source and retries only that cursor", async () => {
  bridge.invoke
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce({ entries: [file] })
    .mockResolvedValueOnce({ entries: [{ ...file, name: "retry.pdf" }] });
  await click("network");
  expect(document.body.textContent).toContain(file.name);
  const retry = Array.from(document.querySelectorAll("button")).find((b) =>
    b.textContent?.includes(i18n.t("common.retry")),
  )!;
  await act(async () => retry.click());
  expect(document.body.textContent).toContain("retry.pdf");
  expect(document.body.textContent).toContain(file.name);
  expect(
    bridge.invoke.mock.calls
      .filter(([cmd]) => cmd === "owner_drive_remote")
      .map(([, args]) => args.device),
  ).toEqual(["relay", "there", "relay"]);
});
it("retires a listing on refresh, waits for native completion and drops late rows", async () => {
  let finish!: (value: unknown) => void;
  bridge.invoke
    .mockClear()
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({ entries: [] });
  await click("network");
  await click("reload");
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  await act(async () => finish({ entries: [file] }));
  expect(document.body.textContent).not.toContain(file.name);
  expect(bridge.invoke).toHaveBeenCalledTimes(3);
});

it("bounds network reads and visits fresh devices before loading another page", async () => {
  const peer = useChat.getState().peers[0];
  await act(async () =>
    useChat.setState({
      peers: [
        { ...peer, user_id: "here" },
        { ...peer, user_id: "offline", online: false },
        { ...peer, user_id: "indirect", directly_reachable: false },
        ...Array.from({ length: 21 }, (_, index) => ({
          ...peer,
          user_id: "device-" + index,
        })),
      ],
    }),
  );
  bridge.invoke
    .mockClear()
    .mockImplementation(async (_, { device, action }) => ({
      entries: [{ ...file, name: device + ".txt" }],
      more: device === "device-0" && !action.offset,
    }));
  await click("network");
  expect(bridge.invoke).toHaveBeenCalledTimes(20);
  expect(document.body.textContent).not.toContain("device-20.txt");
  await click("moreFiles");
  expect(
    bridge.invoke.mock.calls
      .slice(-2)
      .map(([, args]) => [args.device, args.action.offset]),
  ).toEqual([
    ["device-20", 0],
    ["device-0", 20],
  ]);
  await change("sources", "office/device-20");
  expect(document.body.textContent).not.toContain("device-1.txt");
  expect(document.body.textContent).toContain("device-20.txt");
});

it("stops querying other devices when leaving the network view", async () => {
  let finish!: (value: unknown) => void;
  bridge.invoke.mockClear().mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await click("network");
  await click("back");
  await act(async () =>
    finish({ entries: [{ ...file, name: "retired.txt" }] }),
  );
  expect(document.body.textContent).not.toContain("retired.txt");
  expect(
    bridge.invoke.mock.calls.filter(([cmd]) => cmd === "owner_drive_remote"),
  ).toHaveLength(1);
});

it("searches unloaded pages without sending search terms and combines verified candidates", async () => {
  const sha256 = "a".repeat(64);
  bridge.invoke
    .mockClear()
    .mockImplementation(async (_, { device, action }) => {
      if (action.op !== "list") return {};
      if (!action.offset) return { entries: [], more: true };
      return {
        entries: [{ ...file, id: device, sha256, name: "needle.txt" }],
        more: false,
      };
    });
  await click("network");
  await change("findLoaded", "needle");
  await click("searchFurther");
  expect(bridge.invoke.mock.calls.map(([, args]) => args.action)).toEqual(
    [0, 0, 20, 20].map((offset) => ({ op: "list", offset })),
  );
  expect(document.querySelectorAll("li").length).toBe(1);
  bridge.save.mockResolvedValue("/tmp/example");
  await click("export");
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
    owner,
    source: "office",
    device: "relay",
    action: {
      op: "download",
      id: "relay",
      revision: 7,
      path: "/tmp/example",
      sha256,
      alternatives: [
        { source: "self", device: "there", id: "there", revision: 7 },
      ],
    },
  });
});

it("keeps overlapping public and direct access and explicitly hosts an independent group copy", async () => {
  const peer = useChat.getState().peers[0];
  await act(async () =>
    useChat.setState({
      peers: [{ ...peer, post_office: false, account_id: "bob" }],
    }),
  );
  bridge.invoke.mockResolvedValue({
    entries: [
      { ...file, access_mask: 5 },
      {
        ...file,
        id: "group-copy",
        name: "team.pdf",
        parent: group,
        access_mask: 8,
      },
    ],
  });
  await click("network");
  for (const scope of ["directFiles", "publicReachable"]) {
    await change("allAccess", scope);
    expect(document.body.textContent).toContain(file.name);
    expect(document.body.textContent).not.toContain("team.pdf");
  }
  await change("allAccess", "group");
  expect(document.body.textContent).not.toContain(file.name);
  const hostCopy =
    document.querySelector<HTMLButtonElement>("li details button")!;
  await act(async () => hostCopy.click());
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
    owner,
    source: "bob",
    device: "relay",
    action: {
      op: "save",
      id: "group-copy",
      name: "team.pdf",
      revision: 7,
      group,
    },
  });
});

it("does not merge names and lengths with conflicting or missing digests", async () => {
  bridge.invoke.mockImplementation(async (_, { device }) => ({
    entries: [
      {
        ...file,
        id: device,
        sha256: (device === "relay" ? "a" : "b").repeat(64),
      },
      { ...file, id: "legacy" },
    ],
    more: false,
  }));
  await click("network");
  expect(document.querySelectorAll("li").length).toBe(4);
  await change("allAccess", "linked");
  expect(document.querySelectorAll("li").length).toBe(2);
});

it("keeps a selected account through a nonmatching link search without granting bearer access", async () => {
  await pick();
  await click("createLink");
  await choose("account/bob");
  await change("audienceSearch", "unmatched-name");
  expect(document.body.textContent).toContain(key("audienceEmpty"));
  expect(
    document.querySelector<HTMLInputElement>('input[value="account/bob"]')
      ?.checked,
  ).toBe(true);
  expect(document.querySelector('input[value="bearer/*"]:checked')).toBeNull();
  await click("createLink");
  local("createLink", { ...ref, recipient: "bob", once: true });
});

it("preserves the exact grant while filtering, clearing and escaping the search", async () => {
  await pick();
  await click("grant");
  await choose("account/bob");
  const search = document.querySelector<HTMLInputElement>(
    'input[data-workspace-row="drive-recipient-search"]',
  )!;
  for (const query of ["missing", "", "missing"]) {
    await change("audienceSearch", query);
    expect(
      document.querySelector<HTMLInputElement>('input[value="account/bob"]')
        ?.checked,
    ).toBe(true);
  }
  await act(async () => {
    search.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(search.value).toBe("");
  await click("grant");
  local("grant", { ...ref, account: "bob" });
});

it("announces link expiry and requires review before a new link", async () => {
  await pick();
  await click("createLink");
  await choose("account/bob");
  vi.useFakeTimers();
  try {
    await click("createLink");
    await act(async () => {
      vi.advanceTimersByTime(86400001);
    });
    expect(document.body.textContent).toContain(key("linkExpired"));
    expect(
      document.querySelector<HTMLInputElement>("input[readonly]")?.value,
    ).toBe("");
    await click("createLink");
    expect(
      document.querySelector<HTMLInputElement>('input[value="account/bob"]')
        ?.checked,
    ).toBe(true);
    expect(
      bridge.invoke.mock.calls.filter(([, p]) => p.action.op === "createLink"),
    ).toHaveLength(1);
  } finally {
    vi.useRealTimers();
  }
});

it("restores the filtered library selection after network Back", async () => {
  await change("search", "report");
  await click("search");
  await pick();
  await click("network");
  await click("back");
  local("list", { query: "report" });
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain(file.name);
  expect(document.activeElement).toBe(button("network"));
});
it("retains import success when only the listing fails and retries just that read", async () => {
  bridge.open.mockResolvedValueOnce("/example");
  bridge.invoke
    .mockResolvedValueOnce({})
    .mockRejectedValueOnce(Error("refresh failed"));
  await click("import");
  expect(document.body.textContent).toContain(key("importDone"));
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "refresh failed",
  );
  const retry = Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent === i18n.t("common.retry"),
  )!;
  await act(async () => retry.click());
  expect(bridge.invoke.mock.calls.map(([, p]) => p.action.op)).toEqual([
    "list",
    "import",
    "list",
    "list",
  ]);
});
it("returns keyboard focus to the version action after a failed restore is cancelled", async () => {
  await pick();
  await click("versions");
  await click("restoreVersion");
  bridge.invoke.mockRejectedValueOnce(Error("stale"));
  await click("restoreVersion");
  expect(document.querySelector("[role=alert]")?.textContent).toContain(
    "stale",
  );
  await act(async () => {
    button("cancel").dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(button("restoreVersion"));
  expect(document.querySelector("[role=alert]")).toBeNull();
});

it("refuses to copy an already consumed grant even when a different link is live", async () => {
  const writeText = vi.fn();
  vi.stubGlobal(
    "navigator",
    Object.create(navigator, { clipboard: { value: { writeText } } }),
  );
  await pick();
  await click("createLink");
  await choose("account/bob");
  await click("createLink");
  bridge.invoke
    .mockResolvedValueOnce({
      access: [["once:bob:other", grantExpiry]],
      more: true,
    })
    .mockResolvedValueOnce({
      access: [["used:bob:1122", grantExpiry]],
      more: false,
    });
  const copy = Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent === i18n.t("lanReview.copy"),
  )!;
  await act(async () => copy.click());
  expect(copy.disabled).toBe(true);
  expect(writeText).not.toHaveBeenCalled();
  expect(document.body.textContent).toContain(key("used"));
  expect(
    document.querySelector<HTMLInputElement>("input[readonly]")?.value,
  ).toBe("");
});

it("recovers an unfinished folder name after closing the compact dialog", async () => {
  await click("folder");
  await change("folder", "Draft");
  const close = Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent === i18n.t("common.close"),
  )!;
  await act(async () => close.click());
  await act(async () => host.querySelector("button")!.click());
  await click("folder");
  expect(
    document.querySelector<HTMLInputElement>(
      'input[aria-label="' + key("folder") + '"]',
    )?.value,
  ).toBe("Draft");
});

it("hides an unverified link on read failure and rechecks revocation before clipboard retry", async () => {
  const writeText = vi.fn();
  vi.stubGlobal(
    "navigator",
    Object.create(navigator, { clipboard: { value: { writeText } } }),
  );
  await pick();
  await click("createLink");
  await choose("account/bob");
  await click("createLink");
  bridge.invoke
    .mockRejectedValueOnce(Error("timeout"))
    .mockResolvedValueOnce({ access: [], more: false });
  const action = (key: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (b) => b.textContent === i18n.t(key),
    )!;
  await act(async () => action("lanReview.copy").click());
  expect(
    document.querySelector<HTMLInputElement>("input[readonly]")?.value,
  ).toBe("");
  expect(document.body.textContent).not.toContain(
    i18n.t("lanReview.copyFailed"),
  );
  await act(async () => action("common.retry").click());
  expect(document.body.textContent).toContain(key("linkUnavailable"));
  expect(writeText).not.toHaveBeenCalled();
});
it("keeps the disconnected source identified until a fresh listing succeeds", async () => {
  const peers = useChat.getState().peers;
  await change("incoming", "self/there");
  await pick();
  await act(async () => {
    useChat.setState({ peers: peers.map((p) => ({ ...p, online: false })) });
  });
  expect(document.querySelector("button[aria-pressed]")).toBeNull();
  await act(async () => {
    useChat.setState({ peers: [] });
  });
  expect(document.querySelector<HTMLSelectElement>("select")?.value).toBe(
    "self/there",
  );
  expect(document.querySelector("button[aria-pressed]")).toBeNull();
  expect(document.body.textContent).toContain(i18n.t("presence.offline"));
  bridge.invoke.mockClear();
  await act(async () => {
    useChat.setState({ peers });
  });
  expect(bridge.invoke).toHaveBeenCalledWith(
    "owner_drive_remote",
    expect.objectContaining({
      device: "there",
      action: expect.objectContaining({ op: "list" }),
    }),
  );
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain(file.name);
});
it("clears local search on Escape before closing the dialog", async () => {
  await change("search", "report");
  const field = document.querySelector<HTMLInputElement>(
    '[data-workspace-row="drive-search"]',
  )!;
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(field.isConnected).toBe(true);
  expect(field.value).toBe("");
});

it("uses the catalog parent in both search and destructive confirmation", async () => {
  bridge.invoke.mockResolvedValueOnce({
    entries: [
      { ...file, parent: "p1" },
      { ...file, id: "other", parent: "p2" },
    ],
    folders: { p1: "Design", p2: "Finance" },
    more: false,
    bytes: 84,
  });
  await change("search", "report");
  await click("search");
  const rows = document.querySelectorAll("button[aria-pressed]");
  expect(rows[0].textContent).toContain("Design");
  expect(rows[1].textContent).toContain("Finance");
  await pick(1);
  await click("trash");
  expect(document.body.textContent).toContain("Finance · #p2 / report.txt");
});
it("revokes the displayed URL on foreground revalidation after an external claim", async () => {
  await pick();
  await click("createLink");
  await choose("account/bob");
  await click("createLink");
  const input = document.querySelector<HTMLInputElement>("input[readonly]")!;
  expect(input.value).toContain("#secret");
  bridge.invoke.mockResolvedValueOnce({
    access: [["used:bob:1122", grantExpiry]],
    more: false,
  });
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(input.value).toBe("");
  expect(input.disabled).toBe(true);
  expect(document.body.textContent).toContain(key("used"));
});

it("drops a rejected trash confirmation when the refreshed file revision changed", async () => {
  await pick();
  await click("trash");
  bridge.invoke.mockRejectedValueOnce(Error("stale")).mockResolvedValueOnce({
    entries: [{ ...file, revision: 8 }],
    more: false,
    bytes: 42,
  });
  await click("trash");
  expect(document.querySelector("button[aria-pressed=true]")).toBeNull();
  expect(document.body.textContent).toContain(i18n.t("workspace.changedFile"));
  await pick();
  await click("trash");
  await click("trash");
  local("trash", { id: file.id, revision: 8 });
});

it("uses the account photo for a network copy and follows avatar ownership changes", async () => {
  const auth = useAuth.getState(),
    avatars = useAvatars.getState();
  const picture = "data:image/png;base64,YWJj";
  const replacement = "data:image/png;base64,ZGVm";
  try {
    await act(async () => {
      useAuth.setState({
        user: { ...auth.user, id: owner } as NonNullable<typeof auth.user>,
      });
      useAvatars.setState({
        owner,
        local: { there: "wrong-device" },
        received: { self: picture },
      });
    });
    await click("network");
    const photo = () =>
      document.querySelector<HTMLImageElement>(
        'li [data-drive-avatar="account"] img',
      );
    expect(photo()?.getAttribute("src")).toBe(picture);
    expect(
      document.querySelector('li [data-drive-avatar="office"] svg'),
    ).toBeTruthy();
    await act(async () => {
      useAvatars.setState({ local: { self: replacement } });
    });
    expect(photo()?.getAttribute("src")).toBe(replacement);
    await act(async () => {
      useAvatars.setState({ owner: "other" });
    });
    expect(photo()).toBeNull();
    expect(
      document.querySelector('li [data-drive-avatar="account"] svg'),
    ).toBeTruthy();
  } finally {
    await act(async () => {
      useAuth.setState(auth);
      useAvatars.setState(avatars);
    });
  }
});

it("keeps the current page after trash and falls back when its last file leaves", async () => {
  bridge.invoke.mockResolvedValueOnce({ entries: [file, folder], more: false });
  await click("next");
  await pick();
  await click("trash");
  bridge.invoke
    .mockResolvedValueOnce({})
    .mockResolvedValueOnce({ entries: [folder] });
  await click("trash");
  expect(bridge.invoke.mock.calls.slice(-1)[0]?.[1].action.offset).toBe(100);
  await pick();
  await click("trash");
  bridge.invoke
    .mockResolvedValueOnce({})
    .mockResolvedValueOnce({ entries: [] });
  await click("trash");
  expect(
    bridge.invoke.mock.calls.slice(-2).map(([, p]) => p.action.offset),
  ).toEqual([100, 0]);
});

it("keeps a network filter bound to its account when a device changes owners", async () => {
  await click("network");
  await change("sources", "self/there");
  expect(
    document.querySelector('li [data-drive-avatar="account"]'),
  ).toBeTruthy();
  await act(async () => {
    useChat.setState({
      peers: useChat
        .getState()
        .peers.map((peer) =>
          peer.user_id === "there"
            ? { ...peer, account_id: "bob", name: "Bob" }
            : peer,
        ),
    });
  });
  expect(document.querySelector('li [data-drive-avatar="account"]')).toBeNull();
  await click("reload");
  const source = document.querySelector<HTMLSelectElement>(
    'select[aria-label="' + key("sources") + '"]',
  )!;
  expect(source.value).toBe("self/there");
  expect(source.selectedOptions[0].textContent).toContain(
    i18n.t("presence.offline"),
  );
  expect(document.querySelector('li [data-drive-avatar="account"]')).toBeNull();
  await change("sources", "bob/there");
  expect(
    document.querySelector('li [data-drive-avatar="account"]'),
  ).toBeTruthy();
});

it("keeps the exact revision selected across a page boundary after a rejected trash", async () => {
  await pick();
  await click("trash");
  bridge.invoke
    .mockClear()
    .mockRejectedValueOnce(Error("busy"))
    .mockResolvedValueOnce({ entries: [folder], more: true })
    .mockResolvedValueOnce({ entries: [file] })
    .mockResolvedValueOnce({ entries: [file] });
  await click("trash");
  expect(
    bridge.invoke.mock.calls.map(([, p]) => [p.action.op, p.action.offset]),
  ).toEqual([
    ["trash", undefined],
    ["list", 0],
    ["list", 100],
    ["list", 100],
  ]);
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain(file.name);
});

it("parks the network queue while hidden and resumes once without polling", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  let finish!: (page: unknown) => void;
  bridge.invoke.mockClear().mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  try {
    await click("network");
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    visibility.mockReturnValue("hidden");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      finish({ entries: [file] });
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    visibility.mockReturnValue("visible");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      window.dispatchEvent(new Event("focus"));
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    expect(bridge.invoke.mock.calls.map(([, args]) => args.device)).toEqual([
      "relay",
      "there",
    ]);
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
  } finally {
    visibility.mockRestore();
  }
});

it("publishes the first network result immediately and batches later pages on a fixed deadline", async () => {
  const peer = useChat.getState().peers[0];
  await act(async () => {
    useChat.setState({
      peers: Array.from({ length: 20 }, (_, i) => ({
        ...peer,
        user_id: "office-" + i,
      })),
    });
  });
  let finish!: (page: unknown) => void;
  bridge.invoke.mockClear().mockImplementation(async (_, { device }) => {
    if (device === "office-19")
      return new Promise((resolve) => {
        finish = resolve;
      });
    return { entries: [{ ...file, name: device + ".txt" }] };
  });
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "performance", "Date"],
  });
  try {
    await click("network");
    expect(bridge.invoke).toHaveBeenCalledTimes(20);
    const count = () => document.querySelectorAll("[data-drive-file]").length;
    expect(count()).toBe(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(79);
    });
    expect(count()).toBe(1);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1);
    });
    expect(count()).toBe(19);
    await act(async () => {
      finish({ entries: [file] });
    });
    expect(count()).toBe(20);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(60000);
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(20);
  } finally {
    vi.useRealTimers();
  }
});

it.each([false, true])(
  "parks placement between files and retires hidden work on navigation (%s)",
  async (navigate) => {
    const visibility = vi.spyOn(document, "visibilityState", "get");
    let finish!: () => void;
    const held = new Promise<void>((resolve) => {
      finish = resolve;
    });
    bridge.invoke
      .mockClear()
      .mockResolvedValueOnce({
        entries: [file, { ...file, id: "second" }],
        protection: [
          [file.id, 0],
          ["second", 0],
        ],
        bytes: 84,
      })
      .mockImplementationOnce(() => held);
    const operations = () =>
      bridge.invoke.mock.calls.map(([, p]) => p.action.op);
    try {
      await click("files");
      expect(operations()).toEqual(["list", "place"]);
      visibility.mockReturnValue("hidden");
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
        finish();
      });
      expect(operations()).toEqual(["list", "place"]);
      if (navigate) await click("bin");
      visibility.mockReturnValue("visible");
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
        window.dispatchEvent(new Event("focus"));
      });
      expect(operations()).toEqual(
        navigate
          ? ["list", "place", "list"]
          : ["list", "place", "place", "list"],
      );
    } finally {
      visibility.mockRestore();
      finish();
    }
  },
);

it("counts a failed source, retries once after reconnection and distinguishes an empty reply", async () => {
  const peer = {
    ...useChat.getState().peers[1],
    name: "Duncan",
    account_id: "duncan",
  };
  const roster = async (online: boolean, account_id = "duncan") => {
    await act(async () =>
      useChat.setState({ peers: [{ ...peer, online, account_id }] }),
    );
  };
  await roster(true);
  bridge.invoke
    .mockClear()
    .mockRejectedValueOnce(Error("private native details"))
    .mockRejectedValueOnce({ kind: "invalid-input", message: "Drive is busy" })
    .mockResolvedValue({ entries: [], more: false });
  await click("network");
  const text = () => document.body.textContent!;
  expect(text()).toContain(i18n.t("meshDrive.scanSources", { sources: 1 }));
  expect(text()).toContain(key("listingUnavailable"));
  expect(text()).not.toContain("private native details");
  expect(text()).not.toContain(key("empty"));
  expect(text()).not.toContain(key("noAccessible"));
  expect(
    document.querySelector("details[open] [data-drive-avatar=account]"),
  ).toBeTruthy();
  await roster(true);
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
  await roster(false);
  expect(text()).toContain(key("noDevices"));
  await roster(true);
  expect(text()).toContain(key("listingBusy"));
  await roster(true);
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await act(async () =>
    document.querySelector<HTMLButtonElement>("details button")!.click(),
  );
  expect(text()).toContain(key("noAccessible"));
  expect(document.querySelector("details")).toBeNull();
  await roster(false);
  await roster(true);
  expect(bridge.invoke).toHaveBeenCalledTimes(3);
});

it("never accepts a disconnected page or retries it against a different account", async () => {
  const peer = useChat.getState().peers[1];
  await act(async () => useChat.setState({ peers: [peer] }));
  let finish!: (result: unknown) => void;
  bridge.invoke.mockClear().mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await click("network");
  await act(async () => {
    useChat.setState({ peers: [] });
    useChat.setState({ peers: [{ ...peer, account_id: "replacement" }] });
    finish({ entries: [file] });
  });
  expect(document.body.textContent).not.toContain(file.name);
  expect(bridge.invoke).toHaveBeenCalledTimes(1);
});

it("shows a deadline failure and drains the old listing before recovery", async () => {
  const peer = useChat.getState().peers[1];
  await act(async () => useChat.setState({ peers: [peer] }));
  let finish!: (result: unknown) => void;
  bridge.invoke
    .mockClear()
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({
      entries: [{ ...file, name: "fresh.txt" }],
      more: false,
    });
  vi.useFakeTimers({
    toFake: ["setTimeout", "clearTimeout", "performance", "Date"],
  });
  try {
    await click("network");
    await act(async () => {
      await vi.advanceTimersByTimeAsync(10000);
    });
    expect(document.body.textContent).toContain(key("listingTimeout"));
    await act(async () => {
      useChat.setState({ peers: [] });
      useChat.setState({ peers: [peer] });
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    await act(async () => finish({ entries: [file] }));
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).toContain("fresh.txt");
    expect(document.body.textContent).not.toContain(file.name);
    expect(document.body.textContent).not.toContain(key("listingTimeout"));
  } finally {
    vi.useRealTimers();
  }
});

it("filters a sharing pause without hiding other sources or treating it as a failed request", async () => {
  bridge.invoke
    .mockClear()
    .mockResolvedValueOnce({ entries: [file], more: false })
    .mockResolvedValueOnce({
      entries: [],
      more: false,
      sharing_disabled: true,
    });
  await click("network");
  expect(document.body.textContent).toContain(file.name);
  expect(document.body.textContent).not.toContain(key("sharingOff"));
  expect(document.querySelector("details")).toBeNull();
  expect(document.body.textContent).toContain(
    i18n.t("meshDrive.results", { shown: 1, total: 1, sources: 1, pending: 0 }),
  );
});

it("clears a source paused between pages and finds it again on refresh", async () => {
  const peer = useChat.getState().peers[1];
  await act(async () => useChat.setState({ peers: [peer] }));
  bridge.invoke
    .mockClear()
    .mockResolvedValueOnce({ entries: [file], more: true })
    .mockResolvedValueOnce({ entries: [], more: false, sharing_disabled: true })
    .mockResolvedValueOnce({ entries: [file], more: false });
  await click("network");
  await click("moreFiles");
  expect(document.body.textContent).toContain(key("sharingOff"));
  expect(document.body.textContent).not.toContain(file.name);
  expect(document.querySelector("details")).toBeNull();
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await click("reload");
  expect(document.body.textContent).toContain(file.name);
  expect(document.body.textContent).not.toContain(key("sharingOff"));
});

it("explains a sharing pause when browsing an individual device", async () => {
  bridge.invoke.mockResolvedValueOnce({
    entries: [],
    more: false,
    sharing_disabled: true,
  });
  await change("incoming", "self/there");
  expect(document.body.textContent).toContain(key("sharingOff"));
  expect(document.body.textContent).not.toContain(key("empty"));
  expect(document.querySelector("[role=alert]")).toBeNull();
});

it("returns from a search result folder to its exact query and selected row", async () => {
  await change("search", "Plans");
  await click("search");
  await pick(1);
  await click("open");
  local("list", { parent: "dir", query: "" });
  await click("back");
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive", {
    owner,
    action: { op: "list", parent: "", trash: false, query: "Plans", offset: 0 },
  });
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain("Plans");
});

it("revalidates the visible network window after suspension and drops removed sources", async () => {
  const { DriveNetwork } = await import("./DriveNetwork");
  const { WorkspaceProvider } = await import("../WorkspacePanel");
  const { Dialog } = await import("@/components/ui/dialog");
  const leave = vi.fn();
  const render = (mode: "hidden" | "visible") =>
    act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(
            WorkspaceProvider,
            { value: true },
            createElement(Activity, {
              mode,
              children: createElement(DriveNetwork, {
                owner,
                channels: [],
                busy: false,
                error: "",
                notice: "",
                leave,
                transfer: vi.fn(),
              }),
            }),
          ),
        ),
      ),
    );
  let version = 1;
  bridge.invoke
    .mockClear()
    .mockImplementation(async (_, { device, action }) => ({
      entries: [
        {
          ...file,
          id: device,
          name: device + version + ".txt",
          size: device === "relay" ? 100 : 1,
          access_mask: 2,
        },
      ],
      more: !action.offset,
    }));
  await render("visible");
  expect(host.textContent).toContain("relay1.txt");
  await change("order", "name");
  expect(host.querySelector("li")?.textContent).toContain("relay1.txt");
  await change("order", "size");
  expect(host.querySelector("li")?.textContent).toContain("relay1.txt");
  await change("order", "modified");
  const pane = host.querySelector<HTMLElement>("[data-workspace-panel]")!;
  const keydown = (el: Element, key: string) =>
    act(async () => {
      el.dispatchEvent(
        new KeyboardEvent("keydown", { key, cancelable: true, bubbles: true }),
      );
    });
  await keydown(pane, "PageDown");
  pane.scrollTop = 12;
  pane.dispatchEvent(new Event("scroll"));
  const row = pane.querySelector<HTMLElement>("[data-drive-file]")!;
  vi.spyOn(row, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 20, 100, 35),
  );
  await render("hidden");
  version = 2;
  const peers = useChat.getState().peers;
  await act(async () => useChat.setState({ peers: peers.slice(0, 1) }));
  await render("visible");
  expect(host.textContent).toContain("relay2.txt");
  expect(host.textContent).not.toContain("there1.txt");
  expect(bridge.invoke.mock.calls.map(([, args]) => args.device)).toEqual([
    "relay",
    "there",
    "relay",
    "relay",
  ]);
  const search = host.querySelector("input")!;
  await change("findLoaded", "relay");
  await keydown(search, "Enter");
  expect(bridge.invoke.mock.calls.slice(-1)[0][1].action.offset).toBe(20);
  await keydown(search, "Escape");
  expect(search.value).toBe("");
  expect(leave).not.toHaveBeenCalled();
  await act(async () =>
    pane
      .querySelector<HTMLButtonElement>('[data-workspace-row^="source:"]')!
      .click(),
  );
  expect(leave).toHaveBeenCalledWith(
    expect.objectContaining({ device: "relay" }),
    undefined,
  );
  await keydown(pane, "Escape");
  expect(leave).toHaveBeenLastCalledWith();
});

it("restores the exact grant, bounds saved scroll offsets and cancels a removal without mutation", async () => {
  const { DriveAccess } = await import("./DriveAccess");
  const scroll = {
    current: new Map(Array.from({ length: 32 }, (_, i) => [i + 1, i])),
  };
  const remember = vi.fn();
  const onChange = vi.fn();
  const props = {
    entry: file,
    owner,
    trash: false,
    targets: [],
    remember,
    scroll,
    onChange,
    working: vi.fn(),
    onClose: vi.fn(),
    position: { offset: 0, recipient: "bob" },
  };
  await act(async () => root.render(createElement(DriveAccess, props)));
  const target = button("remove");
  expect(document.activeElement).toBe(target);
  const pane = host.querySelector<HTMLElement>("div.overflow-auto")!;
  pane.scrollTop = 44;
  pane.dispatchEvent(new Event("scroll"));
  expect(scroll.current.size).toBe(32);
  expect(scroll.current.get(0)).toBe(44);
  expect(scroll.current.has(1)).toBe(false);
  await click("remove");
  await act(async () => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(target);
  expect(onChange).not.toHaveBeenCalled();
  await click("remove");
  bridge.invoke.mockRejectedValueOnce(Error("access changed"));
  await confirmRemoval();
  expect(host.textContent).toContain("access changed");
  await act(async () => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(host.textContent).not.toContain("access changed");
  expect(onChange).not.toHaveBeenCalled();
});
it("rechecks a vanished grant page from the beginning and refocuses the read-only review", async () => {
  const { DriveAccess } = await import("./DriveAccess");
  const remember = vi.fn();
  const original = bridge.invoke.getMockImplementation()!;
  bridge.invoke.mockImplementation(async (cmd, args) =>
    args.action.offset ? { access: [], more: false } : original(cmd, args),
  );
  await act(async () =>
    root.render(
      createElement(DriveAccess, {
        entry: file,
        owner,
        trash: false,
        targets: [],
        readOnly: true,
        remember,
        onChange: vi.fn(),
        working: vi.fn(),
        onClose: vi.fn(),
      }),
    ),
  );
  await click("next");
  expect(remember).toHaveBeenLastCalledWith({ offset: 0, recipient: "" });
  expect(host.querySelector('[title="bob"]')).toBeTruthy();
  expect(document.activeElement).toBe(host.querySelector("section"));
});

async function library(
  drafts: import("./DriveContents").NameDrafts = new Map(),
) {
  const { default: Contents } = await import("./DriveContents");
  const { DrivePlacement } = await import("./drivePlacement");
  const { WorkspaceProvider } = await import("../WorkspacePanel");
  const { Dialog } = await import("@/components/ui/dialog");
  const placement = new DrivePlacement(vi.fn());
  const render = (mode: "hidden" | "visible") =>
    act(async () =>
      root.render(
        createElement(
          Dialog,
          { open: true },
          createElement(
            WorkspaceProvider,
            { value: true },
            createElement(Activity, {
              mode,
              children: createElement(Contents, {
                owner,
                drafts,
                placement,
                accounts: [
                  { account_id: "bob", names: ["Bob"], device_count: 1 },
                ],
                channels: [],
              }),
            }),
          ),
        ),
      ),
    );
  await render("visible");
  return render;
}
async function escape(target: Element) {
  await act(async () => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
}
const byText = (label: string) =>
  [...host.querySelectorAll("button")].find((b) => b.textContent === label)!;
it.each(["missing", "changed", "adjacent"])(
  "rechecks a %s source after suspending a move inside another folder",
  async (state) => {
    const show = await library();
    await pick();
    await click("move");
    await pick(1);
    await show("hidden");
    bridge.invoke.mockClear().mockImplementation(async (_, { action }) => {
      if (action.op !== "list") return {};
      if (action.parent)
        return { entries: [], more: false, trail: [["dir", "Updated plans"]] };
      return {
        entries:
          action.offset && state !== "missing"
            ? [{ ...file, revision: state === "changed" ? 8 : 7 }]
            : [folder],
        more: !action.offset,
      };
    });
    await show("visible");
    local("list", { parent: "", offset: 100 });
    expect(host.textContent).toContain("Updated plans");
    if (state === "adjacent") {
      expect(button("here").disabled).toBe(false);
      await escape(host.querySelector("[data-workspace-panel]")!);
      expect(
        host.querySelector("button[aria-pressed=true]")?.textContent,
      ).toContain(file.name);
    } else {
      expect(host.textContent).toContain(i18n.t("workspace.changedFile"));
      expect(byText(key("here"))).toBeUndefined();
    }
    expect(
      bridge.invoke.mock.calls.every(([, args]) => args.action.op === "list"),
    ).toBe(true);
  },
);
it("keeps unfinished names on Escape and drops one only after explicit confirmation", async () => {
  const drafts = new Map();
  await library(drafts);
  await click("folder");
  await change("folder", "Review");
  const field = host.querySelector<HTMLInputElement>(
    "form input[aria-label='" + key("folder") + "']",
  )!;
  await escape(field);
  expect(drafts.size).toBe(1);
  const discard = () => byText(i18n.t("workspace.discard"));
  const disclosure = discard().closest("details")!;
  disclosure.open = true;
  await change("folder", "Revised");
  const saved = disclosure.querySelector("input")!;
  await act(async () => {
    saved.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  });
  expect(saved.selectionEnd).toBe(7);
  expect(saved.selectionStart).toBe(0);
  await act(async () => discard().click());
  await escape(discard());
  expect(document.activeElement).toBe(discard());
  expect(drafts.size).toBe(1);
  await escape(saved);
  expect(disclosure.open).toBe(false);
  disclosure.open = true;
  await act(async () => discard().click());
  await act(async () => byText(i18n.t("nearby.confirmDraft")).click());
  expect(drafts.size).toBe(0);
  expect(host.contains(disclosure)).toBe(false);
});
it("protects parked names at capacity and cancels a pending store removal before closing its disclosure", async () => {
  const drafts = new Map(
    Array.from({ length: 16 }, (_, i) => [
      JSON.stringify(["folder", "dir" + i, null]),
      { name: "folder " + i, range: null },
    ]),
  );
  await library(drafts);
  await click("folder");
  expect(host.textContent).toContain(i18n.t("workspace.nameLimit"));
  expect(drafts.size).toBe(16);
  const trigger = button("removeStore");
  const details = trigger.closest("details")!;
  details.open = true;
  await click("removeStore");
  await escape(trigger);
  expect(document.activeElement).toBe(trigger);
  expect(details.open).toBe(true);
  await escape(trigger);
  expect(details.open).toBe(false);
  expect(bridge.invoke).not.toHaveBeenCalledWith(
    "owner_drive",
    expect.objectContaining({
      action: expect.objectContaining({ op: "removeStore" }),
    }),
  );
});
it("preserves a rename as a draft when its revision disappears while parked", async () => {
  const drafts = new Map();
  const show = await library(drafts);
  await pick();
  await click("rename");
  await change("rename", "proposed.txt");
  await show("hidden");
  bridge.invoke.mockResolvedValueOnce({ entries: [], bytes: 0, more: false });
  await show("visible");
  await act(async () => byText(i18n.t("workspace.keepName")).click());
  expect([...drafts.values()]).toContainEqual(
    expect.objectContaining({ name: "proposed.txt" }),
  );
});

it("queues a failed source for the next window and requires explicit confirmation before replacing results", async () => {
  bridge.invoke
    .mockClear()
    .mockRejectedValueOnce(Error("offline"))
    .mockImplementation(async (_, { device, action }) => ({
      entries: Array.from({ length: 20 }, (_, i) => ({
        ...file,
        id: device + (i + action.offset),
        name: device + (i + action.offset) + ".txt",
      })),
      more: true,
    }));
  await click("network");
  await change("findLoaded", "absent");
  const search = document.querySelector<HTMLInputElement>(
    'input[aria-label="' + key("findLoaded") + '"]',
  )!;
  const enter = () =>
    act(async () => {
      search.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  for (let page = 0; page < 5; page++) await enter();
  expect(bridge.invoke).toHaveBeenCalledTimes(101);
  await enter();
  expect(document.activeElement).toBe(button("nextWindow"));
  await act(async () => {
    button("retryNext").focus();
    button("retryNext").click();
  });
  expect(bridge.invoke).toHaveBeenCalledTimes(101);
  await click("nextWindow");
  expect(bridge.invoke.mock.calls[101][1]).toMatchObject({
    device: "relay",
    action: { offset: 0 },
  });
  await change("findLoaded", "");
  expect(document.body.textContent).toContain("relay0.txt");
  expect(document.body.textContent).not.toContain("there0.txt");
  expect(document.querySelectorAll("[data-drive-file]")).toHaveLength(60);
  await click("moreFiles");
  expect(document.querySelectorAll("[data-drive-file]")).toHaveLength(120);
});

it("returns from repeated listing failures to the first available result", async () => {
  bridge.invoke
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce({ entries: [file] })
    .mockRejectedValueOnce(Error("Native read timed out"));
  await click("network");
  const details = document.querySelector("details[open]")!;
  const retry = details.querySelector<HTMLButtonElement>("button[aria-label]")!;
  await act(async () => retry.click());
  expect(document.body.textContent).toContain(file.name);
  const row = document.querySelector<HTMLElement>("[data-drive-file]")!;
  row.scrollIntoView = vi.fn();
  await click("resumeTop");
  expect(row.scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
  expect(row.contains(document.activeElement)).toBe(true);
});

it.each(["revoked", "expired", "invalid"])(
  "keeps a %s bearer link off the clipboard",
  async (reason) => {
    const writeText = vi.fn();
    vi.stubGlobal(
      "navigator",
      Object.create(navigator, { clipboard: { value: { writeText } } }),
    );
    await pick();
    await click("createLink");
    await choose("bearer/*");
    if (reason === "invalid")
      bridge.invoke.mockResolvedValueOnce({
        link: "meshdrive://publisher/report",
      });
    await click("createLink");
    bridge.invoke.mockResolvedValueOnce({
      access: [["once:*:1122", reason === "revoked" ? null : Date.now() - 1]],
      more: false,
    });
    const copy = [...document.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("lanReview.copy"),
    )!;
    await act(async () => copy.click());
    expect(document.body.textContent).toContain(
      reason === "invalid" ? i18n.t("common.loadFailed") : key("linkExpired"),
    );
    expect(writeText).not.toHaveBeenCalled();
  },
);

it("stops page synchronization at the first completed file after leaving the workspace", async () => {
  const show = await library();
  bridge.invoke.mockResolvedValueOnce({
    entries: [file, { ...file, id: "next", name: "new.txt" }],
  });
  await change("incoming", "self/there");
  let finish!: (value: object) => void;
  bridge.invoke.mockClear().mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await click("sync");
  await show("hidden");
  await act(async () => finish({}));
  await show("visible");
  expect(
    bridge.invoke.mock.calls.filter(([, args]) => args.action.op === "save"),
  ).toHaveLength(1);
  expect(host.textContent).toContain(key("syncInterrupted"));
  expect(host.textContent).toContain("1/2");
});

it("rejects a suspended rename when the sharing scope changes on the same revision", async () => {
  const show = await library();
  await pick();
  await click("rename");
  await change("rename", "private.txt");
  await show("hidden");
  bridge.invoke.mockImplementation(async (_, { action }) =>
    action.op === "list"
      ? { entries: [{ ...file, shared: false }] }
      : { access: [] },
  );
  await show("visible");
  expect(host.textContent).toContain(i18n.t("workspace.sharingChanged"));
  expect(
    bridge.invoke.mock.calls.some(([, args]) => args.action.op === "rename"),
  ).toBe(false);
});

it("cancels creation before the network request, then reloads the file selection", async () => {
  await pick();
  await click("createLink");
  bridge.invoke.mockClear();
  await click("back");
  local("list");
  expect(
    bridge.invoke.mock.calls.some(
      ([, args]) => args.action.op === "createLink",
    ),
  ).toBe(false);
  expect(
    document.querySelector("button[aria-pressed=true]")?.textContent,
  ).toContain(file.name);
});

it("opens the device named in a network result", async () => {
  await click("network");
  const source = document.querySelector<HTMLButtonElement>(
    '[data-workspace-row^="source:"]',
  )!;
  bridge.invoke.mockClear();
  await act(async () => source.click());
  expect(bridge.invoke).toHaveBeenCalledWith(
    "owner_drive_remote",
    expect.objectContaining({
      source: "office",
      device: "relay",
      action: expect.objectContaining({ op: "list" }),
    }),
  );
});

it("closes nested controls in order before backing out of the library", async () => {
  await click("backupMenu");
  await escape(button("backup"));
  await pick();
  await click("move");
  await escape(button("here"));
  expect(document.body.textContent).not.toContain(key("here"));
  await click("rename");
  const field = document.querySelector<HTMLInputElement>(
    "form input[aria-label='" + key("rename") + "']",
  )!;
  await change("rename", "replacement");
  await change("rename", file.name);
  await escape(field);
  expect(document.body.contains(field)).toBe(false);
});

it("allows cancelling a recipient choice without sending after losing the listing", async () => {
  const show = await library();
  await pick();
  await click("send");
  await choose("account/bob");
  await show("hidden");
  bridge.invoke.mockRejectedValueOnce(Error("no listing"));
  await show("visible");
  expect(host.textContent).toContain("no listing");
  await act(async () => byText(i18n.t("common.cancel")).click());
  expect(
    bridge.invoke.mock.calls.some(([cmd]) => cmd === "owner_drive_send_copy"),
  ).toBe(false);
});
it("retries failed history, cancels a pending replacement and refreshes after a stale deletion", async () => {
  await library();
  await pick();
  bridge.invoke.mockRejectedValueOnce(Error("offline history"));
  await click("versions");
  expect(host.textContent).toContain("offline history");
  await act(async () => byText(i18n.t("common.retry")).click());
  await click("replace");
  await escape(button("replace"));
  expect(bridge.open).not.toHaveBeenCalled();
  await click("deleteVersion");
  bridge.invoke.mockRejectedValueOnce(Error("obsolete"));
  await click("deleteVersion");
  expect(host.textContent).toContain("obsolete");
  bridge.invoke.mockClear();
  await act(async () => byText(i18n.t("nearby.refresh")).click());
  local("list");
  expect(host.textContent).not.toContain("obsolete");
});
it.each(["input", "escape"])(
  "returns from search via %s and restores reading position",
  async (via) => {
    await library();
    const pane =
      host.querySelector<HTMLElement>("[data-reading-row]")!.parentElement!;
    Object.defineProperties(pane, {
      clientHeight: { value: 200 },
      scrollHeight: { value: 500 },
    });
    pane.scrollTop = 120;
    pane.dispatchEvent(new Event("scroll"));
    await change("search", "report");
    await click("search");
    const field = host.querySelector<HTMLInputElement>(
      '[data-workspace-row="drive-search"]',
    )!;
    if (via === "escape") await escape(field);
    else await change("search", "");
    expect(field.value).toBe("");
    expect(host.textContent).toContain(folder.name);
    expect(pane.scrollTop).toBe(120);
  },
);

it("waits for a timed-out native request to drain before resuming the next source", async () => {
  vi.useFakeTimers({
    toFake: ["Date", "performance", "setTimeout", "clearTimeout"],
  });
  let finish!: (value: object) => void;
  bridge.invoke
    .mockClear()
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValue({ entries: [{ ...file, name: "second.txt" }] });
  try {
    await click("network");
    await act(async () => vi.advanceTimersByTimeAsync(20001));
    expect(document.body.textContent).toContain(key("listingBusy"));
    expect(bridge.invoke).toHaveBeenCalledTimes(1);
    await act(async () => finish({ entries: [file] }));
    const retry = document.querySelector<HTMLButtonElement>(
      "[role=alert] [data-restore-results]",
    )!;
    await act(async () => retry.click());
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    expect(document.body.textContent).not.toContain(file.name);
    expect(document.body.textContent).toContain("second.txt");
  } finally {
    vi.useRealTimers();
  }
});

it("restarts grant pagination if the reviewed summary expires while the next page loads", async () => {
  const { DriveAccess } = await import("./DriveAccess");
  const remember = vi.fn();
  vi.useFakeTimers({
    toFake: ["Date", "performance", "setTimeout", "clearTimeout"],
  });
  try {
    const expiry = Date.now() + 1000;
    bridge.invoke.mockImplementation(async (_, { action }) => {
      if (action.offset) {
        vi.setSystemTime(expiry + 1);
        return { access: [["later", expiry + 10000]], more: false };
      }
      return {
        access: [
          ["temporary", expiry],
          ["permanent", null],
        ],
        more: true,
      };
    });
    await act(async () =>
      root.render(
        createElement(DriveAccess, {
          entry: file,
          owner,
          trash: false,
          targets: [],
          readOnly: true,
          remember,
          onChange: vi.fn(),
          working: vi.fn(),
          onClose: vi.fn(),
        }),
      ),
    );
    await click("next");
    expect(remember).toHaveBeenLastCalledWith({ offset: 0, recipient: "" });
    expect(host.textContent).not.toContain("temporary");
    expect(host.textContent).toContain("permanent");
  } finally {
    vi.useRealTimers();
  }
});

it.each(["retry", "back"])(
  "offers %s after a resumed link loses its source listing",
  async (action) => {
    const show = await library();
    await pick();
    await click("createLink");
    await choose("account/bob");
    await show("hidden");
    const base = bridge.invoke.getMockImplementation()!;
    bridge.invoke.mockImplementation(async (cmd, args) => {
      if (args.action.op === "list") {
        bridge.invoke.mockImplementation(base);
        throw Error("offline listing");
      }
      return base(cmd, args);
    });
    await show("visible");
    expect(host.textContent).toContain("offline listing");
    if (action === "retry") {
      await act(async () => byText(i18n.t("common.retry")).click());
      expect(
        host.querySelector<HTMLInputElement>('input[value="account/bob"]')
          ?.checked,
      ).toBe(true);
    } else {
      await click("back");
      expect(host.textContent).toContain(file.name);
    }
    expect(
      bridge.invoke.mock.calls.some(([, p]) => p.action.op === "createLink"),
    ).toBe(false);
  },
);

it("rechecks the grant summary on an explicit retry after a failed read", async () => {
  await pick();
  bridge.invoke.mockRejectedValueOnce(Error("grant read failed"));
  await click("access");
  expect(document.body.textContent).toContain("grant read failed");
  const retry = document.querySelector<HTMLButtonElement>(
    "[role=alert] button",
  )!;
  await act(async () => retry.click());
  expect(document.body.textContent).not.toContain("grant read failed");
  expect(document.querySelector('[title="bob"]')).toBeTruthy();
});

it("reports a failed revocation to the workspace after the initiating review retires", async () => {
  const show = await library();
  await pick();
  await click("access");
  await click("remove");
  let fail!: (error: Error) => void;
  bridge.invoke.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  await confirmRemoval();
  await show("hidden");
  await act(async () => fail(Error("grant revision changed")));
  await show("visible");
  expect(host.textContent).toContain("grant revision changed");
  expect(
    bridge.invoke.mock.calls.filter(([, a]) => a.action.op === "removeGrant"),
  ).toHaveLength(1);
});

it("rejects expired grants both before and during a slow clipboard check", async () => {
  vi.useFakeTimers({ toFake: ["Date"] });
  try {
    await pick();
    await click("createLink");
    await choose("account/bob");
    await click("createLink");
    const copy = () =>
      [...document.querySelectorAll("button")].find(
        (b) => b.textContent === i18n.t("lanReview.copy"),
      )!;
    bridge.invoke.mockImplementationOnce(async () => {
      vi.setSystemTime(Date.now() + 86400001);
      return { access: [["once:bob:1122", Date.now() + 10000]], more: false };
    });
    await act(async () => copy().click());
    expect(document.body.textContent).toContain(key("linkExpired"));
    await click("createLink");
    await click("createLink");
    vi.setSystemTime(Date.now() + 86400001);
    bridge.invoke.mockClear();
    await act(async () => copy().click());
    expect(bridge.invoke).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain(key("linkExpired"));
  } finally {
    vi.useRealTimers();
  }
});

it("keeps a selected recipient visible above a partial match and reveals offscreen selections", async () => {
  const { DriveAudience } = await import("./DriveAudience");
  const choices = [
    { id: "account/first", label: "Alex" },
    { id: "account/second", label: "Alex" },
    { id: "account/last", label: "Other" },
  ];
  const onChange = vi.fn();
  const render = (value: string) =>
    act(async () =>
      root.render(createElement(DriveAudience, { value, choices, onChange })),
    );
  await render("");
  const field = host.querySelector<HTMLInputElement>("input[type=search]")!;
  const rows = () => Array.from(host.querySelectorAll("label"));
  expect(rows()[0].textContent).toContain("first");
  const pane = rows()[0].parentElement!;
  pane.getBoundingClientRect = () => new DOMRect(0, 30, 300, 100);
  rows()[2].getBoundingClientRect = () => new DOMRect(0, 140, 300, 30);
  rows()[0].getBoundingClientRect = () => new DOMRect(0, 10, 300, 30);
  await render("account/last");
  expect(pane.scrollTop).toBe(40);
  pane.dispatchEvent(new Event("scroll"));
  await render("account/first");
  expect(pane.scrollTop).toBe(20);
  await render("account/last");
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(field, "Alex");
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(
      new KeyboardEvent("keydown", { key: "a", bubbles: true }),
    );
  });
  expect(rows()[0].querySelector("input")?.value).toBe("account/last");
  await escape(field);
  expect(field.value).toBe("");
  await render("");
  expect(host.querySelector("input:checked")).toBeNull();
});

it("does not transfer a recipient choice to a changed file revision", async () => {
  const show = await library();
  await pick();
  await click("send");
  await choose("account/bob");
  await show("hidden");
  bridge.invoke.mockResolvedValueOnce({
    entries: [{ ...file, revision: 8 }],
    more: false,
  });
  await show("visible");
  expect(host.textContent).toContain(i18n.t("workspace.changedFile"));
  await pick();
  await click("send");
  expect(host.textContent).toContain(i18n.t("workspace.previousRecipient"));
  expect(host.querySelector("input:checked")).toBeNull();
  expect(button("send").disabled).toBe(true);
});

it("restores the original folder and saved row when a move is interrupted at its source", async () => {
  const show = await library();
  const pane =
    host.querySelector<HTMLElement>("[data-reading-row]")!.parentElement!;
  Object.defineProperties(pane, {
    clientHeight: { value: 180 },
    scrollHeight: { value: 540 },
  });
  pane.scrollTop = 120;
  pane.dispatchEvent(new Event("scroll"));
  await pick();
  await pick();
  await click("move");
  await pick();
  expect(button("here").disabled).toBe(false);
  await show("hidden");
  pane.scrollTop = 0;
  await show("visible");
  expect(pane.scrollTop).toBe(120);
  await click("cancel");
  expect(host.querySelector("[aria-pressed=true]")?.textContent).toContain(
    file.name,
  );
});

it("isolates a network transfer failure from a rejected local revocation", async () => {
  await click("network");
  bridge.invoke.mockRejectedValueOnce(Error("transfer denied"));
  await click("saveIn");
  expect(document.body.textContent).toContain("transfer denied");
  expect(document.body.textContent).toContain("#report");
  await click("back");
  await pick();
  await click("revoke");
  bridge.invoke.mockRejectedValueOnce(Error("scope changed"));
  await click("revoke");
  expect(document.body.textContent).toContain("scope changed");
  expect(document.body.textContent).toContain(file.name);
});

it("discards a late picker path after leaving the workspace and checks the listing again", async () => {
  const show = await library();
  let finish!: (path: string) => void;
  bridge.open.mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  await click("import");
  await show("hidden");
  await show("visible");
  bridge.invoke.mockClear();
  await act(async () => finish("/old"));
  local("list");
  expect(
    bridge.invoke.mock.calls.some(([, p]) => p.action.op === "import"),
  ).toBe(false);
});

it("clears a nested search without leaving the current folder", async () => {
  await pick(1);
  await click("open");
  await change("search", "docs");
  await click("search");
  expect(document.body.textContent).toContain(
    key("searchScope") + " · " + key("files") + " / Plans",
  );
  const clear = [...document.querySelectorAll("button")].find((b) =>
    b.textContent?.includes(i18n.t("help.clearSearch")),
  )!;
  bridge.invoke.mockClear();
  await act(async () => clear.click());
  local("list", { parent: "dir", query: "" });
});

it("conceals a reusable link while hidden and checks the exact grant before restoring without copying", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  const writeText = vi.fn();
  vi.stubGlobal(
    "navigator",
    Object.create(navigator, { clipboard: { value: { writeText } } }),
  );
  const visible = (state: "visible" | "hidden") =>
    act(async () => {
      visibility.mockReturnValue(state);
      document.dispatchEvent(new Event("visibilitychange"));
    });
  try {
    const show = await library();
    await pick();
    await click("createLink");
    await choose("account/bob");
    await act(async () =>
      host.querySelector<HTMLInputElement>("input[type=checkbox]")!.click(),
    );
    await click("createLink");
    const secret = () =>
      host.querySelector<HTMLInputElement>("input[readonly]")!.value;
    expect(secret()).toContain("#secret");
    const original = bridge.invoke.getMockImplementation()!;
    bridge.invoke
      .mockClear()
      .mockImplementation(async (cmd, args) =>
        args.action.op === "access"
          ? { access: [["link:bob:1122", grantExpiry]], more: false }
          : original(cmd, args),
      );
    await visible("hidden");
    expect(secret()).toBe("");
    await act(async () => byText(i18n.t("lanReview.copy")).click());
    expect(bridge.invoke).not.toHaveBeenCalled();
    await visible("visible");
    expect(secret()).toContain("#secret");
    await show("hidden");
    await show("visible");
    expect(secret()).toContain("#secret");
    expect(writeText).not.toHaveBeenCalled();
    await act(async () => byText(i18n.t("lanReview.copy")).click());
    expect(writeText).toHaveBeenCalledExactlyOnceWith(secret());
  } finally {
    visibility.mockRestore();
  }
});

it.each(["access", "clipboard", "failure"])(
  "retires a link copy at the %s boundary without leaking its outcome on resume",
  async (phase) => {
    const show = await library();
    await pick();
    await click("createLink");
    await choose("account/bob");
    await click("createLink");
    let finish!: () => void;
    const pending = new Promise<void>((resolve, reject) => {
      finish = () =>
        phase === "failure" ? reject(Error("denied")) : resolve();
    });
    const writeText = vi.fn(() => pending);
    vi.stubGlobal(
      "navigator",
      Object.create(navigator, { clipboard: { value: { writeText } } }),
    );
    if (phase === "access")
      bridge.invoke.mockImplementationOnce(async () => {
        await pending;
        return { access: [["once:bob:1122", grantExpiry]] };
      });
    await act(async () => byText(i18n.t("lanReview.copy")).click());
    await show("hidden");
    await act(async () => {
      finish();
      await pending.catch(() => {});
    });
    await show("visible");
    expect(writeText).toHaveBeenCalledTimes(phase === "access" ? 0 : 1);
    expect(host.textContent).not.toContain(i18n.t("lanReview.copied"));
    expect(host.textContent).not.toContain(i18n.t("lanReview.copyFailed"));
  },
);

it("retires paused network sources across visits and releases them when disconnected", async () => {
  const show = await library();
  const peers = useChat.getState().peers;
  bridge.invoke
    .mockClear()
    .mockResolvedValueOnce({ entries: [], sharing_disabled: true })
    .mockRejectedValueOnce(Error("offline"));
  await click("network");
  expect(host.textContent).not.toContain(key("sharingOff"));
  const details = host.querySelector<HTMLDetailsElement>("details[open]")!;
  await escape(details.querySelector("summary")!);
  expect(details.open).toBe(false);
  await show("hidden");
  await show("visible");
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await act(async () => useChat.setState({ peers: peers.slice(1) }));
  expect(host.textContent).not.toContain(key("sharingOff"));
  await act(async () => useChat.setState({ ready: true }));
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
});

it("resumes the network window with multiple verified copies and keeps composition keystrokes out of search", async () => {
  const show = await library();
  bridge.invoke.mockClear().mockImplementation(async (_, { device }) => ({
    entries: [{ ...file, id: device, name: device + ".txt" }],
    more: true,
  }));
  await click("network");
  const pane = host.querySelector<HTMLElement>("[data-workspace-panel]")!;
  const field = host.querySelector<HTMLInputElement>("input[type=search]")!;
  await change("findLoaded", "relay");
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        isComposing: true,
      }),
    );
  });
  expect(bridge.invoke).toHaveBeenCalledTimes(2);
  await escape(field);
  expect(field.value).toBe("");
  pane.scrollTop = 75;
  pane.dispatchEvent(new Event("scroll"));
  await show("hidden");
  await show("visible");
  expect(
    [...host.querySelectorAll("[data-drive-file]")].map(
      (el) => el.textContent?.split(".txt")[0],
    ),
  ).toEqual([
    expect.stringContaining("relay"),
    expect.stringContaining("there"),
  ]);
});

it("closes a dialog disclosure and consumes the first Escape inside a populated link search", async () => {
  await pick();
  const disclosure = button("versions").closest("details")!;
  disclosure.open = true;
  await escape(button("versions"));
  expect(disclosure.open).toBe(false);
  expect(document.activeElement).toBe(disclosure.querySelector("summary"));
  await click("createLink");
  await change("audienceSearch", "bob");
  const query = document.querySelector<HTMLInputElement>("input[type=search]")!;
  await escape(query);
  expect(query.value).toBe("");
  expect(query.isConnected).toBe(true);
  await escape(query);
  expect(query.isConnected).toBe(false);
});

it("holds the final placement listing while hidden, preserving only the selected revision", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  let finish!: () => void;
  const held = new Promise<void>((resolve) => {
    finish = resolve;
  });
  bridge.invoke
    .mockClear()
    .mockResolvedValueOnce({
      entries: [file, { ...file, id: "placing" }],
      protection: [["placing", 0]],
    })
    .mockImplementationOnce(() => held)
    .mockResolvedValueOnce({ entries: [{ ...file, replicas: 2 }] });
  try {
    await click("files");
    await pick();
    visibility.mockReturnValue("hidden");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
      finish();
    });
    expect(bridge.invoke).toHaveBeenCalledTimes(2);
    visibility.mockReturnValue("visible");
    await act(async () => {
      document.dispatchEvent(new Event("visibilitychange"));
    });
    expect(bridge.invoke.mock.calls.map(([, p]) => p.action.op)).toEqual([
      "list",
      "place",
      "list",
    ]);
    expect(
      document.querySelector("button[aria-pressed=true]")?.textContent,
    ).toContain(file.name);
  } finally {
    visibility.mockRestore();
    finish();
  }
});

it("dismisses the prior removal error after a foreground grant refresh", async () => {
  const visibility = vi.spyOn(document, "visibilityState", "get");
  try {
    await pick();
    await click("access");
    await click("remove");
    bridge.invoke.mockRejectedValueOnce(Error("not removed"));
    await confirmRemoval();
    expect(document.body.textContent).toContain("not removed");
    for (const state of ["hidden", "visible"] as const) {
      visibility.mockReturnValue(state);
      await act(async () => {
        document.dispatchEvent(new Event("visibilitychange"));
      });
    }
    const dismiss = [...document.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("common.dismiss"),
    )!;
    await act(async () => dismiss.click());
    expect(document.body.textContent).not.toContain("not removed");
    expect(
      bridge.invoke.mock.calls.filter(([, p]) => p.action.op === "removeGrant"),
    ).toHaveLength(1);
  } finally {
    visibility.mockRestore();
  }
});

it("reports a retired version write once and closes history without sending another request", async () => {
  const show = await library();
  await pick();
  await click("versions");
  await click("deleteVersion");
  let reject!: (reason: Error) => void;
  bridge.invoke.mockImplementationOnce(
    () =>
      new Promise((_, fail) => {
        reject = fail;
      }),
  );
  await click("deleteVersion");
  await escape(button("deleteVersion"));
  await show("hidden");
  await act(async () => reject(Error("revision retired")));
  await show("visible");
  expect(host.textContent).toContain("revision retired");
  await escape(host.querySelector("[data-drive-versions]")!);
  expect(host.querySelector("[data-drive-versions]")).toBeNull();
  expect(
    bridge.invoke.mock.calls.filter(([, p]) => p.action.op === "deleteVersion"),
  ).toHaveLength(1);
});

it("restores the saved scroll offset when the prioritized network page loses its anchor during a multi-batch recheck", async () => {
  const show = await library();
  const peer = useChat.getState().peers[1];
  await act(async () => useChat.setState({ peers: [peer] }));
  let removed = false;
  bridge.invoke.mockClear().mockImplementation(async (_, { action }) => ({
    entries:
      removed && action.offset === 400
        ? []
        : [
            {
              ...file,
              id: String(action.offset),
              name: "page-" + action.offset + ".txt",
            },
          ],
    more: true,
  }));
  await click("network");
  await change("findLoaded", "absent");
  await click("searchFurther");
  await change("findLoaded", "");
  const pane = host.querySelector<HTMLElement>("[data-workspace-panel]")!;
  Object.defineProperties(pane, {
    clientHeight: { value: 140 },
    scrollHeight: { value: 1200 },
  });
  pane.scrollTop = 225;
  pane.dispatchEvent(new Event("scroll"));
  const anchor = [
    ...host.querySelectorAll<HTMLElement>("[data-drive-file]"),
  ].find((row) => row.textContent?.includes("page-400.txt"))!;
  anchor.getBoundingClientRect = () => new DOMRect(0, 0, 300, 70);
  anchor.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true }));
  await show("hidden");
  removed = true;
  bridge.invoke.mockClear();
  await show("visible");
  expect(host.querySelector("[data-workspace-panel]")).toBe(pane);
  expect(pane.scrollTop).toBe(225);
  expect(bridge.invoke).toHaveBeenCalledTimes(20);
  expect(
    bridge.invoke.mock.calls.slice(0, 2).map(([, p]) => p.action.offset),
  ).toEqual([380, 400]);
  await click("resumeListing");
  expect(host.querySelector("[data-workspace-panel]")).toBe(pane);

  expect(host.textContent).not.toContain("page-400.txt");

  expect(host.querySelectorAll("[data-drive-file]")).toHaveLength(21);
  expect(pane.scrollTop).toBe(225);
});

async function openGroupCatalog() {
  const base = useChat.getState().peers[0];
  const members = ["here", "bob", "cam", "pending"].map((user_id) => ({
    user_id,
    name: user_id,
    account_id: user_id === "here" ? "self" : user_id,
    pending: user_id === "pending",
  }));
  await act(async () =>
    useChat.setState({
      channelMembersById: { [group]: members },
      peers: [
        base,
        ...[
          ...members.slice(1),
          { user_id: "stranger", name: "Stranger", account_id: "other" },
        ].map((m) => ({ ...base, ...m, post_office: false })),
      ],
    }),
  );
  await click("archive");
  await change("group", group);
  await click("groupCatalog");
}

it("builds the group catalog from this archive and current members only, keeping each version scoped", async () => {
  const sha256 = "c".repeat(64);
  const same = { ...file, parent: group, sha256 };
  const other = { ...same, id: "other", sha256: "d".repeat(64) };
  bridge.invoke.mockImplementation(async (cmd, { device, action }) => {
    if (cmd === "owner_drive_remote" && action.op === "list")
      return {
        entries: [
          { ...same, id: device, name: device + ".txt" },
          { ...other, id: device + "-other" },
          { ...same, id: "bad", parent: "b".repeat(64), name: "elsewhere.pdf" },
        ],
      };
    return { entries: action.op === "archiveList" ? [same] : [], bytes: 42 };
  });
  await openGroupCatalog();
  expect(
    bridge.invoke.mock.calls
      .filter(([cmd]) => cmd === "owner_drive_remote")
      .map(([, args]) => [args.source, args.device, args.action]),
  ).toEqual(
    ["bob", "cam"].map((id) => [id, id, { op: "list", group, offset: 0 }]),
  );
  const entries = document.querySelectorAll("[data-drive-file]");
  expect(entries).toHaveLength(2);
  expect(entries[0].textContent).toContain(key("onDevice"));
  expect(entries[0].textContent).toContain("bob.txt");
  expect(entries[0].textContent).toContain("cam.txt");
  expect(document.body.textContent).not.toContain("elsewhere.pdf");
  expect(entries[0].querySelector("details")).toBeNull();
  bridge.save.mockResolvedValue("/out");
  await act(async () =>
    entries[0]
      .querySelector<HTMLButtonElement>(
        'button[aria-label^="' + key("export") + '"]',
      )!
      .click(),
  );
  local("archiveExport", { group, id: file.id, path: "/out" });
  await act(async () =>
    entries[1]
      .querySelector<HTMLButtonElement>(
        'button[aria-label^="' + key("saveIn") + '"]',
      )!
      .click(),
  );
  expect(bridge.invoke).toHaveBeenLastCalledWith("owner_drive_remote", {
    owner,
    source: "bob",
    device: "bob",
    action: {
      op: "save",
      id: "bob-other",
      revision: 7,
      name: file.name,
      sha256: other.sha256,
      alternatives: [
        { source: "cam", device: "cam", id: "cam-other", revision: 7 },
      ],
    },
  });
  await change("findLoaded", "cam");
  expect(document.body.textContent).not.toContain("bob.txt");
  await act(async () => useChat.setState({ channelMembersById: {} }));
  expect(document.body.textContent).not.toContain("cam.txt");
  await click("back");
  expect(button("publish")).toBeDefined();
});

it("retires withdrawn catalog sources and keeps pending copies private", async () => {
  const same = { ...file, parent: group, sha256: "e".repeat(64) };
  let removed = false;
  bridge.invoke.mockImplementation(async (cmd, { device, action }) => {
    if (cmd === "owner_drive_remote" && action.op === "list")
      return {
        entries:
          removed && device === "bob"
            ? []
            : [{ ...same, id: device, name: device + ".txt" }],
      };
    return {
      entries: [{ ...same, name: "pending.txt" }],
      archive_waiting: [file.id],
      bytes: 42,
    };
  });
  await openGroupCatalog();
  expect(document.body.textContent).not.toContain("pending.txt");
  expect(document.body.textContent).toContain("bob.txt");
  removed = true;
  await act(async () =>
    notifySyncInvalidation({ owner, kind: "archive_receipts" }),
  );
  expect(document.body.textContent).toContain("bob.txt");
  await act(async () =>
    notifySyncInvalidation({ owner: "other", kind: "archive" }),
  );
  expect(document.body.textContent).toContain("bob.txt");
  await act(async () => notifySyncInvalidation({ owner, kind: "archive" }));
  expect(document.body.textContent).not.toContain("bob.txt");
  expect(document.body.textContent).toContain("cam.txt");
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>(
        '[data-drive-file] button[aria-label^="' + key("saveIn") + '"]',
      )!
      .click(),
  );
  expect(bridge.invoke).toHaveBeenLastCalledWith(
    "owner_drive_remote",
    expect.objectContaining({
      device: "cam",
      action: expect.objectContaining({ id: "cam", alternatives: [] }),
    }),
  );
  await change("findLoaded", "bob.txt");
  expect(document.querySelector("[data-drive-file]")).toBeNull();
});

it("ignores a retired group catalog page and keeps local and remote offsets independent", async () => {
  let finish!: (page: object) => void;
  const delayed = new Promise<object>((resolve) => {
    finish = resolve;
  });
  bridge.invoke.mockImplementation(async (cmd, { device, action }) => {
    if (cmd === "owner_drive_remote" && device === "cam") return delayed;
    return {
      entries: [{ ...file, parent: group, id: "page-" + action.offset }],
      more: !action.offset,
    };
  });
  await openGroupCatalog();
  await act(async () =>
    useChat.setState((s) => ({
      peers: s.peers.filter((p) => p.user_id !== "cam"),
    })),
  );
  await act(async () =>
    finish({ entries: [{ ...file, parent: group, name: "stale" }] }),
  );
  expect(document.body.textContent).not.toContain("stale");
  await click("moreFiles");
  local("archiveList", { group, offset: 100 });
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
    owner,
    source: "bob",
    device: "bob",
    action: { op: "list", group, offset: 20 },
  });
});

it("pins a group catalog grant from the chosen member and shows the new local copy", async () => {
  const grant = { ...file, parent: "", access_mask: 8, sha256: "9".repeat(64) };
  let held = false;
  bridge.invoke.mockImplementation(async (cmd, { device, action }) => {
    if (cmd === "owner_drive_remote") {
      if (action.op === "save") {
        held = true;
        return {};
      }
      return {
        entries: [
          { ...grant, id: device },
          {
            ...grant,
            access_mask: 1,
            name: "private-only-file.txt",
            id: "personal",
          },
        ],
      };
    }
    return {
      entries: held ? [{ ...grant, parent: group, id: "local" }] : [],
      bytes: 0,
    };
  });
  await openGroupCatalog();
  expect(document.body.textContent).not.toContain("private-only-file.txt");
  const pins = document.querySelectorAll<HTMLButtonElement>(
    "[data-drive-file] details button",
  );
  expect(pins).toHaveLength(2);
  await act(async () => pins[1].click());
  expect(bridge.invoke).toHaveBeenCalledWith("owner_drive_remote", {
    owner,
    source: "cam",
    device: "cam",
    action: {
      op: "save",
      name: file.name,
      group,
      id: "cam",
      revision: file.revision,
      sha256: grant.sha256,
      alternatives: [],
    },
  });
  expect(document.querySelector("[data-drive-file]")?.textContent).toContain(
    key("onDevice"),
  );
  expect(document.querySelector("[data-drive-file] details")).toBeNull();
});
