import type { Page } from "@playwright/test";
import AxeBuilder from "@axe-core/playwright";
import { test, expect } from "./tauri-mock";
import { enterChat, seedThemeBeforeLoad, BOB } from "./helpers/session";

test.use({ reducedMotion: "reduce" });

// Keep host identity refreshes consistent with the simulated device switch.
function switchDevice(page: Page, device: string) {
  return page.evaluate(async (next) => {
    const path = "/src/store/chat.ts";
    const { useChat } = await import(/* @vite-ignore */ path);
    const { myId, myAccountId } = useChat.getState();
    const host = window as unknown as {
      __mockReplaceIdentity(account: string, device: string): void;
    };
    host.__mockReplaceIdentity(myAccountId, next);
    useChat.setState({ myId: next });
    return myId;
  }, device);
}

for (const [theme, width, height] of [
  ["light", 1100, 760],
  ["dark", 720, 500],
] as const) {
  test(
    "private notes keyboard, preview, sharing and recovery " + theme,
    async ({ page }) => {
      await page.setViewportSize({ width, height });
      await seedThemeBeforeLoad(page, theme);
      await enterChat(page);
      const trigger = page.getByTestId("open-private-notes");
      await trigger.hover();
      await expect(trigger.locator("span")).toBeVisible();
      await page.mouse.move(1, 1);
      await page.keyboard.press("Tab");
      await trigger.focus();
      await expect(trigger.locator("span")).toBeVisible();
      await page.keyboard.press("Enter");
      const dialog = page.getByRole("dialog");
      const button = (name: string) =>
        dialog.getByRole("button", { name, exact: true });
      const shot = async (name: string) => {
        if (process.env.NOTES_EVAL)
          await page.screenshot({
            path: process.env.NOTES_EVAL + "/" + theme + "-" + name + ".png",
          });
        expect(
          await dialog.evaluate((d) => d.scrollWidth <= d.clientWidth),
        ).toBe(true);
      };
      await expect(button("New note")).toBeVisible();
      await shot("empty");
      await button("New note").click();
      const body = dialog.locator("textarea");
      await expect(body).toBeVisible();
      await expect(dialog.locator("input")).toBeFocused();
      await shot("new");
      await dialog.locator("input").fill("Rehearsal plan · 秋季演出");
      await body.fill(
        "# Saturday\n\n- [x] Check microphones\n- [ ] Reserve studio\n\n| Person | Time |\n| --- | --- |\n| Alex | 14:00 |\n\n" +
          "长".repeat(180),
      );
      await expect(dialog.getByText("Saved locally")).toBeVisible();
      await button("Preview").click();
      await shot("preview");
      await button("Share").click();
      await dialog.getByRole("combobox").selectOption(BOB.account);
      await shot("share");
      const preview = dialog.getByRole("article");
      await expect(preview).toHaveAttribute("tabindex", "0");
      expect(
        await preview.evaluate((e) => e.clientHeight),
      ).toBeGreaterThanOrEqual(120);
      await preview.focus();
      await page.keyboard.press("End");
      await expect
        .poll(() =>
          preview.evaluate(
            (e) => e.scrollTop > 0 || e.scrollHeight <= e.clientHeight,
          ),
        )
        .toBe(true);
      await button("Cancel").click();
      await expect(button("Share")).toBeFocused();
      await button("Share").click();
      await expect(button("Send copy")).toBeDisabled();
      await expect(dialog.getByRole("combobox")).toHaveValue("");

      const violations = (
        await new AxeBuilder({ page })
          .include("[role=dialog]")
          .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"])
          .analyze()
      ).violations;
      expect
        .soft(violations.map((v) => [v.id, v.nodes.map((n) => n.target)]))
        .toEqual([]);
      await button("Share").click();
      await dialog.getByRole("button", { name: /All notes/ }).click();
      await expect(dialog.getByText(/Rehearsal/)).toBeVisible();
      await expect(dialog.getByRole("searchbox")).toBeFocused();
      await shot("list");
      await dialog.getByText(/Rehearsal/).click();
      await expect(body).toHaveValue(/Saturday/);
      await button("Move to trash").click();
      await button("Trash").click();
      await dialog.getByText(/Rehearsal/).click();
      await button("Delete permanently").dblclick();
      await expect(button("Cancel")).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(button("Delete permanently")).toBeFocused();
      await button("Restore").click();
      await expect(dialog.getByRole("searchbox")).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(trigger).toBeFocused();
    },
  );
}

