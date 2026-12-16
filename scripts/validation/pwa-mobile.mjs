import { chromium } from "../../frontend/node_modules/playwright/index.mjs";
import assert from "node:assert/strict";

export async function checkMobile(request) {
  const browser = await chromium.launch();
  try {
    const page = await browser.newPage();
    page.setDefaultTimeout(6000);
    page.on("pageerror", (e) => console.error(e.message));
    await page.route("https://example.org/**", async (route) => {
      const file =
        new URL(route.request().url()).pathname.split("/").pop() ||
        "index.html";
      try {
        await route.fulfill({
          path: new URL("../../tmp/site/pwa/" + file, import.meta.url).pathname,
        });
      } catch {
        await route.abort();
      }
    });
    const client = await page.context().newCDPSession(page);
    await client.send("WebAuthn.enable");
    const { authenticatorId } = await client.send(
      "WebAuthn.addVirtualAuthenticator",
      {
        options: {
          protocol: "ctap2",
          ctap2Version: "ctap2_1",
          transport: "internal",
          hasResidentKey: true,
          hasUserVerification: true,
          isUserVerified: true,
          hasPrf: true,
          automaticPresenceSimulation: true,
        },
      },
    );
    await page.goto("https://example.org/mesh-talk/pwa/");
    const ready = () =>
      page.waitForFunction(() => document.querySelector("#launch").hidden);
    await ready();
    const read = (value) =>
      page.evaluate(
        async (value) =>
          (await import("./outbox.js")).localPreference("sample", value),
        value,
      );
    await read("original");
    const change = async () => {
      await page.evaluate(() => document.querySelector("#app-lock").click());
      await page.locator("#privacy-action").waitFor();
      console.log(await page.locator("#privacy-action").textContent());
      await page.locator("#privacy-action").click();
    };
    await change();

    await page
      .locator("#privacy-action")
      .filter({ hasText: "Unlock" })
      .waitFor();
    await assert.rejects(read(), /Locked/);
    // Exercise cancellation without mutating the virtual authenticator's
    // persistent verification state.
    await page.evaluate(() => {
      navigator.credentials.get = async () => {
        delete navigator.credentials.get;
        throw new DOMException("Cancelled", "NotAllowedError");
      };
    });
    await page.locator("#privacy-action").click();
    await page.waitForFunction(
      () => document.querySelector("#privacy-status").textContent.length > 0,
    );
    await assert.rejects(read(), /Locked/);
    await page.locator("#privacy-action").click();
    await ready();
    assert.equal(await read(), "original");
    await read("updated");
    await change();
    await ready();
    assert.equal(await read(), "updated");
    console.log(
      "Passkey rotation, lock, unlock, protected write and removal passed",
    );
    const run = async (op, params = {}) => {
      const info = await request({ op, ...params });
      assert.ok(info.challenge);
      const response = await page.evaluate(
        async ({ op, info }) =>
          (await import("./alerts.js")).credential(op, info),
        { op, info },
      );
      assert.equal((await request({ op, response, ...params })).ok, true);
    };
    await run("register");
    assert.ok((await request({ op: "status" })).id);
    const state = await request({ op: "status" });
    await run("subscribe", {
      token: "ab".repeat(16),
      subscription: {
        endpoint: "https://web.push.apple.com/fake",
        keys: {
          auth: Buffer.alloc(16).toString("base64url"),
          p256dh: state.pushKey,
        },
      },
    });
    assert.equal((await request({ op: "status" })).enabled, true);
    await request({ op: "unsubscribe" });
    assert.equal((await request({ op: "status" })).enabled, false);
    await run("remove");
    assert.equal((await request({ op: "status" })).id, null);
    console.log("Verified registration and assertion against real Worker code");
    await change();
    await page
      .locator("#privacy-action")
      .filter({ hasText: "Unlock" })
      .waitFor();
    await client.send("WebAuthn.setUserVerified", {
      authenticatorId,
      isUserVerified: false,
    });
    await page.locator("#privacy-action").click();
    await page.waitForFunction(
      () => document.querySelector("#privacy-status").textContent.length > 0,
    );
    await assert.rejects(read(), /Locked/);
  } finally {
    await browser.close();
  }
}
