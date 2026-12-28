import type { Page } from "@playwright/test";
import { expect, test } from "./tauri-mock";
import { BOB, CAROL, CHANNEL, enterChat, openBobDm } from "./helpers/session";
import {
  expandOfflineContacts,
  openSidebarMenuAction,
} from "./helpers/sidebar-actions";
import {
  expectDialogFitsViewport,
  expectElementsWithin,
  expectNoHorizontalOverflow,
} from "./helpers/ui-audit";

test.use({ viewport: { width: 760, height: 520 } });

function translationTrigger(page: Page) {
  return page
    .getByTestId("message-bubble")
    .filter({ hasText: "hey, welcome to the mesh" })
    .getByTestId("message-translation");
}
async function translationAction(page: Page, name: string | RegExp) {
  await translationTrigger(page).click();
  await page
    .getByTestId("message-translation-actions")
    .getByRole("button", { name })
    .click();
}

test("first run keeps the form reachable at the minimum window size", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByTestId("login-form")).toBeVisible();
  const tabs = await page.getByTestId("login-tab-signin").boundingBox();
  expect(tabs?.y).toBeGreaterThanOrEqual(32);
  await expectElementsWithin(page, '[data-testid="login-submit"]', "body");
  await page.getByTestId("login-tab-register").click();
  await expectElementsWithin(page, '[data-testid="login-submit"]', "body");
  await expectNoHorizontalOverflow(page, "first run");
});

test("conversation and destinations remain usable at the minimum size", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await expectElementsWithin(page, '[data-testid="composer-input"]', "body");
  await expectElementsWithin(page, '[data-testid="sidebar-overflow"]', "body");
  await expectNoHorizontalOverflow(page, "chat shell");

  for (const [trigger, surface] of [
    ["sidebar-action-files", "files-tray"],
    ["sidebar-nav-connection", "diagnostics-dialog"],
    ["sidebar-nav-settings", "settings-dialog"],
  ]) {
    if (trigger === "sidebar-action-files")
      await page.getByTestId(trigger).click();
    else
      await openSidebarMenuAction(
        page,
        trigger as "sidebar-nav-connection" | "sidebar-nav-settings",
      );
    await expect(page.getByTestId(surface)).toBeVisible();
    await expectDialogFitsViewport(page, surface);
    await page.keyboard.press("Escape");
  }
});

test("conversation controls stay inside a narrow pane after sidebar resize", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("mesh-talk-sidebar-width", "460");
  });
  await enterChat(page);
  await openBobDm(page);
  await expectElementsWithin(
    page,
    '[data-testid="conversation-history-trigger"], [data-testid="conversation-more"]',
    '[data-testid="conversation-header"]',
  );
  await expectElementsWithin(page, '[data-testid="composer-input"]', "main");
  await expectNoHorizontalOverflow(page, "narrow conversation pane");
});

test.describe("conversation actions on Mac", () => {
  test.use({
    userAgent:
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
  });
  test("selection disable confirmation fits expanded labels and restores keyboard focus with reduced motion", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await enterChat(page);
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    const search = page.getByRole("combobox", { name: "Search settings" });
    await search.fill("Smart Assistant");
    await search.press("Enter");
    const control = page.locator("#setting-external-selection-tool");
    if ((await control.getAttribute("aria-checked")) !== "true")
      await control.press("Space");
    await control.press("Space");
    const dialog = page.getByRole("dialog", {
      name: "Smart Assistant",
      exact: true,
    });
    await expect(dialog).toBeVisible();
    const cancel = dialog.getByRole("button", { name: "Cancel" });
    await expect(cancel).toBeFocused();
    expect(
      await dialog.evaluate((el) => getComputedStyle(el).animationName),
    ).toBe("none");
    const actions = cancel.locator("..").locator("button");
    await expect(actions).toHaveCount(2);
    expect(
      await actions.evaluateAll((nodes) => {
        for (const node of nodes)
          node.textContent = (node.textContent + " ").repeat(4);
        return nodes.every(
          (node) =>
            node.scrollWidth <= node.clientWidth + 1 &&
            node.scrollHeight <= node.clientHeight + 1,
        );
      }),
    ).toBe(true);
    await page.keyboard.press("Tab");
    await expect(actions.last()).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
    await expect(control).toBeFocused();
    await expect(control).toHaveAttribute("aria-checked", "true");
  });
  for (const locale of [
    "en",
    "zh-Hans",
    "zh-Hant",
    "yue",
    "es",
    "pt-BR",
    "ja",
    "ko",
  ]) {
    test(`More fits the conversation without clipping actions in ${locale}`, async ({
      page,
    }, testInfo) => {
      await page.addInitScript(
        (lang) => localStorage.setItem("mesh-talk-lang", lang),
        locale,
      );
      await enterChat(page);
      await page.evaluate(() => {
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (cmd: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = api.invoke.bind(api);
        api.invoke = async (cmd, args) =>
          cmd === "conversation_translation"
            ? {
                enabled: true,
                target: (args as { peer: string }).peer.startsWith("group:")
                  ? "a".repeat(32)
                  : "zh-TW",
                direction: "both",
                preview: true,
                inherited: false,
              }
            : cmd === "translate_message"
              ? (args as { mode: number }).mode === 1
                ? [0, JSON.stringify({ "zh-TW": true, en: true })]
                : [1, ""]
              : invoke(cmd, args);
      });
      await openBobDm(page);
      await expect(page.locator("html")).toHaveAttribute("lang", locale);
      const trigger = page.getByTestId("conversation-more");
      const menu = page.getByTestId("conversation-actions");
      const headerTranslation = page
        .getByTestId("conversation-header")
        .locator('[data-testid^="translation-"],svg.lucide-languages');
      if (locale === "en") {
        const message = page
          .locator('[aria-keyshortcuts="Shift+F10"]')
          .filter({ hasText: "hey, welcome to the mesh" })
          .first();
        await message.focus();
        await page.keyboard.press("Shift+F10");
        await expect(page.getByTestId("message-context-menu")).toBeVisible();
        await page.keyboard.press("Escape");
        await expect(message).toBeFocused();
      }
      const checkActions = async () => {
        const actions = menu.getByRole("button");
        expect(await actions.count()).toBeGreaterThan(1);
        for (const action of await actions.all()) {
          if (
            (await action.getAttribute("data-testid")) === "translation-menu"
          ) {
            const title = await action.locator("span").first().innerText();
            const target = await action.getAttribute("title");
            expect(target).toContain(" · ");
            const translate = target!.split(" · ")[0];
            expect(translate.length).toBeGreaterThan(2);
            await expect(action).toHaveAccessibleName(
              title + " · " + translate,
            );
          } else {
            const text = (await action.innerText()).trim();
            expect(text).not.toBe("");
            await expect(action).toHaveAccessibleName(text);
          }
        }
        const overflow = await menu.evaluate((el) =>
          [el, ...el.querySelectorAll("button,span")]
            .filter(
              (node) =>
                node.scrollWidth > node.clientWidth + 1 ||
                node.scrollHeight > node.clientHeight + 1,
            )
            .map((node) => [
              node.textContent,
              node.scrollWidth,
              node.clientWidth,
            ]),
        );
        expect.soft(overflow).toEqual([]);
        const icons = await menu
          .locator("button > svg:first-child")
          .evaluateAll((icons) =>
            icons.map((svg) => svg.getBoundingClientRect().left),
          );
        expect(Math.max(...icons) - Math.min(...icons)).toBeLessThan(1);
      };
      for (const width of [960, 760]) {
        await page.setViewportSize({
          width,
          height: width === 760 ? 520 : 600,
        });

        await trigger.click();
        await expect(menu).toBeVisible();
        await expect(menu.getByTestId("translation-menu")).toContainText(
          "ZH-TW",
        );
        await expect(headerTranslation).toHaveCount(0);
        if (width === 760)
          await page.addStyleTag({
            content:
              'html {font-size:20px!important} [role="dialog"] button {font-size:17px!important}',
          });
        await expect(menu.getByRole("button")).toHaveCount(5);
        await page.evaluate(() => document.fonts.ready);
        await testInfo.attach(`menu-${width}`, {
          body: await menu.screenshot({
            path: testInfo.outputPath(`menu-${width}.png`),
            animations: "disabled",
          }),
          contentType: "image/png",
        });
        await checkActions();
        await menu.getByTestId("translation-menu").click();
        const panel = page.getByTestId("translation-options");
        await expect(panel).toBeVisible();
        await expect(panel.getByRole("switch").first()).toBeChecked();
        const targetChoice = panel.getByRole("combobox").nth(1);
        await expect(targetChoice).toBeEnabled();
        const shown = targetChoice.locator("..").locator("span").first();
        expect(await shown.innerText()).toBe(
          await targetChoice.getAttribute("title"),
        );
        expect(
          await shown.evaluate(
            (el) =>
              el.scrollWidth <= el.clientWidth + 1 &&
              el.scrollHeight <= el.clientHeight + 1,
          ),
        ).toBe(true);
        await testInfo.attach("options-" + width, {
          body: await panel.screenshot({
            animations: "disabled",
            path: testInfo.outputPath("options-" + width + ".png"),
          }),
          contentType: "image/png",
        });
        expect(
          await panel.evaluate((el) => el.scrollWidth - el.clientWidth),
        ).toBe(0);
        await page.keyboard.press("Escape");
        await expect(panel).toBeHidden();
        await page.keyboard.press("Escape");
        await expect(menu).toBeHidden();
      }
      await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();

      await trigger.click();
      await expect(menu.getByTestId("translation-menu")).toContainText(
        "A".repeat(32),
      );
      await expect(headerTranslation).toHaveCount(0);
      await checkActions();
      await testInfo.attach("group-menu-760", {
        body: await menu.screenshot({
          animations: "disabled",
          path: testInfo.outputPath("group-menu-760.png"),
        }),
        contentType: "image/png",
      });
      await page.keyboard.press("Escape");
      await openSidebarMenuAction(page, "sidebar-nav-settings");
      const search = page
        .getByTestId("settings-dialog")
        .locator('input[aria-autocomplete="list"]');
      for (const alias of ["AI Translation", "Custom Relay"]) {
        await search.fill(alias);
        await search.press("Enter");
        await expect(page.locator("#setting-chat-translation")).toBeFocused();
      }
    });
  }
});

