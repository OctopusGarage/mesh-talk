import { checkRuntime } from "../evals/pwa-runtime.mjs";
import {
  chromium,
  devices,
} from "../../frontend/node_modules/playwright/index.mjs";
import assert from "node:assert/strict";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const defaultSite =
  process.env.PWA_TEST_SITE ||
  fileURLToPath(new URL("../../tmp/site/", import.meta.url));

async function install(
  browser,
  model,
  origin = "https://example.org",
  legacy = false,
  site = defaultSite,
) {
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
  if (legacy) {
    await page.goto(origin + "/mesh-talk/pwa/device.js");
    await page.evaluate(async () => {
      const { result, committed, protect } =
        await import("./message-storage.js");
      const request = indexedDB.open("mesh-talk-pwa-devices", 4);
      request.onupgradeneeded = () => {
        const db = request.result;
        for (const name of ["identity", "sessions", "sentHistory"])
          db.createObjectStore(name);
        db.createObjectStore("outbox", { keyPath: "eventId" });
      };
      const db = await result(request);
      const key = await crypto.subtle.generateKey(
        { name: "AES-GCM", length: 256 },
        false,
        ["encrypt", "decrypt"],
      );
      const sample = await protect(key, "legacy", "preserved");
      const tx = db.transaction(["identity", "outbox"], "readwrite"),
        done = committed(tx);
      tx.objectStore("identity").put(key, "message-storage-key");
      tx.objectStore("identity").put(sample, "legacy");
      for (let i = 0; i < 256; i++)
        tx.objectStore("outbox").put({
          eventId: String(i),
          account: "a",
          recipient: i === 1 ? "b" : "c",
        });
      await done;
      db.close();
    });
  }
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

// Isolate simulated provider changes and WebAuthn from the enrolled account.
export async function checkMobileControls(browser, site) {
  const { page, ready } = await install(
    browser,
    "iPhone 13",
    "https://example.org",
    false,
    site,
  );
  try {
    await checkRuntime("MT-PWA-031", "browser_runtime", () =>
      checkAppLock(page, ready),
    );
    await checkRuntime("MT-PWA-030", "browser_runtime", async () => {
      await checkProviderSwitch(page);
      await checkDeviceNotifications(page);
    });
  } finally {
    await page.close();
  }
}

async function checkAppLock(page, ready) {
  const read = (value) =>
    page.evaluate(
      async (value) =>
        (await import("./outbox.js")).localPreference("sample", value),
      value,
    );
  await read("original");
  // The locked worker gets exactly a presentation record. It cannot use
  // that record's key to read the encrypted subscription preference.
  await page.evaluate(async () => {
    const { presentation, publishNotice } = await import("./notification-preview.js");
    const peer = { name: "Display", remark: "Alias", account: "a", device: "d" };
    const state = {
      showSender: true,
      active: { revision: "ae".repeat(16), muted: [], tokens: { "a/d": "bc".repeat(16) } },
    };
    await publishNotice("test-lock-notice", state,
      saved => presentation(saved, new Map([["a/d", peer]]), false), () => true);
  });
  const ciphertext = () =>
    page.evaluate(async () => {
      const { openDatabase } = await import("./device.js");
      const { result } = await import("./message-storage.js");
      const db = await openDatabase();
      try {
        const row = await result(
          db.transaction("identity").objectStore("identity").get("sample"),
        );
        return [...new Uint8Array(row.encrypted)];
      } finally {
        db.close();
      }
    });
  const original = await ciphertext();
  const change = async () => {
    await page.evaluate(() => document.querySelector("#app-lock").click());
    await page.locator("#privacy-action").waitFor();
    console.log(await page.locator("#privacy-action").textContent());
    await page.locator("#privacy-action").click();
  };
  await change();

  await page
    .locator("#privacy-action")
    .filter({ hasText: "Slide right to verify" })
    .waitFor();
  await assert.rejects(read(), /Locked/);
  const lockedView = await page.evaluate(async () => {
    const { openDatabase } = await import("./device.js");
    const { result, noticeSlot, unprotect } = await import("./message-storage.js");
    const db = await openDatabase();
    try {
      const store = db.transaction("identity").objectStore("identity");
      const [preview, settings] = await Promise.all([
        result(store.get(noticeSlot)), result(store.get("test-lock-notice")),
      ]);
      if (await unprotect(preview.key, "test-lock-notice", settings).then(() => true, () => false))
        throw Error("Shared preview and subscription key");
      return unprotect(preview.key, noticeSlot, preview.payload);
    } finally {
      db.close();
    }
  });
  assert.deepEqual(lockedView, {
    labels: { ["bc".repeat(16)]: "Alias" }, test: "ae".repeat(16), zh: false,
  });
  const action = page.locator("#privacy-action");
  const bounds = await action.boundingBox();
  assert.ok(bounds && bounds.height >= 44);
  assert.equal(
    await action.evaluate((el) => getComputedStyle(el).outlineStyle),
    "none",
  );
  const slide = async (fraction) => {
    const x = bounds.x + bounds.height / 2,
      y = bounds.y + bounds.height / 2;
    await page.mouse.move(x, y);
    await page.mouse.down();
    await page.mouse.move(x + (bounds.width - bounds.height) * fraction, y, {
      steps: 5,
    });
    await page.mouse.up();
  };
  await slide(0.38);
  await assert.rejects(read(), /Locked/);
  assert.equal(await page.locator("#privacy-status").textContent(), "");
  // Exercise cancellation without mutating the virtual authenticator's
  // persistent verification state.
  await page.evaluate(() => {
    navigator.credentials.get = async () => {
      delete navigator.credentials.get;
      throw new DOMException("Cancelled", "NotAllowedError");
    };
  });
  await action.tap();
  await page.waitForFunction(
    () => document.querySelector("#privacy-status").textContent.length > 0,
  );
  await assert.rejects(read(), /Locked/);
  await slide(0.9);
  await ready();
  assert.equal(await read(), "original");
  assert.deepEqual(await ciphertext(), original);
  await read("updated");
  const updated = await ciphertext();
  await change();
  await ready();
  assert.equal(await read(), "updated");
  assert.deepEqual(await ciphertext(), updated);
  await page.evaluate(async () => {
    const { publishNotice } = await import("./notification-preview.js");
    await publishNotice("test-lock-notice", {}, () => undefined, () => true);
  });
  console.log(
    "Passkey rotation, lock, unlock, protected write and removal passed",
  );
  return { read, change };
}

export async function checkMobile(request, { push = true } = {}) {
  const browser = await chromium.launch();
  try {
    await checkStorage(browser);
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
    const { read, change } = await checkAppLock(page, ready);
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
      .filter({ hasText: "Slide right to verify" })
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
    await page
      .locator("#privacy-action")
      .filter({ hasText: "Slide right to verify" })
      .click();
    await page
      .locator("#privacy-status")
      .filter({ hasText: "Your data was kept" })
      .waitFor();
    await assert.rejects(read(), /Locked/);
    await assert.rejects(read("replacement"), /Locked/);
    await assert.rejects(identity(page), /Locked/);
    const retained = await page.evaluate(async () => {
      const { openDatabase, deviceId } = await import("./device.js");
      const { result } = await import("./message-storage.js");
      const db = await openDatabase();
      try {
        const saved = await result(
          db.transaction("identity").objectStore("identity").get("local"),
        );
        return deviceId(saved);
      } finally {
        db.close();
      }
    });
    assert.equal(retained, phone.id);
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

// Run in a separate profile so legacy data, fault injection and quota-shaped
// fixtures cannot affect office credentials or the chat acceptance scenario.
export async function checkStorage(browser) {
  const { page, ready } = await install(
    browser,
    "iPhone 13",
    "https://legacy.example.org",
    true,
  );
  try {
    const inspect = () =>
      page.evaluate(async () => {
        const { localPreference } = await import("./message-storage.js");
        return [
          await localPreference("legacy"),
          (await localPreference("directory/test"))?.length,
        ];
      });
    const exercise = await page.evaluate(async () => {
      const { loadDevice, borrowDatabase, releaseDatabase } =
        await import("./device.js");
      const {
        localPreference,
        stageArchive,
        archivePage,
        storageKey,
        result,
        committed,
      } = await import("./message-storage.js");
      const devices = await Promise.all(
        Array.from({ length: 50 }, () => loadDevice()),
      );
      if (new Set(devices).size !== 1) throw Error("Repeated identity restore");
      const db = await borrowDatabase();
      const key = await storageKey(db);
      if (key.extractable || key !== (await storageKey(db)))
        throw Error("Unexpected key lifecycle");
      const rows = await result(
        db
          .transaction("outbox")
          .objectStore("outbox")
          .index("conversation")
          .getAll(["a", "b"]),
      );
      if (rows.length !== 1 || rows[0].eventId !== "1")
        throw Error("Queue index lost data");
      const inbox = { messages: [] };
      const entries = Array.from({ length: 260 }, (_, i) => ({
        id: String(i),
        clock: i,
        text: "fixture-" + i,
      }));
      const archive = await stageArchive(key, inbox, entries);
      const tx = db.transaction("archive", "readwrite"),
        done = committed(tx);
      archive(tx);
      await done;
      const refs = inbox.archive.slice(-32);
      const messages = await archivePage(db, key, refs);
      if (
        inbox.archive.length !== 256 ||
        messages[0].clock !== 228 ||
        messages.at(-1).clock !== 259
      )
        throw Error("History order or retention");
      await localPreference("page-refs", refs);
      releaseDatabase(db);
      return db.version;
    });
    assert.equal(exercise, 5);
    assert.equal((await inspect())[0], "preserved");
    await page.evaluate(() => document.querySelector("#app-lock").click());
    const action = page.locator("#privacy-action");
    await action.filter({ hasText: "Turn on" }).click();
    await action.filter({ hasText: "Slide right to verify" }).waitFor();
    await assert.rejects(inspect(), /Locked/);
    await action.click();
    await ready();
    assert.equal((await inspect())[0], "preserved");
    const info = await page.evaluate(async () => {
      const { borrowDatabase, releaseDatabase } = await import("./device.js");
      const { localPreference, archivePage, storageKey, result } =
        await import("./message-storage.js");
      const db = await borrowDatabase(),
        key = await storageKey(db);
      const rows = await archivePage(
        db,
        key,
        await localPreference("page-refs"),
      );
      if (rows[0].text !== "fixture-228") throw Error("Unreadable legacy page");
      const data = "private".repeat(150000);
      const start = performance.now();
      await localPreference("directory/test", data);
      const stored = () =>
        result(
          db
            .transaction("identity")
            .objectStore("identity")
            .get("directory/test"),
        );
      const first = await stored();
      if (first.slot !== 0 || first.encrypted.byteLength > 1024)
        throw Error("Missing encrypted file");
      // Abort pointer publication after writing the other slot.
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function (...args) {
        const req = put.apply(this, args);
        if (args[1] === "directory/test") this.transaction.abort();
        return req;
      };
      let aborted = false;
      try {
        await localPreference("directory/test", data + "new");
      } catch {
        aborted = true;
      } finally {
        IDBObjectStore.prototype.put = put;
      }
      if (!aborted || (await localPreference("directory/test")) !== data)
        throw Error("Lost prior slot");
      await localPreference("directory/test", data + "ok");
      if ((await stored()).slot !== 1) throw Error("Failed slot recovery");
      releaseDatabase(db);
      return {
        bytes: data.length,
        writeAbortReadRewriteMs: Math.round(performance.now() - start),
      };
    });
    await page.evaluate(() => document.querySelector("#app-lock").click());
    await action.filter({ hasText: "Turn off" }).click();
    await ready();
    assert.deepEqual(await inspect(), ["preserved", info.bytes + 2]);
    await page.evaluate(async () => {
      const dir = await navigator.storage.getDirectory();
      for await (const [name, handle] of dir.entries()) {
        if (!name.startsWith("mesh-directory-") || !name.endsWith("-1"))
          continue;
        const bytes = new Uint8Array(
          await (await handle.getFile()).arrayBuffer(),
        );
        bytes[40] ^= 1;
        const writer = await handle.createWritable();
        await writer.write(bytes);
        await writer.close();
      }
    });
    await assert.rejects(inspect());
    await page.evaluate(async () => {
      const { directoryForRefresh, localPreference } =
        await import("./message-storage.js");
      if ((await directoryForRefresh("directory/test")) !== undefined)
        throw Error("Corrupt directory reused during refresh");
      if ((await localPreference("legacy")) !== "preserved")
        throw Error("Directory corruption affected unrelated preferences");
    });
    // A failed network refresh must leave the broken file observable until
    // a verified replacement can be published.
    await assert.rejects(inspect());
    await page.reload();
    await ready();
    await page.evaluate(async () => {
      const { localPreference, result } = await import("./message-storage.js");
      const { openDatabase } = await import("./device.js");
      const db = await openDatabase();
      const worker = window.Worker;
      const directory = navigator.storage.getDirectory;
      try {
        window.Worker = undefined;
        navigator.storage.getDirectory = async () => {
          throw new DOMException("Unavailable", "NotSupportedError");
        };
        const value = "fallback".repeat(40000);
        await localPreference("directory/test", value);
        const row = await result(
          db
            .transaction("identity")
            .objectStore("identity")
            .get("directory/test"),
        );
        if (
          row.slot !== undefined ||
          !(row.encrypted instanceof ArrayBuffer) ||
          (await localPreference("directory/test")) !== value
        )
          throw Error("Encrypted IndexedDB fallback failed");
      } finally {
        window.Worker = worker;
        navigator.storage.getDirectory = directory;
        db.close();
      }
    });
    console.log(
      "Verified v4 migration, 256 indexed drafts, 50 shared restores, bounded encrypted pages, OPFS rollback and corruption rejection",
      info,
    );
  } finally {
    await page.context().close();
  }
}

// The browser signs real account requests. Substitute only the OS permission,
// push service and HTTPS transport. No notification leaves the test process.
export async function checkDeviceNotifications(page) {
  const root = "../../services/public-post-office/";
  const { openOfficeStorage } = await import(root + "node-office-storage.mjs");
  const { accountClass, office } = await import(root + "office-core.mjs");
  const { checks } = await import(root + "node-office-verifier.mjs");
  const { generateKeyPairSync, sign } = await import("node:crypto");
  const storage = openOfficeStorage(":memory:");
  const issuer = generateKeyPairSync("ed25519");
  const account = issuer.publicKey
    .export({ type: "spki", format: "der" })
    .subarray(-32);
  const origin = new URL(page.url()).origin;
  const device = await page.evaluate(async () => {
    const { loadDevice } = await import("./device.js");
    const phone = await loadDevice();
    return [
      ...new Uint8Array(
        await crypto.subtle.exportKey("raw", phone.signing.publicKey),
      ),
    ];
  });
  const signature = sign(
    null,
    Buffer.concat([
      Buffer.from("mesh-talk-device-cert-v1"),
      account,
      Buffer.from(device),
    ]),
    issuer.privateKey,
  );
  const push = generateKeyPairSync("ec", { namedCurve: "prime256v1" });
  const vapid = push.publicKey
    .export({ type: "spki", format: "der" })
    .subarray(-65)
    .toString("base64url");
  const Account = accountClass(
    class {
      constructor(ctx) {
        this.ctx = ctx;
      }
    },
    checks,
  );
  const env = {
    ACCOUNT_KEYS: account.toString("hex"),
    PWA_ORIGIN: origin,
    NODE_SIGNING_PKCS8: issuer.privateKey
      .export({ type: "pkcs8", format: "der" })
      .toString("hex"),
    VAPID_SUBJECT: origin,
    VAPID_PUBLIC_KEY: vapid,
    VAPID_PRIVATE_KEY: "never-send",
    MAIL: { getByName: () => box },
  };
  const box = new Account({ storage, getWebSockets: () => [] }, env);
  const url = "https://office.test";
  const rows = () => storage.sql.exec("SELECT * FROM alerts").toArray();
  let requests = 0,
    dropReply = false;
  try {
    await box.handle("grant", { account: env.ACCOUNT_KEYS, role: "account" });
    await page.route(url + "/**", async (route) => {
      const req = route.request();
      assert.ok(!req.postData()?.includes("Private nickname"), "contact label left the device");
      const response = await office.fetch(
        new Request(req.url(), {
          method: req.method(),
          headers: { ...req.headers(), origin },
          body: req.postData() ?? undefined,
        }),
        env,
        checks,
      );
      if (req.method() === "POST" && req.url().endsWith("/mobile")) {
        requests++;
        if (
          dropReply &&
          JSON.parse(req.postDataJSON().packet).op === "subscribe"
        ) {
          dropReply = false;
          return route.abort();
        }
      }
      await route.fulfill({
        status: response.status,
        headers: Object.fromEntries(response.headers),
        body: await response.text(),
      });
    });
    await page.evaluate(
      async ({ account, device, signature, url, vapid }) => {
        const { notificationSettings, notificationTarget } =
          await import("./notifications.js");
        const contact = async (id) => {
          const pub = async (name, usage) => [
            ...new Uint8Array(
              await crypto.subtle.exportKey(
                "raw",
                (await crypto.subtle.generateKey(name, true, usage)).publicKey,
              ),
            ),
          ];
          return {
            name: id,
            account: id,
            device: id,
            public: {
              ed25519_pub: await pub("Ed25519", ["sign", "verify"]),
              x25519_pub: await pub("X25519", ["deriveBits"]),
            },
          };
        };
        const [source, peer, second] = await Promise.all(
          ["pc", "first", "second"].map(contact),
        );
        const binding = {
          source: source.public,
          certificate: {
            account_ed25519_pub: account,
            device_ed25519_pub: device,
            signature,
          },
        };
        const state = {
          source,
          peer,
          binding,
          offices: [
            {
              key: account.map((b) => b.toString(16).padStart(2, "0")).join(""),
              url,
            },
          ],
        };
        let subscription, usableAuth = true;
        const manager = {
          getSubscription: async () => subscription,
          async subscribe(options) {
            subscription = {
              options,
              getKey: () => usableAuth ? new Uint8Array(16).buffer : null,
              toJSON: () => ({
                endpoint: "https://web.push.apple.com/fake",
                keys: { auth: "A".repeat(22), p256dh: vapid },
              }),
            };
            return subscription;
          },
        };
        // Preserve ready and the real service worker lifecycle during startup.
        Object.defineProperty(navigator, "standalone", { configurable: true, value: true });
        navigator.serviceWorker.getRegistration = async () => ({
          pushManager: manager, scope: new URL("./", location.href).href,
        });
        Object.defineProperty(window, "PushManager", {
          configurable: true,
          value: class {},
        });
        let permission = "denied",
          prompts = 0;
        Object.defineProperty(window, "Notification", {
          configurable: true,
          value: {
            get permission() {
              return permission;
            },
            requestPermission: async () => {
              prompts++;
              return (permission = "granted");
            },
          },
        });
        const notices = notificationSettings(
          (en) => en,
          () => state,
          show,
        );
        function show(name) {
          const dialog = document.querySelector("#details");
          if (!dialog.open) dialog.showModal();
          for (const child of dialog.children)
            if (child.matches("details,section"))
              child.hidden = child.id !== name;
          document.querySelector("#details-title").textContent =
            name === "notifications" ? "Notifications" : "Chat details";
          notices.show(name === "chat-info" ? "chat" : name);
        }
        window.fixture = {
          show,
          prompts: () => prompts,
          allowPreview: allowed => { usableAuth = allowed; },
          allow: () => (permission = "default"),
          target: async (token) =>
            (await notificationTarget(binding, token, [peer, second]))?.device,
          inbox: token => notices.inbox(token)?.peer.device ?? null,
          directory: () => notices.directory([second, peer]),
          rename: () => notices.directory([{ ...peer, remark: "Private nickname" }, second]),
          renameFromSibling: () =>
            notices.renamed({ ...peer, device: "another", remark: "Private nickname updated" }),
          revoke: () => notices.denied(),
          rebind: async () => {
            await notices.bind(binding);
            notices.directory([{ ...peer, remark: "Private nickname" }, second]);
          },
          preview: async () => {
            const { openDatabase } = await import("./device.js");
            const { result, unprotect } = await import("./message-storage.js");
            const db = await openDatabase();
            try {
              const entry = await result(db.transaction("identity").objectStore("identity").get("notice-presentation-v1"));
              if (!entry) return null;
              if (entry.key.extractable || JSON.stringify(entry).includes("Private nickname"))
                throw Error("Exposed preview material");
              return unprotect(entry.key, "notice-presentation-v1", entry.payload);
            } finally {
              db.close();
            }
          },
          lose: () => (subscription = undefined),
        };
        await notices.bind(binding);
        notices.directory([peer, second]);
        show("notifications");
      },
      { account: [...account], device, signature: [...signature], url, vapid },
    );
    const toggle = page.locator("#notify-switch");
    assert.ok(
      await toggle.evaluate((button) => {
        const track = getComputedStyle(button, "::after");
        return (
          getComputedStyle(button).display === "flex" &&
          track.display !== "inline" &&
          parseFloat(track.width) >= 44 &&
          parseFloat(track.height) >= 24
        );
      }),
      "The notification switch track must render inside the sheet",
    );
    const status = page.locator("#notify-status");
    await status.filter({ hasText: "system settings" }).waitFor();
    assert.ok(await toggle.isDisabled());
    assert.equal(await page.evaluate(() => window.fixture.prompts()), 0);
    await page.evaluate(() => {
      window.fixture.allow();
      window.fixture.show("notifications");
    });
    await toggle.click();
    await page.locator("#notify-test").waitFor();
    assert.equal(rows().length, 3);
    assert.equal(await page.evaluate(() => window.fixture.prompts()), 1);
    const token = rows().find(
      (r) => JSON.parse(r.subscription).inbox === "chat",
    ).token;
    assert.equal(
      await page.evaluate((t) => window.fixture.target(t), token),
      "first",
    );
    const privacy = page.locator("#notify-preview");
    assert.deepEqual(await page.evaluate(t => [
      window.fixture.inbox(t), window.fixture.inbox("00".repeat(16)),
    ], token), ["first", null]);
    const reads = requests;
    assert.equal(await privacy.getAttribute("aria-checked"), "false");
    assert.deepEqual((await page.evaluate(() => window.fixture.preview())).labels, {});
    await privacy.click();
    await page.locator('#notify-preview[aria-checked="true"]:enabled').waitFor();
    assert.equal(await page.locator("#preview-name").textContent(), "Alex");
    assert.equal((await page.evaluate(() => window.fixture.preview())).labels[token], "first");
    await page.evaluate(() => window.fixture.rename());
    await page.waitForFunction(async token =>
      (await window.fixture.preview())?.labels[token] === "Private nickname", token);
    await page.evaluate(() => window.fixture.renameFromSibling());
    await page.waitForFunction(async token =>
      (await window.fixture.preview())?.labels[token] === "Private nickname updated", token);
    await privacy.click();
    await page.locator('#notify-preview[aria-checked="false"]:enabled').waitFor();
    assert.deepEqual((await page.evaluate(() => window.fixture.preview())).labels, {});
    assert.equal(await page.locator("#preview-name").textContent(), "Mesh Talk");
    await privacy.click();
    await page.locator('#notify-preview[aria-checked="true"]:enabled').waitFor();
    assert.equal((await page.evaluate(() => window.fixture.preview())).labels[token], "Private nickname updated");
    await page.evaluate(() => window.fixture.revoke());
    await page.waitForFunction(async () => !(await window.fixture.preview()));
    assert.equal(await page.evaluate(t => window.fixture.inbox(t), token), null);
    await page.evaluate(() => {
      window.fixture.allowPreview(false);
      return window.fixture.rebind();
    });
    await page.waitForFunction(async token =>
      (await window.fixture.preview())?.labels[token] === "Private nickname", token);
    assert.equal(requests, reads, "renames and preview privacy are local");
    const warning = page.locator("#preview-error");
    await warning.filter({ hasText: "lock screen" }).waitFor();
    assert.equal(await privacy.getAttribute("aria-checked"), "true");
    await page.evaluate(() => {
      window.fixture.allowPreview(true);
      window.fixture.show("notifications");
    });
    await warning.waitFor({ state: "hidden" });
    assert.equal(await page.evaluate(() => caches.has(new URL(".notice-labels", location.href).href)), true);
    assert.equal(await page.evaluate(() => window.fixture.prompts()), 1);
    await page.locator("#notify-test:enabled").waitFor();
    await page.locator("#notify-test").click();
    await status.filter({ hasText: "Test queued" }).waitFor();
    assert.equal(rows().filter((r) => r.attempts === -1).length, 1);
    const before = requests;
    await page.evaluate(() => {
      window.fixture.directory();
      window.fixture.show("chat-info");
    });
    assert.equal(requests, before);
    const mute = page.locator("#mute-chat");
    await mute.click();
    await page.locator('#mute-chat[aria-checked="true"]').waitFor();
    assert.equal(rows().length, 2);
    assert.equal((await page.evaluate(() => window.fixture.preview())).labels[token], undefined);
    assert.equal(
      await page.evaluate((t) => window.fixture.target(t), token),
      undefined,
    );
    dropReply = true;
    await mute.click();
    await page
      .locator("#mute-status")
      .filter({ hasText: "Could not update" })
      .waitFor();
    assert.equal(rows().length, 3);
    assert.equal(await page.evaluate(() => window.fixture.preview()), null, "lost response must hide stale labels");
    assert.equal(await page.evaluate(t => window.fixture.inbox(t), token), null);
    await page.evaluate(() => window.fixture.show("notifications"));
    await page.locator("#notify-test").waitFor();
    await page.evaluate(() => {
      window.fixture.lose();
      window.fixture.show("notifications");
    });
    await status.filter({ hasText: "renewed" }).waitFor();
    await page.waitForFunction(async () => !(await window.fixture.preview()));
    await toggle.click();
    await page.locator('#notify-switch[aria-checked="false"]').waitFor();
    assert.equal(rows().length, 0);
    assert.equal(await page.evaluate(() => window.fixture.preview()), null);
    await page.locator("#close").click();
    console.log(
      "Device notifications, permission, mute, opaque routing, lost reply repair and removal passed",
    );
  } catch (e) {
    console.log(
      "Notification setting",
      await page.locator("#notify-status").textContent(),
      requests,
      rows().length,
    );
    throw e;
  } finally {
    await page.unroute(url + "/**");
    storage.close();
  }
}