test("a rejected note write keeps the draft through Escape and discard cancellation", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke;
    let reject = 2;
    host.invoke = async (command, args) => {
      if (
        command === "put_account_document" &&
        (args.key as { kind: string }).kind === "private_note" &&
        reject
      ) {
        reject--;
        throw Error("write rejected");
      }
      return invoke(command, args);
    };
  });
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  await dialog.locator("textarea").fill("Only unsaved copy");
  await expect(dialog.getByRole("alert")).toContainText("Save failed");
  await page.keyboard.press("Escape");
  await expect(button("Close")).toBeDisabled();
  await button("Discard changes").click();
  await expect(button("Cancel")).toBeFocused();
  await button("Cancel").click();
  await expect(button("Discard changes")).toBeFocused();
  await expect(dialog.locator("textarea")).toHaveValue("Only unsaved copy");
  await button("Save").focus();
  await page.keyboard.press("Enter");
  await expect(button("Save")).toBeFocused();
  await expect(dialog.getByRole("alert")).toContainText("Save failed");
  await page.keyboard.press("Enter");
  await expect(dialog.getByText("Saved locally")).toBeVisible();
});

test("an edit made during a delayed local commit survives reopening and exports as Markdown", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke;
    let first = true;
    host.invoke = async (command, args) => {
      if (
        command === "put_account_document" &&
        (args.key as { kind: string }).kind === "private_note" &&
        first
      ) {
        first = false;
        await new Promise<void>((resolve) =>
          window.addEventListener("release-note", () => resolve(), {
            once: true,
          }),
        );
      }
      return invoke(command, args);
    };
  });
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  const area = dialog.locator("textarea");
  await area.fill("first");
  await button("Save").click();
  await expect(dialog.getByRole("status")).toContainText("Working");
  await area.fill("second revision");
  await page.evaluate(() => window.dispatchEvent(new Event("release-note")));
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await dialog.getByText("second revision").click();
  await expect(area).toHaveValue("second revision");
  const download = page.waitForEvent("download");
  await button("Export .md").click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("note.md");
  expect(
    await (
      await import("node:fs/promises")
    ).readFile(await file.path(), "utf8"),
  ).toBe("second revision");
});

for (const [language, create, preview, share, saved] of [
  ["zh-Hans", "新建笔记", "预览", "分享", "已保存到本机"],
  ["pt-BR", "Nova nota", "Prévia", "Compartilhar", "Salva neste computador"],
])
  test(
    "short window, long content and localized actions " + language,
    async ({ page }) => {
      await page.addInitScript(
        (lang) => localStorage.setItem("mesh-talk-lang", lang),
        language,
      );
      await page.setViewportSize({ width: 680, height: 460 });
      await seedThemeBeforeLoad(page, "oled");
      await enterChat(page);
      await page.getByTestId("open-private-notes").click();
      const dialog = page.getByRole("dialog");
      const click = async (name: string) =>
        dialog.getByRole("button", { name, exact: true }).click();
      await click(create);
      await dialog.locator("input").fill("项目讨论记录 ".repeat(22));
      await dialog
        .locator("textarea")
        .fill(
          "## 项目安排\n\n- [x] 确定时间\n- [ ] 确认参会人员\n\n" +
            "https://example.com/".repeat(80),
        );
      await expect(dialog.getByText(saved)).toBeVisible();
      await click(preview);
      await click(share);
      await expect(dialog.getByRole("combobox")).toBeFocused();
      await dialog.getByRole("combobox").selectOption(BOB.account);
      await expect(dialog.locator("bdi").last()).toHaveText(BOB.account);
      await expect(dialog.getByRole("article")).toBeInViewport();
      expect(
        await dialog.evaluate((d) => d.scrollWidth - d.clientWidth),
      ).toBeLessThanOrEqual(1);
      expect(
        await dialog
          .getByRole("article")
          .evaluate((d) => d.scrollWidth - d.clientWidth),
      ).toBeLessThanOrEqual(1);
      if (process.env.NOTES_EVAL)
        await page.screenshot({
          path: process.env.NOTES_EVAL + "/" + language + ".png",
        });
    },
  );