test("repeated switches through personal storage, a DM and a group reuse the translation without another Google request", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate((bob) => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    let requests = 0;
    api.invoke = async (cmd, args) => {
      if (cmd === "conversation_translation") {
        if (
          (args as { peer: string }).peer === bob &&
          document.body.dataset.pausePolicy === "fail"
        ) {
          delete document.body.dataset.pausePolicy;
          throw new Error("settings unavailable");
        }
        const paused =
          (args as { peer: string }).peer === bob &&
          document.body.dataset.pausePolicy === "yes";
        if (paused) {
          document.body.dataset.readingPolicy = "yes";
          await new Promise<void>((resolve) =>
            window.addEventListener("resume-policy", () => resolve(), {
              once: true,
            }),
          );
        }
        return {
          enabled: !paused,
          target: "ja",
          direction: "both",
          preview: false,
          provider: "google",
          inherited: false,
        };
      }
      if (cmd === "translate_message") {
        if ((args as { text: string }).text === "hey, welcome to the mesh") {
          document.body.dataset.translations = String(++requests);
          return [0, "メッシュへようこそ"];
        }
        return [1, ""];
      }
      return invoke(cmd, args);
    };
  }, BOB.account);
  await openBobDm(page);
  const result = page.getByText("メッシュへようこそ", { exact: true });
  await expect(result).toBeVisible();
  await expandOfflineContacts(page);
  for (let round = 0; round < 3; round++) {
    for (const peer of [CHANNEL.id, "acc_self_aaaa1111", CAROL.account]) {
      await page.getByTestId(`conversation-row-${peer}`).click();
      await expect(result).toHaveCount(0);
    }
    await openBobDm(page);
    await expect(result).toBeVisible();
    await expect(page.locator("body")).toHaveAttribute(
      "data-translations",
      "1",
    );
  }

  const message = page.getByText("hey, welcome to the mesh");
  await message.click({ button: "right" });
  const menu = page.getByTestId("message-context-menu");
  await expect(menu).toBeVisible();
  await expect(menu).not.toContainText(/translat|read aloud/i);
  await page.keyboard.press("Escape");
  await translationAction(page, "Hide translation");
  await expect(result).toHaveCount(0);
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await openBobDm(page);
  await translationAction(page, /Translate to Japanese/);
  await expect(result).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute("data-translations", "1");

  // Keep the host response pending so an eventual retranslation cannot mask a blank frame.
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await expect(result).toHaveCount(0);
  await page.evaluate(() => {
    document.body.dataset.pausePolicy = "yes";
  });
  await openBobDm(page);
  await expect(page.locator("body")).toHaveAttribute(
    "data-reading-policy",
    "yes",
  );
  await expect(result).toBeVisible();
  await page.getByTestId("conversation-more").click();
  const entry = page.getByTestId("translation-menu");
  await expect(entry).toBeDisabled();
  await expect(entry).toContainText("Chat translation");
  await page.evaluate(() => window.dispatchEvent(new Event("resume-policy")));
  await expect(entry).toBeEnabled();
  await expect(result).toHaveCount(0);
  await expect(page.locator("body")).toHaveAttribute("data-translations", "1");
  await page.keyboard.press("Escape");
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await page.evaluate(() => {
    document.body.dataset.pausePolicy = "fail";
  });
  await openBobDm(page);
  await page.getByTestId("conversation-more").click();
  await expect(entry).toHaveAttribute("aria-description", /unavailable/);
  await entry.click();
  const retry = page.getByRole("button", { name: "Retry", exact: true });
  await page.evaluate(() => {
    document.body.dataset.pausePolicy = "fail";
  });
  await retry.focus();
  await retry.press("Enter");
  await expect(page.locator("body")).not.toHaveAttribute(
    "data-pause-policy",
    "fail",
  );
  await expect(retry).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("translation-provider")).toBeFocused();
  await expect(result).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute("data-translations", "1");
});

