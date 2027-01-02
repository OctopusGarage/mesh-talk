import { createRequire } from "node:module";
import { checkRuntime, paintBudgetMs, recordForegroundPaint } from "../evals/pwa-runtime.mjs";
import { verifySharePictures } from "./pwa-sharing.mjs";
import { capturePhone } from "./pwa-capture.mjs";
import assert from "node:assert/strict";

// Keep the entire transition inside the browser clock. A fast first frame
// alone cannot establish that the composer was still visible after layout.
export async function verifyForegroundPaint(page) {
  const offsets = await page.evaluate(async ({
    document, Event, performance, requestAnimationFrame,
  } = globalThis) => {
    Object.defineProperty(document, "hidden", { configurable: true, value: true });
    try {
      document.dispatchEvent(new Event("visibilitychange"));
    } finally {
      delete document.hidden;
    }
    if (document.hidden) throw Error("Chat must be in the foreground");
    const start = performance.now();
    document.dispatchEvent(new Event("visibilitychange"));
    const dispatch = performance.now() - start;
    if (!document.getElementById("refresh").disabled)
      throw Error("Missing foreground refresh");
    const [first, second] = await new Promise((resolve) =>
      requestAnimationFrame(() => {
        const first = performance.now() - start;
        requestAnimationFrame(() => resolve([first, performance.now() - start]));
      }),
    );
    if (document.hidden || !document.getElementById("message-text").getClientRects().length)
      throw Error("Composer missing on resume");
    return [dispatch, first, second, performance.now() - start];
  });
  recordForegroundPaint(offsets);
  console.log("Simulated foreground chat paint (ms)", offsets[3]);
  assert.ok(offsets[3] < paintBudgetMs, "Foreground paint must take under " + paintBudgetMs + " ms");
  return offsets;
}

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

// Keep artificial network delay out of navigation and interaction metrics.
async function verifyFirstFrame(browser, options, home) {
  const page = await browser.newPage({
    ...options,
    isMobile: true,
    viewport: { width: 390, height: 844 },
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(8000);
  try {
    const held = Promise.withResolvers();
    const pattern = /\/(shell\.js|chat\.css|shell\.css)$/;
    const pause = async (route) => {
      await held.promise;
      await route.continue();
    };
    await page.route(pattern, pause);
    const loading = page.goto(home);
    try {
      const mark = page.locator("#launch > svg");
      await mark.waitFor();
      const brand = mark.locator(".launch-brand");
      // A streamed HTML response can expose the outer SVG before its paths.
      await brand.locator(".wordmark").waitFor({ state: "attached" });
      // Inspect the first frame and a fast return without timing the runner.
      assert.deepEqual(await brand.evaluate((el) => {
        const text = el.querySelector(".wordmark");
        const motion = text.getAnimations()[0];
        motion.pause();
        const frames = [0, 150].map((time) => {
          motion.currentTime = time;
          return [getComputedStyle(el).opacity,
            el.querySelector(".circuit").checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }),
            getComputedStyle(text).opacity];
        });
        motion.play();
        return frames;
      }), [["1", true, "0"], ["1", true, "0"]]);
      await page.waitForFunction(() =>
        getComputedStyle(document.querySelector("#launch .wordmark")).opacity === "1"
      );
      assert.equal((await mark.boundingBox()).width, 390);
      const background = () => page.locator("#launch").evaluate(
        (el) => getComputedStyle(el).backgroundColor,
      );
      assert.equal(await background(), "rgb(246, 249, 248)");
      await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
      assert.equal(await background(), "rgb(23, 40, 37)");
      assert.equal(await mark.locator(".circuit circle").first().evaluate(
        (el) => getComputedStyle(el).animationName,
      ), "none");
      await page.emulateMedia({ colorScheme: "light", reducedMotion: "no-preference" });
    } finally {
      held.resolve();
      await loading;
      await page.unroute(pattern, pause);
    }
    // Exercise the heartbeat race deterministically before closing this
    // isolated, unpaired page. An HTTPS failure can coexist with live WSS.
    const states = await page.evaluate(async () => {
      const { routePanel } = await import("./routes.js");
      const panel = routePanel((en) => en);
      panel.configure({ gateway: "https://desktop.test" }, undefined, undefined, undefined, []);
      const state = () => document.querySelector("#nodes small").dataset.state;
      panel.live(undefined, true);
      const results = [state()];
      await panel.watch(undefined, async () => {
        throw Object.assign(new Error("Unavailable"), { status: 503 });
      }).catch(() => {});
      results.push(state());
      panel.live(undefined, true, 9);
      results.push(state());
      await panel.watch(undefined, async () => ({}));
      results.push(state());
      const before = Date.now;
      try {
        Date.now = () => before() + 61000;
        panel.refresh();
        results.push(panel.desktopStale(), state());
        // A live socket remains connected. Only an unconnected desktop
        // with a successful HTTPS observation can go stale.
        Date.now = before;
        panel.live(undefined, false);
        await panel.watch(undefined, async () => ({}));
        const old = panel.desktopRead();
        Date.now = () => before() + 61000;
        panel.refresh();
        results.push(panel.desktopStale());
        old("https://other.test");
        results.push(state());
        old("https://desktop.test");
        results.push(state());
        await panel.watch(undefined, async () => {
          throw Object.assign(new Error("Revoked"), { status: 403 });
        }).catch(() => {});
        old("https://desktop.test");
        results.push(state());
      } finally { Date.now = before; }
      return results;
    });
    assert.deepEqual(states, ["reachable", "error", "error", "reachable", false, "reachable",
      true, "stale", "reachable", "denied"]);
    // An aborted request can leave a non-null sheet in both engines.
    // The repair link belongs to the inline launch UI, even when CSS fails.
    const failStyle = (route) => route.abort("failed");
    await page.route("**/shell.css", failStyle);
    await page.reload();
    await page.locator("#launch a").waitFor({ state: "visible" });
    assert.ok(await page.locator("main").isHidden());
    await page.unroute("**/shell.css", failStyle);
    await page.reload();
    await page.locator("#scan").waitFor({ state: "visible" });
    assert.ok(await page.locator("#launch").isHidden());
  } finally {
    await page.close();
  }
}

// Render the desktop QR at its actual CSS size and decode its pixels in
// an isolated blank page. No camera permission or third-party QR service.
export function phoneCode(link) {
  const require = createRequire(
    new URL("../../frontend/package.json", import.meta.url),
  );
  const managed = link.includes("&ca=");
  const size = managed ? 387 : 340;
  const svg = require("react-dom/server").renderToStaticMarkup(
    require("react").createElement(require("qrcode.react").QRCodeSVG, {
      value: link,
      xmlns: "http://www.w3.org/2000/svg",
      size,
      minVersion: managed ? 26 : 15,
      marginSize: 4,
    }),
  );
  return { markup: svg, size, decoder: require.resolve("jsqr") };
}

const desktopDownload = "https://octopusgarage.github.io/mesh-talk/?phone=1#download";

