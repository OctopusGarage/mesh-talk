import { test, expect } from "./helpers/portable-evidence";
import {
  enterChat,
  enterChatShell,
  seedThemeBeforeLoad,
} from "./helpers/session";

test("Drive isolates library listings and resumes a local object from its receipts", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem("mesh-talk-sidebar-width", "230"),
  );
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const initial = win.__TAURI_INTERNALS__.invoke;
    let offline = true;
    let resumed = false;
    let placed = false;
    let shared = false;
    let scope = "public:reachable";
    window.addEventListener("drive-scope", (event) => {
      scope = (event as CustomEvent<string>).detail;
    });
    const key = "a".repeat(32);
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "owner_drive_send_copy") {
        if (
          args.target !== "acc_bob_bbbb2222" ||
          args.id !== "draft" ||
          args.group !== false
        )
          throw Error("Wrong destination");
        return {};
      }
      if (cmd !== "owner_drive" && cmd !== "owner_drive_remote")
        return initial(cmd, args);
      const action = args.action as {
        op: string;
        id?: string;
        revision?: number;
        offset?: number;
      };
      if (
        action.op === "resume" &&
        action.id === "draft" &&
        action.revision === 3
      ) {
        resumed = true;
        return {};
      }
      if (
        action.op === "place" &&
        action.id === "draft" &&
        action.revision === 3
      ) {
        placed = true;
        return {};
      }
      if (action.op === "grant") shared = true;
      if (action.op === "removeGrant") shared = false;
      if (action.op === "access" && shared && scope === "paged")
        return action.offset === 50
          ? {
              access: [["acc_bob_bbbb2222", Number.MAX_SAFE_INTEGER]],
              more: false,
            }
          : {
              access: Array.from({ length: 50 }, (_, i) => [
                "office-" + i,
                null,
              ]),
              more: true,
            };
      if (action.op === "access")
        return {
          access: shared ? [[scope, Number.MAX_SAFE_INTEGER]] : [],
          more: false,
        };
      const remote = cmd === "owner_drive_remote";
      if (remote && offline && action.op === "list") {
        offline = false;
        throw Error("Storage node unavailable");
      }
      return {
        protection: remote ? [] : [["draft", placed ? 2 : 1]],
        entries: [
          {
            id: "draft",
            name: remote
              ? "catalog.pdf"
              : resumed
                ? "repaired.pdf"
                : "private.pdf",
            size: 120,
            modified: 100,
            revision: 3,
            folder: false,
            shared,
            replicas: remote ? 0 : 2,
          },
        ],
        stores: [[key, "b".repeat(128) + "@192.0.2.1:47481"]],
        bytes: 120,
        more: false,
      };
    };
  });
  const drive = page.getByRole("button", { name: "My drive", exact: true });
  const rail = page.getByTestId("sidebar-shortcuts");
  let bottom = 0;
  for (const shortcut of await rail.getByRole("button").all()) {
    const box = (await shortcut.boundingBox())!;
    expect(box.y).toBeGreaterThanOrEqual(bottom);
    bottom = box.y + box.height;
  }
  await drive.click();
  const dialog = page.locator('[data-workspace="drive"]');
  await expect(
    dialog.getByRole("button", { name: /private.pdf/ }),
  ).toBeVisible();
  await page.setViewportSize({ width: 420, height: 640 });
  const search = dialog.getByRole("button", { name: "Search", exact: true });
  await search.click({ trial: true });
  // Measure both edges in the same layout after the compact controls settle.
  const overflow = await search.evaluate((button) => {
    const frame = button.closest('[data-workspace="drive"]')!;
    return (
      button.getBoundingClientRect().right - frame.getBoundingClientRect().right
    );
  });
  expect(overflow).toBeLessThanOrEqual(0);
  const stores = dialog.getByText("Storage nodes", { exact: true });
  await stores.click();
  await expect(
    dialog.getByRole("textbox", { name: "Verified public key@IP:port" }),
  ).toBeVisible();
  await stores.click();
  await expect(dialog.getByText(/Auto 2\/2/)).toBeVisible();
  await dialog.getByRole("button", { name: /private.pdf/ }).click();
  const more = dialog.locator("summary").filter({ hasText: "More actions" });
  await expect(
    dialog.getByRole("button", { name: "Grant online access", exact: true }),
  ).toBeVisible();
  await dialog
    .getByRole("button", { name: "Send to chat", exact: true })
    .click();
  await expect(
    dialog.getByText(
      "An independent attachment will appear in the selected chat.",
    ),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Send to chat", exact: true }),
  ).toBeDisabled();
  await dialog.getByRole("searchbox").fill("bob");
  const bob = dialog.getByRole("radio", { name: /bob/i });
  await bob.check();
  await expect(bob).toBeChecked();
  await test.info().attach("selected-chat", {
    body: await dialog.screenshot(),
    contentType: "image/png",
  });
  await dialog
    .getByRole("button", { name: "Send to chat", exact: true })
    .click();
  await expect(
    dialog.getByRole("status").filter({ hasText: /private.pdf.*bob/i }),
  ).toBeVisible();

  const grant = dialog.getByRole("button", {
    name: "Grant online access",
    exact: true,
  });
  await grant.click();
  const searchRecipients = dialog.getByRole("searchbox", {
    name: "Search access options",
  });
  await expect(searchRecipients).toBeFocused();
  await searchRecipients.fill("unmatched-name");
  await expect(dialog.getByText("No matching access options")).toBeVisible();
  await searchRecipients.fill("");
  await dialog
    .getByRole("radio", { name: "Anyone on permitted reachable networks" })
    .check();
  await dialog
    .getByRole("combobox", { name: "Access duration" })
    .selectOption("0");
  await grant.click();
  await expect(
    dialog.getByRole("status").filter({ hasText: "Recipients can find" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "Sharing details" }),
  ).toBeVisible();
  await test.info().attach("sharing-details", {
    body: await dialog.screenshot(),
    contentType: "image/png",
  });
  await expect(dialog.getByText("Until revoked")).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  const setScope = (detail: string) =>
    page.evaluate(
      (detail) =>
        window.dispatchEvent(new CustomEvent("drive-scope", { detail })),
      detail,
    );
  await setScope("public:lan");
  const rename = dialog.getByRole("button", { name: "Rename", exact: true });
  if (!(await rename.isVisible())) await more.click();
  await rename.click();
  const name = dialog.getByRole("textbox", { name: "Rename" });
  await name.fill("pending.pdf");
  await expect(dialog.getByText("Anyone on this LAN").first()).toBeVisible();
  await rail.getByRole("button", { name: "Chat", exact: true }).click();
  await setScope("public:reachable");
  await drive.click();
  await expect(dialog.getByText(/Sharing changed/)).toBeVisible();
  await expect(name).toHaveValue("pending.pdf");
  await expect(rename).toBeDisabled();
  await name.press("Escape");
  await page.keyboard.press("Escape");
  await drive.click();
  await setScope("paged");
  await dialog.getByRole("button", { name: "My shares", exact: true }).click();
  await dialog.getByRole("button", { name: /private.pdf/ }).click();
  await dialog.getByRole("button", { name: "Next", exact: true }).click();
  await expect(dialog.getByText("Until revoked")).toBeVisible();
  const revoke = dialog.getByRole("button", { name: /^Revoke ·/ });
  await revoke.click();
  await page.keyboard.press("Escape");
  await expect(revoke).toBeFocused();
  await rail.getByRole("button", { name: "Chat", exact: true }).click();
  await drive.click();
  await expect(revoke).toBeFocused();
  await expect(
    dialog.getByRole("button", { name: "Remove", exact: true }),
  ).toBeHidden();
  await revoke.click();
  await dialog.getByRole("button", { name: "Remove", exact: true }).click();
  // Removing the last grant exits My shares details. Verify the persisted
  // access list by reopening the original file from Files.
  await expect(
    dialog.getByRole("button", { name: "Done", exact: true }),
  ).toBeHidden();
  await dialog.getByRole("button", { name: "Files", exact: true }).click();
  await dialog.getByRole("button", { name: /private.pdf/ }).click();
  await dialog
    .getByRole("button", { name: "Sharing details", exact: true })
    .click();
  await expect(
    dialog.getByText("No shares or storage replicas on this page."),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Done" }).click();
  await more.focus();
  await page.keyboard.press("Enter");
  await dialog.getByRole("button", { name: "Resume from replicas" }).click();
  await expect(dialog.getByText("repaired.pdf")).toBeVisible();
  const source = dialog.getByRole("combobox", { name: /Network shares/ });
  await source.selectOption("office/" + "a".repeat(32));
  await expect(dialog.getByRole("alert")).toContainText(
    "Storage node unavailable",
  );
  await dialog.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(dialog.getByText("catalog.pdf")).toBeVisible();
  await expect(dialog.getByText("repaired.pdf")).toHaveCount(0);
  await dialog.getByText("catalog.pdf").click();
  await expect(
    dialog.getByRole("button", { name: "Resume from replicas" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await drive.click();
  await expect(source).toHaveValue("office/" + "a".repeat(32));
  await expect(
    dialog.getByRole("strong").filter({ hasText: "catalog.pdf" }),
  ).toBeVisible();
});

test("Manage one file from import through sharing, recovery and trash", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = bridge.invoke;
    let displaced = false;
    window.addEventListener("displace-drive-file", () => {
      displaced = true;
    });
    let name = "",
      trash = false,
      linked = false;
    bridge.invoke = async (cmd, args) => {
      if (cmd === "plugin:dialog|open") return "/fixture/design.pdf";
      if (cmd === "plugin:dialog|save") return "/fixture/export.pdf";
      if (cmd !== "owner_drive") return original(cmd, args);
      const action = args.action as {
        op: string;
        name: string;
        trash: boolean;
        offset?: number;
        recipient?: string;
      };
      switch (action.op) {
        case "export":
          return new Promise((resolve) => {
            window.addEventListener("complete-export", () => resolve({}), {
              once: true,
            });
            document.body.dataset.exporting = "true";
          });
        case "import":
          name = "design.pdf";
          return {};
        case "list":
          if (displaced && !action.offset)
            return {
              entries: Array.from({ length: 100 }, (_, i) => ({
                id: "new-" + i,
                name: "added-" + i,
                revision: 1,
                size: 1,
                folder: false,
                shared: false,
                replicas: 0,
              })),
              more: true,
              bytes: 4196,
            };
          return {
            entries:
              name && action.trash === trash
                ? [
                    {
                      name,
                      id: "doc",
                      size: 4096,
                      shared: linked,
                      revision: 1,
                      folder: false,
                      replicas: 0,
                    },
                  ]
                : [],
            bytes: 4096,
            more: false,
          };
        case "rename":
          displaced = false;
          name = action.name;
          return {};
        case "trash":
          trash = true;
          linked = false;
          return {};
        case "restore":
          trash = false;
          return {};
        case "versions":
          return { entries: [] };
        case "createLink":
          if (action.recipient !== "acc_carol_cccc3333")
            throw Error("Unexpected link audience");
          linked = true;
          return { link: "meshdrive://fixture-only/file#secret" };
        case "access":
          return {
            access: linked
              ? [
                  [
                    "once:acc_carol_cccc3333:2bb80d537b1da3e38bd30361aa855686bde0eacd7162fef6a25fe97bf527a25b",
                    Date.now() + 86400000,
                  ],
                ]
              : [],
            more: false,
          };
        case "generateKey":
          return { recovery_key: "fixture-key" };
        case "backup":
        case "recover":
          return {};
        default:
          throw Error("Unexpected drive operation " + action.op);
      }
    };
  });
  await page.getByRole("button", { name: "My drive", exact: true }).click();
  const dialog = page.locator('[data-workspace="drive"]');
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  const more = () => dialog.getByText("More actions", { exact: true }).click();
  await button("Import file").click();
  await dialog.getByRole("button", { name: /design.pdf/ }).click();
  await more();
  await button("Rename").click();
  const nameEditor = dialog.getByRole("textbox", { name: "Rename" });
  await nameEditor.fill("review.pdf");
  await nameEditor.evaluate((node: HTMLInputElement) =>
    node.setSelectionRange(1, 5),
  );
  await page.keyboard.press("Shift+ArrowRight");
  await expect(nameEditor).toHaveJSProperty("selectionEnd", 6);
  const rail = page.getByTestId("sidebar-shortcuts");
  await rail.getByRole("button", { name: "Chat", exact: true }).click();
  await page.evaluate(() =>
    window.dispatchEvent(new Event("displace-drive-file")),
  );
  await rail.getByRole("button", { name: "My drive", exact: true }).click();
  await expect(nameEditor).toBeFocused();
  await expect(nameEditor).toHaveJSProperty("selectionStart", 1);
  await expect(nameEditor).toHaveJSProperty("selectionEnd", 6);
  await expect(nameEditor).toHaveValue("review.pdf");
  await nameEditor.press("Escape");
  await expect(
    dialog.getByRole("button", { name: /design.pdf/ }),
  ).toBeFocused();
  if (!(await button("Rename").isVisible())) await more();
  await button("Rename").click();
  await expect(nameEditor).toHaveValue("review.pdf");
  await expect(nameEditor).toHaveJSProperty("selectionStart", 1);
  await expect(nameEditor).toHaveJSProperty("selectionEnd", 6);
  await button("Rename").click();
  const file = dialog.getByRole("button", { name: /review.pdf/ });
  await file.click();
  await more();
  await button("Version history").click();
  await button("Upload a new version").click();
  await button("Cancel").click();
  await expect(button("Upload a new version")).toBeFocused();
  await button("Cancel").click();
  await more();
  await button("Temporary link").click();
  const filter = dialog.getByRole("searchbox");
  await filter.fill("missing");
  await filter.press("Escape");
  await expect(filter).toHaveValue("");
  await expect(filter).toBeFocused();
  await filter.fill("carol");
  const carol = dialog.getByRole("radio", { name: /carol/i });
  await carol.check();
  await filter.fill("missing");
  await expect(carol).toBeChecked();
  await filter.press("Escape");
  await expect(filter).toHaveValue("");
  await expect(carol).toBeChecked();
  await dialog.screenshot({ path: test.info().outputPath("sharing.png") });
  await button("Temporary link").click();
  await expect(dialog.getByRole("textbox")).toHaveValue(
    "meshdrive://fixture-only/file#secret",
  );
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"]);
  await button("Copy link").click();
  await expect(button("Link copied")).toBeVisible();
  expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
    "meshdrive://fixture-only/file#secret",
  );
  await button("Back").click();
  await expect(
    dialog.getByRole("heading", { name: "Sharing details" }),
  ).toBeVisible();
  await expect(
    dialog.getByText(/Temporary link.*carol.*Single use/i),
  ).toBeVisible();
  await button("Done").click();
  await button("Export to device").click();
  await expect(page.locator("body")).toHaveAttribute("data-exporting", "true");
  await rail.getByRole("button", { name: "Chat", exact: true }).click();
  await page.evaluate(() => window.dispatchEvent(new Event("complete-export")));
  await rail.getByRole("button", { name: "My drive", exact: true }).click();
  await expect(dialog.getByRole("status")).toContainText("/fixture/export.pdf");
  await file.click();
  await more();
  await button("Move to trash").click();
  await expect(
    dialog.getByText(/will not restore sharing permissions/),
  ).toBeVisible();
  await button("Cancel").click();
  await expect(file).toBeVisible();
  if (!(await button("Move to trash").isVisible())) await more();
  await button("Move to trash").click();
  await button("Move to trash").click();
  await expect(file).toHaveCount(0);
  await button("Trash").click();
  await file.click();
  await button("Restore").click();
  await button("Files").click();
  await expect(file).toBeVisible();
  await button("Backup & recovery").click();
  await button("Back up drive").click();
  await expect(button("Back up drive")).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await button("Back up drive").click();
  await expect(dialog.getByRole("status")).toContainText(
    "Drive operation completed",
  );
  await button("Backup & recovery").click();
  await button("Restore drive").click();
  await dialog.getByLabel("Drive recovery key").fill("fixture-key");
  await button("Restore drive").click();
  await expect(file).toBeVisible();
});