for (const platform of ["Windows NT 10.0", "X11; Linux x86_64", "Macintosh"]) {
  test.describe(`Translation service on ${platform}`, () => {
    test.use({ userAgent: `Mozilla/5.0 (${platform})` });
    test("requires opting into Google and clears automatic requests on a switch", async ({
      page,
    }) => {
      await enterChat(page);
      await page.evaluate((native) => {
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (cmd: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = api.invoke.bind(api);
        let japaneseAttempts = 0,
          frenchAttempts = 0;
        let inherited = false;
        let policy = {
          provider: "system",
          enabled: native,
          preview: native,
          direction: "both",
          target: "en",
        };
        api.invoke = async (cmd, args) => {
          const input = args as {
            reset?: boolean;
            policy?: typeof policy;
            online?: { purpose: string };
            target: string;
            mode: number;
          };
          if (cmd === "conversation_translation") {
            if (input.policy) policy = input.policy;
            if (input.reset) {
              inherited = true;
              policy = {
                ...policy,
                provider: native ? "relay" : "google",
                direction: "incoming",
                enabled: false,
                preview: true,
              };
            }
            return {
              ...policy,
              native_available: native,
              inherited,
              relay: native
                ? {
                    endpoint: "https://translator.example/v1",
                    model: "demo",
                    revision: "one",
                  }
                : null,
              device_defaults: {
                ...policy,
                provider: native ? "relay" : "google",
                direction: "incoming",
                enabled: false,
                preview: true,
              },
            };
          }
          if (cmd === "translate_message") {
            if (input.mode === 1)
              return [
                0,
                JSON.stringify({
                  en: true,
                  ja: !!input.online || japaneseAttempts > 1,
                  fr: !!input.online || frenchAttempts > 1,
                }),
              ];
            if (input.mode === 2 && input.target === "fr")
              return [++frenchAttempts === 1 ? 2 : 0, ""];
            if (input.mode === 2 && input.target === "ja")
              return [++japaneseAttempts === 1 ? 2 : 0, ""];
            if (input.online)
              document.body.dataset.onlinePurpose = input.online.purpose;
            if ((input as { text?: string }).text === "缺少语言包")
              return [2, ""];
            return input.online ? [4, ""] : [1, ""];
          }
          return invoke(cmd, args);
        };
      }, platform === "Macintosh");
      if (platform === "Macintosh")
        await page.addStyleTag({
          content: "html { font-size: 20px !important; }",
        });
      await openBobDm(page);
      const header = page.getByTestId("conversation-header");
      const originalHeader = await header.innerText();
      if (platform === "Macintosh") {
        const editor = page.getByTestId("composer-input");
        await editor.fill("缺少语言包");
        const recovery = page.locator("[data-language-recovery]");
        await expect(recovery).toBeVisible();
        await page.getByTestId("conversation-more").press("Enter");
        await page.getByTestId("translation-menu").press("Enter");
        await page
          .getByTestId("translation-options")
          .getByRole("button", { name: /This language pair needs a download/ })
          .press("Enter");
        await expect(page.getByTestId("translation-options")).toHaveCount(0);
        await expect(page.getByTestId("conversation-actions")).toHaveCount(0);
        await expect(recovery).toBeFocused();
        await editor.fill("");
      }
      await page.getByTestId("conversation-more").press("Enter");
      await page.getByTestId("translation-menu").press("Enter");
      const panel = page.getByTestId("translation-options");
      const provider = panel.getByTestId("translation-provider");
      await expect(provider).toHaveValue("system");
      await expect(provider).not.toHaveAccessibleDescription(/With Google/);
      await expect(panel.getByRole("switch")).toHaveCount(
        platform === "Macintosh" ? 1 : 0,
      );
      const reset = panel.getByRole("button", {
        name: "Use device defaults",
        exact: true,
      });
      await expect(reset).toHaveAccessibleDescription(
        /Draft translation Auto-preview/,
      );
      expect(
        await reset.evaluate((el) => {
          const css = getComputedStyle(el);
          return (
            parseFloat(css.borderTopWidth) >= 1 &&
            el.clientHeight >= 32 &&
            el.scrollWidth <= el.clientWidth + 1 &&
            !!el.querySelector("svg")
          );
        }),
      ).toBe(true);
      if (platform !== "Macintosh") {
        await provider.press("a");
        await expect(provider).toHaveValue("relay");
        await expect(page.locator("body")).not.toHaveAttribute(
          "data-online-purpose",
          /.+/,
        );
        await expect(reset).toHaveAccessibleDescription(/including drafts/);
        const setup = panel.getByRole("button", {
          name: "Set up AI Translation",
        });
        await setup.focus();
        await setup.press("Enter");
        const dialog = page.getByTestId("settings-dialog");
        await expect(dialog.getByLabel("API URL")).toBeVisible();
        await expect(panel).toBeHidden();
        await page.keyboard.press("Escape");
        await expect(dialog).toBeHidden();
        await expect(page.getByTestId("conversation-more")).toBeFocused();
        await page.getByTestId("conversation-more").click();
        await page.getByTestId("translation-menu").click();
        await provider.selectOption("system");
      } else {
        await expect(reset).toHaveAccessibleDescription(
          /translator\.example.*including drafts/,
        );
        await expect(reset).toHaveAccessibleDescription(
          /Auto-translate messages Off/,
        );
      }
      if (platform === "Macintosh") {
        const language = panel.getByRole("combobox").nth(1);
        await language.selectOption("ja");
        const retry = panel.getByRole("button", {
          name: "Retry downloading Japanese",
          exact: true,
        });
        await expect(retry).toBeVisible();
        await expect(language).toHaveValue("en");
        await retry.click();
        await expect(retry).toHaveCount(0);
        await expect(language).toHaveValue("ja");
        await expect(language).toBeEnabled();
        await expect(language).toBeFocused();
        await expect(language).toBeInViewport();
        const draftLanguage = panel.locator("[data-draft-target]");
        await draftLanguage.focus();
        await draftLanguage.selectOption("fr");
        await panel
          .getByRole("button", { name: "Retry downloading French" })
          .click();
        await expect(draftLanguage).toHaveValue("fr");
        await expect(draftLanguage).toBeFocused();
        await expect(language).toHaveValue("ja");
        await draftLanguage.selectOption("");
        await language.selectOption("en");
        await expect(language).toHaveValue("en");
        await provider.focus();
      }
      await provider.selectOption("google");
      await expect(provider).toHaveValue("google");
      await expect(provider).toHaveAccessibleDescription(/With Google/);
      await expect(provider).toBeFocused();
      const toggles = panel.getByRole("switch");
      const mode = panel.locator("[data-draft-mode]");
      await expect(toggles.first()).not.toBeChecked();
      await expect(mode).toHaveValue("off");
      await expect(page.locator("body")).not.toHaveAttribute(
        "data-online-purpose",
        /.+/,
      );
      const target = panel.getByRole("combobox").nth(1);
      await target.focus();
      await target.selectOption("ja");
      await expect(target).toHaveValue("ja");
      await expect(target).toBeFocused();
      await expect(panel.locator("[data-draft-target]")).toHaveCount(0);
      const direction = panel.getByRole("combobox").nth(2);
      await direction.focus();
      await direction.selectOption("incoming");
      await expect(direction).toBeFocused();
      await expect(direction).toHaveValue("incoming");
      await expect(toggles.first()).not.toBeChecked();
      await expect(page.locator("body")).not.toHaveAttribute(
        "data-online-purpose",
        /.+/,
      );
      await toggles.first().focus();
      await page.keyboard.press("Space");
      await expect(toggles.first()).toBeFocused();
      await expect(page.locator("body")).toHaveAttribute(
        "data-online-purpose",
        "incoming",
      );
      await expect(mode).toHaveValue("off");
      expect(
        await panel.evaluate((el) => el.scrollWidth - el.clientWidth),
      ).toBe(0);
      const translationEntry = page.getByTestId("translation-menu");
      await expect(translationEntry).toHaveAttribute(
        "aria-description",
        /messages · On.*translation · Off/,
      );
      expect(await header.innerText()).toBe(originalHeader);
      await mode.selectOption("autoPreview");
      await expect(translationEntry).toHaveAttribute(
        "aria-description",
        /messages · On.*translation · Auto-preview/,
      );
      await expect(
        translationEntry.locator("[data-translation-auto]"),
      ).toBeVisible();
      await toggles.first().click();
      await expect(
        translationEntry.locator("[data-translation-auto]"),
      ).toHaveCount(0);
      await expect(translationEntry).toHaveAttribute(
        "aria-description",
        /messages · Off.*translation · Auto-preview/,
      );
      await expect(translationEntry).toContainText("JA");
      expect(
        await translationEntry.evaluate(
          (el) => el.scrollWidth - el.clientWidth,
        ),
      ).toBeLessThanOrEqual(1);
      if (platform !== "Macintosh") {
        await mode.selectOption("manual");
        await expect(translationEntry).toHaveAttribute(
          "aria-description",
          /translation · Manual/,
        );
      }
      await provider.selectOption("system");
      await expect(translationEntry).not.toContainText("JA");
      await expect(translationEntry).toHaveAttribute(
        "aria-description",
        /messages · Off.*translation · Off/,
      );
      await expect(provider).toHaveValue("system");
      await expect(panel.getByRole("switch")).toHaveCount(
        platform === "Macintosh" ? 1 : 0,
      );
      await provider.selectOption("google");
      await toggles.first().click();
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
      await page.keyboard.press("Escape");
      await expect(page.getByTestId("conversation-actions")).toBeHidden();
      await expect(page.getByTestId("conversation-more")).toBeFocused();
      const changeTarget = page
        .getByRole("button", { name: "Translate to", exact: true })
        .first();
      await changeTarget.focus();
      await changeTarget.press("Enter");
      await expect(target).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(panel).toBeHidden();
      await expect(page.getByTestId("conversation-more")).toBeFocused();
      await page.getByTestId("conversation-more").click();
      await translationEntry.click();
      await mode.selectOption("autoPreview");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      const editor = page.getByTestId("composer-input");
      await editor.fill("keep this draft");
      const correction = page
        .getByTestId("composer")
        .getByRole("button", { name: "Translate to", exact: true });
      await correction.focus();
      await correction.press("Enter");
      await expect(target).toBeFocused();
      await target.press((await target.inputValue()) === "ja" ? "Home" : "End");
      await expect(target).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(editor).toBeFocused();
      await expect(editor).toHaveValue("keep this draft");
      await page.getByTestId("conversation-more").click();
      await translationEntry.click();
      await panel.getByRole("combobox").nth(2).selectOption("outgoing");
      await expect(reset).toHaveAccessibleDescription(/Received only/);
      await reset.focus();
      await reset.press("Enter");
      await expect(reset).toHaveCount(0);
      await expect(provider).toBeInViewport();
      await expect(provider).toBeFocused();
      await expect(provider).toHaveValue(
        platform === "Macintosh" ? "relay" : "google",
      );
      await expect(direction).toHaveValue("incoming");
      await expect(mode).toHaveValue("autoPreview");
      await expect(editor).toHaveValue("keep this draft");
    });
  });
}

test("AI Translation saves ten profiles but dispatches only three selected sources", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    const config = (n: number) => ({
      name:
        n === 6
          ? ""
          : n === 7
            ? "AI Translation 6"
            : n === 9
              ? "Google Translate"
              : n === 2
                ? "Google"
                : "Model " + n,
      endpoint: "http://127.0.0.1:3425",
      model: "m" + n,
      revision: "r" + n,
    });
    const relays = Object.fromEntries(
      Array.from({ length: 8 }, (_, i) => ["relay" + (i + 2), config(i + 2)]),
    );
    const policy = {
      provider: "relay",
      enabled: false,
      preview: false,
      target: "ja",
      direction: "both",
      compare: {},
    };
    const calls: string[] = [];
    api.invoke = async (cmd, args) => {
      const input = args as {
        slot: string;
        change: ReturnType<typeof config> & { key: string };
        mode: number;
        online?: { relay_slot?: string; relay_revision: string };
      };
      if (cmd === "configure_translation_relay") {
        if (
          input.slot !== "relay10" ||
          input.change.name !== "Model 10" ||
          input.change.key !== "test-key" ||
          input.change.model !== "m10"
        )
          throw Error("Wrong profile");
        relays.relay10 = config(10);
      } else if (cmd === "translate_message") {
        if (input.mode === 1) return [0, '{"ja":true}'];
        const slot = input.online?.relay_slot ?? "relay";
        calls.push(slot + "/" + input.online?.relay_revision);
        document.body.dataset.requests = calls.sort().join(",");
        return [0, "result-" + slot];
      } else if (cmd !== "conversation_translation") return invoke(cmd, args);
      return {
        ...policy,
        relay: config(1),
        relays,
        native_available: true,
        device_defaults: policy,
        inherited: false,
      };
    };
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  const search = page.getByRole("combobox", { name: "Search settings" });
  await search.fill("AI Translation");
  await search.press("Enter");
  const panel = page.getByTestId("settings-page-appearance");
  const add = panel.getByRole("button", { name: /Add profile/ });
  await add.click();
  const name = panel
    .getByLabel("Profile name (optional)")
    .filter({ visible: true })
    .last();
  await expect(name).toBeFocused();
  await name.fill("Model 10");
  await panel.getByLabel("API URL").last().fill("http://127.0.0.1:3425");
  await panel.getByLabel("Model (optional)").last().fill("m10");
  await panel.getByLabel("API Key", { exact: true }).last().fill("test-key");
  await panel.getByRole("button", { name: "Test & save" }).last().click();
  await expect(panel.getByText(/10\/10/)).toBeVisible();
  await expect(add).toHaveCount(0);
  await expect(
    panel.getByTestId("translation-provider").locator("option[value=relay9]"),
  ).toHaveText("Google Translate · AI Translation 9 · 127.0.0.1:3425");
  await expect(
    panel.getByTestId("translation-provider").locator("option[value=relay6]"),
  ).toHaveText("AI Translation 6 · 127.0.0.1:3425");
  await expect(
    panel.getByTestId("translation-provider").locator("option[value=relay7]"),
  ).toHaveText("AI Translation 6 · AI Translation 7 · 127.0.0.1:3425");
  await expect(
    panel.getByTestId("translation-provider").locator("option"),
  ).toHaveCount(12);
  await page.keyboard.press("Escape");
  await openBobDm(page);
  const message = page
    .locator('[aria-keyshortcuts="Shift+F10"]')
    .filter({ hasText: "hey, welcome to the mesh" })
    .first();
  await message.focus();
  const dialog = page.getByRole("dialog");
  for (const cancel of [true, false]) {
    await translationTrigger(page).press("Enter");
    const compare = page
      .getByTestId("message-translation-actions")
      .getByRole("button", {
        name: "Compare translations",
      });
    await compare.press("Enter");
    await expect(dialog).toBeVisible();
    if (cancel) {
      await page.keyboard.press("Escape");
      await expect(message).toBeFocused();
    }
  }
  const choice = (n: number) =>
    dialog.getByRole("checkbox", {
      name: n === 2 ? "Google · AI Translation 2" : "Model " + n,
      exact: true,
    });
  await expect(
    dialog.getByRole("checkbox", { name: /^Model 1 127\.0\.0\.1/ }),
  ).toBeChecked();
  await expect(
    dialog.getByRole("checkbox", {
      name: "Google Translate · AI Translation 9",
      exact: true,
    }),
  ).toHaveAccessibleDescription("127.0.0.1:3425 · m9");
  await choice(2).press("Space");
  await choice(10).press("Space");
  await expect(choice(3)).toBeDisabled();
  await expect(
    dialog.getByRole("checkbox", { name: "Google Translate", exact: true }),
  ).toBeDisabled();
  await choice(2).press("Space");
  await expect(choice(3)).toBeEnabled();
  await choice(2).press("Space");
  await expect(page.locator("body")).not.toHaveAttribute("data-requests", /.+/);
  await dialog
    .getByRole("button", { name: "Compare translations" })
    .press("Enter");
  await expect(message).toBeFocused();
  const results = page.getByTestId("translation-comparison");
  await expect(
    results.getByText("Google · AI Translation 2", { exact: true }),
  ).toBeVisible();
  for (const slot of ["relay", "relay2", "relay10"])
    await expect(
      results.getByText("result-" + slot, { exact: true }),
    ).toBeVisible();
  await expect(page.locator("body")).toHaveAttribute(
    "data-requests",
    "relay/r1,relay10/r10,relay2/r2",
  );
});