test("a rejected snapshot keeps the recipient and returns keyboard focus for retry", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke;
    let reject = true;
    host.invoke = async (command, args) => {
      if (command === "owner_enqueue_text" && reject) {
        reject = false;
        await new Promise<void>((resolve) =>
          window.addEventListener("reject-copy", () => resolve(), {
            once: true,
          }),
        );
        throw Error("submission failed");
      }
      return invoke(command, args);
    };
  });
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  await dialog.locator("textarea").fill("A private draft");
  await button("Share").click();
  const recipient = dialog.getByRole("combobox");
  await recipient.selectOption(BOB.account);
  const submit = button("Send copy");
  await submit.focus();
  await page.keyboard.press("Enter");
  await expect(submit).toBeDisabled();
  await page.evaluate(() => window.dispatchEvent(new Event("reject-copy")));
  await expect(dialog.getByRole("alert")).toContainText("Could not submit");
  await expect(recipient).toHaveValue(BOB.account);
  await expect(submit).toBeFocused();
  await recipient.selectOption("");
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(submit).toBeDisabled();
  await recipient.selectOption(BOB.account);
  await submit.focus();
  await page.keyboard.press("Enter");
  await expect(dialog.getByText("Snapshot submitted")).toBeVisible();
});

test("a 64 KiB Markdown import preserves all text for shortening before the first write", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const body = "a".repeat(65536);
  await dialog.locator("input[type=file]").setInputFiles({
    name: "limit.md",
    mimeType: "text/markdown",
    buffer: Buffer.from(body),
  });
  await expect(dialog.getByRole("alert")).toContainText("including metadata");
  await expect(dialog.locator("textarea")).toHaveValue(body);
  await expect(
    dialog.getByRole("button", { name: "Save", exact: true }),
  ).toBeDisabled();
  await dialog.locator("textarea").fill(body + "!");
  await dialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(dialog.locator("textarea")).toBeFocused();
  await expect(dialog.locator("textarea")).toHaveValue(body + "!");
  await dialog.locator("textarea").fill("shorter");
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await expect(dialog.getByRole("alert")).toHaveCount(0);
});

test("a new device can close Notes while only the original device can recover its unsaved text", async ({
  page,
}) => {
  await enterChat(page);
  const trigger = page.getByTestId("open-private-notes");
  await trigger.click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  await dialog.locator("textarea").fill("unfinished text");
  await button("Discard changes").click();
  const original = await switchDevice(page, "d".repeat(32));
  await expect(dialog).toHaveCount(0);
  await trigger.click();
  await expect(dialog.getByRole("searchbox")).toBeVisible();
  await expect(dialog.getByText("unfinished text")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await trigger.click();
  await button("Close").click();
  await expect(dialog).toHaveCount(0);
  await switchDevice(page, original);
  await trigger.click();
  await expect(dialog.locator("textarea")).toHaveValue("unfinished text");
});

test("a failed permanent deletion returns focus and retains the trashed text", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  await dialog.locator("textarea").fill("keep me");
  await button("Move to trash").click();
  await button("Trash").click();
  await dialog.getByText("keep me").click();
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke;
    host.invoke = async (command, args) => {
      if (
        command === "put_account_document" &&
        (args.key as { kind: string }).kind === "private_note"
      )
        throw Error("rejected deletion");
      return invoke(command, args);
    };
  });
  await button("Delete permanently").click();
  await button("Confirm permanent deletion").focus();
  await page.keyboard.press("Enter");
  await expect(dialog.getByRole("alert")).toContainText("Change failed");
  await expect(button("Delete permanently")).toBeFocused();
  await expect(dialog.locator("textarea")).toHaveValue("keep me");
});

