import { capturePhone } from "./pwa-capture.mjs";
import assert from "node:assert/strict";

async function pinch(page) {
  const cdp = await page.context().newCDPSession(page);
  try {
    for (let i = 0; i < 12; i++) {
      const touchPoints = [
        { x: 160 - i * 10, y: 315, id: 1 },
        { x: 230 + i * 10, y: 315, id: 2 },
      ];
      await cdp.send("Input.dispatchTouchEvent", {
        type: i ? "touchMove" : "touchStart",
        touchPoints,
      });
    }
    await cdp.send("Input.dispatchTouchEvent", {
      type: "touchEnd",
      touchPoints: [],
    });
    return await page.evaluate(async () => {
      await new Promise((resolve) =>
        requestAnimationFrame(() => requestAnimationFrame(resolve)),
      );
      return visualViewport.scale;
    });
  } finally {
    await cdp.detach();
  }
}

// An emulated display mode is not evidence of an OS installation.
export async function verifyShell(browser, options, origin, useWebKit) {
  const home = origin + "/mesh-talk/pwa/";
  for (const standalone of [true, false]) {
    const context = await browser.newContext({
      ...options,
      isMobile: true,
      hasTouch: true,
      viewport: { width: 390, height: 844 },
    });
    try {
      await context.addInitScript((value) => {
        Object.defineProperty(navigator, "standalone", { value });
        Object.defineProperty(navigator, "share", {
          value: async (payload) => {
            window.shared = payload.url;
            throw new DOMException("cancel", "AbortError");
          },
        });
        Object.defineProperty(navigator, "clipboard", {
          value: {
            writeText: async () => {
              throw Error("denied");
            },
          },
        });
      }, standalone);
      const page = await context.newPage();
      page.setDefaultTimeout(8000);
      await page.goto(home);
      await page.locator("#scan").waitFor();
      assert.equal(await page.locator("#install-tip").isHidden(), standalone);
      const guards = await page.evaluate(() => {
        const el = document.querySelector("#link");
        const test = (event) => !el.dispatchEvent(event);
        const init = { bubbles: true, cancelable: true };
        const result = ["gesturestart", "gesturechange", "gestureend"].map(
          (type) => test(new Event(type, init)),
        );
        result.push(test(new WheelEvent("wheel", { ...init, ctrlKey: true })));
        for (const key of ["+", "-", "0", "="])
          for (const modifier of ["metaKey", "ctrlKey"])
            result.push(
              test(
                new KeyboardEvent("keydown", {
                  ...init,
                  key,
                  [modifier]: true,
                }),
              ),
            );
        const move = (n) =>
          test(
            Object.assign(new Event("touchmove", init), { touches: Array(n) }),
          );
        result.push(move(2));
        return {
          zoom: result,
          ordinary: [
            move(1),
            test(new WheelEvent("wheel", init)),
            test(
              new KeyboardEvent("keydown", {
                ...init,
                metaKey: true,
                key: "c",
              }),
            ),
          ],
        };
      });
      assert.ok(guards.zoom.every((blocked) => blocked === standalone));
      assert.ok(guards.ordinary.every((blocked) => !blocked));
      const title = page.locator("#link h1:visible");
      await capturePhone(page, standalone ? "installed-home" : "browser-home");
      await title.dblclick();
      if (!useWebKit) {
        const cdp = await context.newCDPSession(page);
        const box = await title.boundingBox();
        await cdp.send("Input.dispatchTouchEvent", {
          type: "touchStart",
          touchPoints: [{ x: box.x + 18, y: box.y + 16 }],
        });
        await page.waitForTimeout(650); // Deliberate long press.
        await cdp.send("Input.dispatchTouchEvent", {
          type: "touchEnd",
          touchPoints: [],
        });
        await cdp.detach();
      }
      assert.equal(await page.evaluate(() => getSelection().toString()), "");
      assert.equal(
        await page.locator("#brand").evaluate((img) => img.draggable),
        false,
      );
      if (standalone) {
        await title.tap();
        await title.tap();
        assert.equal(await page.evaluate(() => visualViewport.scale), 1);
      } else {
        await page.locator("#install-tip summary").click();
        await page.evaluate(() => {
          const event = new Event("beforeinstallprompt", { cancelable: true });
          Object.assign(event, {
            prompt: async () => {},
            userChoice: Promise.resolve({ outcome: "dismissed" }),
          });
          window.dispatchEvent(event);
        });
        await page.locator("#install").click();
        assert.ok(await page.locator("#install").isHidden());
        assert.ok(await page.locator("#scan").isVisible());
      }
      await page.locator("#settings").click();
      await page.locator("#large-text").check();
      await page.locator("#public-link summary").click();
      await page.locator("#share-home").click();
      assert.equal(await page.evaluate(() => window.shared), home);
      assert.equal(await page.locator("#share-feedback").textContent(), "");
      await page.locator("#copy-home").click();
      assert.equal(
        await page
          .locator("#public-address")
          .evaluate((el) => el.value.slice(el.selectionStart, el.selectionEnd)),
        home,
      );
      if (standalone) await capturePhone(page, "public-sharing");
      await page.locator("#close").click();
      await page.waitForFunction(() => !history.state?.view);
      await page.reload();
      await page.locator("#scan").waitFor();
      assert.ok(
        await page.evaluate(() =>
          document.documentElement.hasAttribute("data-large-text"),
        ),
      );
      await page.setViewportSize({ width: 667, height: 320 });
      await page.locator("#manual summary").click();
      const input = page.locator("#invitation");
      await input.fill("one two");
      await input.evaluate((el) => el.setSelectionRange(4, 7));
      await page.keyboard.insertText("three");
      assert.equal(await input.inputValue(), "one three");
      await page.locator("#pair button").scrollIntoViewIfNeeded();
      assert.ok(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= innerWidth,
        ),
      );
      if (standalone) await capturePhone(page, "large-landscape");
      await page.setViewportSize({ width: 390, height: 844 });
      await page.reload();
      await page.locator("#scan").waitFor();
      if (!useWebKit) {
        const scale = await pinch(page);
        assert.ok(
          standalone ? scale === 1 : scale > 1,
          "unexpected pinch scale " + scale,
        );
        console.log(
          "Chromium pinch scale",
          standalone ? "installed simulation" : "browser",
          scale,
        );
      }
    } finally {
      await context.close();
    }
  }
  console.log(
    "Passed display mode guards, input selection, installation dismissal, public sharing and larger text.",
    browser.version(),
  );
}