test("AI Translation tests a fresh key before saving and accepts a local URL without a model", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    let policy = {
      provider: "system",
      enabled: false,
      preview: false,
      direction: "both",
      target: "en",
    };
    let relay: unknown = null;
    api.invoke = async (cmd, args) => {
      const input = args as {
        policy?: typeof policy;
        change: {
          key: string;
          model: string;
          endpoint: string;
          action: string;
        };
      };
      if (cmd === "configure_translation_relay") {
        const { key, model, endpoint, action } = input.change;
        if (action === "remove") throw "storage";
        if (key === "session" || key === "storage") throw key;
        if (action === "save" && key === "needs-model") throw "model";
        if (action === "save" && key !== "test-key") throw "denied";
        if (action === "save")
          await new Promise<void>((resolve) =>
            window.addEventListener("finish-test-save", () => resolve(), {
              once: true,
            }),
          );
        relay = action === "save" ? { endpoint, model, revision: "r1" } : null;
      } else if (cmd !== "conversation_translation") {
        if (cmd === "translate_message") return [0, '{"en":true}'];
        return invoke(cmd, args);
      }
      if (input.policy) policy = input.policy;
      return {
        ...policy,
        relay,
        native_available: false,
        inherited: true,
        device_defaults: policy,
      };
    };
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await expect(page.locator("#setting-chat-translation")).toHaveCount(0);
  const search = page.getByRole("combobox", { name: "Search settings" });
  await search.fill("Custom Relay");
  await search.press("Enter");
  const panel = page.getByTestId("settings-page-appearance");
  await expect(panel.locator("#setting-chat-translation")).toBeFocused();
  await panel.getByTestId("translation-provider").selectOption("relay");
  const url = panel.getByLabel("API URL");
  const secret = panel.getByLabel("API Key", { exact: true });
  await url.fill("https://relay.example/v1");
  await panel.getByLabel("Model (optional)").fill("test-model");
  await secret.fill("old");
  await url.fill("https://second.example/v1");
  await expect(
    panel.getByText("Re-enter the API key.", { exact: true }),
  ).toBeVisible();
  await expect(secret).toHaveValue("");
  const toggle = panel.getByRole("button", { name: /AI Translation/ });
  await toggle.click();
  await expect(url).toBeHidden();
  await toggle.click();
  await expect(url).toHaveValue("https://second.example/v1");
  await expect(panel.getByLabel("Model (optional)")).toHaveValue("test-model");
  await panel.getByLabel("Model (optional)").fill("");
  await url.fill("http://127.0.0.1:3425");
  const submit = panel.getByRole("button", { name: "Test & save" });
  await submit.click();
  await expect(secret).toBeFocused();
  await expect(secret).toHaveAttribute("aria-invalid", "true");
  await expect(secret).toHaveAccessibleDescription("Enter the API key.");
  await secret.fill("bad");
  await expect(secret).toHaveAttribute("aria-invalid", "false");
  expect(
    await submit.evaluate((btn) => btn.getBoundingClientRect().height),
  ).toBeGreaterThanOrEqual(32);
  await submit.click();
  await expect(panel.getByRole("alert")).toContainText("API key rejected");
  await expect(secret).toHaveValue("");
  await expect(secret).toBeFocused();
  await expect(secret).toHaveAccessibleDescription(/API key rejected/);
  await toggle.click();
  await toggle.click();
  await expect(secret).toHaveAccessibleDescription(/API key rejected/);
  await secret.focus();
  await page.keyboard.type("needs-model");
  await expect(secret).toHaveAttribute("aria-invalid", "false");
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await submit.click();
  await expect(panel.getByRole("alert")).toContainText("requires a model");
  await expect(panel.getByRole("alert")).toContainText("Re-enter the API key");
  await expect(panel.getByLabel("Model (optional)")).toBeFocused();
  const model = panel.getByLabel("Model (optional)");
  await model.fill("unknown");
  await expect(model).toHaveAttribute("aria-invalid", "false");
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(
    panel.getByText("Re-enter the API key.", { exact: true }),
  ).toBeVisible();
  await secret.fill("needs-model");
  await submit.click();
  await expect(model).toHaveAccessibleDescription(/rejected this model/);
  await expect(model).toBeFocused();
  await model.fill("");
  await secret.fill("test-key");
  await submit.click();
  for (const field of [url, model, secret, toggle])
    await expect(field).toBeDisabled();
  await page.evaluate(() =>
    window.dispatchEvent(new Event("finish-test-save")),
  );
  await expect(panel.getByText(/127\.0\.0\.1:3425 receives/)).toBeVisible();
  await expect(secret).toBeHidden();
  await panel
    .getByRole("button", { name: /AI Translation.*Default model/ })
    .click();
  await expect(secret).toHaveValue("");
  await expect(
    panel.getByText(/automatic translation, draft previews and comparisons/),
  ).toBeVisible();
  await secret.fill("unsaved-replacement");
  const remove = panel.getByRole("button", { name: "Remove", exact: true });
  await remove.click();
  await remove.click();
  await expect(panel.getByRole("alert")).toContainText("disk space");
  await expect(panel.getByRole("alert")).not.toContainText("Re-enter");
  await expect(secret).toHaveValue("unsaved-replacement");
  await expect(panel.getByText(/127\.0\.0\.1:3425 receives/)).toBeVisible();
  await url.fill("http://other.example/v1");
  await secret.fill("test-key");
  await submit.click();
  await expect(url).toBeFocused();
  await expect(url).toHaveAccessibleDescription(/Use HTTPS/);
  await url.fill("https://next.example/v1");
  await expect(
    panel.getByText("Test destination · next.example"),
  ).toBeVisible();
  await secret.fill("bad");
  await submit.click();
  await expect(secret).toBeFocused();
  await expect(panel.getByText(/127\.0\.0\.1:3425 receives/)).toBeVisible();
  await expect(
    panel.getByText("Test destination · next.example"),
  ).toBeVisible();
  for (const [failure, hint] of [
    ["storage", "disk space"],
    ["session", "Reopen settings"],
  ]) {
    await secret.fill(failure);
    await submit.click();
    await expect(panel.getByRole("alert")).toContainText(hint);
    await expect(panel.getByText(/127\.0\.0\.1:3425 receives/)).toBeVisible();
  }
  expect(
    await panel.evaluate((el) => el.scrollWidth - el.clientWidth),
  ).toBeLessThanOrEqual(1);
});