test("only protected notes require verification, including trash and subsequent opens", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  const body = dialog.locator("textarea");
  const search = dialog.getByRole("searchbox");
  const verify = async (password: string) => {
    await dialog.locator("input[type=password]").fill(password);
    await button("Verify and view").click();
  };
  await button("New note").click();
  await body.fill("normal content");
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await button("New note").click();
  await dialog.locator("input").fill("private title");
  await body.fill("secret content");
  await button("Require verification").click();
  await expect(
    dialog.getByText("Protected note", { exact: true }),
  ).toBeVisible();
  await expect(dialog).not.toContainText("private title");
  await expect(dialog).not.toContainText("secret content");
  await search.fill("secret");
  await expect(
    dialog.getByText("Protected notes are excluded from search."),
  ).toBeVisible();
  await expect(dialog.getByText("No matching notes")).toBeVisible();
  await search.fill("");
  await dialog.getByText("normal content").click();
  await expect(body).toHaveValue("normal content");
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await button("Cancel").click();
  await expect(dialog.getByRole("searchbox")).toBeVisible();
  await dialog.getByText("Protected note", { exact: true }).click();
  const protectedRow = dialog.getByRole("button", { name: /Protected note/ });
  await page.keyboard.press("Escape");
  await expect(protectedRow).toBeFocused();
  await page.keyboard.press("Enter");
  await button("Cancel").click();
  await expect(protectedRow).toBeFocused();
  await page.keyboard.press("Enter");
  await verify("incorrect");
  await expect(dialog.locator("input[type=password]")).toBeFocused();
  await expect(dialog.getByRole("alert")).toBeVisible();
  await expect(body).toHaveCount(0);
  await verify("test-note-password");
  await expect(body).toHaveValue("secret content");
  await body.fill("revised secret");
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await verify("test-note-password");
  await expect(body).toHaveValue("revised secret");
  await button("Move to trash").click();
  await button("Trash").click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await verify("test-note-password");
  await button("Restore").click();
  await button("All notes").click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await verify("test-note-password");
  await button("Remove protection").click();
  await dialog.getByText("private title").click();
  await expect(body).toHaveValue("revised secret");
});

test("canceling protected draft recovery preserves it while ordinary notes stay usable", async ({
  page,
}) => {
  await enterChat(page);
  const trigger = page.getByTestId("open-private-notes");
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  const body = dialog.locator("textarea");
  const verify = async (value: string) => {
    await dialog.locator("input[type=password]").fill(value);
    await button("Verify and view").click();
  };
  await trigger.click();
  await button("New note").click();
  await body.fill("first version");
  await button("Require verification").click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await verify("test-note-password");
  await body.fill("unsaved secret");
  await button("Discard changes").click();
  const original = await switchDevice(page, "d".repeat(32));
  await expect(dialog).toHaveCount(0);
  await switchDevice(page, original);
  await trigger.click();
  const recover = dialog.getByRole("button", {
    name: /Protected note.*Unsaved/,
  });
  await recover.click();
  await verify("wrong");
  await expect(dialog.getByRole("alert")).toBeVisible();
  await button("Cancel").click();
  await dialog.getByText("Protected note", { exact: true }).click();
  await verify("test-note-password");
  await expect(body).toHaveValue("first version");
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await expect(recover).toHaveCount(1);
  await button("New note").click();
  await body.fill("ordinary note");
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await recover.click();
  await expect(body).toHaveCount(0);
  await verify("test-note-password");
  await expect(body).toHaveValue("unsaved secret");
  await expect(button("Remove protection")).toHaveCount(0);
  await button("Save").click();
  await expect(button("Remove protection")).toBeVisible();
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await body.fill("new draft");
  await button("Discard changes").click();
  await switchDevice(page, "d".repeat(32));
  await expect(dialog).toHaveCount(0);
  await switchDevice(page, original);
  await trigger.click();
  await expect(recover).toHaveCount(1);
  await recover.click();
  await verify("test-note-password");
  await expect(body).toHaveValue("new draft");
});

