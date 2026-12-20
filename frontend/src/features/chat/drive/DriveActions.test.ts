// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import { useAvatars } from "@/store/avatars";
import { useAuth } from "@/store/auth";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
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
  await click("purge");
  await click("purge");
  local("archiveRemove", { group, id: ref.id });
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