async function verifyDesktopCode(browser, options, home) {
  const page = await browser.newPage({
    ...options, serviceWorkers: "block", viewport: { width: 1100, height: 790 },
    isMobile: false, hasTouch: false, locale: "en-US",
  });
  const { Resvg } = createRequire(new URL("../../frontend/package.json", import.meta.url))("@resvg/resvg-js");
  const gateway = "https://desktop.invalid:8877";
  const fragment = "#link=" + ["aa".repeat(16), ...["ab", "bc", "cd"].map(x => x.repeat(32)), gateway].join(".");
  const code = site => new Resvg(phoneCode(site + fragment).markup).render().asPng();
  const requests = [];
  try {
    await page.route("**/*", route => {
      const url = route.request().url();
      if (!url.startsWith(home) || route.request().method() !== "GET") {
        requests.push(route.request().method());
        return route.abort();
      }
      return route.continue();
    });
    await page.goto(home);
    await page.locator("#choose-qr").waitFor();
    assert.match(await page.locator("#paste-key").innerText(), /(?:⌘|Ctrl).*V/);
    assert.ok(await page.locator("#qr-drop").isVisible());
    const native = page.locator("#desktop-start a");
    assert.equal(await native.getAttribute("href"), desktopDownload);
    assert.equal(await native.getAttribute("rel"), "noopener noreferrer");
    assert.ok(await native.isVisible());
    assert.ok(await page.locator("#get-desktop").isHidden());
    assert.equal(await page.locator("#install-label").innerText(), "Install the web app");
    assert.ok(await page.locator("#install-tip").isVisible());
    const instructions = await page.evaluate(async () => {
      const { rootSetup } = await import("./root-setup.js");
      const host = document.createElement("div");
      const clean = rootSetup(host, { der: new Uint8Array(16), hash: "ab".repeat(32) },
        en => en, () => { throw Error("No automatic connection"); });
      const select = host.querySelector("select");
      const text = {};
      for (const mode of ["macos", "windows", "ios", "android"]) {
        select.value = mode;
        select.dispatchEvent(new Event("change"));
        text[mode] = host.querySelector("ol").textContent;
      }
      clean();
      return text;
    });
    assert.match(instructions.macos, /login keychain.*Always Trust.*SSL.*other sites/);
    assert.match(instructions.windows, /Current User.*Trusted Root Certification Authorities/);
    assert.match(instructions.ios, /Certificate Trust Settings/);
    assert.match(instructions.android, /CA certificate/);
    const file = page.locator("#qr-file");
    const select = buffer => file.setInputFiles({ name: "crop.png", mimeType: "image/png", buffer });
    const status = page.locator("#pair-status");
    await select(Buffer.from("invalid file"));
    await status.filter({ hasText: "PNG" }).waitFor();
    await select(code("https://other.invalid/"));
    await status.filter({ hasText: "Invalid desktop invitation" }).waitFor();
    await select(new Resvg(phoneCode(desktopDownload).markup).render().asPng());
    await status.filter({ hasText: "private code" }).waitFor();
    assert.ok(await page.locator("#scan-host").isHidden());
    assert.deepEqual(requests, []);
    const image = code(home);
    await select(image);
    const verify = async () => {
      await page.locator("#scan-host").filter({ hasText: gateway }).waitFor();
      assert.ok(await page.locator("#pair button").isVisible());
      assert.ok(!(await page.locator("#camera").evaluate(dialog => dialog.open)));
      assert.equal(await file.inputValue(), "");
      assert.equal(await page.locator("#invitation").inputValue(), "");
      assert.equal(page.url(), home);
      assert.deepEqual(requests, []);
    };
    await verify();
    assert.ok(await native.isHidden());
    await page.locator("#rescan").click();
    await page.locator("#choose-qr").waitFor();
    // Dropping a screenshot shares the paste decoder and never navigates or
    // submits a code. A URL drop cannot replace the current invitation.
    const drop = bytes => page.locator("#qr-drop").evaluate((target, bytes) => {
      const transfer = new DataTransfer();
      if (bytes) transfer.items.add(new File([new Uint8Array(bytes)], "crop.png", { type: "image/png" }));
      else transfer.setData("text/uri-list", "https://example.invalid/");
      for (const type of ["dragover", "drop"]) {
        const event = new Event(type, { bubbles: true, cancelable: true });
        Object.defineProperty(event, "dataTransfer", { value: transfer });
        target.dispatchEvent(event);
        if (!event.defaultPrevented) throw Error("Unprotected QR drop");
      }
    }, bytes);
    await drop(null);
    assert.ok(await page.locator("#scan-host").isHidden());
    await drop([...image]);
    await verify();
    assert.ok(await page.locator("#install-tip").isHidden());
    assert.equal(await page.evaluate(() => document.activeElement.id), "scan-host");
    await page.locator("#rescan").click();
    await page.evaluate(bytes => {
      const event = new Event("paste", { bubbles: true, cancelable: true });
      const image = new File([new Uint8Array(bytes)], "clipboard.png", { type: "image/png" });
      Object.defineProperty(event, "clipboardData", { value: { files: [image] } });
      document.dispatchEvent(event);
      if (!event.defaultPrevented) throw Error("Image paste was ignored");
    }, [...image]);
    await verify();
    console.log("Passed desktop QR paste, file selection, origin refusal and explicit confirmation.");
  } finally {
    await page.close();
  }
}

// An emulated display mode is not evidence of an OS installation.
export async function verifyDeviceUpgrades(browser, options, home) {
  await verifyDesktopCode(browser, options, home);
  for (const fixture of ["desktop", "history", "first", "direct", "extractable", "orphan", "newer"]) {
    const page = await browser.newPage({ ...options, serviceWorkers: "block" });
    try {
      await page.route(home + "fixture.html", route =>
        route.fulfill({ contentType: "text/html", body: "<!doctype html>" }));
      await page.goto(home + "fixture.html");
      const before = await page.evaluate(async (fixture) => {
        const { createExchangePair } = await import("./wire.js");
        const { result, committed, protect } = await import("./message-storage.js");
        const { deviceId, openDatabase, DeviceDatabaseError } = await import("./device.js");
        const signing = await crypto.subtle.generateKey("Ed25519", false, ["sign", "verify"]);
        const exchange = await createExchangePair();
        const key = await crypto.subtle.generateKey(
          { name: "AES-GCM", length: 256 }, false, ["encrypt", "decrypt"]);
        const sample = await protect(key, "legacy", "preserved");
        const version = fixture === "newer" ? 6 : fixture === "history" ? 3 :
          fixture === "first" ? 1 : 2;
        const direct = ["first", "direct", "extractable"].includes(fixture);
        const original = direct
          ? await crypto.subtle.generateKey("X25519", fixture === "extractable", ["deriveBits"])
          : exchange.storage;
        const request = indexedDB.open("mesh-talk-pwa-devices", version);
        request.onupgradeneeded = () => {
          const db = request.result;
          db.createObjectStore("identity");
          if (version === 1) return;
          db.createObjectStore("sessions");
          db.createObjectStore("outbox", { keyPath: "eventId" });
          if (version >= 3) db.createObjectStore("sentHistory");
        };
        const old = await result(request);
        const write = old.transaction(old.objectStoreNames, "readwrite");
        const done = committed(write);
        const identity = write.objectStore("identity");
        if (fixture !== "orphan")
          identity.put({ signing, exchange: original }, "local");
        if (version >= 2) identity.put(key, "message-storage-key");
        if (fixture === "direct") {
          const { startRatchet } = await import("./ratchet.js");
          const { checkpoint } = await import("./message-storage.js");
          await done;
          const remote = await crypto.subtle.exportKey("raw", exchange.publicKey);
          const state = await startRatchet({ ...original, storage: original }, new Uint8Array(remote), true);
          const row = await checkpoint(key, "legacy", state, null, {
            sequence: 1, messages: [{ text: "preserved", clock: 1 }],
          });
          const tx = old.transaction("sessions", "readwrite");
          const saved = committed(tx);
          tx.objectStore("sessions").put(row, "legacy");
          await saved;
        }
        if (fixture === "history") {
          identity.put({ gateway: "preserve" }, "binding");
          write.objectStore("sessions").put(sample, "session");
          write.objectStore("sentHistory").put(sample, "history");
          write.objectStore("outbox").put({
            eventId: "event", account: "me", recipient: "peer", sample,
          });
        }
        await done;
        if (direct && fixture !== "extractable") {
          let readable = false;
          try {
            const stored = await new Promise((resolve, reject) => {
              const get = old.transaction("identity").objectStore("identity").get("local");
              get.onsuccess = () => {
                try { resolve(get.result); } catch (error) { reject(error); }
              };
              get.onerror = () => reject(get.error);
            });
            readable = stored.exchange?.privateKey instanceof CryptoKey;
          } catch { /* Some WebKit versions cannot restore a native X25519 key. */ }
          if (readable) {
            const publicBytes = [...new Uint8Array(await crypto.subtle.exportKey("raw", original.publicKey))];
            old.close();
            return { id: await deviceId({ signing }), version, publicBytes };
          }
        }
        if (fixture === "desktop") {
          const denied = await openDatabase().then(() => false,
            error => error instanceof DeviceDatabaseError && error.reason === "blocked");
          if (!denied) throw Error("A busy upgrade must reject promptly");
        }
        old.close();
        const id = await deviceId({ signing });
        if (fixture === "history") {
          const { loadDevice, savedBinding } = await import("./device.js");
          const { unprotect } = await import("./message-storage.js");
          const db = await openDatabase();
          try {
            const tx = db.transaction(db.objectStoreNames);
            const [stored, session, history, row, count] = await Promise.all([
              result(tx.objectStore("identity").get("message-storage-key")),
              result(tx.objectStore("sessions").get("session")),
              result(tx.objectStore("sentHistory").get("history")),
              result(tx.objectStore("outbox").index("conversation").get(["me", "peer"])),
              result(tx.objectStore("outbox").index("owner").count("me")),
            ]);
            if (count !== 1 || (await savedBinding()).gateway !== "preserve" ||
                await deviceId(await loadDevice()) !== id)
              throw Error("Upgrade lost identity, binding or queued event");
            for (const record of [session, history, row.sample])
              if (await unprotect(stored, "legacy", record) !== "preserved")
                throw Error("Upgrade lost encrypted data");
          } finally {
            db.close();
          }
        }
        return { id, version };
      }, fixture);
      if (fixture === "history") continue;
      await page.goto(home);
      if (fixture === "desktop" || before.publicBytes) {
        for (let i = 0; i < 2; i++) {
          if (i) await page.reload();
          await page.locator("#scan").waitFor();
          assert.equal(await page.locator("#device-id").textContent(), before.id);
          if (before.publicBytes) assert.deepEqual(await page.evaluate(async fixture => {
            const { loadDevice, openDatabase } = await import("./device.js");
            const { restore, result } = await import("./message-storage.js");
            const { exchange } = await loadDevice();
            if (exchange.privateKey.extractable) throw Error("Exportable key");
            if (fixture === "direct") {
              const db = await openDatabase();
              try {
                const tx = db.transaction(["identity", "sessions"]);
                const [key, row] = await Promise.all([
                  result(tx.objectStore("identity").get("message-storage-key")),
                  result(tx.objectStore("sessions").get("legacy")),
                ]);
                const session = await restore(key, "legacy", row);
                if (session.inbox.messages[0].text !== "preserved" || session.state.local.privateKey.extractable)
                  throw Error("Unreadable legacy session");
              } finally { db.close(); }
            }
            return [...new Uint8Array(await crypto.subtle.exportKey("raw", exchange.publicKey))];
          }, fixture), before.publicBytes);
        }
      } else {
        await page.locator("#retry-launch").waitFor();
        assert.match(await page.locator("#pair-status").textContent(),
          fixture === "newer" ? /older version/ : /can’t upgrade/);
        const after = await page.evaluate(async (fixture) => {
          const { deviceId } = await import("./device.js");
          const { result } = await import("./message-storage.js");
          const db = await result(indexedDB.open("mesh-talk-pwa-devices"));
          try {
            const store = db.transaction("identity").objectStore("identity");
            if (["first", "direct", "extractable"].includes(fixture)) {
              // WebKit cannot deserialize this old key pair. Check its
              // original row by key without accessing the value.
              return { version: db.version, id: await result(store.getKey("local")) };
            }
            const local = await result(store.get("local"));
            return { version: db.version, id: local ? await deviceId(local) : null };
          } finally {
            db.close();
          }
        }, fixture);
        assert.deepEqual(after, { ...before,
          id: fixture === "orphan" ? null : fixture === "newer" ? before.id : "local" });
      }
    } finally {
      await page.close();
    }
  }
  console.log("Passed legacy device upgrade, blocked retry, encrypted history and safe refusal.");
}

