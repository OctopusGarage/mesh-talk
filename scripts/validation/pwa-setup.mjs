// The operator page and the paired PWA must agree on a public invitation.
// Use local built assets and a synthetic Stable inventory throughout.
import assert from "node:assert/strict";
import { join } from "node:path";

export async function verifyOfficeSetup(browser, site) {
  const page = await browser.newPage({viewport: {width: 360, height: 780}, locale: "en-US"});
  const requests = [], errors = [];
  page.on("request", request => requests.push(request.url()));
  page.on("pageerror", error => errors.push(error.message));
  const tag = "v1.2.3";
  const asset = name => ({name, size: 42, state: "uploaded",
    browser_download_url: "https://github.com/OctopusGarage/mesh-talk/releases/download/" + tag + "/" + name});
  const office = asset("mesh-talk-post-office_" + tag + "_macos_arm64.zip");
  const redirected = asset("mesh-talk-post-office_" + tag + "_windows_arm64.zip");
  redirected.browser_download_url = "https://other.invalid/installer";
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (url.href === "https://api.github.com/repos/OctopusGarage/mesh-talk/releases/latest")
      return route.fulfill({json: {draft:false, prerelease:false, tag_name:tag,
        assets: [asset("mesh-talk_" + tag + "_macos_arm64.zip"), office, redirected]}});
    if (url.origin !== "https://fixture.invalid" ||
        !/^\/(?:downloads\.js|(?:self-host|pwa)\/[\w.-]*)$/.test(url.pathname))
      return route.abort();
    return route.fulfill({path: join(site, url.pathname, url.pathname.endsWith("/") ? "index.html" : "")});
  });
  try {
    await page.goto("https://fixture.invalid/self-host/");
    await page.waitForFunction(() => document.querySelector("#package").href.endsWith(".zip"));
    assert.equal(await page.locator("#package").getAttribute("href"), office.browser_download_url);
    const docs = "https://github.com/OctopusGarage/mesh-talk/blob/" + tag + "/docs/";
    const instructions = () => page.locator("#instructions").getAttribute("href");
    assert.equal(await instructions(), docs + "operations/post-office-macos-service.md");
    await page.selectOption("#office-platform", "windows_arm64");
    assert.equal(await page.locator("#package").getAttribute("href"), "https://github.com/OctopusGarage/mesh-talk/releases/latest");
    assert.equal(await instructions(), docs + "operations/post-office-windows-service.md");
    await page.locator("#office-platform").evaluate(select =>
      select.add(new Option("Unknown", "macos/invalid?path=1")));
    await page.selectOption("#office-platform", "macos/invalid?path=1");
    assert.equal(await instructions(), docs + "post-office-release.md");
    assert.equal(await page.locator("#package").getAttribute("href"), "https://github.com/OctopusGarage/mesh-talk/releases/latest");
    await page.selectOption("#office-platform", "docker");
    assert.equal(await instructions(), docs + "post-office-release.md#linux-container-image");
    assert.equal(await page.locator("#package").getAttribute("href"), await instructions());
    const yaml = decodeURIComponent((await page.locator("#compose").getAttribute("href")).split(",")[1]);
    assert.ok(yaml.includes("image: ghcr.io/octopusgarage/mesh-talk-post-office:" + tag));
    assert.ok(yaml.includes("create_host_path: false") && yaml.includes("/var/lib/mesh-talk/password"));
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await page.selectOption("#office-platform", "worker");
    assert.equal(await instructions(), "https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md#provision-an-office");
    assert.ok(await page.locator("#compose").isHidden() && await page.locator("#profile").isHidden());
    await page.selectOption("#office-platform", "macos_arm64");
    // Profile and invitation creation must stay local, even on the site's own origin.
    requests.length = 0;
    await page.fill("#host", "mini.local");
    await page.fill("#account", "cd".repeat(32));
    await page.check("#remote");
    await page.click("#profile button");
    const files = await page.locator("#files a").evaluateAll(links =>
      Object.fromEntries(links.map(a => [a.download, JSON.parse(decodeURIComponent(a.href.split(",")[1]))])));
    assert.deepEqual(files["config.json"], {host:"mini.local", port:8878, origin:"https://fixture.invalid", require_approval:true});
    assert.deepEqual(files["grants.json"], [{role:"account", account:"cd".repeat(32)}]);
    assert.deepEqual(files["proxy.json"], {port:18879, accounts:["cd".repeat(32)]});
    await page.uncheck("#remote");
    assert.equal(await page.locator("#files a").count(), 0);
    const url = "https://home.example.org", key = "ab".repeat(32);
    await page.fill("#address", url + "/private");
    await page.fill("#key", key);
    await page.click("#code button");
    assert.ok(await page.locator("figure").isHidden());
    await page.fill("#address", url);
    await page.click("#code button");
    const png = await page.locator("#save-qr").getAttribute("href");
    assert.match(png, /^data:image\/png;base64,/);
    const qr = Buffer.from(png.split(",")[1], "base64");
    assert.ok(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth));
    await page.click("#language");
    assert.equal(await page.locator("h1").innerText(), "搭建自己的邮局");
    await page.fill("#address", url + "/a/..");
    await page.click("#code button");
    assert.ok(await page.locator("figure").isHidden());
    assert.equal(await page.locator("#save-qr").getAttribute("href"), null);
    assert.deepEqual(requests, [], "Generating a profile or QR must not issue network requests");
    // The independent phone decoder loads its own modules and worker.
    const decoded = await page.evaluate(async bytes => {
      const {readCodeImage} = await import("../pwa/scanner.js");
      const {officeInvitation} = await import("../pwa/office-setup.js");
      const file = new File([Uint8Array.from(bytes)], "office.png", {type:"image/png"});
      return officeInvitation(await readCodeImage(file, new AbortController().signal));
    }, [...qr]);
    assert.deepEqual(decoded, {url, key});
    for (const request of requests) {
      const asset = new URL(request);
      assert.equal(asset.origin, "https://fixture.invalid");
      assert.equal(asset.search, "");
      assert.match(asset.pathname, /^\/pwa\/[\w.-]+\.(?:js|wasm)$/);
      assert.ok(!asset.pathname.includes(key));
    }
    assert.deepEqual(errors, []);
  } finally {
    await page.close();
  }
}