test("compare translations only on confirmation, retry one service and reveal blind choices", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    const calls = { system: 0, google: 0, relay: 0 };
    let target = "zh";
    let provider = "system";
    let rejectSwitch = true;
    api.invoke = async (cmd, args) => {
      if (cmd === "conversation_translation") {
        const policy = (
          args as {
            policy?: {
              target: string;
              provider: string;
              enabled: boolean;
              preview: boolean;
            };
          }
        ).policy;
        if (policy) {
          if (policy.provider === "google" && rejectSwitch) {
            rejectSwitch = false;
            throw Error("Write failed");
          }
          target = policy.target;
          provider = policy.provider;
          document.body.dataset.policy = JSON.stringify([
            provider,
            policy.enabled,
            policy.preview,
          ]);
        }
        return {
          enabled: false,
          target,
          direction: "both",
          preview: false,
          provider,
          native_available: true,
          inherited: false,
          relay: {
            revision: "one",
            endpoint: "http://127.0.0.1:3425",
            model: "auto/auto",
          },
        };
      }
      if (cmd === "translate_message") {
        if ((args as { mode: number }).mode === 1)
          return [0, JSON.stringify({ ja: true, zh: true })];
        const input = args as {
          online?: {
            purpose: { compare: { provider: string } };
            relay_revision?: string;
          };
        };
        const service = !input.online
          ? "system"
          : input.online.relay_revision
            ? "relay"
            : "google";
        if (input.online && input.online.purpose.compare.provider !== service)
          throw Error("Unconfirmed");
        calls[service]++;
        document.body.dataset.requests = JSON.stringify(calls);
        if (target === "zh")
          return service === "google" ? [4, ""] : [0, "初始结果"];
        if (service === "relay" && calls.relay === 2) return [3, ""];
        return [0, service === "google" ? "こんにちは" : "ようこそ"];
      }
      return invoke(cmd, args);
    };
  });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await openBobDm(page);
  await translationAction(page, "Compare translations");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toHaveCSS("animation-name", "none");
  await expect(
    page.locator("body > .fixed.inset-0[data-state=open]"),
  ).toHaveCSS("animation-name", "none");
  await expect(dialog.getByRole("checkbox", { name: /Apple/ })).toBeChecked();
  const relayChoice = dialog.getByRole("checkbox", {
    name: "AI Translation",
    exact: true,
  });
  await dialog.getByRole("checkbox", { name: "Google Translate" }).press("Tab");
  await expect(relayChoice).toBeFocused();
  await expect(relayChoice).toHaveAccessibleDescription(
    "127.0.0.1:3425 · auto/auto",
  );
  await expect(dialog.getByText("127.0.0.1:3425 · auto/auto")).toBeVisible();
  await dialog.getByRole("checkbox", { name: "Google Translate" }).check();
  await dialog
    .getByRole("checkbox", { name: "AI Translation", exact: true })
    .check();
  await expect(page.locator("body")).not.toHaveAttribute("data-requests", /.+/);
  await dialog.getByRole("button", { name: "Compare translations" }).click();
  const results = page.getByTestId("translation-comparison");
  await results.getByRole("button", { name: "Translate to" }).click();
  await page.locator("[data-translation-target]").selectOption("ja");
  await expect(results.getByText("こんにちは")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(
    results.getByRole("button", { name: "Hide sources" }),
  ).toHaveCount(0);
  const retry = results.getByRole("button", { name: "Retry" });
  await retry.focus();
  await retry.press("Enter");
  await expect(results).toBeFocused();
  await expect(results.getByText("ようこそ", { exact: true })).toHaveCount(1);
  const more = results.getByRole("button", {
    name: /Compare translations · More/,
  });
  await more.focus();
  await more.press("Enter");
  await page.getByRole("button", { name: "Hide sources" }).click();
  await expect(results).not.toContainText("Google");
  await translationAction(page, "Compare translations");
  await expect(
    dialog.getByRole("checkbox", { name: "Hide sources" }),
  ).toBeChecked();
  await page.keyboard.press("Escape");
  await expect(results).not.toContainText("Google");
  for (const letter of ["A", "B"]) {
    await expect(
      results.getByRole("button", {
        name: "Prefer this · " + letter,
        exact: true,
      }),
    ).toHaveCount(1);
    await expect(
      results.getByRole("button", {
        name: "Copy translation · " + letter,
        exact: true,
      }),
    ).toHaveCount(1);
  }
  await results
    .getByText("ようこそ", { exact: true })
    .locator("..")
    .getByRole("button", { name: "Prefer this" })
    .click();
  await results.getByRole("button", { name: "Reveal sources" }).click();
  await expect(results).toContainText("Google");
  await expect(results).toContainText("Apple ✓");
  await expect(results).toContainText("AI Translation ✓");
  await expect(results).not.toContainText(/3425|auto\/auto/);
  await expect(
    results.getByText("AI Translation", { exact: true }),
  ).toHaveAttribute("title", "127.0.0.1:3425 · auto/auto");
  const serviceInfo = results.getByRole("button", {
    name: "AI Translation",
    exact: true,
  });
  await serviceInfo.press("Enter");
  await expect(
    page.getByText("127.0.0.1:3425 · auto/auto", { exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(serviceInfo).toBeFocused();
  await translationAction(page, "Compare translations");
  await expect(
    dialog.getByRole("checkbox", { name: "Google Translate" }),
  ).toBeChecked();
  await expect(
    dialog.getByRole("checkbox", { name: "Hide sources" }),
  ).not.toBeChecked();
  await dialog.getByRole("checkbox", { name: "Google Translate" }).uncheck();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(results).toContainText("AI Translation ✓");
  await expect(results).toContainText("こんにちは");
  await expect(page.locator("body")).toHaveAttribute(
    "data-requests",
    JSON.stringify({ system: 2, google: 2, relay: 3 }),
  );
  await expectNoHorizontalOverflow(page, "translation comparison");
  await more.click();
  await page.getByRole("button", { name: /Preferred service/ }).click();
  const panel = page.getByTestId("translation-options");
  // Preferred service delegates to ConversationMore. Only that popover can commit a switch.
  await expect(page.getByTestId("conversation-more")).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(page.getByTestId("conversation-more")).toHaveAttribute(
    "aria-controls",
    (await panel.getAttribute("id"))!,
  );
  await expect(panel.getByRole("button", { name: /Apple/ })).toBeDisabled();
  await expect(
    panel.getByRole("button", { name: "Google Translate" }),
  ).toBeEnabled();
  await page.keyboard.press("Escape");
  await expect(more).toBeFocused();
  await expect(page.locator("body")).toHaveAttribute(
    "data-policy",
    '["system",false,false]',
  );
  await more.click();
  await page.getByRole("button", { name: /Preferred service/ }).click();
  const selectGoogle = panel.getByRole("button", { name: "Google Translate" });
  await selectGoogle.focus();
  await selectGoogle.press("Enter");
  await expect(selectGoogle).toHaveAccessibleDescription(
    /Settings not saved.*Apple/,
  );
  await expect(selectGoogle).toBeFocused();
  await selectGoogle.press("Enter");
  await expect(page.locator("body")).toHaveAttribute(
    "data-policy",
    '["google",false,false]',
  );
  await expect(panel).toHaveCount(0);
  await expect(results).toHaveCount(0);
  await expect(page.getByTestId("conversation-more")).toBeFocused();
});

test("comparison retry names the recipient and translates visible history only after saving", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    let failed = false;
    const policy = {
      provider: "system",
      enabled: true,
      preview: false,
      target: "ja",
      direction: "both",
      native_available: true,
      inherited: false,
      compare: {},
    };
    api.invoke = async (cmd, args) => {
      if (cmd === "conversation_translation") {
        const change = (args as { policy?: { compare?: { google?: number } } })
          .policy;
        if (change?.compare) {
          if (!failed) {
            failed = true;
            throw Error("Write failed");
          }
          policy.compare =
            change.compare.google === 0 ? { google: Date.now() } : {};
        }
        return policy;
      }
      if (cmd === "translate_message") {
        const input = args as { mode: number; online?: unknown };
        if (input.mode === 1) return [0, JSON.stringify({ ja: true })];
        if (input.online) document.body.dataset.forwarded = "yes";
        return [1, ""];
      }
      return invoke(cmd, args);
    };
  });
  await openBobDm(page);
  await page.getByTestId("conversation-more").click();
  await page.getByTestId("translation-menu").click();
  const panel = page.getByTestId("translation-options");
  await panel.getByText("Compare translations", { exact: true }).click();
  const google = panel.getByRole("checkbox", { name: "Google Translate" });
  await google.focus();
  await google.press("Space");
  const retry = panel.getByRole("button", {
    name: /Retry.*Compare translations.*Google Translate.*On/,
  });
  await expect(retry).toBeVisible();
  await expect(google).not.toBeChecked();
  await expect(page.locator("body")).not.toHaveAttribute(
    "data-forwarded",
    "yes",
  );
  await retry.click();
  await expect(google).toBeChecked();
  await expect(panel.getByRole("alert")).toHaveCount(0);
  await expect(page.locator("body")).toHaveAttribute("data-forwarded", "yes");
  await expectNoHorizontalOverflow(page, "comparison permissions");
});

