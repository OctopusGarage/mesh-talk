import { test, expect } from "./helpers/portable-evidence";
import { enterChat, openBobDm } from "./helpers/session";

test("pasted image reserves its geometry before image decoding", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/pending-preview.svg", async (route) => {
    await gate;
    await route.fulfill({
      contentType: "image/svg+xml",
      body: '<svg xmlns="http://www.w3.org/2000/svg" width="400" height="100"><rect width="400" height="100" fill="red"/></svg>',
    });
  });
  await page.evaluate(() => {
    URL.createObjectURL = () => `${location.origin}/pending-preview.svg`;
    URL.revokeObjectURL = () => {};
    const transfer = new DataTransfer();
    transfer.items.add(
      new File(["image"], "wide.svg", { type: "image/svg+xml" }),
    );
    document.querySelector('[data-testid="composer-input"]')!.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: transfer,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  const image = page.getByTestId("composer-pending-image");
  await expect(image).toBeAttached();
  const before = await image.boundingBox();
  release();
  await expect
    .poll(() =>
      image.evaluate((element) => (element as HTMLImageElement).naturalWidth),
    )
    .toBe(400);
  const after = await image.boundingBox();
  console.log({ before, after });
  expect(before).toEqual(after);
});

test("removing a duplicate name preserves the remaining attachment and edit focus", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  const input = page.getByTestId("composer-input");
  await input.focus();
  await input.evaluate((node) => {
    const data = new DataTransfer();
    const sameFile = new File(["same"], "same.txt", { type: "text/plain" });
    data.items.add(sameFile);
    data.items.add(sameFile);
    node.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  const buttons = page
    .getByTestId("composer-pending-files")
    .getByRole("button");
  await expect(buttons).toHaveCount(2);
  await expect(buttons.first()).toHaveAccessibleName(/same.txt .*1\/2/);
  await expect(buttons.last()).toHaveAccessibleName(/same.txt .*2\/2/);
  await buttons
    .last()
    .evaluate((node) => node.setAttribute("data-original", "second"));
  await buttons.first().click();
  await expect(buttons).toHaveCount(1);
  await expect(buttons).toHaveAttribute("data-original", "second");
  await buttons.click();
  await expect(page.getByTestId("composer-send")).toBeDisabled();
  await expect(input).toBeFocused();
});
