import {
  chromium,
  devices,
} from "../../frontend/node_modules/playwright/index.mjs";
import assert from "node:assert/strict";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const site =
  process.env.PWA_TEST_SITE ||
  fileURLToPath(new URL("../../tmp/site/", import.meta.url));

async function install(browser, model, origin = "https://example.org") {
  const page = await browser.newPage(devices[model]);
  page.setDefaultTimeout(6000);
  page.on("pageerror", (e) => console.error(e.message));
  await page.route(origin + "/**", async (route) => {
    const file =
      new URL(route.request().url()).pathname.split("/").pop() || "index.html";
    try {
      await route.fulfill({
        path: join(site, "pwa", file),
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
  await page.goto(origin + "/mesh-talk/pwa/");
  const ready = () =>
    page.waitForFunction(() => document.querySelector("#launch").hidden);
  await ready();
  return { page, client, authenticatorId, ready };
}

// Keep the same authenticator alive across the offline host change. The
// snapshot only transports the registered public credential.
export async function startOfficeAuthenticator() {
  const browser = await chromium.launch();
  try {
    const phone = await install(browser, "iPhone 13");
    let stale;

    return {
      async saveCounter() {
        const { credentials } = await phone.client.send(
          "WebAuthn.getCredentials",
          {
            authenticatorId: phone.authenticatorId,
          },
        );
        assert.equal(credentials.length, 1);
        stale = await install(browser, "iPad Pro 11");
        await stale.client.send("WebAuthn.addCredential", {
          authenticatorId: stale.authenticatorId,
          credential: credentials[0],
        });
      },
      async submit(request, op, expected = 200, params = {}) {
        const { page } = expected === 403 && op === "remove" ? stale : phone;
        const info = await request({ op, ...params });
        const response = await page.evaluate(
          async ({ op, info }) =>
            (await import("./alerts.js")).credential(op, info),
          { op, info },
        );
        const result = await request({ op, response, ...params }, expected);
        if (expected === 200) assert.equal(result.ok, true);
        return response.id;
      },
      close: () => browser.close(),
    };
  } catch (error) {
    await browser.close();
    throw error;
  }
}

export async function checkMobile(request, { push = true } = {}) {
  const browser = await chromium.launch();
  try {
    const identity = (page) =>
      page.evaluate(async () => {
        const { loadDevice, deviceId, savedBinding } =
          await import("./device.js");
        return {
          id: await deviceId(await loadDevice()),
          paired: !!(await savedBinding()),
        };
      });
    const { page, client, authenticatorId, ready } = await install(
      browser,
      "iPhone 13",
    );
    const phone = await identity(page);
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
    const run = async (op, params = {}, actor = page, expected = 200) => {
      const info = await request({ op, ...params });
      assert.ok(info.challenge);
      const response = await actor.evaluate(
        async ({ op, info }) =>
          (await import("./alerts.js")).credential(op, info),
        { op, info },
      );
      const packet = { op, response, ...params };
      const result = await request(packet, expected);
      if (expected === 200) assert.equal(result.ok, true);
      return packet;
    };
    const foreign = await install(
      browser,
      "iPhone 13",
      "https://example.org:8443",
    );
    await run("register", {}, foreign.page, 403);
    await foreign.page.context().close();
    assert.equal((await request({ op: "status" })).id, null);
    await run("register");
    assert.ok((await request({ op: "status" })).id);
    const state = await request({ op: "status" });
    // Model an OS-synced office passkey. Never copy PWA storage or the PRF lock.
    const tablet = await install(browser, "iPad Pro 11");
    const fresh = await identity(tablet.page);
    assert.notEqual(fresh.id, phone.id);
    assert.equal(fresh.paired, false);
    const { credentials } = await client.send("WebAuthn.getCredentials", {
      authenticatorId,
    });
    const officeKey = credentials.find(
      (c) =>
        Buffer.from(c.credentialId, "base64").toString("base64url") ===
        state.id,
    );
    assert.ok(officeKey);
    await tablet.client.send("WebAuthn.addCredential", {
      authenticatorId: tablet.authenticatorId,
      credential: officeKey,
    });
    if (!push) {
      assert.equal(state.pushKey, null);
      assert.equal(state.enabled, false);
      await request({ op: "subscribe" }, 400);
      await request({ op: "register" }, 409);
      const info = await request({ op: "remove" });
      const response = await page.evaluate(
        async (info) =>
          (await import("./alerts.js")).credential("remove", info),
        info,
      );
      const invalid = structuredClone(response);
      invalid.response.signature = "AA";
      await request({ op: "remove", response: invalid }, 403);
      await request({ op: "remove", response }, 403);
      assert.equal((await request({ op: "status" })).id, state.id);
      const removed = await run("remove", {}, tablet.page);
      assert.equal((await request({ op: "status" })).id, null);
      assert.deepEqual(await identity(tablet.page), fresh);
      await run("register");
      await request(removed, 403);
      assert.notEqual((await request({ op: "status" })).id, state.id);
      console.log(
        "Native office registration, consumed proof, synced removal and replacement passed",
      );
      const pending = await request({ op: "remove" });
      return {
        op: "remove",
        response: await page.evaluate(
          async (info) =>
            (await import("./alerts.js")).credential("remove", info),
          pending,
        ),
      };
    }
    const subscription = await run(
      "subscribe",
      {
        token: "ab".repeat(16),
        subscription: {
          endpoint: "https://web.push.apple.com/fake",
          keys: {
            auth: Buffer.alloc(16).toString("base64url"),
            p256dh: state.pushKey,
          },
        },
      },
      tablet.page,
    );
    await tablet.page.reload();
    await tablet.ready();
    assert.deepEqual(await identity(tablet.page), fresh);
    assert.equal(
      await tablet.page.evaluate(async () =>
        (await import("./outbox.js")).localPreference("sample"),
      ),
      undefined,
    );
    assert.equal(await read(), "updated");
    assert.equal((await request({ op: "status" })).enabled, true);
    assert.deepEqual(await request({ op: "unsubscribe" }), { ok: true });
    assert.equal((await request({ op: "status" })).enabled, false);
    // Use a fresh device proof so that rejection is due to the consumed assertion.
    await request(subscription, 403);
    assert.equal((await request({ op: "status" })).enabled, false);
    await tablet.client.send("WebAuthn.clearCredentials", {
      authenticatorId: tablet.authenticatorId,
    });
    const challenge = await request({ op: "remove" });
    assert.equal(challenge.id, state.id);
    const missing = await tablet.page.evaluate(async (info) => {
      try {
        await (await import("./alerts.js")).credential("remove", info);
        return "unexpected success";
      } catch (error) {
        return error.name;
      }
    }, challenge);
    assert.equal(missing, "NotAllowedError");
    assert.equal((await request({ op: "status" })).id, state.id);
    await checkProviderSwitch(tablet.page);
    await tablet.page.context().close();
    console.log(
      "Independent phone and tablet identities, synced office assertion, replay and credential loss passed",
    );
    // The two virtual authenticators advance separate nonzero counters.
    // The phone's first assertion repeats the tablet's last counter.
    await run("remove", {}, page, 403);
    assert.equal((await request({ op: "status" })).id, state.id);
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
    await client.send("WebAuthn.setUserVerified", {
      authenticatorId,
      isUserVerified: true,
    });
    await client.send("WebAuthn.clearCredentials", { authenticatorId });
    await page.reload();
    await page.locator("#privacy-action").filter({ hasText: "Unlock" }).click();
    await page
      .locator("#privacy-status")
      .filter({ hasText: "Your data was kept" })
      .waitFor();
    await assert.rejects(read(), /Locked/);
    await assert.rejects(read("replacement"), /Locked/);
    assert.deepEqual(await identity(page), phone);
    console.log(
      "Missing local PRF credential kept the original installation locked after reload",
    );
  } finally {
    await browser.close();
  }
}

// Substitute the platform subscription only. Use the shipped alerts handler
// and await its actual completion, including restoration of the controls.
async function checkProviderSwitch(page) {
  const results = await page.evaluate(async () => {
    const { alerts } = await import("./alerts.js");
    const section = document.querySelector("#alerts");
    const button = section.querySelector('[data-op="switch"]');
    const status = document.querySelector("#alert-status");
    const peer = {};
    let office = {};
    alerts(
      (english) => english,
      () => ({ peer, office }),
    );
    const outcomes = [];
    for (const mode of [
      "cancel",
      "unavailable",
      "changed",
      "failed",
      "success",
    ]) {
      status.textContent = "";
      let attempts = 0;
      window.confirm = () => mode !== "cancel";
      navigator.serviceWorker.getRegistration = async () =>
        mode === "unavailable"
          ? undefined
          : {
              pushManager: {
                async getSubscription() {
                  if (mode === "changed") office = {};
                  return {
                    async unsubscribe() {
                      attempts++;
                      return mode !== "failed";
                    },
                  };
                },
              },
            };
      await section.onclick({ target: button });
      outcomes.push([attempts, button.disabled, status.textContent]);
    }
    return outcomes;
  });
  const failure = "Could not update. Check office support and authorization.";
  assert.deepEqual(results, [
    [0, false, ""],
    [0, false, "Open from your Home Screen on a supported device."],
    [0, false, failure],
    [1, false, failure],
    [1, false, "Previous subscription stopped. Enable alerts here."],
  ]);
  console.log(
    "Provider switch cancellation, unavailable API, changed selection, failure and retry passed",
  );
}