test("Browse group files and manage storage nodes from the file library", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const bridge = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = bridge.invoke;
    let pin = "",
      group = "",
      withdrawn = false;
    bridge.invoke = async (cmd, args) => {
      if (cmd === "plugin:dialog|open" || cmd === "plugin:dialog|save")
        return "/fixture/agenda.pdf";
      if (cmd !== "owner_drive") return original(cmd, args);
      const action = args.action as {
        op: string;
        pin: string;
        group: string;
        device: string;
      };
      switch (action.op) {
        case "addStore":
          pin = action.pin;
          return {};
        case "removeStore":
          if (action.device !== "office") throw Error("Unknown storage node");
          pin = "";
          return {};
        case "list":
          return {
            entries: [],
            stores: pin ? [["office", pin]] : [],
            bytes: 0,
          };
        case "archiveList":
          return {
            archive_hosts: withdrawn
              ? [
                  {
                    id: "agenda",
                    device: "offline",
                    withdrawn: true,
                    confirmed: false,
                  },
                ]
              : [],
            entries: group
              ? [
                  {
                    id: "agenda",
                    name: "agenda.pdf",
                    size: 1024,
                    revision: 1,
                    parent: group,
                  },
                ]
              : [],
            bytes: 1024,
          };
        case "archiveImport":
          group = action.group;
          return {};
        case "archiveWithdraw":
          if (action.group !== group || !group)
            throw Error("Wrong withdrawal group");
          withdrawn = true;
          group = "";
          return {};
        case "archiveExport":
        case "archiveRemove":
          if (action.group !== group) throw Error("Wrong group");
          if (action.op === "archiveRemove") group = "";
          return {};
        default:
          throw Error("Unexpected drive operation " + action.op);
      }
    };
  });
  await page.getByRole("button", { name: "My drive", exact: true }).click();
  const dialog = page.locator('[data-workspace="drive"]');
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await dialog.getByText("Storage nodes", { exact: true }).click();
  await dialog
    .getByRole("textbox", { name: "Verified public key@IP:port" })
    .fill("b".repeat(128) + "@192.0.2.1:47481");
  await button("Add or update").click();
  await expect(
    dialog.locator("details").getByText("192.0.2.1:47481 · office"),
  ).toBeVisible();
  await button("Remove").click();
  await expect(button("Cancel")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(button("Remove")).toBeFocused();
  await button("Remove").click();
  await button("Cancel").click();
  await button("Remove").click();
  await button("Remove · office").click();
  await expect(
    dialog.locator("details").getByText("192.0.2.1:47481 · office"),
  ).toHaveCount(0);
  await button("Group files").click();
  await dialog
    .getByRole("combobox", { name: "Group", exact: true })
    .selectOption("chan_team_dddd4444");
  await button("Publish file to group").click();
  const file = dialog.getByRole("button", { name: /agenda.pdf/ });
  await file.click();
  await button("Export to device").click();
  await expect(dialog.getByRole("status")).toContainText("/fixture/agenda.pdf");
  await file.click();
  await button("Delete local copy").click();
  await button("Cancel").click();
  await expect(file).toBeVisible();
  await button("Delete local copy").click();
  await button("Delete local copy").click();
  await expect(file).toHaveCount(0);
  await button("Publish file to group").click();
  await file.click();
  await button("Withdraw from group").click();
  await expect(
    dialog.getByText(/Offline devices may still share/),
  ).toBeVisible();
  await button("Withdraw from group").click();
  await expect(file).toHaveCount(0);
  await dialog.getByText("Withdrawal receipts").click();
  await expect(dialog.getByText(/offline · Unconfirmed/)).toBeVisible();
});