test("interrupting the first protection write cannot auto-open the pending text", async ({
  page,
}) => {
  await enterChat(page);
  const trigger = page.getByTestId("open-private-notes");
  await trigger.click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await button("New note").click();
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke;
    host.invoke = async (command, args) => {
      if (
        command === "put_account_document" &&
        (args.key as { kind: string }).kind === "private_note"
      ) {
        await new Promise<void>((resolve) =>
          window.addEventListener("fail-protect", () => resolve(), {
            once: true,
          }),
        );
        throw Error("interrupted");
      }
      return invoke(command, args);
    };
  });
  await dialog.locator("textarea").fill("sensitive unfinished text");
  await button("Require verification").click();
  await expect(button("Close")).toBeDisabled();
  const original = await switchDevice(page, "d".repeat(32));
  await expect(dialog).toHaveCount(0);
  await page.evaluate(() => window.dispatchEvent(new Event("fail-protect")));
  await switchDevice(page, original);
  await trigger.click();
  await expect(dialog.getByRole("searchbox")).toBeVisible();
  await expect(dialog.locator("textarea")).toHaveCount(0);
  await expect(
    dialog.getByText("Create a note or import a Markdown file."),
  ).toHaveCount(0);
  await dialog.getByRole("searchbox").fill("sensitive");
  await expect(
    dialog.getByText("Protected notes are excluded from search."),
  ).toBeVisible();
  await dialog.getByRole("searchbox").fill("");
  await dialog.getByRole("button", { name: /Protected note.*Unsaved/ }).click();
  await dialog.locator("input[type=password]").fill("test-note-password");
  await button("Verify and view").click();
  await expect(dialog.locator("textarea")).toHaveValue(
    "sensitive unfinished text",
  );
});

for (const retry of ["keyboard", "autosave"])
  test(
    "a rejected protection change distinguishes the saved ordinary version and permits retry by " +
      retry,
    async ({ page }) => {
      await enterChat(page);
      await page.getByTestId("open-private-notes").click();
      const dialog = page.getByRole("dialog");
      const button = (name: string) =>
        dialog.getByRole("button", { name, exact: true });
      await button("New note").click();
      await dialog.locator("textarea").fill("ordinary version");
      await expect(dialog.getByText("Saved locally")).toBeVisible();
      await page.evaluate(() => {
        const host = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (
                command: string,
                args: Record<string, unknown>,
              ) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = host.invoke;
        let reject = true;
        host.invoke = async (command, args) => {
          if (
            reject &&
            command === "put_account_document" &&
            (args.key as { kind: string }).kind === "private_note"
          ) {
            reject = false;
            throw Error("failed");
          }
          return invoke(command, args);
        };
      });
      await button("Require verification").click();
      await expect(dialog.getByText(/saved copy may still open/)).toBeVisible();
      await expect(button("Remove protection")).toHaveCount(0);
      await expect(button("Require verification")).toBeFocused();
      if (retry === "keyboard") await page.keyboard.press("Enter");
      else await dialog.locator("textarea").fill("protected retry text");
      await expect(
        dialog.getByText("Protected note", { exact: true }),
      ).toBeVisible();
      await expect(dialog).not.toContainText("ordinary version");
    },
  );

test("notes show encoded capacity and download a ZIP of eligible saved Markdown only", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("open-private-notes").click();
  const dialog = page.getByRole("dialog");
  const button = (name: string) =>
    dialog.getByRole("button", { name, exact: true });
  await expect(dialog.getByText(/0 \/ 256 sync records/)).toBeVisible();
  await button("New note").click();
  const field = dialog.locator("textarea");
  await field.fill("字".repeat(21000));
  await expect(dialog.getByText(/Near limit/)).toBeVisible();
  await field.fill("字".repeat(22000));
  await expect(dialog.getByText(/bytes over/)).toBeVisible();
  await field.fill("# Saved 🍎");
  await expect(dialog.getByText(/bytes left/)).toBeVisible();
  await expect(dialog.getByText("Saved locally")).toBeVisible();
  await dialog.getByRole("button", { name: /All notes/ }).click();
  await button("New note").click();
  await field.fill("Do not include");
  await button("Require verification").click();
  await expect(dialog.getByText(/2 \/ 256 sync records/)).toBeVisible();
  await button("Export notes").click();
  await expect(dialog.getByText(/Markdown notes selected · 1/)).toBeVisible();
  await button("Cancel").click();
  await button("Export notes").click();
  const download = page.waitForEvent("download");
  await button("Download ZIP").click();
  const file = await download;
  expect(file.suggestedFilename()).toBe("notes.zip");
  const { unzipSync, strFromU8 } = await import("fflate");
  const files = unzipSync(
    await (await import("node:fs/promises")).readFile(await file.path()),
  );
  expect(Object.keys(files)).toHaveLength(1);
  expect(strFromU8(Object.values(files)[0])).toBe("# Saved 🍎");
});
