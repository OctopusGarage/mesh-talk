import { test, expect } from "./helpers/portable-evidence";
import { enterChat } from "./helpers/session";

test("Drive isolates library listings and resumes a local object from its receipts", async ({
  page,
}) => {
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
    let resumed = false;
    let placed = false;
    const key = "a".repeat(32);
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd !== "owner_drive" && cmd !== "owner_drive_remote")
        return initial(cmd, args);
      const action = args.action as {
        op: string;
        id?: string;
        revision?: number;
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
      const remote = cmd === "owner_drive_remote";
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
  const [favoritesBox, driveBox] = await Promise.all([
    page.getByTestId("open-message-favorites").boundingBox(),
    drive.boundingBox(),
  ]);
  expect(driveBox?.y).toEqual(favoritesBox?.y);
  expect(driveBox!.x).toBeGreaterThanOrEqual(
    favoritesBox!.x + favoritesBox!.width - 1,
  );
  await drive.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.getByText("private.pdf")).toBeVisible();
  const stores = dialog.getByText("Storage nodes", { exact: true });
  await stores.click();
  await expect(
    dialog.getByRole("textbox", { name: "Verified public key@IP:port" }),
  ).toBeVisible();
  await stores.click();
  await expect(dialog.getByText(/Auto 2\/2/)).toBeVisible();
  await dialog.getByText("private.pdf").click();
  await dialog.getByRole("button", { name: "Resume from replicas" }).click();
  await expect(dialog.getByText("repaired.pdf")).toBeVisible();
  const source = dialog.getByRole("combobox", { name: /Shared with me/ });
  await source.selectOption("office/" + "a".repeat(32));
  await expect(dialog.getByText("catalog.pdf")).toBeVisible();
  await expect(dialog.getByText("repaired.pdf")).toHaveCount(0);
  await dialog.getByText("catalog.pdf").click();
  await expect(
    dialog.getByRole("button", { name: "Resume from replicas" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
});
