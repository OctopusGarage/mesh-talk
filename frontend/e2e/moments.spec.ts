import { test, expect } from "./tauri-mock";
import { enterChatShell, seedTheme } from "./helpers/session";

for (const [theme, width, height] of [
  ["light", 1000, 760],
  ["dark", 430, 580],
] as const) {
  test(`Moments • ${theme} • keyboard recovery and private publishing`, async ({
    page,
  }, info) => {
    if (theme === "dark") await page.emulateMedia({ reducedMotion: "reduce" });
    await seedTheme(page, theme);
    await enterChatShell(page);
    await page.setViewportSize({ width, height });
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
      const invoke = api.invoke.bind(api);
      const canvas = document.createElement("canvas");
      const ctx = canvas.getContext("2d")!;
      ctx.fillStyle = "#337568";
      ctx.fillRect(0, 0, 300, 150);
      ctx.fillStyle = "#ebd693";
      ctx.beginPath();
      ctx.arc(218, 55, 25, 0, 2 * Math.PI);
      ctx.fill();
      const photo = canvas.toDataURL("image/jpeg").split(",")[1];
      const other = {
        author: "acc_bob_bbbb2222",
        device: "device_bob_2222",
        id: "a",
        stamp: 1735970400000,
        owned: false,
        text: "A quiet morning by the lake.",
        images: [photo],
      };
      let own = {
        ...other,
        author: "acc_self_aaaa1111",
        device: "device_self_0001",
        owned: true,
        id: "b",
        text: "Finished the first chapter today.",
        images: [] as string[],
      };
      let pageReads = 0,
        checks = 0,
        authorReads = 0;
      let deleted = false,
        fail = true;
      api.invoke = async (cmd, args) => {
        if (cmd === "moment_feed" && args.offset === 8) {
          // Fail two forward reads and the first Back from an author filter.
          if ([1, 2, 4].includes(++pageReads)) {
            throw new Error("local read interrupted");
          }
          return {
            audience: "snapshot",
            readers: 1,
            recipients: [[other.author, other.device]],
            more: false,
            peers: [],
            posts: [{ ...other, text: "Earlier chapter" }],
          };
        }
        if (cmd === "moment_feed")
          return {
            audience: "snapshot",
            readers: 1,
            recipients: [[other.author, other.device]],
            more: !args.author && !deleted,
            peers: ["bob"],
            posts:
              args.author === other.author && ++authorReads === 1
                ? []
                : [...(deleted ? [] : [own]), other].filter(
                    (p) =>
                      !args.author ||
                      (args.author === "me"
                        ? p.owned
                        : p.author === args.author),
                  ),
          };
        if (cmd === "moment_refresh") {
          if (++checks === 1)
            throw { kind: "authorization", message: "unavailable" };
          return [false, false];
        }
        if (cmd === "moment_write") {
          if (args.remove) deleted = true;
          else {
            if (!deleted) return "full";
            if (fail) {
              fail = false;
              throw new Error("write failed");
            }
            await new Promise<void>((resolve) => {
              window.addEventListener("moment-ack", () => resolve(), {
                once: true,
              });
            });
            deleted = false;
            own = {
              ...own,
              ...(args.body as { text: string; images: string[] }),
            };
          }
          return args.remove ? "deleted" : "published";
        }
        if (cmd === "nearby_close") return;
        return invoke(cmd, args);
      };
    });
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    await button("Moments").click();
    const dialog = page
      .locator('[data-workspace="moments"], [role="dialog"]')
      .last();
    const shot = async (name: string) =>
      dialog.screenshot({
        path: info.outputPath(name + ".png"),
        animations: "disabled",
      });
    await expect(dialog.getByRole("article")).toHaveCount(2);
    await expect(dialog.getByText(/Showing local posts/)).toBeVisible();
    await expect(
      dialog.getByText(/Couldn’t refresh from contacts|Last refresh/),
    ).toHaveCount(0);
    await shot("feed");
    const photo = dialog.getByRole("button", { name: /^Photo 1 · bob · /i });
    await photo.focus();
    await page.keyboard.press("Enter");
    await expect(
      dialog.getByRole("heading", { name: /Photo 1/ }),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(photo).toBeFocused();
    await button("Show moments by bob").focus();
    await page.keyboard.press("Enter");
    await expect(dialog.getByRole("heading")).toBeFocused();
    await expect(dialog.getByText(/Showing local posts/)).toBeVisible();
    await expect(dialog.getByText("No local posts from bob.")).toBeVisible();
    await expect(dialog.getByText("Showing local posts.")).not.toHaveClass(
      /sr-only/,
    );
    await button("Back").click();
    await expect(dialog.getByRole("article")).toHaveCount(2);
    await button("Refresh").click();
    await expect(dialog.getByText("Refresh complete")).toBeVisible();
    await expect(dialog.getByText("Showing local posts.")).toHaveCount(0);
    await button("Next page").focus();
    await page.keyboard.press("Enter");
    await expect(button("Retry")).toBeVisible();
    await button("Return to previous view").click();
    await expect(dialog.getByRole("article")).toHaveCount(2);
    await button("Next page").click();
    await button("Retry").click();
    await expect(dialog.getByText("Earlier chapter")).toBeVisible();
    await expect(dialog.getByRole("heading")).toBeFocused();
    await button("Show moments by bob").click();
    await expect(
      dialog.getByText("A quiet morning by the lake."),
    ).toBeVisible();
    await button("Back").click();
    await button("Return to previous view").click();
    await expect(
      dialog.getByText("A quiet morning by the lake."),
    ).toBeVisible();
    await button("Back").click();
    await expect(dialog.getByText("Earlier chapter")).toBeVisible();
    await button("Previous page").click();
    await expect(dialog.getByRole("heading")).toBeFocused();
    await button("My moments").click();
    await expect(dialog.getByRole("article")).toHaveCount(1);
    await button("Back").click();
    await expect(dialog.getByRole("article")).toHaveCount(2);
    await button("Delete moment").click();
    await expect(button("Cancel")).toBeFocused();
    await shot("delete");
    await button("Cancel").click();
    await button("New moment").click();
    await shot("compose");
    await dialog.locator("summary").click();
    await expect(dialog.getByText("device_bob_2222")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(dialog.locator("summary")).toBeFocused();
    await expect(dialog.getByText("device_bob_2222")).toBeHidden();
    const editor = dialog.locator("textarea");
    await editor.fill("A new chapter");
    await page
      .getByTestId("sidebar-shortcuts")
      .getByRole("button", { name: "Chat", exact: true })
      .click();
    await expect(editor).toBeHidden();
    const unsaved = page.locator('[data-unsaved-workspace="moments"]');
    await expect(unsaved).toHaveCount(1);
    await button("Moments").click();
    await expect(editor).toHaveValue("A new chapter");
    const jpeg = await page.evaluate(
      () =>
        document.createElement("canvas").toDataURL("image/jpeg").split(",")[1],
    );
    await dialog.locator('input[type="file"]').setInputFiles({
      name: "lake.jpg",
      mimeType: "image/jpeg",
      buffer: Buffer.from(jpeg, "base64"),
    });
    await expect(button("Remove · Photo 1")).toBeVisible();
    await button("Publish").click();
    await expect(dialog.getByRole("alert")).toContainText("64 posts");
    await editor.evaluate((node: HTMLTextAreaElement) =>
      node.setSelectionRange(2, 5),
    );
    await button("Keep draft · My moments").click();
    await expect(button("Resume draft")).toBeVisible();
    await expect(dialog.getByRole("article")).toHaveCount(1);
    await button("Delete moment").click();
    await dialog.getByRole("button", { name: "Delete moment" }).click();
    await expect(dialog.getByRole("heading")).toBeFocused();
    await button("Resume draft").click();
    await expect(editor).toBeFocused();
    expect(
      await editor.evaluate((node: HTMLTextAreaElement) => [
        node.selectionStart,
        node.selectionEnd,
      ]),
    ).toEqual([2, 5]);
    await expect(editor).toHaveValue("A new chapter");
    await expect(button("Remove · Photo 1")).toBeVisible();
    await button("Publish").click();
    await expect(dialog.getByRole("alert")).toContainText("Couldn’t publish");
    await expect(editor).toHaveValue("A new chapter");
    await button("Publish").click();
    await expect(editor).toHaveJSProperty("readOnly", true);
    await page
      .getByTestId("sidebar-shortcuts")
      .getByRole("button", { name: "Chat", exact: true })
      .click();
    await expect(editor).toBeHidden();
    await page.evaluate(() => window.dispatchEvent(new Event("moment-ack")));
    await button("Moments").click();
    await expect(dialog.getByText("Moment published.")).toBeVisible();
    await expect(unsaved).toHaveCount(0);
    await expect(editor).toBeHidden();
    await expect(dialog.getByText("A new chapter")).toBeVisible();
    await expect(dialog.getByRole("heading")).toBeFocused();
    await button("Delete moment").click();
    await dialog.getByRole("button", { name: "Delete moment" }).click();
    await expect(dialog.getByText("Moment deleted.")).toBeVisible();
    await expect(dialog.getByRole("article")).toHaveCount(1);
    await expect(button("Delete moment")).toHaveCount(0);
    await button("My moments").click();
    await expect(
      dialog.getByText("You haven’t posted on this device yet."),
    ).toBeVisible();
    await button("Back").click();
    await expect(dialog.getByRole("article")).toHaveCount(1);
  });
}
