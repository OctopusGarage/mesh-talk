import assert from "node:assert/strict";
import { readFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { capturePhone } from "./pwa-capture.mjs";

const stable = "https://octopusgarage.github.io/mesh-talk/pwa/";
const preview = "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev/mesh-talk/pwa/";

// Serve only the local candidate, including the artwork and QR decoder. The
// hosted URLs exercise the actual origin checks without contacting either site.
export async function verifySharePictures(browser, options, home, useWebKit) {
  for (const [site, locale] of [[stable, "en-US"], [stable, "zh-CN"], [preview, "en-US"]]) {
    const context = await browser.newContext({
      ...options, locale, serviceWorkers: "block", isMobile: true, hasTouch: true,
      userAgent: useWebKit ? "Mozilla/5.0 (iPhone)" : "Mozilla/5.0 (Android)",
      viewport: { width: 390, height: 844 },
    });
    const page = await context.newPage();
    page.setDefaultTimeout(9000);
    const outside = [];
    let renders = 0;
    try {
      await page.route("**/*", async route => {
        const url = route.request().url();
        // WebKit also intercepts local object URLs. Let its blob store
        // resolve them, including failure after revocation.
        if (url.startsWith("blob:" + new URL(site).origin + "/") ||
            url.startsWith("data:image/")) return route.continue();
        if (!url.startsWith(site)) {
          outside.push(new URL(url).origin);
          return route.abort();
        }
        const file = new URL(url).pathname.slice(new URL(site).pathname.length);
        if (file === "share-card.js") renders++;
        if (!/^[\w.-]*$/.test(file)) return route.abort();
        const response = await page.request.get(home + file, {
          ignoreHTTPSErrors: true, maxRedirects: 0,
        });
        await route.fulfill({ response });
      });
      await page.addInitScript(enable => {
        Object.defineProperties(navigator, {
          standalone: { value: !enable },
          clipboard: { value: { writeText: () => new Promise((_, reject) => {
            window.denyCopy = () => reject(Error("denied"));
          }) } },
          canShare: { value: ({ files }) => enable && files?.length === 1 &&
            files[0].type === "image/png" && !!(window.probed = files[0]) },
          share: { value: async payload => {
            window.sent = payload;
            throw new DOMException("dismissed", window.failShare ? "NotAllowedError" : "AbortError");
          } },
        });
      }, site === stable);
      await page.goto(site + "?test=private");
      await page.locator("#share-app").waitFor();
      assert.equal(renders, 0);
      await page.evaluate(() => history.replaceState(history.state, "", "?test=private#link=private"));
      await page.locator("#share-app").click();
      const save = page.locator("#save-card");
      const share = page.locator("#share-picture");
      await save.waitFor();
      const png = await save.getAttribute("href");
      assert.ok(png.startsWith("blob:"));
      assert.equal(await page.locator("#install-qr img").getAttribute("src"), png);
      assert.equal(await page.locator("#public-address").inputValue(), site);
      if (site === stable) {
        await capturePhone(page, locale === "en-US" ? "share-image-en" : "share-image-zh");
        await share.click();
        assert.equal(await page.locator("#picture-status").textContent(), "");
        assert.ok(await page.evaluate(() =>
          Object.keys(window.sent).join() === "files" &&
          window.sent.files.length === 1 && window.sent.files[0] === window.probed));
      } else assert.ok(await share.isHidden());

      // Decode the generated file itself, also after a messaging-style resize
      // and JPEG encode. Merely reading the input SVG cannot prove either.
      await page.addScriptTag({ url: site + "jsqr.js" });
      const decoded = await page.evaluate(async () => {
        const save = document.getElementById("save-card");
        const blob = await (await fetch(save.href)).blob();
        const file = window.sent?.files[0] ?? blob;
        const same = new Uint8Array(await blob.arrayBuffer());
        const sent = new Uint8Array(await file.arrayBuffer());
        if (sent.length !== same.length || sent.some((v, i) => v !== same[i]))
          throw Error("Downloaded and shared files differ");
        const img = new Image();
        img.src = URL.createObjectURL(file);
        await img.decode();
        URL.revokeObjectURL(img.src);
        if (img.naturalWidth !== 1080 || img.naturalHeight !== 1440)
          throw Error("Unexpected public card dimensions");
        const canvas = document.createElement("canvas"), ctx = canvas.getContext("2d");
        function read(width) {
          canvas.width = width;
          canvas.height = width * 4 / 3;
          ctx.drawImage(img, 0, 0, width, canvas.height);
          return window.jsQR(ctx.getImageData(0, 0, width, canvas.height).data, width, canvas.height)?.data;
        }
        const original = read(1080);
        read(360);
        img.src = canvas.toDataURL("image/jpeg", 0.7);
        await img.decode();
        return [file.type, save.download, original, read(360)];
      });
      const name = (site === stable ? "mesh-talk-" : "mesh-talk-preview-") +
        (locale === "en-US" ? "en" : "zh-Hans") + ".png";
      assert.deepEqual(decoded, ["image/png", name, site, site]);
      if (!useWebKit) {
        const [download] = await Promise.all([page.waitForEvent("download"), save.click()]);
        try {
          assert.equal(download.suggestedFilename(), name);
          const digest = await save.evaluate(async anchor => {
            const bytes = await (await fetch(anchor.href)).arrayBuffer();
            return Array.from(new Uint8Array(await crypto.subtle.digest("SHA-256", bytes)));
          });
          const bytes = await readFile(await download.path());
          assert.deepEqual([...createHash("sha256").update(bytes).digest()], digest);
        } finally {
          await download.delete();
        }
      }
      if (site === stable && locale === "en-US") await verifyRecovery(page, png);
      await page.locator("#close").click();
      await page.waitForFunction(() => !document.querySelector("#save-card").hasAttribute("href"));
      assert.deepEqual(outside, []);
    } finally {
      await context.close();
    }
  }
  console.log("Passed public image sharing, download, compressed QR decoding and panel recovery.");
}

async function verifyRecovery(page, first) {
  const save = page.locator("#save-card"), feedback = page.locator("#share-feedback");
  await page.evaluate(() => { window.failShare = true; });
  await page.locator("#share-picture").click();
  await page.locator("#picture-status").filter({ hasText: "Download" }).waitFor();
  await page.locator("#copy-home").click();
  await page.evaluate(() => {
    const lang = document.getElementById("language");
    lang.value = "zh-Hans";
    lang.dispatchEvent(new Event("change"));
    window.denyCopy();
  });
  assert.equal(await feedback.textContent(), "");
  assert.equal(await page.locator("#details-title").innerText(), "分享 Mesh Talk");
  await save.waitFor();
  assert.match(await save.getAttribute("download"), /zh-Hans\.png$/);
  assert.ok(await page.evaluate(async url => {
    try { await fetch(url); return false; } catch { return true; }
  }, first));

  await page.locator("#close").click();
  await page.waitForFunction(() => !history.state?.view);
  await page.evaluate(() => {
    const encode = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function (callback) {
      HTMLCanvasElement.prototype.toBlob = encode;
      callback(null);
    };
  });
  await page.locator("#settings").click();
  const summary = page.locator("#public-link summary");
  await summary.click();
  await page.locator("#retry-card").waitFor();
  assert.ok(await save.isHidden());
  await page.locator("#share-home").click();
  assert.equal(await page.evaluate(() => window.sent.url), stable);
  await page.locator("#retry-card").click();
  await save.waitFor();
  await page.locator("#copy-home").click();
  await summary.click();
  await summary.click();
  await save.waitFor();
  await page.evaluate(() => window.denyCopy());
  assert.equal(await feedback.textContent(), "");
  assert.notEqual(await page.evaluate(() => document.activeElement.id), "public-address");

  // Retire an in-flight PNG, immediately reopen and let the old encode
  // fail after the replacement has already succeeded.
  await page.evaluate(() => {
    const panel = document.getElementById("public-link");
    const encode = HTMLCanvasElement.prototype.toBlob;
    HTMLCanvasElement.prototype.toBlob = function (callback) {
      HTMLCanvasElement.prototype.toBlob = encode;
      window.failRetired = () => callback(null);
    };
    panel.open = false;
    panel.open = true;
  });
  await page.waitForFunction(() => !!window.failRetired);
  await page.evaluate(() => {
    const panel = document.getElementById("public-link");
    panel.open = false;
    panel.open = true;
  });
  await save.waitFor();
  const fresh = await save.getAttribute("href");
  await page.evaluate(() => window.failRetired());
  assert.equal(await save.getAttribute("href"), fresh);
  assert.ok(await page.locator("#retry-card").isHidden());
}