export async function verifyShell(browser, options, origin, useWebKit) {
  const home = origin + "/mesh-talk/pwa/";
  await verifyDeviceUpgrades(browser, options, home);
  await verifyFirstFrame(browser, options, home);
  for (const standalone of [true, false]) {
    const context = await browser.newContext({
      ...options,
      userAgent: useWebKit
        ? "Mozilla/5.0 (iPhone; CPU iPhone OS 18_5 like Mac OS X) AppleWebKit/605.1.15"
        : "Mozilla/5.0 (Linux; Android 14) Chrome/140.0 Mobile",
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
      await page.addInitScript(() => {
        window.measurements = {};
        for (const type of [
          "largest-contentful-paint",
          "event",
          "layout-shift",
          "longtask",
        ]) {
          if (!PerformanceObserver.supportedEntryTypes.includes(type)) continue;
          window.measurements[type] = 0;
          new PerformanceObserver((list) => {
            for (const entry of list.getEntries()) {
              const data = window.measurements;
              if (type === "layout-shift") {
                if (!entry.hadRecentInput) data[type] += entry.value;
              } else if (type === "event") {
                if (entry.interactionId && entry.duration > data.event) {
                  data.event = entry.duration;
                  data.slowestInteraction = {
                    type: entry.name,
                    element: entry.target?.tagName,
                    startMs: Math.round(entry.startTime),
                    inputMs: Math.round(entry.processingStart - entry.startTime),
                    handlerMs: Math.round(
                      entry.processingEnd - entry.processingStart,
                    ),
                  };
                }
              } else
                data[type] = Math.max(
                  data[type],
                  type === "largest-contentful-paint"
                    ? entry.startTime
                    : entry.duration,
                );
            }
          }).observe({
            type,
            buffered: true,
            ...(type === "event" ? { durationThreshold: 16 } : {}),
          });
        }
      });
      await page.goto(home);
      await page.locator("#scan").waitFor();
      await page.locator("#launch").waitFor({ state: "hidden" });
      assert.equal(await page.locator("#install-tip").isHidden(), standalone);
      await checkTopEdge(page, standalone, 0);
      if (standalone) {
        const snapshot = await page.evaluate(() => {
          const surface = document.querySelector("main");
          const cover = document.getElementById("launch");
          Object.defineProperty(document, "hidden", { configurable: true, value: true });
          document.dispatchEvent(new Event("visibilitychange"));
          const masked = getComputedStyle(surface).visibility === "hidden" &&
            getComputedStyle(cover.querySelector(".wordmark")).visibility === "hidden" &&
            getComputedStyle(cover.querySelector(".circuit")).visibility === "visible";
          delete document.hidden;
          document.dispatchEvent(new Event("visibilitychange"));
          return masked && getComputedStyle(surface).visibility === "visible" &&
            getComputedStyle(cover).display === "none" && cover.hidden;
        });
        assert.equal(snapshot, true);
      }
      const guards = await page.evaluate(() => {
        const el = document.querySelector("#link");
        const test = (event) => !el.dispatchEvent(event);
        const init = { bubbles: true, cancelable: true };
        const pinch = ["gesturestart", "gesturechange"].map(
          (type) => test(new Event(type, init)),
        );
        const shortcuts = [test(new WheelEvent("wheel", { ...init, ctrlKey: true }))];
        for (const key of ["+", "-", "0", "="])
          for (const modifier of ["metaKey", "ctrlKey"])
            shortcuts.push(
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
        return {
          pinch,
          ordinary: [
            ...shortcuts,
            move(1),
            move(2),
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
      assert.deepEqual(guards.pinch, [standalone, standalone]);
      if (standalone) {
        const sizes = await page.evaluate(() => {
          const root = document.documentElement;
          const fields = [...document.querySelectorAll("input,textarea,select")];
          const initial = root.style.fontSize;
          const small = [12, 16, 20].flatMap((size) => {
            root.style.fontSize = size + "px";
            return fields.filter((field) =>
              parseFloat(getComputedStyle(field).fontSize) < Math.max(16, size)
            ).map((field) => [field.id, size]);
          });
          root.style.fontSize = initial;
          return small;
        });
        assert.deepEqual(sizes, []);
      }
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
        for (const outcome of ["failed", "accepted"]) {
          await page.evaluate((result) => {
            const event = new Event("beforeinstallprompt", {
              cancelable: true,
            });
            Object.assign(event, {
              prompt: async () => {
                if (result === "failed") throw Error("unavailable");
              },
              userChoice: Promise.resolve({ outcome: result }),
            });
            window.dispatchEvent(event);
          }, outcome);
          await page.locator("#install").click();
          await page
            .getByText(
              outcome === "failed"
                ? "Use the browser menu to install."
                : "Open the installed app to link.",
              { exact: true },
            )
            .waitFor();
          assert.ok(await page.locator("#install").isHidden());
        }
        await page.evaluate(() => {
          window.dispatchEvent(new Event("appinstalled"));
          window.dispatchEvent(
            new Event("beforeinstallprompt", { cancelable: true }),
          );
        });
        assert.ok(await page.locator("#install").isHidden());
        assert.ok(await page.locator("#scan").isVisible());
      }
      const hint = page.locator("#contact-hint");
      assert.equal(
        await hint.evaluate((el) => {
          const style = getComputedStyle(el);
          return style.userSelect || style.webkitUserSelect;
        }),
        "none",
        "Saved contact status must not expose selection handles",
      );
      // Both share actions must ignore current search parameters and private
      // navigation state. No permission or release lookup on the phone.
      await page.evaluate(() => history.replaceState(history.state, "", "?source=private#link=private"));
      assert.ok(await page.locator("#desktop-start").isHidden());
      await page.locator("#get-desktop").click();
      await page.locator("#desktop-download").waitFor();
      assert.equal(await page.locator("#desktop-address").inputValue(), desktopDownload);
      assert.equal(await page.locator("#desktop-code img").getAttribute("src"), null);
      await page.locator("#share-desktop").click();
      assert.equal(await page.evaluate(() => window.shared), desktopDownload);
      assert.equal(await page.locator("#desktop-feedback").textContent(), "");
      await page.locator("#copy-desktop").click();
      assert.equal(await page.locator("#desktop-address").evaluate(
        el => el.value.slice(el.selectionStart, el.selectionEnd)), desktopDownload);
      await page.locator("#desktop-code summary").click();
      await page.locator("#desktop-code img").waitFor();
      await page.locator("#desktop-ready").click();
      await page.waitForFunction(() => !history.state?.view);
      assert.equal(await page.evaluate(() => document.activeElement.id), "scan");
      assert.ok(await page.locator("#camera").isHidden());
      await page.evaluate(() => history.replaceState(history.state, "", location.pathname));
      await page.locator("#settings").click();
      assert.equal(await page.locator("#large-text, #text-switch").count(), 0);
      const initialSize = await page.evaluate(() => {
        localStorage.setItem("mesh-talk.large-text", "1");
        return getComputedStyle(document.documentElement).fontSize;
      });
      const verifySharing = async () => {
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
      };
      if (standalone) await checkRuntime("MT-PWA-026", "browser_runtime", async () => {
        await verifySharing();
        assert.ok(await page.locator("#share-card").isHidden());
        await verifySharePictures(browser, options, home, useWebKit);
      });
      else await verifySharing();
      if (standalone) await capturePhone(page, "public-sharing");
      assert.ok(
        await page.locator("#install-qr").isHidden(),
        "Never show a different deployment's code",
      );
      if (!standalone) {
        await page.addScriptTag({ url: home + "jsqr.js" });
        for (const [asset, url] of [
          [
            "install-dev.svg",
            "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev/mesh-talk/pwa/",
          ],
          ["install.svg", "https://octopusgarage.github.io/mesh-talk/pwa/"],
          ["desktop.svg", desktopDownload],
        ]) {
          const decoded = await page.evaluate(async (file) => {
            const image = new Image();
            image.src = "./" + file;
            await image.decode();
            const canvas = document.createElement("canvas");
            canvas.width = canvas.height = 270;
            const ctx = canvas.getContext("2d");
            ctx.drawImage(image, 0, 0);
            const pixels = ctx.getImageData(0, 0, 270, 270);
            const qr = window.jsQR(pixels.data, 270, 270);
            const modules = 17 + 4 * qr.version;
            const border = Math.floor((270 * 4) / (modules + 8));
            for (let i = 0; i < 270; i++)
              for (let j = 0; j < 270; j++) {
                if (Math.min(i, j, 269 - i, 269 - j) >= border) continue;
                const off = 4 * (i * 270 + j);
                if (pixels.data[off] !== 255 || pixels.data[off + 3] !== 255)
                  throw Error("Installation QR margin");
              }
            return qr.data;
          }, asset);
          assert.equal(decoded, url);
        }
        console.log("Passed public app and desktop download codes and margins.");
      }
      await page.locator("#close").tap();
      await page.waitForFunction(() => !history.state?.view);
      assert.equal(
        await page.evaluate(() => document.activeElement.id),
        "settings",
      );
      assert.equal(await page.locator("#settings").evaluate(
        (button) => getComputedStyle(button).outlineStyle,
      ), "none", "Returning from settings by touch must not leave a ring");
      const metrics = await page.evaluate(() => window.measurements);
      console.log(
        "Lab launch and controls",
        standalone ? "installed simulation" : "browser",
        JSON.stringify(metrics),
      );
      if ("layout-shift" in metrics) assert.ok(metrics["layout-shift"] <= 0.1);
      if ("event" in metrics) assert.ok(metrics.event <= 200);
      if (!useWebKit && standalone) {
        await verifyPrivatePush(page, home);
        await page.emulateMedia({
          forcedColors: "active",
          reducedMotion: "reduce",
        });
        await page.locator("#scan").focus();
        await page.keyboard.press("Tab");
        await page.keyboard.press("Shift+Tab");
        assert.ok(
          await page
            .locator("#scan")
            .evaluate((node) => document.activeElement === node),
        );
        await capturePhone(page, "high-contrast");
        await page.emulateMedia({
          forcedColors: "none",
          reducedMotion: "no-preference",
        });
      }
      await page.reload();
      await page.locator("#scan").waitFor();
      assert.equal(
        await page.evaluate(
          () => getComputedStyle(document.documentElement).fontSize,
        ),
        initialSize,
      );
      await page.addStyleTag({ content: ":root { font-size:120% }" });
      await page.setViewportSize({ width: 667, height: 320 });
      const verifySelection = async () => {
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
      };
      if (standalone) await checkRuntime("MT-PWA-025", "browser_runtime", verifySelection);
      else await verifySelection();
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
      if (standalone) {
        const worker = useWebKit ? undefined :
          context.serviceWorkers().find(w => w.url().startsWith(home));
        if (!useWebKit) assert.ok(worker, "Expected the installed worker");
        await verifyTablet(page, home, worker);
        await verifyNoticeResume(page, home);
        await verifyTapAtLockExpiry(page);
      }
    } finally {
      await context.close();
    }
  }
  console.log(
    "Passed display mode guards, input selection, installation dismissal, public sharing and legacy text preference removal.",
    browser.version(),
  );
}

// Dispatch to the installed worker. Keep OS notifications and new windows off
// the developer's desktop and observe only the arguments at those boundaries.
export async function verifyPrivatePush(page, home) {
  await page.waitForFunction(() => !!navigator.serviceWorker.controller);
  const url = await page.evaluate(
    () => navigator.serviceWorker.controller.scriptURL,
  );
  const worker = page
    .context()
    .serviceWorkers()
    .find((w) => w.url() === url);
  assert.ok(worker);
  const token = "ab".repeat(16);
  const result = await worker.evaluate(async (token) => {
    const shown = [],
      opened = [];
    let closed = 0;
    async function dispatch(event) {
      const pending = [];
      event.waitUntil = (promise) => pending.push(promise);
      self.dispatchEvent(event);
      await Promise.all(pending);
    }
    self.registration.showNotification = async (title, options) => {
      shown.push({ title, ...options });
    };
    self.clients.matchAll = async () => [];
    self.clients.openWindow = async (url) => opened.push(url);
    self.navigator.setAppBadge = async () => {
      throw Error("badge unavailable");
    };
    const name = self.registration.scope + ".notice-wake";
    const cache = await caches.open(name);
    try {
      for (const data of [
        "{",
        '{"token":"bad"}',
        JSON.stringify({
          token,
          body: "private text",
          sender: "private sender",
        }),
      ]) {
        await dispatch(new PushEvent("push", { data }));
      }
      for (const data of [{ token: "../other" }, shown[0]?.data, undefined]) {
        const click = new ExtendableEvent("notificationclick");
        Object.defineProperty(click, "notification", {
          value: { data, tag: token, close: () => closed++ },
        });
        await dispatch(click);
      }
      const { hints } = await (await cache.match(name)).json();
      return { shown, opened, closed, hints };
    } finally {
      await caches.delete(name);
      delete self.clients.matchAll;
      delete self.registration.showNotification;
      delete self.clients.openWindow;
      delete self.navigator.setAppBadge;
    }
  }, token);
  assert.ok(Number.isSafeInteger(result.shown[0].data.issuedAt));
  assert.deepEqual(result, {
    hints: [{ token, issuedAt: result.shown[0].data.issuedAt }],
    shown: [
      {
        title: "Mesh Talk",
        body: "New chat activity",
        icon: home + "icon-192.png",
        tag: token,
        data: { token, issuedAt: result.shown[0].data.issuedAt, fallback: "record" },
      },
    ],
    opened: [home + "#alert=" + token, home + "#alert=" + token],
    closed: 3,
  });
  await verifyNoticeLabels(page, token, input => worker.evaluate(dispatchNotice, input));
  console.log("Installed worker verified private labels, generic fallback and opaque notification targets.");
}

// Playwright cannot evaluate inside a WebKit service worker. The loopback
// fixture imports the built worker and accepts only the synthetic inputs
// below. No hooks or message handlers are added to the published worker.
export const webKitNoticeProbe = `importScripts("./sw.js");
${dispatchNotice}
self.addEventListener("message", event => {
  if (event.data?.kind !== "notice-fixture") return;
  event.waitUntil(dispatchNotice(event.data).then(
    result => event.ports[0].postMessage(result),
    error => event.ports[0].postMessage({ error: error.name + " " + error.message }),
  ));
});`;

export async function verifyWebKitNotices(browser, options, origin) {
  const page = await browser.newPage(options);
  try {
    await page.goto(origin + "/mesh-talk/pwa/notice-probe.html");
    await page.evaluate(async () => {
      await navigator.serviceWorker.register("./notice-probe.js");
      const reg = await navigator.serviceWorker.ready;
      Object.defineProperty(reg, "pushManager", { value: {} });
      navigator.serviceWorker.getRegistration = async () => reg;
    });
    await verifyNoticeLabels(page, "ab".repeat(16), input => page.evaluate(async sample => {
      const reg = await navigator.serviceWorker.ready;
      return new Promise((resolve, reject) => {
        const channel = new MessageChannel();
        const timeout = setTimeout(() => reject(Error("Notification probe timed out")), 5000);
        channel.port1.onmessage = ({ data }) => {
          clearTimeout(timeout);
          channel.port1.close();
          if (data.error) reject(Error(data.error));
          else resolve(data);
        };
        reg.active.postMessage({ kind: "notice-fixture", ...sample }, [channel.port2]);
      });
    }, input));
    console.log("WebKit installed worker verified sender labels and privacy under synthetic push.");
  } finally {
    await page.close();
  }
}

async function dispatchNotice({ token, fault }) {
  const shown = [];
  const wakes = [];
  let attempts = 0;
  if (!self.registration.pushManager) Object.defineProperty(self.registration, "pushManager", { value: {} });
  const original = self.indexedDB.open;
  const get = IDBObjectStore.prototype.get;
  const decode = self.crypto.subtle.decrypt;
  const realNow = Date.now;
  try {
    // A locked worker can open the database and get a successful empty
    // value. Preserve the real key lookup and transaction in this case.
    const unreadable = ["empty-value", "clone-error", "protected-rotated", "protected-expired"].includes(fault);
    if (unreadable) {
      IDBObjectStore.prototype.get = function (key) {
        if (this.name !== "identity" || key !== "notice-presentation-v1")
          return get.call(this, key);
        const request = get.call(this, "fixture-missing-value");
        if (fault === "clone-error") Object.defineProperty(request, "result", {
          get() { throw new DOMException("unreadable key", "DataCloneError"); },
        });
        return request;
      };
    }
    if (["asleep", "rotated", "expired", "resuming", "no-subscription"].includes(fault))
      Object.defineProperty(self, "indexedDB", { value: undefined, configurable: true });
    if (!self.indexedDB || unreadable) {
      self.registration.pushManager.getSubscription = async () => {
        attempts++;
        if (fault === "no-subscription" || (fault === "resuming" && attempts === 1)) return null;
        return { getKey: () => new Uint8Array(16).fill(fault?.endsWith("rotated") ? 14 : 13).buffer };
      };
    }
    if (fault?.endsWith("expired")) {
      const now = Date.now();
      Date.now = () => now + 8 * 86400000;
    }
    if (fault === "unlocked" || fault === "asleep")
      Object.defineProperty(self.navigator, "locks", { value: undefined, configurable: true });
    self.clients.matchAll = async () => [
      { visibilityState: "visible", frameType: "top-level", url: self.registration.scope },
      { visibilityState: "hidden", frameType: "top-level", url: self.registration.scope },
      { visibilityState: "visible", frameType: "nested", url: self.registration.scope },
      { visibilityState: "visible", frameType: "top-level", url: self.registration.scope + "repair.html" },
    ].map(client => ({ ...client, postMessage: msg => wakes.push(msg) }));
    self.registration.showNotification = async (title, { body, tag, data }) =>
      shown.push({ title, body, tag, data });
    self.navigator.setAppBadge = async () => {};
    if (fault === "blocked") self.indexedDB.open = () => ({});
    if (fault === "transient") self.indexedDB.open = (...args) => {
      if (++attempts === 1) throw new DOMException("resuming", "InvalidStateError");
      return original.apply(self.indexedDB, args);
    };
    if (fault === "cold") self.crypto.subtle.decrypt = async (...args) => {
      await new Promise(resolve => setTimeout(resolve, 350));
      return decode.apply(self.crypto.subtle, args);
    };
    if (fault === "damaged") self.crypto.subtle.decrypt = async () => { throw Error("damaged"); };
    const payload = { token, sender: "spoof", title: "spoof", body: "never show" };
    const event = typeof PushEvent === "function"
      ? new PushEvent("push", { data: JSON.stringify(payload) })
      : Object.assign(new Event("push"), { data: { json: () => payload } });
    const pending = [];
    event.waitUntil = task => pending.push(task);
    self.dispatchEvent(event);
    await Promise.all(pending);
    return { shown, wakes, attempts };
  } finally {
    delete self.clients.matchAll;
    delete self.indexedDB;
    delete self.navigator.locks;
    delete self.registration.pushManager.getSubscription;
    if (fault?.endsWith("expired")) Date.now = realNow;
    self.indexedDB.open = original;
    IDBObjectStore.prototype.get = get;
    self.crypto.subtle.decrypt = decode;
    delete self.registration.showNotification;
    delete self.navigator.setAppBadge;
  }
}

async function verifyNoticeLabels(page, token, dispatch) {
  const test = "cd".repeat(16);
  // Simulate an Apple Home Screen worker. An awake page can see IndexedDB
  // while the background worker in the same installation cannot.
  const inheritedStandalone = await page.evaluate(async () => {
    const reg = await navigator.serviceWorker.getRegistration();
    const installed = navigator.standalone === true;
    if (!installed) Object.defineProperty(navigator, "standalone", { value: true, configurable: true });
    reg.pushManager.getSubscription = async () => ({
      getKey: () => new Uint8Array(16).fill(13).buffer,
      toJSON: () => ({ endpoint: "https://test.invalid/", keys: { auth: "auth", p256dh: "key" } }),
    });
    return installed;
  });
  const publish = (mode) => page.evaluate(async ({ token, test, mode }) => {
    const { presentation, publishNotice, subscriptionId } = await import("./notification-preview.js");
    const reg = await navigator.serviceWorker.getRegistration();
    const peer = { account: "account", device: "device", name: "Example", remark: "Private\nAlias\u202e" };
    const targets = new Map(mode === "removed" ? [] : [["account/device", peer]]);
    const state = { active: { revision: test, tokens: { "account/device": token }, muted: [] } };
    state.active.subscription = await subscriptionId(await reg.pushManager.getSubscription());
    if (mode === "muted") state.active.muted.push("account");
    if (mode === "pending") state.pending = state.active;
    if (mode !== "legacy") state.showSender = mode !== "hidden";
    if (mode === "name") peer.remark = null;
    if (mode === "disabled") delete state.active;
    const put = Cache.prototype.put;
    if (mode === "evicted") Cache.prototype.put = async () => {
      throw new DOMException("full", "QuotaExceededError");
    };
    try {
      return await publishNotice("test-only-notices", state,
        saved => presentation(saved, targets, mode === "zh"), () => true);
    } finally {
      Cache.prototype.put = put;
    }
  }, { token, test, mode });
  const push = (token, fault) => dispatch({ token, fault });
  async function expect(key, title, body, fault, fallback) {
    const { shown, wakes, attempts } = await push(key, fault);
    assert.deepEqual(wakes, [{ type: "inbox-notice", token: key }]);
    if (["transient", "resuming", "no-subscription"].includes(fault)) assert.equal(attempts, 2);
    if (fallback === "cache") assert.equal(attempts, 0);
    assert.equal(shown.length, 1);
    assert.ok(Number.isSafeInteger(shown[0].data.issuedAt));
    assert.deepEqual(shown[0], {
      title, body, tag: key, data: {
        token: key, issuedAt: shown[0].data.issuedAt,
        ...(fallback ? { fallback } : {}),
      },
    });
  }
  try {
    await publish("legacy");
    await expect(token, "Mesh Talk", "New chat activity");
    await publish("name");
    await expect(token, "Example", "New message");
    await expect(token, "Example", "New message", "empty-value");
    await expect(token, "Example", "New message", "clone-error");
    await expect(token, "Mesh Talk", "New chat activity", "protected-rotated", "unavailable");
    await expect(token, "Mesh Talk", "New chat activity", "protected-expired", "expired");
    await expect("ef".repeat(16), "Mesh Talk", "New chat activity", "clone-error");
    await expect(token, "Example", "New message", "asleep");
    await expect(token, "Example", "New message", "resuming");
    await expect(token, "Mesh Talk", "New chat activity", "no-subscription", "subscription");
    await expect(token, "Example", "New message", "unlocked");
    await expect(token, "Example", "New message", "cold");
    await expect(token, "Example", "New message", "transient");
    const cacheName = new URL(".notice-labels", page.url()).href;
    const legacySalt = () => page.evaluate(async name => {
      const { borrowDatabase, releaseDatabase } = await import("./device.js");
      const { committed } = await import("./message-storage.js");
      const bytes = await (await caches.match(name, { cacheName: name })).arrayBuffer();
      const db = await borrowDatabase();
      try {
        const tx = db.transaction("identity", "readwrite");
        tx.objectStore("identity").put(new Uint8Array(bytes, 0, 32), "notice-presentation-v1/salt");
        await committed(tx);
      } finally {
        releaseDatabase(db);
      }
    }, cacheName);
    await legacySalt();
    await expect(token, "Example", "New message", "empty-value");
    const prior = await page.evaluateHandle(name => caches.match(name, { cacheName: name }), cacheName);
    await publish("remark");
    await expect(token, "Private Alias", "New message");
    await expect(token, "Private Alias", "New message", "empty-value");
    // An older, otherwise authentic projection for the same subscription
    // cannot override a newer remark or restore a retracted name.
    await page.evaluate(async ([name, old]) => (await caches.open(name)).put(name, old.clone()), [cacheName, prior]);
    await expect(token, "Private Alias", "New message", "empty-value");
    await publish("remark");
    await legacySalt();
    await page.evaluate(async ([name, old]) => (await caches.open(name)).put(name, old), [cacheName, prior]);
    await prior.dispose();
    await expect(token, "Mesh Talk", "New chat activity", "empty-value", "unavailable");
    assert.equal(await publish("evicted"), "limited");
    await expect(token, "Private Alias", "New message", "clone-error");
    await expect(token, "Mesh Talk", "New chat activity", "asleep", "cache");
    await publish("remark");
    await expect(token, "Private Alias", "New message", "asleep");
    await expect(token, "Mesh Talk", "New chat activity", "rotated", "unavailable");
    await expect(token, "Mesh Talk", "New chat activity", "expired", "expired");
    const bytes = await page.evaluate(async name =>
      (await caches.match(name, { cacheName: name }))?.text(), cacheName);
    assert.ok(bytes && bytes.length < 33000);
    for (const secret of [token, test, "Private", "account", "test.invalid"])
      assert.ok(!bytes.includes(secret));
    await expect(test, "Mesh Talk", "Test notification received");
    await expect("ef".repeat(16), "Mesh Talk", "New chat activity");
    await expect(token, "Mesh Talk", "New chat activity", "damaged", "unavailable");
    await expect(token, "Mesh Talk", "New chat activity", "blocked", "timeout");
    await publish("zh");
    await expect(token, "Private Alias", "有一条新消息");
    await expect(test, "Mesh Talk", "通知测试成功");
    await page.evaluate(async () => {
      const { borrowDatabase, releaseDatabase } = await import("./device.js");
      const { committed, noticeSlot } = await import("./message-storage.js");
      const db = await borrowDatabase();
      try {
        const tx = db.transaction("identity", "readwrite");
        tx.objectStore("identity").delete(noticeSlot);
        await committed(tx);
      } finally {
        releaseDatabase(db);
      }
    });
    await expect(token, "Mesh Talk", "New chat activity", "empty-value", "record");
    await expect(token, "Mesh Talk", "New chat activity", "clone-error", "record");
    for (const mode of ["removed", "hidden", "pending", "muted", "disabled"]) {
      await publish("remark");
      await publish(mode);
      const removed = mode === "disabled" || mode === "pending";
      await expect(token, "Mesh Talk", "New chat activity", undefined, removed ? "record" : undefined);
      await expect(token, "Mesh Talk", "New chat activity", "empty-value", "record");
      await expect(token, "Mesh Talk", "New chat activity", "clone-error", "record");
      await expect(token, "Mesh Talk", "New chat activity", "asleep", "cache");
      assert.equal(await page.evaluate(name => caches.has(name), cacheName), false);
    }
    await publish("remark");
    await page.evaluate(async () => {
      const { localPreference } = await import("./message-storage.js");
      await localPreference("directory/notice-test", { denied: true });
    });
    await expect(token, "Mesh Talk", "New chat activity", "empty-value", "record");
    await expect(token, "Mesh Talk", "New chat activity", "asleep", "cache");
    assert.equal(await page.evaluate(name => caches.has(name), cacheName), false);
  } finally {
    await publish("disabled");
    await page.evaluate(async (installed) => {
      if (!installed) delete navigator.standalone;
      delete (await navigator.serviceWorker.getRegistration()).pushManager.getSubscription;
    }, inheritedStandalone);
  }
}

// WebKit's system effect is outside the document. Check the solid edge,
// space below the OS inset and actual hit targets independently of screenshots.
async function checkTopEdge(page, installed, inset) {
  const result = await page.evaluate(async ({ installed, inset }) => {
    const root = document.documentElement;
    const previous = root.style.getPropertyValue("--inset-top");
    try {
      root.style.setProperty("--inset-top", inset + "px");
      const main = document.querySelector("main");
      await Promise.all(main.querySelector("header").getAnimations().map(a => a.finished));
      const top = main.getBoundingClientRect().top;
      const header = main.querySelector("#lookup:not([hidden])") ?? main.querySelector("header");
      const edge = document.querySelector("#status-edge");
      const box = edge?.getBoundingClientRect();
      if (!installed) {
        return !box?.height && header.getBoundingClientRect().top === top + inset;
      }
      const start = top + inset + 24;
      for (const node of main.querySelectorAll(
        "header, #list-bar, #title, #list-title, #return, #new-chat, #settings, #find, #audio-call, #query, #end-find",
      )) {
        if (!node.getClientRects().length) continue;
        const rect = node.getBoundingClientRect();
        if (rect.top < start - 0.5) return [node.id || node.tagName, rect.top, start];
        if (node.matches("button,input") && !node.disabled &&
            !node.contains(document.elementFromPoint(rect.x + rect.width / 2, rect.y + rect.height / 2)))
          return ["covered", node.id];
      }
      if (!box || box.top || box.left || box.width !== innerWidth ||
          box.bottom !== start || header.getBoundingClientRect().top !== start)
        return "missing or doubled inset";
      const style = getComputedStyle(edge);
      return style.position === "fixed" && style.pointerEvents === "none" &&
        style.backgroundColor.startsWith("rgb(") &&
        (style.backdropFilter || style.webkitBackdropFilter || "none") === "none";
    } finally {
      root.style.setProperty("--inset-top", previous);
    }
  }, { installed, inset });
  assert.equal(result, true, "Top edge clearance and actionability: " + JSON.stringify(result));
}

// Exercise the installed shell and its real local resolver. Only the two
// synthetic contacts and the delivery of the OS click are supplied here.
export async function verifyTablet(page, home, worker) {
  const token = "08".repeat(16);
  const resize = async (width, height) => {
    await page.setViewportSize({ width, height });
    await page.waitForFunction((width) =>
      document.querySelector("main").classList.contains("split") === (width >= 900) &&
      Math.abs(document.querySelector("main").clientHeight - visualViewport.height) < 2, width);
  };
  await page.evaluate(async token => {
    const { loadDevice, saveBinding } = await import("./device.js");
    const { localPreference } = await import("./message-storage.js");
    const { hex, fingerprint } = await import("./wire.js");
    const device = await loadDevice();
    const raw = async key => [...new Uint8Array(await crypto.subtle.exportKey("raw", key))];
    const signing = async () => raw((await crypto.subtle.generateKey("Ed25519", true, ["sign", "verify"])).publicKey);
    const identity = async () => ({
      ed25519_pub: await signing(),
      x25519_pub: await raw((await crypto.subtle.generateKey("X25519", true, ["deriveBits"])).publicKey),
    });
    const certificate = {
      device_ed25519_pub: await raw(device.signing.publicKey),
      device_x25519_pub: await raw(device.exchange.publicKey),
      account_ed25519_pub: await signing(),
      signature: [...crypto.getRandomValues(new Uint8Array(64))],
    };
    await saveBinding({ gateway: "https://computer.invalid", source: await identity(), certificate });
    const contacts = [];
    for (const name of ["River", "Valley"]) {
      const keys = await identity();
      contacts.push({
        name, account: hex(await signing()), public: keys,
        device: await fingerprint("mesh-talk-id-v1", new Uint8Array(keys.ed25519_pub)),
      });
    }
    await localPreference("directory/" + hex(certificate.signature), { revision: 1, contacts });
    const { notificationTarget } = await import("./notifications.js");
    const legacy = "07".repeat(16);
    await localPreference("push-target/" + legacy, contacts[0]);
    if ((await notificationTarget({ certificate }, legacy, contacts))?.device !== contacts[0].device ||
        await notificationTarget({ certificate }, legacy, [{ ...contacts[0], device: contacts[1].device }]))
      throw Error("Legacy notification must resolve only the current device");
    const key = hex(certificate.device_ed25519_pub) + "/" + hex(certificate.account_ed25519_pub);
    await localPreference("device-notices/" + key, {
      active: {
        provider: "local", revision: "09".repeat(16), muted: [],
        tokens: { [contacts[0].account + "/" + contacts[0].device]: token },
      },
    });
    // A previous app version could commit the desktop projection and
    // mailbox delivery for one ID. Another send can share the text and time.
    const { openDatabase } = await import("./device.js");
    const { checkpoint, committed, storageKey } = await import("./message-storage.js");
    const { startRatchet } = await import("./ratchet.js");
    const peer = contacts[0];
    const scope = await fingerprint("mesh-talk-account-v1",
      new Uint8Array(certificate.account_ed25519_pub)) + "/" + peer.device;
    const state = await startRatchet(device.exchange, new Uint8Array(peer.public.x25519_pub), true);
    const shared = { clock: Date.now(), text: "See you there" };
    const native = { ...shared, native: "12".repeat(32), own: false, delivered: false };
    const local = { ...shared, id: native.native, receivedAt: shared.clock + 1 };
    const db = await openDatabase();
    try {
      const saved = await checkpoint(await storageKey(db), scope, state, null, {
        sequence: 1, messages: [native, local, { ...native, native: "13".repeat(32) }],
      });
      const tx = db.transaction("sessions", "readwrite");
      const done = committed(tx);
      tx.objectStore("sessions").put(saved, scope);
      await done;
    } finally {
      db.close();
    }
  }, token);
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "onLine", { configurable: true, value: false });
    window.probes = 0;
    const fetch = window.fetch;
    window.fetch = (input, init) => {
      const url = new URL(input.url ?? input, location.href);
      if (url.hostname !== "computer.invalid") return fetch(input, init);
      if (url.pathname === "/v1/challenge") window.probes++;
      return Promise.reject(new TypeError("Offline"));
    };
  });
  await page.reload();
  await page.locator("#new-chat").waitFor();
  // WebKit can retain the last software keyboard frame after a tab switch
  // or suspension. No matching visualViewport resize is guaranteed.
  for (const [width, height] of [[390, 844], [1180, 788]]) {
    await resize(width, height);
    const geometry = await page.evaluate(async () => {
      const view = visualViewport;
      const frame = () => new Promise(requestAnimationFrame);
      const rect = selector => document.querySelector(selector).getBoundingClientRect();
      const search = document.querySelector("#chat-search");
      const root = document.documentElement.style;
      const previous = root.getPropertyValue("--inset-top");
      try {
        root.setProperty("--inset-top", innerWidth < 900 ? "59px" : "24px");
        search.focus();
        Object.defineProperties(view, {
          height: { configurable: true, value: innerHeight - 325 },
          offsetTop: { configurable: true, value: 14 },
        });
        view.dispatchEvent(new Event("resize"));
        await frame();
        const panned = rect("main").top === 14 && rect("main").height === view.height;
        document.querySelector("#prefs-tab").click();
        search.blur();
        await frame();
        const afterBlur = rect("main").bottom;
        document.dispatchEvent(new Event("visibilitychange"));
        view.dispatchEvent(new Event("resize"));
        await frame();
        const dock = rect("#dock");
        const action = document.querySelector('#preferences [data-detail="device-settings"]');
        const first = action.getBoundingClientRect();
        return {
          panned, afterBlur, top: rect("main").top, bottom: rect("main").bottom,
          dock: innerHeight - dock.bottom < 65,
          first: first.top >= rect("#preferences").top &&
            action.contains(document.elementFromPoint(first.left + 24, first.top + 20)),
        };
      } finally {
        delete view.height;
        delete view.offsetTop;
        root.setProperty("--inset-top", previous);
        document.querySelector("#destinations button").click();
        view.dispatchEvent(new Event("resize"));
        await frame();
      }
    });
    assert.deepEqual(geometry, {
      panned: true, afterBlur: height, top: 0, bottom: height, dock: true, first: true,
    }, "Leaving search must release stale keyboard geometry on " + width);
  }
  await resize(1180, 788);
  await checkTopEdge(page, true, 0);
  await page.locator("#start-chat").click();
  await page.locator("#contacts button").filter({ hasText: "Valley" }).click();
  const field = page.locator("#message-text");
  await field.fill("Valley's unsent text");
  await page.locator("#contacts [aria-current]").filter({ hasText: "Valley" }).waitFor();
  const checkChat = async (name, draft) => {
    await page.waitForFunction(([name, draft]) =>
      document.querySelector("#title").textContent === name &&
      document.querySelector("#message-text").value === draft &&
      !document.querySelector("#chat").inert &&
      !!document.querySelector("#compose").offsetWidth && !location.hash,
    [name, draft]);
  };
  const fromURL = code => page.evaluate(code => { location.hash = "alert=" + code; }, code);
  const tap = async (rejectFocus) => {
    if (!worker) return fromURL(token);
    await worker.evaluate(async ({ token, rejectFocus }) => {
      const click = new ExtendableEvent("notificationclick");
      Object.defineProperty(click, "notification", { value: { data: {token}, close() {} } });
      const pending = [];
      click.waitUntil = task => pending.push(task);
      // Synthetic clicks have no user activation. Stub only the OS focus,
      // then deliver the real worker message to the existing client.
      const focus = WindowClient.prototype.focus;
      let suspended;
      WindowClient.prototype.focus = async function () {
        if (!rejectFocus) return this;
        suspended = this;
        throw Error("Suspended");
      };
      self.clients.openWindow = async (url) => {
        if (suspended && url === self.registration.scope + "#alert=" + token) return suspended;
        throw Error("Unexpected new window");
      };
      try {
        self.dispatchEvent(click);
        await Promise.all(pending);
      } finally {
        WindowClient.prototype.focus = focus;
        delete self.clients.openWindow;
      }
    }, { token, rejectFocus });
  };
  await tap(false);
  await checkChat("River", "");
  await checkTopEdge(page, true, 24);
  const history = await page.locator("#reply-list li > button").evaluateAll(buttons =>
    buttons.map(button => ({
      id: button.parentElement.dataset.message,
      received: !!JSON.parse(button.dataset.times).receivedAt,
    })),
  );
  assert.deepEqual(history, [
    { id: "12".repeat(32), received: true },
    { id: "13".repeat(32), received: false },
  ]);
  const panes = await page.evaluate(() => {
    const list = document.querySelector("#choose").getBoundingClientRect();
    const chat = document.querySelector("#chat").getBoundingClientRect();
    const dock = document.querySelector("#dock").getBoundingClientRect();
    return list.width >= 320 && list.right <= chat.left && dock.right <= chat.left && chat.width >= 600;
  });
  assert.ok(panes, "The active editor and dock need separate panes");
  await page.locator("#contacts button").filter({ hasText: "Valley" }).click();
  await checkChat("Valley", "Valley's unsent text");
  await resize(507, 788);
  assert.ok(await page.locator("#choose").isHidden());
  await checkChat("Valley", "Valley's unsent text");
  await checkTopEdge(page, true, 59);
  await resize(390, 844);
  await checkTopEdge(page, true, 0);
  await page.locator("#find").click();
  await page.locator("#query").waitFor();
  await checkTopEdge(page, true, 59);
  // Hiding the keyboard should restore both the title and its solid backdrop.
  const pan = (active) => page.evaluate(async active => {
    const view = visualViewport;
    if (active) {
      Object.defineProperties(view, {
        offsetTop: { configurable: true, value: 64 },
        height: { configurable: true, value: 340 },
      });
    } else {
      delete view.offsetTop;
      delete view.height;
    }
    view.dispatchEvent(new Event("resize"));
    await new Promise(requestAnimationFrame);
    if (document.querySelector("main").getBoundingClientRect().top !== view.offsetTop)
      throw Error("Search lost the panned viewport");
  }, active);
  await pan(true);
  try {
    await checkTopEdge(page, true, 59);
  } finally {
    await pan(false);
  }
  await checkTopEdge(page, true, 59);
  await page.locator("#end-find").click();
  await resize(844, 390);
  await checkTopEdge(page, true, 0);
  await resize(1180, 788);
  await checkChat("Valley", "Valley's unsent text");
  await page.locator("#return").click();
  await page.locator("#chat-placeholder").waitFor();
  await fromURL("09".repeat(16));
  await page.waitForFunction(() => !location.hash && !document.querySelector("#contacts").inert);
  assert.ok(await field.isHidden(), "Self-tests must not open a contact");
  if (worker) {
    await tap(true);
    await checkChat("River", "");
    await page.locator("#return").click();
    await page.locator("#chat-placeholder").waitFor();
  }
  await fromURL(token);
  await checkChat("River", "");
  for (let i = 0; i < 3; i++) {
    await page.locator("#return").click();
    await page.locator("#reload-contacts:enabled").waitFor({state:"attached"});
    await page.locator("#recent").click();
    await checkChat("River", "");
  }
  assert.equal(await page.evaluate(() => window.probes), 0);
  // A saved send can outlive the old chat across a network change.
  // Hold the submission lock while switching to an existing local draft.
  await field.fill("River's pending send");
  await page.locator("#send").click();
  await page.locator("#deliver:visible").waitFor();
  await page.evaluate(() => new Promise((resolve, reject) => {
    navigator.locks.request("mesh-talk-pwa/submission", () =>
      new Promise(release => {
        window.releaseQueue = release;
        Object.defineProperty(navigator, "onLine", { configurable: true, value: true });
        dispatchEvent(new Event("online"));
        resolve();
      })).catch(reject);
  }));
  try {
    await page.locator("#send[aria-busy]").waitFor();
    await page.locator("#prefs-tab").click();
    for (const detail of ["device-settings", "notifications", "app-updates", "desktop-download", "public-link", "nodes"]) {
      await page.locator('[data-detail="' + detail + '"]').click();
      await page.locator("#details[open]").waitFor({ timeout: 2000 });
      const section = detail === "nodes" ? "connections" : detail;
      assert.ok(await page.locator("#" + section).isVisible());
      if (detail === "desktop-download")
        assert.ok(await page.locator("#desktop-return").isHidden());
      assert.ok(await page.locator("#relink").isDisabled());
      assert.ok(await page.locator("#deposit").isDisabled());
      await page.locator("#close").click();
      await page.waitForFunction(() => history.state?.view === "chat");
    }
    await page.locator("#settings").click();
    await page.locator("#chat-info").waitFor();
    await page.locator("#close").click();
    await page.waitForFunction(() => history.state?.view === "chat");
    assert.ok(await page.locator("#send[aria-busy]").isVisible());
    await page.locator("#reply-list li.own").filter({ hasText: "River's pending send" }).waitFor();
    console.log("Passed all six settings pages and chat details during a held reconnect submission.");
    await page.locator("#people-tab").click();
    await page.locator("#contacts button").filter({ hasText: "Valley" }).click();
    await checkChat("Valley", "Valley's unsent text");
    assert.ok(await page.locator("#send").isEnabled());
  } finally {
    await page.evaluate(async () => {
      Object.defineProperty(navigator, "onLine", { configurable: true, value: false });
      dispatchEvent(new Event("offline"));
      window.releaseQueue();
      await navigator.locks.request("mesh-talk-pwa/submission", () => {});
    });
  }
  await checkChat("Valley", "Valley's unsent text");
  assert.ok(await page.locator("#deliver").isHidden());
  assert.equal(await page.locator("#send-status").textContent(), "");
  await page.goto("about:blank");
  await page.goto(home + "#alert=" + token);
  await checkChat("River", "");
  console.log("Passed tablet layout, notification targets, isolated drafts and offline returns.");
}

// Simulate an installed WebKit scene that resumes but never fires a click.
// No OS notification, synthetic service worker message or hash navigation.
export async function verifyNoticeResume(page, home) {
  await page.locator("#return").click();
  await page.locator("#chat-placeholder").waitFor();
  await page.locator("#chats-tab").click();
  await page.evaluate(home => {
    Object.defineProperty(window, "Notification", {
      value: { permission: "granted" }, configurable: true,
    });
    navigator.serviceWorker.getRegistration = async () => ({
      scope: home, getNotifications: async () => window.shown,
    });
    window.wake = async (codes, stale, stored) => {
      const name = home + ".notice-wake";
      Object.defineProperty(document, "hidden", { value: true, configurable: true });
      document.dispatchEvent(new Event("visibilitychange"));
      await new Promise(requestAnimationFrame);
      const issuedAt = Date.now() - (stale ? 181000 : 0);
      const hints = codes.map(code => ({ token: code.repeat(16), issuedAt }));
      window.shown = stored ? [] : hints.map(data => ({ tag: data.token, data }));
      const cache = await caches.open(name);
      if (stored) await cache.put(name, Response.json({ hints }));
      delete document.hidden;
      window.resumed = Date.now();
      document.dispatchEvent(new Event("visibilitychange"));
    };
  }, home);
  const resume = async (codes, stale = false, stored = false) => {
    await page.evaluate(args => window.wake(...args), [codes, stale, stored]);
    await page.waitForFunction(async name =>
      (await (await caches.match(name))?.json())?.seen >= window.resumed &&
      !document.querySelector("#contacts").inert, home + ".notice-wake");
  };
  const list = page.locator("#chat-placeholder");
  await resume(["08", "07"]);
  assert.ok(await list.isVisible(), "Ambiguous alerts must leave the list alone");
  await resume(["09"]);
  assert.ok(await list.isVisible(), "A self-test is not a conversation");
  await resume(["08"], true, true);
  assert.ok(await list.isVisible(), "Old notifications must not reopen a chat");
  for (const stored of [true, false]) {
    await resume(["08"], false, stored);
    await page.locator("#compose").waitFor();
    assert.equal(await page.locator("#title").textContent(), "River");
    if (stored) {
      await page.locator("#message-text").fill("Keep this edit");
      await resume(["07"]);
      assert.equal(await page.locator("#message-text").inputValue(), "Keep this edit");
      await page.locator("#message-text").fill("");
      await page.locator("#return").click();
      await list.waitFor();
    }
  }
  console.log("Passed missing click recovery with one, multiple, stale and self-test notifications.");
}

// Last test in this disposable profile. Use synthetic credentials to exercise
// the app lock lifecycle without a platform prompt or a physical authenticator.
async function verifyTapAtLockExpiry(page) {
  await page.addInitScript(() => {
    class FixtureCredential {
      rawId = new Uint8Array(32).buffer;
      getClientExtensionResults() {
        return { prf: { enabled: true, results: { first: new Uint8Array(32).fill(2) } } };
      }
    }
    Object.defineProperty(window, "PublicKeyCredential", { value: FixtureCredential });
    Object.defineProperty(navigator, "credentials", {
      value: {
        create: async () => new FixtureCredential(),
        get: async () => new FixtureCredential(),
      },
    });
  });
  const list = async () => {
    await page.locator("#return").click();
    await page.locator("#chat-placeholder").waitFor();
  };
  const tap = async () => {
    await page.evaluate(() => { location.hash = "alert=" + "08".repeat(16); });
    await page.waitForFunction(() => !location.hash);
  };
  const gate = page.locator("#privacy-gate[data-unlock][open]");
  const verify = async () => {
    await gate.waitFor();
    assert.ok(await page.locator("#compose").isHidden());
    await gate.locator("#privacy-action").click();
    await page.waitForFunction(() =>
      document.querySelector("main").dataset.view === "chat" &&
      document.querySelector("#title").textContent === "River" && !location.hash);
  };
  await list();
  await page.locator("#prefs-tab").click();
  await page.locator("#app-lock").click();
  await page.locator("#privacy-action").filter({ hasText: "Turn on" }).click();
  await gate.waitFor();
  await tap();
  await verify();
  await list();
  // Suppress the background timer by advancing only the page clock.
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", { value: true, configurable: true });
    document.dispatchEvent(new Event("visibilitychange"));
    const later = Date.now() + 62000;
    Date.now = () => later;
  });
  await tap();
  await page.evaluate(() => {
    delete document.hidden;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await verify();
  console.log("Passed notification during unlock and expired background session.");
}
