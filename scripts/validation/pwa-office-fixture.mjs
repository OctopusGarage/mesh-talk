// HTTPS façade over the local Workers runtime. Chromium trusts only the test
// certificate installed by the enclosing enrollment scenario.
import assert from "node:assert/strict";
import { createServer } from "node:https";
import { createHash, randomUUID } from "node:crypto";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { tmpdir } from "node:os";
import { createRequire } from "node:module";
const require = createRequire(
  new URL("../../services/public-post-office/package.json", import.meta.url),
);
const { Miniflare } = require("miniflare");

// Miniflare resolves the same source imports as the deployed worker.
export async function officeModules() {
  const modulesRoot = fileURLToPath(new URL("../../", import.meta.url));
  const modules = await Promise.all(
    ["services/public-post-office/worker.mjs", "site/pwa/envelope.js"].map(
      async (name) => ({
        type: "ESModule",
        path: join(modulesRoot, name),
        contents: await readFile(join(modulesRoot, name), "utf8"),
      }),
    ),
  );
  return { modules, modulesRoot };
}

export async function verifyOffice(page, origin, tls, listen, native) {
  await page.locator("#compose:visible").waitFor();
  await page.locator("#settings").click();
  await page.locator("#office-settings summary").click();
  await page.getByText("Show mailbox grant details", { exact: true }).click();
  await page.waitForFunction(
    () => document.getElementById("grant-data").value.length > 0,
  );
  const grant = JSON.parse(await page.locator("#grant-data").inputValue());
  const keys = await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ]);
  const raw = async (format, key) =>
    Buffer.from(await crypto.subtle.exportKey(format, key)).toString("hex");
  const key = await raw("raw", keys.publicKey),
    secret = await raw("pkcs8", keys.privateKey);
  const admin = "Bearer " + randomUUID();
  const root = resolve("services/public-post-office");
  const source = await officeModules();
  const dir = await mkdtemp(join(tmpdir(), "mesh-mail-custody-"));
  const start = () =>
    new Miniflare({
      ...source,
      compatibilityDate: "2026-07-01",
      durableObjects: { MAIL: { className: "AccountMail", useSQLite: true } },
      durableObjectsPersist: dir,
      bindings: {
        ADMIN_TOKEN_HASH: createHash("sha256").update(admin).digest("hex"),
        ACCOUNT_KEYS: grant.account,
        PWA_ORIGIN: origin,
        NODE_SIGNING_PKCS8: secret,
      },
    });
  let worker = start();
  try {
    const office = await listen(
      createServer(tls, async (req, res) => {
        try {
          const chunks = [];
          for await (const chunk of req) chunks.push(chunk);
          const body = Buffer.concat(chunks);
          const response = await worker.dispatchFetch(
            "https://office.test" + req.url,
            {
              method: req.method,
              headers: req.headers,
              ...(body.length ? { body } : {}),
            },
          );
          res.writeHead(response.status, Object.fromEntries(response.headers));
          res.end(Buffer.from(await response.arrayBuffer()));
        } catch {
          res.writeHead(500);
          res.end();
        }
      }),
    );
    const enroll = await worker.dispatchFetch("https://office.test/v1/grant", {
      method: "POST",
      headers: { Authorization: admin },
      body: JSON.stringify(grant),
    });
    assert.equal(enroll.status, 200);
    // Simulate an unreadable endpoint without sending any grant material.
    const unavailable = await listen(
      createServer(tls, (req, res) => req.socket.destroy()),
    );
    await page.locator("#office-url").fill(unavailable);
    await page.locator("#office-key").fill(key);
    await page
      .getByText("Verify and save post office", { exact: true })
      .click();
    await page.locator("#office-guide a").waitFor();
    assert.equal(
      await page.locator("#office-guide a").getAttribute("href"),
      unavailable + "/",
    );
    await page.locator("#office-url").fill(office);
    await page.locator("#office-key").fill(key);
    await page
      .getByText("Verify and save post office", { exact: true })
      .click();
    await page
      .getByText("Verified post office at " + office, { exact: true })
      .waitFor();
    assert.equal(await page.locator("#office-guide").isVisible(), false);
    await page.locator("#use-backup").click();
    await page
      .locator("#message-text")
      .fill("Offline custody via public office");
    await page.getByRole("button", { name: "Send", exact: true }).click();

    await page
      .locator("#reply-list li.own")
      .filter({ hasText: "Held by post office" })
      .last()
      .waitFor();
    await page.locator("#settings").click();
    await worker.dispose();
    worker = start();
    await page.reload();
    await page.locator("#compose:visible").waitFor();
    await page.locator("#settings").click();
    await page.locator("#office-settings summary").click();
    await page.getByText("Check post-office replies", { exact: true }).click();
    await page.getByText("Post-office check complete.").waitFor();
    await page.getByText("Deposit pending messages", { exact: true }).click();
    await page
      .getByText("Post office confirmed custody of 1 message(s).")
      .waitFor();
    if (process.env.PWA_TEST_NATIVE_OFFICE === "1") {
      const { verifyNativeOffice } =
        await import("./pwa-native-office-fixture.mjs");
      await verifyNativeOffice({
        page,
        origin,
        tls,
        listen,
        grant,
        dir,
        root,
        office,
        key,
        worker,
        admin,
        ...native,
      });
    }
  } finally {
    await worker.dispose();
    await rm(dir, { recursive: true, force: true });
  }
}