for (const [width, height, theme] of [
  [420, 640, "dark"],
  [1280, 800, "light"],
] as const) {
  test(`Drive network resources keep search, source and transfer controls reachable at ${width}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    if (width === 420) await page.emulateMedia({ reducedMotion: "reduce" });
    await seedThemeBeforeLoad(page, theme);
    await enterChatShell(page);
    await page.evaluate(() => {
      const api = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              cmd: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = api.invoke;
      api.invoke = async (cmd, args) => {
        if (cmd === "owner_drive")
          return { entries: [], bytes: 0, more: false };
        if (cmd !== "owner_drive_remote") return invoke(cmd, args);
        const action = args.action as { op: string; offset: number };
        if (action.op !== "list") throw Error("Storage unavailable");
        const bob = args.device === "device_bob_2222";
        return {
          entries: [
            {
              id: "file",
              name: action.offset
                ? "Quarterly report.pdf"
                : bob
                  ? "Product design documentation — December.pdf"
                  : "Release notes.txt",
              size: 245760,
              revision: 1,
              modified: 10,
              access_mask: bob ? 1 : 4,
            },
          ],
          more: bob && !action.offset,
        };
      };
    });
    await page.getByRole("button", { name: "My drive", exact: true }).click();
    const pane = page.locator('[data-workspace="drive"]');
    const network = pane.getByRole("button", {
      name: "Network resources",
      exact: true,
    });
    await network.focus();
    await page.keyboard.press("Enter");
    await expect(pane.getByText("Release notes.txt")).toBeVisible();
    await expect(
      pane.locator('li button [data-drive-avatar="account"]'),
    ).toHaveCount(2);
    await expect(
      pane.locator('li button [data-drive-avatar="account"]').first(),
    ).toBeVisible();
    await test.info().attach(`network-${theme}`, {
      body: await pane.screenshot({
        path: test.info().outputPath("network.png"),
      }),
      contentType: "image/png",
    });
    const search = pane.getByRole("searchbox");
    await expect(search).toBeFocused();
    await search.fill("Quarterly");
    await search.press("Enter");
    await expect(pane.getByText("Quarterly report.pdf")).toBeVisible();
    if (width === 1280) {
      const rail = page.getByTestId("sidebar-shortcuts");
      await rail.getByRole("button", { name: "Chat", exact: true }).click();
      await rail.getByRole("button", { name: "My drive", exact: true }).click();
      await expect(search).toHaveValue("Quarterly");
      await expect(pane.getByText("Quarterly report.pdf")).toBeVisible();
    }
    const save = pane.getByRole("button", { name: "Save to My drive" });
    const download = pane.getByRole("button", { name: "Export to device" });
    const buttons = await Promise.all([
      save.boundingBox(),
      download.boundingBox(),
    ]);
    expect(buttons[0]?.y).toBe(buttons[1]?.y);
    await save.click();
    await expect(pane.getByRole("alert")).toContainText("Storage unavailable");
    await expect(search).toHaveValue("Quarterly");
    await expect(
      pane.getByRole("button", { name: "Export to device" }),
    ).toBeInViewport();
    await pane.getByRole("button", { name: "Back", exact: true }).click();
    await expect(network).toBeFocused();
  });
}

test("Network resources distinguish failed listings from an empty Drive", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 620 });
  await seedThemeBeforeLoad(page, "light");
  await enterChatShell(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    let paused = true;
    window.addEventListener(
      "drive-resumed",
      () => {
        paused = false;
      },
      { once: true },
    );
    let available = false;
    window.addEventListener(
      "drive-available",
      () => {
        available = true;
      },
      { once: true },
    );
    api.invoke = async (cmd, args) => {
      if (cmd === "owner_drive_remote" && !available)
        throw Error("untrusted error");
      if (cmd === "owner_drive_remote" && paused)
        return { sharing_disabled: true, entries: [], more: false, bytes: 0 };
      if (cmd === "owner_drive" || cmd === "owner_drive_remote")
        return { entries: [], more: false, bytes: 0 };
      return invoke(cmd, args);
    };
  });
  await page.getByRole("button", { name: "My drive", exact: true }).click();
  const pane = page.locator('[data-workspace="drive"]');
  await pane
    .getByRole("button", { name: "Network resources", exact: true })
    .click();
  const failures = pane
    .locator("details")
    .filter({ hasText: "Couldn’t load files" });
  await expect(failures).toBeVisible();
  await expect(pane.getByText("No files", { exact: true })).toHaveCount(0);
  await expect(pane.getByText("No files are shared with you.")).toHaveCount(0);
  if (!(await failures.evaluate((el) => el.hasAttribute("open"))))
    await failures.locator("summary").click();
  await expect(
    failures.getByRole("button", { name: /Retry/ }).first(),
  ).toBeEnabled();
  await expect(pane).not.toContainText("untrusted error");
  for (const width of [900, 420]) {
    await page.setViewportSize({ width, height: 620 });
    await expect(pane.getByRole("combobox")).toHaveCount(4);
    await expect
      .poll(() => pane.evaluate((el) => el.scrollWidth - el.clientWidth))
      .toBeLessThanOrEqual(1);
    await pane.screenshot({
      path: test.info().outputPath("failure-" + width + ".png"),
    });
  }
  await page.evaluate(() => window.dispatchEvent(new Event("drive-available")));
  await pane.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(failures).toHaveCount(0);
  await expect(pane.getByText("Drive sharing is turned off.")).toBeVisible();
  await expect(pane.getByRole("button", { name: /Retry/ })).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event("drive-resumed")));
  await pane.getByRole("button", { name: "Refresh", exact: true }).click();
  await expect(pane.getByText("No files are shared with you.")).toBeVisible();
});

test("Group catalog merges local and member copies and survives a host going offline", async ({
  page,
}) => {
  await enterChat(page);
  const group = "f".repeat(64);
  await page.evaluate(async (group) => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args?: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
    };
    const invoke = host.__TAURI_INTERNALS__.invoke.bind(
      host.__TAURI_INTERNALS__,
    );
    const self = (await invoke("owner_node_identity", { owner: "u_self" })) as {
      device_id: string;
      account_id: string;
    };
    const local = {
      id: "local",
      name: "notes.txt",
      parent: group,
      size: 23,
      modified: 100,
      revision: 1,
      sha256: "a".repeat(64),
    };
    let offline = false;
    host.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "list_channels")
        return [
          {
            channel_id: group,
            owner: self.device_id,
            owner_account_id: self.account_id,
            member_count: 2,
            name: "Research",
          },
        ];
      if (cmd === "channel_members")
        return {
          owner: self.device_id,
          members: [
            {
              user_id: self.device_id,
              account_id: self.account_id,
              name: "tester",
            },
            {
              user_id: "device_bob_2222",
              account_id: "acc_bob_bbbb2222",
              name: "bob",
            },
          ],
        };
      const action = args?.action as { op: string; group?: string };
      if (cmd === "owner_drive")
        return {
          entries: action.op === "archiveList" ? [local] : [],
          bytes: 23,
        };
      if (cmd === "owner_drive_remote") {
        if (
          action.group !== group ||
          args?.device !== "device_bob_2222" ||
          offline
        )
          throw Error("Unavailable");
        offline = true;
        return {
          entries: [
            { ...local, id: "remote", name: "minutes.txt", access_mask: 8 },
          ],
          bytes: 0,
        };
      }
      return invoke(cmd, args);
    };
    host.__mockEmit("channel-changed", { ...self, channel_id: group });
  }, group);
  await page.getByRole("button", { name: "My drive", exact: true }).click();
  const pane = page.locator('[data-workspace="drive"]');
  const button = (name: string) =>
    pane.getByRole("button", { name, exact: true });
  await button("Group files").click();
  await pane
    .getByRole("combobox", { name: "Group", exact: true })
    .selectOption(group);
  await button("Group catalog").click();
  const row = pane.locator("[data-drive-file]");
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("This device");
  await expect(row).toContainText("minutes.txt");
  await expect(row).toContainText("notes.txt");
  await button("Refresh").click();
  await expect(row).not.toContainText("minutes.txt");
  await expect(row).toContainText("notes.txt");
  await expect(
    row.getByRole("button", { name: /Export to device/ }),
  ).toBeEnabled();
  await button("Back").click();
  await expect(button("Group catalog")).toBeFocused();
});
