import { expect, test } from "./tauri-mock";
import { CHANNEL, enterChat, openBobDm, seedTheme } from "./helpers/session";
import { expectVisibleFocus } from "./helpers/ui-audit";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

// With default macOS WebKit settings Option+Tab includes buttons.
function tabKey(browserName: string, reverse = false) {
  return (
    (browserName === "webkit" ? "Alt+" : "") + (reverse ? "Shift+Tab" : "Tab")
  );
}

test.describe("macOS overlay titlebar", () => {
  test.use({
    userAgent:
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
  });

  test("sign-in and registration explain where Touch ID is configured", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await page.goto("/");
    const guidance = page.getByTestId("mac-auth-guidance");
    await expect(guidance).toContainText("macOS System Settings");
    await expect(page.getByTestId("login-submit")).toBeInViewport();
    await page.getByTestId("login-tab-register").click();
    await expect(guidance).toBeVisible();
    await expect(page.getByTestId("login-submit")).toBeInViewport();
  });

  for (const viewport of [
    { width: 760, height: 520 },
    { width: 1040, height: 720 },
  ]) {
    test(`profile clears traffic lights at ${viewport.width}x${viewport.height}`, async ({
      page,
    }) => {
      await page.setViewportSize(viewport);
      await enterChat(page);
      await expect(page.locator("html")).toHaveAttribute("data-os", "macos");
      const avatar = page.getByTestId("open-profile");
      await expect(page.getByTestId("self-identity")).toHaveCSS(
        "padding-top",
        "28px",
      );
      const bounds = await avatar.boundingBox();
      expect(bounds).not.toBeNull();
      expect(bounds!.y).toBeGreaterThanOrEqual(28);
      // Check the avatar's top edge, not just its center: the old layout's upper
      // portion was covered by both traffic lights and the invisible drag strip.
      expect(
        await avatar.evaluate((element) => {
          const rect = element.getBoundingClientRect();
          return element.contains(
            document.elementFromPoint(rect.x + rect.width / 2, rect.y + 1),
          );
        }),
      ).toBe(true);
      await avatar.click({ position: { x: 19, y: 1 } });
      await expect(page.getByRole("dialog")).toBeVisible();
      await page.keyboard.press("Escape");
      await openBobDm(page);
      await expect(page.getByTestId("conversation-header")).toHaveCSS(
        "padding-top",
        "28px",
      );
    });
  }

  test("compact navigation separates the app title from the two action groups", async ({
    page,
    browserName,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await seedTheme(page, "light");
    await page.setViewportSize({ width: 760, height: 520 });
    await page.addInitScript(() =>
      localStorage.setItem("mesh-talk-sidebar-width", "230"),
    );
    await enterChat(page);
    const rail = page.getByTestId("sidebar-shortcuts");
    await expect(rail).toHaveAttribute("data-navigation", "icons");
    await expect(rail).toHaveCSS("box-shadow", "none");
    const header = page.getByTestId("self-identity");
    await expect(header.getByTestId("open-private-notes")).toBeVisible();
    const setBrand = (text: string) =>
      page.evaluate(async (text) => {
        const path = "/src/lib/appIconTheme.ts";
        const { useAppBrand } = await import(/* @vite-ignore */ path);
        useAppBrand.setState({ text });
      }, text);
    await setBrand("Pikachu");
    const name = header.getByTitle("Pikachu", { exact: true });
    await expect(name).toBeVisible();
    await page.evaluate(() => document.fonts.ready);
    const metrics = await name.evaluate((el) => {
      const rect = (selector: string) =>
        document.querySelector(selector)!.getBoundingClientRect();
      const center = (r: DOMRect) => r.top + r.height / 2;
      const actions = Array.from(
        document.querySelectorAll(".sidebar-brand-actions > button"),
        (b) => b.getBoundingClientRect(),
      );
      const controls = rect(".workspace-layout-controls");
      const title = el.getBoundingClientRect();
      return {
        fits: el.scrollWidth <= el.clientWidth,
        start: rect(".sidebar-brand").left,
        bottom: title.bottom,
        gap: actions[0].left - controls.right,
        drag: el.hasAttribute("data-tauri-drag-region"),
        row: controls.top,
        centers: [
          center(rect('[data-tool="chat"]')),
          center(controls),
          ...actions.map(center),
        ],
        widths: actions.map((r) => r.width),
        searchGap:
          rect('[data-testid="sidebar-action-search"]').top - actions[0].bottom,
      };
    });
    expect(metrics.drag).toBe(true);
    expect(metrics.row).toBeGreaterThanOrEqual(28);
    expect(metrics.start).toBeGreaterThanOrEqual(80);
    expect(metrics.bottom).toBeLessThanOrEqual(28);
    await test.info().attach("toolbar-bounds", {
      body: JSON.stringify(metrics),
      contentType: "application/json",
    });
    expect(metrics.fits).toBe(true);
    expect(metrics.gap).toBeGreaterThanOrEqual(6);
    expect(metrics.widths).toEqual([30, 30, 30]);
    expect(
      Math.max(...metrics.centers) - Math.min(...metrics.centers),
    ).toBeLessThanOrEqual(1);
    expect(metrics.searchGap).toBeGreaterThanOrEqual(6);
    await page.screenshot({
      clip: { x: 0, y: 0, width: 320, height: 205 },
      path: test.info().outputPath("mac-sidebar.png"),
    });
    const longName = "A very long custom application name";
    await setBrand(longName);
    const label = header.getByTitle(longName);
    await expect(label).toBeVisible();
    await label.hover({ timeout: 5000 });
    const disclose = async (target: typeof label) => {
      await target.focus();
      await expect(page.getByRole("tooltip")).toContainText(longName);
      await page.keyboard.press("Escape");
      await expect(target).toBeFocused();
    };
    await disclose(label);
    expect(
      await label.evaluate(
        (el) => el.clientWidth > 0 && el.scrollWidth > el.clientWidth,
      ),
    ).toBe(true);
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const hide = button("Hide conversation list");
    const focus = button("Enter focus mode");
    const checkTargets = async () => {
      for (const target of [
        hide,
        focus,
        header.getByTestId("open-private-notes"),
        button("Temporary chat"),
        button("New channel"),
        header.getByTestId("sidebar-action-search"),
      ]) {
        await expect(target).toBeInViewport({ ratio: 1 });
        await expect
          .poll(() =>
            target.evaluate((el) => {
              const { x, y, width: w, height: h } = el.getBoundingClientRect();
              return [
                [w / 2, h / 2],
                [2, h / 2],
                [w - 2, h / 2],
                [w / 2, 2],
                [w / 2, h - 2],
              ].every(([left, top]) =>
                el.contains(document.elementFromPoint(x + left, y + top)),
              );
            }),
          )
          .toBe(true);
      }
    };
    await checkTargets();
    await hide.focus();
    await page.keyboard.press(tabKey(browserName));
    await expect(focus).toBeFocused();
    await page.keyboard.press(tabKey(browserName));
    await expect(label).toBeFocused();
    await expect(page.getByRole("tooltip")).toContainText(longName);
    for (const action of [
      header.getByTestId("open-private-notes"),
      button("Temporary chat"),
      button("New channel"),
      header.getByTestId("sidebar-action-search"),
    ]) {
      await page.keyboard.press(tabKey(browserName));
      await expect(action).toBeFocused();
      await action.press("Enter");
      await expect(page.getByRole("dialog")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(page.getByRole("dialog")).toHaveCount(0);
      await expect(action).toBeFocused();
    }
    await hide.click();
    await expect(header).toBeHidden();
    const show = button("Show conversation list");
    await expect(show).toBeFocused();
    const collapsedBrand = page
      .locator(".workspace-layout-controls")
      .getByTitle(longName);
    await expect(collapsedBrand).toBeVisible();
    const expandFromTitle = async () => {
      await disclose(collapsedBrand);
      await expect(show).toHaveAttribute("aria-disabled", "false");
      await page.keyboard.press("Meta+b");
      await expect(hide).toBeFocused();
      await expect(label).toBeVisible();
    };
    expect((await show.boundingBox())!.x).toBeGreaterThanOrEqual(80);
    expect((await show.boundingBox())!.y).toBeGreaterThanOrEqual(4);
    await expandFromTitle();
    await checkTargets();
    await focus.click();
    await expect(header).toBeHidden();
    await expect(collapsedBrand).toBeVisible();
    await button("Exit focus mode").click();
    await expect(label).toBeVisible();
    await button("Expand navigation").click();
    await expect(rail).toHaveAttribute("data-navigation", "labels");
    await expect(hide).toBeVisible();
    expect((await hide.boundingBox())!.x).toBeGreaterThanOrEqual(72);
    await hide.press("Enter");
    await expandFromTitle();
    await button("Navigation bar").click();
    await button("Hide navigation").click();
    const trigger = rail.getByRole("button", { name: "Show navigation" });
    await expect(trigger).toBeVisible();
    const bounds = await trigger.boundingBox();
    expect(bounds!.y).toBeGreaterThanOrEqual(4);
    expect(
      (await header.locator(".sidebar-brand").boundingBox())!.x,
    ).toBeGreaterThanOrEqual(bounds!.x + bounds!.width);
    await checkTargets();
    await disclose(label);
    const controls = page.locator(".workspace-layout-controls");
    const notes = header.getByTestId("open-private-notes");
    const leftGroup = await controls.boundingBox();
    expect(leftGroup!.x + leftGroup!.width).toBeLessThan(
      (await notes.boundingBox())!.x,
    );
    for (const action of [
      notes,
      button("Temporary chat"),
      button("New channel"),
    ]) {
      await action.click();
      await expect(page.getByRole("dialog")).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(action).toBeFocused();
    }
    await hide.focus();
    await page.screenshot({
      clip: { x: 0, y: 0, width: 320, height: 205 },
      animations: "disabled",
      path: test.info().outputPath("hidden.png"),
    });
    await focus.click();
    await button("Exit focus mode").press("Enter");
    await hide.click();
    await expandFromTitle();
  });

  test("temporary list retains its toolbar through pointer and keyboard focus changes", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 1040, height: 720 });
    await page.addInitScript(() =>
      localStorage.setItem("mesh-talk-sidebar-width", "230"),
    );
    await enterChat(page);
    const rail = page.getByTestId("sidebar-shortcuts");
    await openBobDm(page);
    const forum = rail.getByRole("button", { name: "Forum" });
    const initialBounds = await forum.boundingBox();
    await page.getByRole("button", { name: "Hide conversation list" }).click();
    await expect(page.getByTestId("sidebar")).toBeHidden();
    await forum.click();
    await expect(page.getByRole("main", { name: "Forum" })).toBeVisible();
    expect(await forum.boundingBox()).toEqual(initialBounds);
    await rail.getByRole("button", { name: "Show alongside chat" }).click();
    const show = page.getByRole("button", { name: "Show conversation list" });
    const focus = page.getByRole("button", { name: "Enter focus mode" });
    await page.getByTestId("composer-input").focus();
    await show.click();
    const pane = page.locator("[data-chat-pane]");
    await expect(pane).toHaveAttribute("data-list", "overlay");
    await page.keyboard.press("Escape");
    await expect(show).toBeFocused();
    await page.getByRole("button", { name: "Write a post" }).focus();
    // Simulate WebKit click activation without a focus transfer to the button.
    await show.evaluate((el) => (el as HTMLButtonElement).click());
    await expect(page.getByTestId("sidebar")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(show).toBeFocused();
    await show.click();
    await expect(pane).toHaveAttribute("data-list", "overlay");
    await page.screenshot({
      clip: { x: 0, y: 0, width: 380, height: 205 },
      path: test.info().outputPath("overlay.png"),
    });
    await page.evaluate(async () => {
      const path = "/src/store/chat.ts";
      const { useChat } = await import(/* @vite-ignore */ path);
      useChat.setState({
        active: { ...useChat.getState().active, name: "Updated name" },
      });
    });
    await expect(pane).toHaveAttribute("data-list", "overlay");
    await page
      .locator("[data-forum-heading]")
      .click({ position: { x: 80, y: 40 } });
    await expect(pane).toHaveAttribute("data-list", "closed");
    await show.click();
    await focus.focus();
    // The keyboard hint owns the first Escape. The list still owns focus.
    await expect(page.getByRole("tooltip")).toContainText("Enter focus mode");
    await page.keyboard.press("Escape");
    await expect(page.getByRole("tooltip")).toHaveCount(0);
    await expect(focus).toBeFocused();
    await expect(pane).toHaveAttribute("data-list", "overlay");
    await page.keyboard.press("Escape");
    await expect(show).toBeFocused();
    await show.click();
    await focus.click();
    await page.getByRole("button", { name: "Exit focus mode" }).click();
    await expect(show).toBeVisible();
    expect(await forum.boundingBox()).toEqual(initialBounds);
    await show.press("Enter");
    await page.getByTestId("conversation-row-" + CHANNEL.id).press("Enter");
    await expect(pane).toHaveAttribute("data-list", "closed");
    await expect(page.getByTestId("conversation-header")).toContainText("team");
    await expect(
      page.locator(":is([data-chat-pane], .workspace-layout-controls) :focus"),
    ).toBeInViewport();
    await show.press("Enter");
    await page.getByTestId("open-private-notes").focus();
    await expect(page.getByTestId("open-private-notes")).toBeFocused();
    await page.setViewportSize({ width: 1500, height: 720 });
    await expect(pane).toHaveAttribute("data-list", "closed");
    await expect(show).toBeFocused();
  });

  test("Forum and Moments keep the same layout button when switching pages", async ({
    page,
    browserName,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await seedTheme(page, "light");
    await enterChat(page);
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
        if (cmd === "set_app_settings")
          document.body.dataset.preferenceWrites = String(
            Number(document.body.dataset.preferenceWrites ?? 0) + 1,
          );
        if (cmd === "moment_feed")
          return {
            audience: "snapshot",
            readers: 0,
            recipients: [],
            more: false,
            peers: [],
            posts: [],
          };
        if (cmd === "moment_refresh") return [false, false];
        return invoke(cmd, args);
      };
    });
    const rail = page.getByTestId("sidebar-shortcuts");
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const focus = button("Enter focus mode");
    const exerciseEntry = async (compose: string) => {
      for (const pointer of [true, false]) {
        if (pointer) await button(compose).click();
        else await button(compose).press("Enter");
        await expect(button("Cancel")).toBeVisible();
        if (pointer) await button("Cancel").click();
        else await button("Cancel").press("Enter");
        await expect(button(compose)).toBeFocused();
      }
    };
    const bounds = [];
    const entries = [];
    for (const [name, compose] of [
      ["Forum", "Write a post"],
      ["Moments", "New moment"],
    ]) {
      await rail.getByRole("button", { name, exact: true }).press("Enter");
      await expect(button(compose)).toBeEnabled();
      await expect(page.getByTestId("sidebar")).toBeHidden();
      await expect(
        page.locator(".workspace-layout-controls > button"),
      ).toHaveCount(1);
      await page.screenshot({
        animations: "disabled",
        clip: { x: 0, y: 0, width: 760, height: 245 },
        path: test.info().outputPath(name + ".png"),
      });
      bounds.push(await focus.boundingBox());
      const entry = await button(compose).boundingBox();
      entries.push([entry!.x, entry!.y]);
      // A lazily mounted page may retain focus on the rail until its
      // surface loads. Traverse via keyboard only, including the rail controls.
      for (let tab = 0; tab < 12; tab++) {
        if (
          await button(compose).evaluate((el) => el === document.activeElement)
        )
          break;
        await page.keyboard.press(tabKey(browserName));
      }
      await expect(button(compose)).toBeFocused();
      await page.keyboard.press(tabKey(browserName));
      await page.keyboard.press(tabKey(browserName, true));
      await expect(button(compose)).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(button("Cancel")).toBeVisible();
      await button("Cancel").press("Enter");
      await expect(button(compose)).toBeFocused();
      await expectVisibleFocus(page, button(compose), { dismissAfter: false });
      await expectVisibleFocus(page, focus, { dismissAfter: false });
      await exerciseEntry(compose);
      await focus.click();
      await expect(button(compose)).toBeVisible();
      await exerciseEntry(compose);
      await button("Exit focus mode").press("Enter");
      await expect(focus).toBeFocused();
    }
    expect(bounds[1]).toEqual(bounds[0]);
    expect(entries[1]).toEqual(entries[0]);
    for (const tool of ["favorites", "drive"]) {
      await rail.locator('[data-tool="' + tool + '"]').click();
      await expect(
        page.locator('[data-workspace="' + tool + '"]'),
      ).toBeVisible();
      expect(await focus.boundingBox()).toEqual(bounds[0]);
    }
    await button("Moments").click();
    await button("Expand navigation").click();
    const expanded = await focus.boundingBox();
    await button("Forum").press("Enter");
    await expect(button("Write a post")).toBeVisible();
    expect(await focus.boundingBox()).toEqual(expanded);
    await button("Navigation bar").click();
    await button("Hide navigation").click();
    const nav = rail.getByRole("button", { name: /Show navigation/ });
    const flyout = page.locator("[data-navigation-menu]");
    await expectVisibleFocus(page, nav, { dismissAfter: false });
    await focus.press("Enter");
    await expect(button("Exit focus mode")).toBeVisible();
    await nav.press("Enter");
    await expect(flyout).toBeVisible();
    await page.keyboard.press("Meta+Shift+B");
    await expect(flyout).toBeHidden();
    await expect(focus).toBeVisible();
    await expect(nav).toBeFocused();
    await nav.press("Enter");
    await expect(flyout).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(nav).toBeFocused();
    await page.evaluate(async () => {
      const path = "/src/lib/i18n.ts";
      const { default: i18n } = await import(/* @vite-ignore */ path);
      await i18n.changeLanguage("pt-BR");
    });
    await rail.locator("[data-navigation-trigger]").press("Enter");
    for (const tool of ["forum", "moments", "drive", "favorites"]) {
      const action = flyout.locator('[data-tool="' + tool + '"]');
      await expect(action).toBeInViewport({ ratio: 1 });
      await expect(action).toHaveAccessibleName(/.+/);
      expect(
        await action.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
    }
    await page.keyboard.press("Escape");
    await page.evaluate(async () => {
      const path = "/src/lib/i18n.ts";
      const { default: i18n } = await import(/* @vite-ignore */ path);
      await i18n.changeLanguage("en");
    });
    for (const name of ["Chat", "Forum", "Moments", "Chat"]) {
      await nav.press("Enter");
      await flyout.getByRole("button", { name, exact: true }).press("Enter");
      await expect(flyout).toBeHidden();
      if (name === "Chat")
        await expect(page.getByTestId("sidebar")).toBeVisible();
      else {
        await expect(
          button(name === "Forum" ? "Write a post" : "New moment"),
        ).toBeVisible();
        const primary = button(
          name === "Forum" ? "Write a post" : "New moment",
        );
        await primary.press("Enter");
        await button("Cancel").press("Enter");
        await expect(primary).toBeFocused();
        await expect(primary).toBeInViewport({ ratio: 1 });
        const trigger = await nav.boundingBox();
        expect((await focus.boundingBox())!.x).toBeGreaterThanOrEqual(
          trigger!.x + trigger!.width,
        );
      }
    }
    await page.keyboard.press("Control+Shift+B");
    await expect(rail).toHaveAttribute("data-navigation", "labels");
    await page.setViewportSize({ width: 1440, height: 800 });
    await button("Forum").click();
    const write = button("Write a post");
    await expect(write).toBeVisible();
    const forumEntry = await write.boundingBox();
    await button("Moments").click();
    const create = button("New moment");
    await expect(create).toBeVisible();
    const momentsEntry = await create.boundingBox();
    expect(momentsEntry!.x).toBeCloseTo(forumEntry!.x, 0);
    expect(momentsEntry!.y).toBe(forumEntry!.y);
    await page.setViewportSize({ width: 1040, height: 720 });
    await button("Show alongside chat").click();
    await expect(button("Show conversation list")).toBeVisible();
    const divider = page.getByRole("separator", {
      name: "Resize chat and page",
    });
    const savedWidth = await divider.getAttribute("aria-valuenow");
    const writes = () =>
      page.locator("body").getAttribute("data-preference-writes");
    const before = await writes();
    for (const name of ["Forum", "Moments"]) {
      await button(name).click();
      await expect(button("Show conversation list")).toBeVisible();
      await exerciseEntry(name === "Forum" ? "Write a post" : "New moment");
      await focus.press("Enter");
      await expect(divider).toBeHidden();
      await page.keyboard.press("Meta+Shift+B");
      await expect(divider).toHaveAttribute("aria-valuenow", savedWidth!);
      await expect(button("Show conversation list")).toBeVisible();
      await expect(rail).toHaveAttribute("data-navigation", "labels");
      expect(await writes()).toEqual(before);
    }
    const language = async (lang: string) =>
      page.evaluate(async (lang) => {
        const path = "/src/lib/i18n.ts";
        const { default: i18n } = await import(/* @vite-ignore */ path);
        await i18n.changeLanguage(lang);
      }, lang);
    await language("pt-BR");
    for (const tool of ["forum", "moments"]) {
      await rail.locator('[data-tool="' + tool + '"]').click();
      const surface = page.locator('[data-workspace="' + tool + '"]');
      const localized = button(
        tool === "forum" ? "Escrever publicação" : "Novo momento",
      );
      await localized.scrollIntoViewIfNeeded();
      await expect(localized).toBeInViewport({ ratio: 1 });
      expect(
        await localized.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
      await localized.press("Enter");
      await button("Cancelar").press("Enter");
      await expect(localized).toBeFocused();
      await expect(localized).toBeInViewport({ ratio: 1 });
      const heading = surface.getByRole("heading").first();
      await expect(heading).toBeInViewport({ ratio: 1 });
      expect(
        await heading.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
      expect(
        await surface.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
    }
    await language("en");
    for (const name of ["Forum", "Moments"]) {
      await button(name).press("Enter");
      const panel = page
        .getByRole("region", { name, exact: true })
        .locator("[data-forum-surface], [data-workspace-panel]")
        .first();
      await divider.press("ArrowLeft");
      await page.setViewportSize({ width: 760, height: 520 });
      await expect(panel).toBeFocused();
      await expect(panel).toHaveCSS("outline-offset", "-2px");
      await page.setViewportSize({ width: 1040, height: 720 });
      await button("Hide chat pane").press("Enter");
      await button("Show alongside chat").focus();
      await page.setViewportSize({ width: 760, height: 520 });
      await expect(panel).toBeFocused();
      if (name === "Forum") {
        await page.setViewportSize({ width: 1040, height: 720 });
        await button("Show alongside chat").press("Enter");
      }
    }
    await expect(button("Show conversation list")).toHaveCount(0);
    await button("Chat").click();
    await expect(page.getByTestId("open-private-notes")).toBeVisible();
    await page.evaluate(() => {
      (
        window as unknown as {
          __mockFailNext: (command: string, message: string) => void;
        }
      ).__mockFailNext("set_app_settings", "Layout write rejected");
    });
    await button("Hide conversation list").click();
    const alert = page
      .getByRole("alert")
      .filter({ hasText: "Layout write rejected" });
    await expect(alert).toBeVisible();
    await expect(page.getByTestId("sidebar")).toBeVisible();
    await alert.getByRole("button").click();
    await button("Hide conversation list").click();
    await button("Show conversation list").click();
    await expect(page.getByTestId("sidebar")).toBeVisible();
  });

  test("Drive and Favorites preserve independent searches across all workspace buttons", async ({
    page,
    browserName,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await page.emulateMedia({ reducedMotion: "reduce" });
    await seedTheme(page, "dark");
    await enterChat(page, "tester", "/?data=favorites-attachment");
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
          return {
            entries: [
              {
                id: "draft",
                name: "private.pdf",
                size: 120,
                modified: 100,
                revision: 3,
                folder: false,
                shared: false,
                replicas: 0,
              },
            ],
            protection: [],
            stores: [],
            bytes: 120,
            more: false,
          };
        if (cmd === "moment_feed")
          return {
            audience: "snapshot",
            readers: 0,
            recipients: [],
            more: false,
            peers: [],
            posts: [],
          };
        if (cmd === "moment_refresh") return [false, false];
        return invoke(cmd, args);
      };
    });
    const rail = page.getByTestId("sidebar-shortcuts");
    const shortcut = (name: string) =>
      rail.getByRole("button", { name, exact: true });
    const button = (name: string) =>
      page.getByRole("button", { name, exact: true });
    const focus = button("Enter focus mode");
    const drive = page.locator('[data-workspace="drive"]');
    const favorites = page.getByTestId("message-favorites");
    const search = drive.getByRole("searchbox");
    const filter = page.getByTestId("favorites-search");
    const entry = page.getByTestId("favorite-item").first();
    const folder = button("New folder");
    await shortcut("My drive").press("Enter");
    await expect(folder).toBeEnabled();
    const shared = await focus.boundingBox();
    await page.screenshot({
      clip: { x: 0, y: 0, width: 760, height: 350 },
      path: test.info().outputPath("drive.png"),
    });
    await folder.click();
    await page.keyboard.press("Escape");
    await expect(folder).toBeFocused();
    await search.fill("private");
    await search.press("Enter");
    const clear = drive.getByRole("button", { name: /Clear search/ });
    await expect(clear).toContainText("New folder");
    await expect(folder).toBeHidden();
    await clear.press("Enter");
    await expect(folder).toBeEnabled();
    await expect(search).toBeFocused();
    await search.fill("private");
    await search.press("Enter");
    await expect(clear).toBeVisible();
    await expect(search).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(folder).toBeEnabled();
    await expect(search).toBeFocused();
    await search.fill("private");
    await search.evaluate((el: HTMLInputElement) => el.setSelectionRange(1, 4));
    await shortcut("Favorites").click();
    await expect(entry).toBeVisible();
    await page.screenshot({
      clip: { x: 0, y: 0, width: 760, height: 350 },
      path: test.info().outputPath("favorites.png"),
    });
    await filter.fill("unmatched text");
    await expect(filter).toBeFocused();
    await filter.evaluate((el: HTMLInputElement) => el.setSelectionRange(2, 6));
    await expect(entry).toBeHidden();
    for (const name of ["Forum", "Moments", "My drive", "Favorites"]) {
      await shortcut(name).press("Enter");
      await expect(shortcut(name)).toHaveAttribute("aria-current", "page");
      await expect(
        page.getByRole("region", { name, exact: true }),
      ).toBeVisible();
      if (name === "My drive" || name === "Favorites") {
        const field = name === "My drive" ? search : filter;
        await expect(field).toBeFocused();
        expect(
          await field.evaluate((el: HTMLInputElement) => [
            el.selectionStart,
            el.selectionEnd,
          ]),
        ).toEqual(name === "My drive" ? [1, 4] : [2, 6]);
      }
      expect(await focus.boundingBox()).toEqual(shared);
      const heading = page.locator(
        "[data-workspace]:visible :is([data-forum-heading], [data-page-heading]) > h2",
      );
      await expect(heading).toBeVisible();
      const title = await heading.boundingBox();
      await test.info().attach(name + "-bounds", {
        body: JSON.stringify({ title, focus: shared }),
        contentType: "application/json",
      });
      expect(
        Math.abs(
          title!.y + title!.height / 2 - (shared!.y + shared!.height / 2),
        ),
      ).toBeLessThan(1);
      await focus.press("Enter");
      await button("Exit focus mode").press("Enter");
      await expect(focus).toBeFocused();
      if (name === "My drive") await expect(search).toHaveValue("private");
    }
    await expect(filter).toHaveValue("unmatched text");
    await filter.press("Escape");
    await expect(filter).toHaveValue("");
    await expect(entry).toBeVisible();
    await entry.press("Enter");
    await expect(favorites).toContainText("Keep for the field report");
    await shortcut("My drive").click();
    await search.press("Escape");
    await expect(search).toHaveValue("");
    await shortcut("Favorites").click();
    await expect(favorites).toContainText("Keep for the field report");

    await button("Navigation bar").click();
    await button("Hide navigation").click();
    const nav = rail.getByRole("button", { name: /Show navigation/ });
    const flyout = page.locator("[data-navigation-menu]");
    for (const name of ["My drive", "Favorites"]) {
      await nav.press("Enter");
      const target = flyout.getByRole("button", { name, exact: true });
      await expect(target).toBeInViewport({ ratio: 1 });
      await expect(flyout.locator('[aria-current="page"]')).toBeFocused();
      await page.keyboard.press(tabKey(browserName, name === "My drive"));
      await expect(target).toBeFocused();
      await page.keyboard.press("Enter");
      await expect(flyout).toBeHidden();
      const trigger = await nav.boundingBox();
      expect((await focus.boundingBox())!.x).toBeGreaterThanOrEqual(
        trigger!.x + trigger!.width,
      );
      await expect(name === "My drive" ? folder : favorites).toBeVisible();
    }
    await page.keyboard.press("Meta+Shift+B");
    await page.setViewportSize({ width: 1040, height: 720 });
    await shortcut("Show alongside chat").click();
    const divider = page.getByRole("separator", {
      name: "Resize chat and page",
    });
    await expect(divider).toBeVisible();
    const width = await divider.getAttribute("aria-valuenow");
    const splitControl = await focus.boundingBox();
    expect(splitControl!.y).toBeGreaterThanOrEqual(4);
    for (const name of ["Forum", "Moments", "My drive", "Favorites"]) {
      await shortcut(name).press("Enter");
      const region = page.getByRole("region", { name, exact: true });
      await expect(
        region.locator(":is([data-forum-heading], [data-page-heading]) > h2"),
      ).toBeInViewport({
        ratio: 1,
      });
      expect(await focus.boundingBox()).toEqual(splitControl);
      const title = await region
        .locator(":is([data-forum-heading], [data-page-heading]) > h2")
        .boundingBox();
      await test.info().attach(name + "-split-bounds", {
        body: JSON.stringify({ title, focus: splitControl }),
        contentType: "application/json",
      });
      expect(
        Math.abs(
          title!.y +
            title!.height / 2 -
            (splitControl!.y + splitControl!.height / 2),
        ),
      ).toBeLessThan(1);
      await focus.press("Enter");
      await expect(divider).toBeHidden();
      await button("Exit focus mode").press("Enter");
      await expect(divider).toHaveAttribute("aria-valuenow", width!);
      await page.setViewportSize({ width: 1440, height: 800 });
      await divider.focus();
      const initial = Number(await divider.getAttribute("aria-valuenow"));
      const grip = await divider.boundingBox();
      await page.mouse.move(grip!.x + 2, grip!.y + 100);
      await page.mouse.down();
      await page.mouse.move(grip!.x + 45, grip!.y + 100);
      await expect(divider).not.toHaveAttribute(
        "aria-valuenow",
        String(initial),
      );
      await page.keyboard.press("ArrowLeft");
      await page.keyboard.press("Escape");
      await page.mouse.up();
      await expect(divider).toHaveAttribute("aria-valuenow", String(initial));
      await divider.press("ArrowLeft");
      await expect(divider).toHaveAttribute(
        "aria-valuenow",
        String(initial + 2),
      );
      await divider.press("ArrowRight");
      await expect(divider).toHaveAttribute("aria-valuenow", String(initial));
      await page.setViewportSize({ width: 760, height: 600 });
      await expect(divider).toBeHidden();
      await expect(region).toBeVisible();
      await expect
        .poll(() => region.evaluate((r) => r.contains(document.activeElement)))
        .toBe(true);
      await page.setViewportSize({ width: 1040, height: 720 });
      await expect(divider).toHaveAttribute("aria-valuenow", width!);
    }
    await expect(favorites).toContainText("Keep for the field report");
  });

  test("a paused navigation exit cannot intercept the next pointer action", async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await enterChat(page);
    await page.addStyleTag({
      content:
        '[data-navigation-menu][data-state="closed"] { animation-play-state: paused !important; }',
    });
    const trigger = page.locator("[data-navigation-trigger]");
    await trigger.press("Enter");
    const menu = page.locator("[data-navigation-menu]");
    await expect(menu).toHaveAttribute("data-state", "open");
    await page.keyboard.press("Escape");
    await expect(menu).toHaveAttribute("data-state", "closed");
    expect(
      await menu.evaluate((el) => {
        const r = el.getBoundingClientRect();
        const hit = document.elementFromPoint(
          r.x + r.width / 2,
          r.y + r.height / 2,
        );
        return (
          !!hit && !el.parentElement?.contains(hit) && (el as HTMLElement).inert
        );
      }),
    ).toBe(true);
  });

  test("Drive and Favorites in the overflow menu return focus to the trigger", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await enterChat(page, "tester", "/?data=favorites-attachment");
    await page.evaluate(async () => {
      const path = "/src/store/settings.ts";
      const { useSettings } = await import(/* @vite-ignore */ path);
      useSettings.setState({ workspaceOrder: ["forum", "moments"] });
    });
    const trigger = page.getByRole("button", {
      name: "Navigation bar",
      exact: true,
    });
    const menu = page.locator("[data-navigation-menu]");
    for (const [tool, name] of [
      ["drive", "My drive"],
      ["favorites", "Favorites"],
    ]) {
      await trigger.press("Enter");
      const destination = menu.getByRole("button", { name, exact: true });
      await expect(destination).toBeInViewport({ ratio: 1 });
      await destination.click();
      await expect(menu).toBeHidden();
      await expect(trigger).toHaveAttribute("data-current-destination", tool);
      await expect(
        page.getByRole("region", { name, exact: true }),
      ).toBeVisible();
      await trigger.press("Enter");
      await expect(destination).toHaveAttribute("aria-current", "page");
      await expect(destination).toBeFocused();
      await page.keyboard.press("Escape");
      await expect(trigger).toBeFocused();
    }
  });

  test("lock uses macOS authentication without asking for the app password", async ({
    page,
  }) => {
    await enterChat(page);
    await page.evaluate(() => {
      const internals = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args?: Record<string, unknown>,
            ) => Promise<unknown>;
          };
          __unlockArgs?: Record<string, unknown>;
        }
      ).__TAURI_INTERNALS__;
      const original = internals.invoke;
      internals.invoke = (command, args) => {
        if (command === "unlock_app") {
          (
            window as unknown as { __unlockArgs?: Record<string, unknown> }
          ).__unlockArgs = args;
          return new Promise(() => {});
        }
        return original(command, args);
      };
    });

    await openSidebarMenuAction(page, "sidebar-lock");
    await expect(page.getByTestId("lock-screen")).toBeVisible();
    await expect(page.getByPlaceholder("Password")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Use Touch ID or Mac password" }),
    ).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { __unlockArgs?: { password: unknown } })
              .__unlockArgs?.password,
        ),
      )
      .toBeNull();
  });
});

for (const [platform, userAgent] of [
  ["Windows", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chromium/120"],
  ["Linux", "Mozilla/5.0 (X11; Linux x86_64) Chromium/120"],
]) {
  test.describe(`${platform} sidebar`, () => {
    test.use({ userAgent });
    test("leaves a drag band above sidebar actions", async ({ page }) => {
      await enterChat(page);
      await expect(page.getByTestId("self-identity")).toHaveCSS(
        "padding-top",
        "40px",
      );
      await page.getByTestId("open-profile").click();
      await expect(page.getByRole("dialog")).toBeVisible();
    });
  });
}