test("blind comparison conceals sources from the first result and sends a rejected model to setup", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke.bind(api);
    let retry = false,
      replaced = false;
    api.invoke = async (cmd, args) => {
      if (cmd === "configure_translation_relay") replaced = true;
      if (
        cmd === "conversation_translation" &&
        replaced &&
        (args as { peer: string }).peer !== "defaults"
      ) {
        document.body.dataset.refreshing = "yes";
        await new Promise<void>((done) =>
          window.addEventListener("continue-reload", () => done(), {
            once: true,
          }),
        );
        document.body.dataset.refreshing = "done";
      }
      if (
        cmd === "conversation_translation" ||
        cmd === "configure_translation_relay"
      )
        return {
          enabled: false,
          target: "ja",
          direction: "both",
          preview: false,
          provider: "google",
          native_available: false,
          inherited: false,
          relay: {
            revision: replaced ? "two" : "one",
            endpoint: "http://127.0.0.1:3425",
            model: replaced ? "new-model" : "unavailable-model",
          },
        };
      if (cmd === "translate_message") {
        const input = args as {
          online?: { relay_revision?: string };
          mode: number;
        };
        if (input.mode === 1) return [0, JSON.stringify({ en: true })];
        if (input.online?.relay_revision && !retry) {
          retry = true;
          return [3, ""];
        }
        return input.online?.relay_revision
          ? [5, ""]
          : [0, "Welcome to the network"];
      }
      return invoke(cmd, args);
    };
  });
  await page.addStyleTag({ content: "html{font-size:20px!important}" });
  await openBobDm(page);
  await translationAction(page, "Compare translations");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  expect(
    await dialog.evaluate((el) => el.scrollWidth - el.clientWidth),
  ).toBeLessThanOrEqual(1);
  await dialog
    .getByRole("checkbox", { name: "AI Translation", exact: true })
    .check();
  await dialog.getByRole("checkbox", { name: "Hide sources" }).check();
  await dialog.getByRole("button", { name: "Compare translations" }).click();
  const results = page.getByTestId("translation-comparison");
  await expect(results).toContainText("Welcome to the network");
  await expect(results.getByText("Welcome to the network")).toHaveAttribute(
    "lang",
    "ja",
  );
  await expect(
    results.getByText("Translation unavailable. Try again."),
  ).toHaveAttribute("lang", /^en/);
  await results.getByRole("button", { name: /Retry · [AB]/ }).click();
  expect(await results.ariaSnapshot()).not.toMatch(
    /Google|3425|unavailable-model/,
  );
  await results.getByRole("button", { name: "Reveal sources to fix" }).click();
  await expect(results).toContainText("The relay rejected this model");
  await results.getByRole("button", { name: /Set up AI Translation/ }).click();
  await expect(
    page.getByTestId("settings-dialog").getByLabel("API URL"),
  ).toBeVisible();
  const editor = page.getByTestId("settings-dialog");
  const remove = editor.getByRole("button", { name: "Remove", exact: true });
  await remove.focus();
  await remove.press("Enter");
  const cancel = editor.getByRole("button", { name: "Cancel", exact: true });
  await expect(cancel).toBeFocused();
  await cancel.press("Enter");
  await expect(remove).toBeFocused();
  await remove.press("Enter");
  await cancel.press("Escape");
  await expect(remove).toBeFocused();
  await editor.evaluate((el) => el.setAttribute("data-instance", "original"));
  await editor.getByLabel("Model (optional)").fill("new-model");
  await editor.getByLabel("API Key", { exact: true }).fill("synthetic");
  await editor.getByRole("button", { name: "Test & save" }).click();
  await expect(page.locator("body")).toHaveAttribute("data-refreshing", "yes");
  await expect(editor).toHaveAttribute("data-instance", "original");
  await page.evaluate(() => window.dispatchEvent(new Event("continue-reload")));
  await expect(page.locator("body")).toHaveAttribute("data-refreshing", "done");
  await expect(editor).toHaveAttribute("data-instance", "original");
  await page.keyboard.press("Escape");
  await expect(editor).toHaveCount(0);
});
for (const preview of [false, true]) {
  test(
    "draft translation " +
      (preview
        ? "accepts only a ready preview with Tab and reuses in-flight work"
        : "translates the selection once, cancels stale work and supports undo"),
    async ({ page }) => {
      await enterChat(page);
      await page.evaluate((preview) => {
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (cmd: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = api.invoke.bind(api);
        let policy = {
          enabled: true,
          preview,
          provider: "google",
          target: "ja",
          draft_target: "en",
          direction: "both",
          compare: {},
        };
        const calls: string[] = [];
        api.invoke = async (cmd, args) => {
          const input = args as {
            policy?: typeof policy;
            text: string;
            target: string;
            mode: number;
            online?: { purpose: string };
          };
          if (cmd === "conversation_translation") {
            if (input.policy) policy = input.policy;
            return {
              ...policy,
              inherited: false,
              native_available: true,
              device_defaults: policy,
            };
          }
          if (cmd === "translate_message") {
            if (input.mode === 1)
              return [0, JSON.stringify({ en: true, ja: true, fr: true })];
            if (["incoming", "outgoing"].includes(input.online?.purpose ?? ""))
              return [1, ""];
            calls.push(
              [input.online?.purpose, input.text, input.target].join(":"),
            );
            document.body.dataset.draftRequests = calls.join("|");
            if (input.text.startsWith("慢"))
              await new Promise<void>((r) =>
                window.addEventListener("finish-translation", () => r(), {
                  once: true,
                }),
              );
            if (input.text === "失败") return [3, ""];
            if (input.text === "你好 @Alice") return [0, "Hello @Alice"];
            return [0, input.target === "fr" ? "Bonjour" : "Hello"];
          }
          return invoke(cmd, args);
        };
      }, preview);
      await openBobDm(page);
      const input = page.getByTestId("composer-input"),
        button = page.getByTestId("draft-translate");
      const requests = page.locator("body");
      const primary = (await page.evaluate(() =>
        /Macintosh|Mac OS X/i.test(navigator.userAgent),
      ))
        ? "Meta"
        : "Control";
      const translate = () => input.press(primary + "+Shift+l");
      const release = () =>
        page.evaluate(() =>
          window.dispatchEvent(new Event("finish-translation")),
        );
      await page.emulateMedia({ reducedMotion: "reduce" });
      await expect(button).toHaveCount(0);
      await input.fill("你好");
      if (preview) {
        await expect(button).toHaveAccessibleName(/English.*Google/);
        await translate();
        const apply = page.getByRole("button", {
          name: "Use translation",
          exact: true,
        });
        await expect(apply).toBeVisible();
        await expect(button).toHaveCount(0);
        await expect(input).toHaveValue("你好");
        await input.press("Tab");
        await expect(input).toHaveValue("Hello");
        await expect(input).toBeFocused();
        await input.press(primary + "+z");
        await expect(input).toHaveValue("你好");
        await input.fill("取消预览");
        await input.press("Escape");
        await expect(input).toHaveValue("取消预览");
        await page.waitForTimeout(550);
        await expect(requests).toHaveAttribute(
          "data-draft-requests",
          "draft:你好:en",
        );
        await input.fill("慢预览");
        await expect(requests).toHaveAttribute(
          "data-draft-requests",
          "draft:你好:en|draft:慢预览:en",
        );
        await page.getByTestId("conversation-more").click();
        const menu = page.getByTestId("translation-menu");
        await expect(menu).toHaveAccessibleDescription(
          /Japanese.*Draft language.*English/,
        );
        await menu.click();
        const direction = page.locator('select:has(option[value="incoming"])');
        await direction.selectOption("incoming");
        await expect(direction).toHaveValue("incoming");
        await page.keyboard.press("Escape");
        await page.keyboard.press("Escape");
        await input.focus();
        for (const hidden of [true, false]) {
          await page.evaluate((hidden) => {
            Object.defineProperty(document, "hidden", {
              configurable: true,
              value: hidden,
            });
            document.dispatchEvent(new Event("visibilitychange"));
          }, hidden);
          await expect(button).toHaveCount(hidden ? 0 : 1);
        }
        await page.evaluate(() => Reflect.deleteProperty(document, "hidden"));
        await translate();
        await expect(button).toHaveAttribute("aria-keyshortcuts", "Escape");
        await expect(page.getByTestId("composer-send")).toBeDisabled();
        await expect(
          page.getByTestId("composer").getByText("Translating…"),
        ).toBeVisible();
        await release();
        await expect(apply).toBeVisible();
        await expect(input).toHaveValue("慢预览");
        await expect(requests).toHaveAttribute(
          "data-draft-requests",
          "draft:你好:en|draft:慢预览:en",
        );
        await input.press("Tab");
        await expect(input).toHaveValue("Hello");
        await input.fill("再见");
        await expect(apply).toBeVisible();
        await input.press("Escape");
        await expect(apply).toHaveCount(0);
        await input.press("Tab");
        await expect(input).not.toBeFocused();
        await expect(input).toHaveValue("再见");
        await expect(requests).toHaveAttribute(
          "data-draft-requests",
          "draft:你好:en|draft:慢预览:en|draft:再见:en",
        );
        await input.fill("仅选部分");
        await expect(apply).toBeVisible();
        await input.evaluate((el: HTMLTextAreaElement) =>
          el.setSelectionRange(0, 2),
        );
        await input.press("Tab");
        await expect(input).toHaveValue("仅选部分");
        await input.fill("你好 @Alice");
        await expect(apply).toBeVisible();
        await input.evaluate((el: HTMLTextAreaElement) =>
          el.setSelectionRange(5, 7),
        );
        await translate();
        await expect(apply).toHaveCount(0);
        await expect(page.getByText(/Keep links and @mentions/)).toBeVisible();
        await input.press("Tab");
        await expect(input).not.toBeFocused();
        await expect(input).toHaveValue("你好 @Alice");
        return;
      }
      // A legacy preview-off profile stays quiet even with message translation on.
      await expect(button).toHaveCount(0);
      await input.press("Tab");
      await expect(input).not.toBeFocused();
      await expect(requests).not.toHaveAttribute("data-draft-requests", /.+/);
      await input.fill("https://example.org");
      await expect(button).toHaveCount(0);
      await input.fill("12345");
      await expect(button).toHaveCount(0);
      await input.fill("输入法");
      await input.dispatchEvent("compositionstart");
      await translate();
      await input.dispatchEvent("compositionend");
      await input.fill("Hello @Alice");
      await input.evaluate((el: HTMLTextAreaElement) =>
        el.setSelectionRange(8, 11),
      );
      await translate();
      await expect(requests).not.toHaveAttribute("data-draft-requests", /.+/);
      await expect(
        page.getByRole("alert").filter({ hasText: "Keep links" }),
      ).toBeVisible();
      await input.fill("单次");
      await translate();
      await expect(input).toHaveValue("Hello");
      await expect(button).toHaveCount(0);
      await input.fill("手动");
      await page.getByTestId("conversation-more").click();
      await page.getByTestId("translation-menu").click();
      const mode = page.locator("[data-draft-mode]");
      await expect(mode).toHaveValue("off");
      await expect(page.locator("[data-draft-target]")).toHaveCount(0);
      await mode.focus();
      await mode.press("m");
      await expect(mode).toHaveValue("manual");
      await expect(mode).toBeFocused();
      await expect(page.locator("[data-draft-target]")).toHaveValue("en");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      await expect(button).toHaveAccessibleName(/English.*Google/);
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        "draft_once:单次:en",
      );
      const long = "x".repeat(3999);
      await input.fill(long + "你好");
      await translate();
      await expect(
        page.getByRole("alert").filter({ hasText: "4,000" }),
      ).toBeVisible();
      await expect(input).toHaveValue(long + "你好");
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        "draft_once:单次:en",
      );
      await input.press("End");
      await input.press("Shift+ArrowLeft");
      await input.press("Shift+ArrowLeft");
      await button.click();
      await expect(input).toHaveValue(long + "Hello");
      await input.fill("Hi 你好!");
      await input.evaluate((el: HTMLTextAreaElement) =>
        el.setSelectionRange(3, 5),
      );
      await translate();
      await expect(input).toHaveValue("Hi Hello!");
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        "draft_once:单次:en|draft_once:你好:en|draft_once:你好:en",
      );
      for (const hidden of [true, false]) {
        await page.evaluate((hidden) => {
          Object.defineProperty(document, "hidden", {
            configurable: true,
            value: hidden,
          });
          document.dispatchEvent(new Event("visibilitychange"));
        }, hidden);
        await expect(button).toHaveCount(hidden ? 0 : 1);
      }
      await page.evaluate(() => Reflect.deleteProperty(document, "hidden"));
      await input.press(primary + "+z");
      await expect(input).toHaveValue("Hi 你好!");
      await expect
        .poll(() =>
          input.evaluate((el: HTMLTextAreaElement) => [
            el.selectionStart,
            el.selectionEnd,
          ]),
        )
        .toEqual([3, 5]);
      await input.fill("慢翻译");
      await translate();
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        /慢翻译:en$/,
      );
      await translate();
      await input.press("Enter");
      await expect(input).toHaveValue("慢翻译");
      await expect(page.getByTestId("composer-send")).toBeDisabled();
      await input.fill("新草稿");
      await release();
      await expect(page.getByTestId("composer-send")).toBeEnabled();
      await expect(input).toHaveValue("新草稿");
      await input.fill("慢取消");
      await button.click();
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        /慢取消:en$/,
      );
      await input.press("Escape");
      await release();
      await expect(input).toHaveValue("慢取消");
      await input.fill("失败 第二段");
      await input.evaluate((el: HTMLTextAreaElement) =>
        el.setSelectionRange(0, 2),
      );
      await translate();
      await expect(
        page.getByTestId("composer").getByRole("button", { name: "Retry" }),
      ).toBeVisible();
      await input.evaluate((el: HTMLTextAreaElement) =>
        el.setSelectionRange(3, 6),
      );
      await expect(
        page.getByTestId("composer").getByRole("button", { name: "Retry" }),
      ).toHaveCount(0);
      await expect(input).toHaveValue("失败 第二段");
      await input.press("ArrowLeft");
      await input.press("Shift+ArrowRight");
      await expect(
        page.getByTestId("composer").getByRole("button", { name: "Retry" }),
      ).toHaveCount(0);
      await input.fill("你好");
      await page.getByTestId("conversation-more").click();
      await page.getByTestId("translation-menu").click();
      await expect(
        page.getByRole("button", { name: "Use device defaults" }),
      ).toHaveAccessibleDescription(/Japanese.*Draft language.*English/);
      await page.locator("[data-draft-target]").selectOption("fr");
      await expect(page.locator("[data-draft-target]")).toHaveValue("fr");
      await expect(page.locator("[data-translation-target]")).toHaveValue("ja");
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      await button.click();
      await expect(input).toHaveValue("Bonjour");
      await expect(input).toBeFocused();
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        "draft_once:单次:en|draft_once:你好:en|draft_once:你好:en|draft_once:慢翻译:en|draft_once:慢取消:en|draft_once:失败:en|draft_once:你好:fr",
      );
      await page.getByTestId("conversation-more").click();
      await page.getByTestId("translation-menu").click();
      await expect(mode).toHaveValue("manual");
      await mode.selectOption("off");
      await expect(page.locator("[data-draft-target]")).toHaveCount(0);
      await page.keyboard.press("Escape");
      await page.keyboard.press("Escape");
      await input.fill("@Alice.你好");
      await input.evaluate((el: HTMLTextAreaElement) =>
        el.setSelectionRange(6, 9),
      );
      await translate();
      await expect(requests).toHaveAttribute(
        "data-draft-requests",
        /draft_once:\.你好:fr$/,
      );
      await expect(
        page.getByRole("alert").filter({ hasText: "Keep links" }),
      ).toBeVisible();
      await expect(input).toHaveValue("@Alice.你好");
      await expect(button).toHaveCount(0);
      await input.press("Escape");
      await input.fill("关闭后");
      await expect(button).toHaveCount(0);
      await expectNoHorizontalOverflow(page, "draft action");
    },
  );
}
