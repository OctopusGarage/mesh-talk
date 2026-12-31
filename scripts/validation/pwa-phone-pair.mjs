// Isolated, pre-paired profiles. Enrollment itself runs in the parent fixture.
// No desktop endpoint exists during this independent phone-to-phone exchange.
import assert from "node:assert/strict";

// Await the result itself. Playwright can treat a Promise from a page
// predicate as truthy before the IndexedDB or gateway read has settled.
export async function waitForCommit(read, description, polling = 100, timeout = 20000) {
  const deadline = Date.now() + timeout;
  while (!(await read())) {
    assert.ok(Date.now() < deadline, description);
    await new Promise((resolve) => setTimeout(resolve, polling));
  }
}

export async function phoneProfiles(browser, origin) {
  const pages = await Promise.all(
    [0, 1].map(async () => {
      const page = await browser.newPage({
        ignoreHTTPSErrors: true,
        viewport: { width: 390, height: 844 },
        locale: "en-US",
      });
      page.setDefaultTimeout(20000);
      await page.goto(origin + "/mesh-talk/pwa/device.js");
      const ids = await page.evaluate(async () => {
        const { deviceId, loadDevice, openDatabase } = await import("./device.js");
        const { result } = await import("./message-storage.js");
        const pair = await Promise.all([loadDevice(), loadDevice()]);
        const db = await openDatabase();
        try {
          for (const name of ["identity", "sessions", "outbox", "sentHistory"]) {
            if (!db.objectStoreNames.contains(name)) throw Error("Missing " + name);
          }
          const { exchange } = await result(
            db.transaction("identity").objectStore("identity").get("local"),
          );
          if (exchange.wrappingKey.extractable !== false || "privateKey" in exchange)
            throw Error("Expected wrapped device storage");
        } finally {
          db.close();
        }
        return Promise.all([...pair, await loadDevice()].map(deviceId));
      });
      assert.equal(new Set(ids).size, 1, "A fresh profile must commit one device");
      await page.goto(origin + "/mesh-talk/pwa/");
      await page.locator("#pair button:enabled").waitFor({ state: "attached" });
      return page;
    }),
  );
  const contacts = await Promise.all(
    pages.map((page) =>
      page.evaluate(async () => {
        const { loadDevice, saveBinding } = await import("./device.js");
        const { phoneAnnouncement, verifyRecipient } =
          await import("./recipient.js");
        const { join, text } = await import("./envelope.js");
        const device = await loadDevice();
        const account = await crypto.subtle.generateKey("Ed25519", false, [
          "sign",
          "verify",
        ]);
        const raw = async (pair) =>
          new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
        const root = await raw(account),
          pub = await raw(device.signing);
        const signature = await crypto.subtle.sign(
          "Ed25519",
          account.privateKey,
          join(text("mesh-talk-device-cert-v1"), root, pub),
        );
        const certificate = {
          account_ed25519_pub: [...root],
          device_ed25519_pub: [...pub],
          signature: [...new Uint8Array(signature)],
        };
        const gatewayKey = await crypto.subtle.generateKey("X25519", false, [
          "deriveBits",
        ]);
        await saveBinding({
          gateway: "https://offline.invalid",
          source: {
            ed25519_pub: [...root],
            x25519_pub: [...(await raw(gatewayKey))],
          },
          certificate,
        });
        const announce = await phoneAnnouncement(device, certificate, 443);
        return verifyRecipient(announce, announce.user_id);
      }),
    ),
  );
  const grants = await Promise.all(
    pages.map((page, i) =>
      page.evaluate(
        async (peer) => {
          const { loadDevice, savedBinding } = await import("./device.js");
          const { federatedMailbox } = await import("./mailbox.js");
          const { localPreference } = await import("./outbox.js");
          const { hex } = await import("./wire.js");
          const { certificate } = await savedBinding();
          const box = await federatedMailbox(await loadDevice(), peer);
          await localPreference("last-recipient", peer);
          return {
            account: hex(certificate.account_ed25519_pub),
            device: hex(certificate.device_ed25519_pub),
            certificate: hex(certificate.signature),
            mailbox: hex(box.id),
            role: "device",
          };
        },
        contacts[1 - i],
      ),
    ),
  );
  assert.equal(grants[0].mailbox, grants[1].mailbox);
  return {
    grants,
    async crossed(office) {
      const low = contacts[0].device < contacts[1].device ? 0 : 1;
      const high = 1 - low;
      const step = (i, text) =>
        pages[i].evaluate(
          async ({ office, peer, text }) => {
            const { queueText, deliverPending, replies } =
              await import("./outbox.js");
            if (text) {
              await queueText(peer, text, office);
              await deliverPending(office, peer);
              return;
            }
            return replies(peer, true, office);
          },
          { office, peer: contacts[1 - i], text },
        );
      // Neither sender has read the other chain. The higher device must
      // re-seal both pending texts before the lower device receives them.
      await step(high, "first from higher");
      await step(high, "second from higher");
      await step(low, "first from lower");
      // Lose the first replacement deposit after the receipt. The durable
      // checkpoint must survive reload without a second ratchet transition.
      await pages[high].evaluate(() => {
        const request = window.fetch;
        let deposits = 0;
        window.fetch = async (url, options) => {
          if (
            new URL(url, location.href).pathname === "/v1/deposit" &&
            ++deposits === 2
          )
            throw new TypeError("offline");
          return request(url, options);
        };
      });
      await assert.rejects(step(high), /Cannot verify HTTPS/);
      await pages[high].evaluate(async () => {
        const { openDatabase } = await import("./device.js");
        const { result } = await import("./message-storage.js");
        const db = await openDatabase();
        try {
          const cursor = await result(
            db.transaction("sessions").objectStore("sessions").openCursor(),
          );
          const key = cursor?.value.local;
          if (key?.wrappingKey?.extractable !== false || "privateKey" in key)
            throw Error("Expected a wrapped session checkpoint");
        } finally {
          db.close();
        }
      });
      await pages[high].reload();
      await step(high);
      await step(low);
      await step(high);
      await step(low, "after recovery");
      // The list can commit the last item and lose connectivity before its
      // receipt leaves the phone. Reconnect with the very same mailbox head.
      const receiver = pages[high];
      const scope = { office, peer: contacts[low] };
      // First project the sender's actual logical ID as a paired desktop
      // would. The later verified envelope must still commit its receipt.
      const projection = await pages[low].evaluate(async peer => {
        const { replies } = await import("./outbox.js");
        const row = (await replies(peer, false)).find(m => m.text === "after recovery");
        return { native: row.id, clock: row.clock, text: row.text, own: false, delivered: false };
      }, contacts[high]);
      assert.match(projection.native, /^[a-f0-9]{64}$/);
      await receiver.evaluate(async ({ peer, projection }) => {
        const { openDatabase, savedBinding } = await import("./device.js");
        const { checkpoint, committed, restore, result, storageKey } = await import("./message-storage.js");
        const { fingerprint } = await import("./wire.js");
        const { certificate } = await savedBinding();
        const name = await fingerprint("mesh-talk-account-v1",
          new Uint8Array(certificate.account_ed25519_pub)) + "/" + peer.device;
        const db = await openDatabase();
        try {
          const key = await storageKey(db);
          const saved = await result(db.transaction("sessions").objectStore("sessions").get(name));
          const { state, next, inbox } = await restore(key, name, saved);
          inbox.messages.push(projection);
          const updated = await checkpoint(key, name, state, next, inbox);
          const tx = db.transaction("sessions", "readwrite");
          const done = committed(tx);
          tx.objectStore("sessions").put(updated, name);
          await done;
        } finally {
          db.close();
        }
      }, { peer: contacts[low], projection });
      const tail = await receiver.evaluate(async ({ peer, office }) => {
        const { replies, hasOfficeWork } = await import("./outbox.js");
        const send = window.fetch;
        let head, blocked = 0;
        window.fetch = async (url, init) => {
          const path = new URL(url, location.href).pathname;
          if (path === "/v1/deposit") {
            blocked++;
            throw new TypeError("offline");
          }
          const response = await send(url, init);
          if (path === "/v1/read")
            head = (await response.clone().json()).items.at(-1)?.cursor;
          return response;
        };
        try {
          await replies(peer, true, office, false, false, undefined, undefined, true);
        } catch (error) {
          if (!blocked || !/Cannot verify HTTPS/.test(error.message)) throw error;
        } finally {
          window.fetch = send;
        }
        if (!head || !blocked || blocked > 2 || !(await hasOfficeWork(peer, office)))
          throw Error("Missing pending receipt at the committed head");
        return head;
      }, scope);
      await receiver.reload();
      const recovery = await receiver.evaluate(async ({ peer, office, tail }) => {
        const { replies, hasOfficeWork } = await import("./outbox.js");
        const send = window.fetch;
        const requests = [], receipts = [];
        let denied = true, attempts = 0;
        window.fetch = async (url, init) => {
          const path = new URL(url, location.href).pathname;
          requests.push(path);
          if (path === "/v1/deposit" && denied) {
            attempts++;
            return new Response("{}", { status: 403 });
          }
          const response = await send(url, init);
          if (path === "/v1/deposit" && response.ok) {
            receipts.push(JSON.parse(init.body).event);
            if (receipts.length === 1) throw new TypeError("response lost");
          }
          return response;
        };
        try {
          const resume = () =>
            replies(peer, true, office, false, false, undefined, undefined, true, tail);
          try {
            await resume();
            throw Error("A denial cannot establish custody");
          } catch (error) {
            if (error.status !== 403) throw error;
          }
          if (attempts !== 1 || !(await hasOfficeWork(peer, office)))
            throw Error("A denial must retain the receipt without immediate retry");
          denied = false;
          const rows = await resume();
          const count = requests.length;
          const duplicate = await resume();
          if (count !== requests.length || duplicate.length)
            throw Error("Duplicate hint repeated mailbox work");
          return {
            pending: await hasOfficeWork(peer, office),
            reads: requests.filter(path => path === "/v1/read").length,
            reused: receipts.length === 2 && receipts[0] === receipts[1],
            rows,
          };
        } finally {
          window.fetch = send;
        }
      }, { ...scope, tail });
      assert.equal(recovery.pending, false, "Same-head reconnect must flush the receipt");
      assert.equal(recovery.reads, 0);
      assert.ok(recovery.reused, "Lost custody response must reuse the receipt envelope");
      const received = recovery.rows;
      const copies = received.filter(m => m.id === projection.native);
      assert.equal(copies.length, 1);
      assert.ok(copies[0].receivedAt, "Keep the verified delivery time after reload");
      assert.equal(
        received.filter((m) => m.text === "after recovery").length,
        1,
      );
      assert.equal(
        received.filter((m) => m.text === "first from lower").length,
        1,
      );
      assert.equal(received.filter((m) => m.own).length, 2);
      assert.ok(
        received.filter((m) => m.own).every((m) => m.state === "delivered"),
      );
      const sent = await step(low);
      assert.equal(sent.find(m => m.text === "after recovery")?.state, "delivered");
      // The lower device authored its text before collecting two older
      // messages. Both timelines must agree despite different arrival order.
      const timeline = [
        "first from higher",
        "second from higher",
        "first from lower",
        "after recovery",
      ];
      for (const rows of [sent, received])
        assert.deepEqual(
          rows.map((m) => m.text),
          timeline,
        );
      await pages[low].reload();
      const restored = await pages[low].evaluate(async (peer) => {
        const { replies } = await import("./outbox.js");
        return replies(peer, false);
      }, contacts[high]);
      assert.deepEqual(
        restored.map((m) => m.text),
        timeline,
      );
      assert.equal(
        sent.filter((m) => m.text === "first from higher").length,
        1,
      );
      assert.equal(
        sent.filter((m) => m.text === "second from higher").length,
        1,
      );
      assert.equal(sent.filter((m) => m.own).length, 2);
      assert.ok(
        sent.filter((m) => m.own).every((m) => m.state === "delivered"),
      );
      // Evict the confirmed rows from the 32-message window while the
      // paired computer remains offline. The durable copy must survive.
      await pages[low].evaluate(
        async ({ peer, office }) => {
          const { queueText, replies } = await import("./outbox.js");
          for (let i = 0; i < 33; i++)
            await queueText(peer, "eviction " + i, office);
          const visible = await replies(peer, false);
          if (
            visible.length !== 32 ||
            visible.some((m) => !m.text.startsWith("eviction "))
          )
            throw Error("History window not evicted");
        },
        { peer: contacts[high], office },
      );
      await pages[low].reload();
      const archived = await pages[low].evaluate(async (peer) => {
        const { replies, olderMessages } = await import("./outbox.js");
        const rows = await replies(peer, false);
        return (await olderMessages(rows.archive)).map((row) => row.text);
      }, contacts[high]);
      assert.deepEqual(archived, [...timeline, "eviction 0"]);
      const pending = await pages[low].evaluate(async () => {
        const { openDatabase } = await import("./device.js");
        const db = await openDatabase();
        try {
          const rows = await new Promise((resolve, reject) => {
            const request = db
              .transaction("sentHistory")
              .objectStore("sentHistory")
              .getAll();
            request.onsuccess = () => resolve(request.result);
            request.onerror = () => reject(request.error);
          });
          return rows.map(
            (row) => row.encrypted instanceof ArrayBuffer && !("text" in row),
          );
        } finally {
          db.close();
        }
      });
      assert.deepEqual(pending, [true, true]);
      const reader = pages[low];
      await reader.addInitScript(() =>
        Object.defineProperty(navigator, "onLine", { get: () => false }),
      );
      await reader.evaluate(() => history.replaceState({ view: "chat" }, ""));
      await reader.reload();
      await reader.locator("#read-older").click();
      await reader.locator("#older-list li").first().waitFor();
      await reader.locator("#archive-term").fill("HIGHER");
      await reader.locator("#archive-term").press("Enter");
      await reader.waitForFunction(
        () => document.querySelectorAll("#older-list li").length === 2,
      );
      assert.ok(
        (await reader.locator("#older-list li").allTextContents()).every(
          (row) => row.includes("higher"),
        ),
      );
      await reader.locator("#archive-term").fill("");
      await reader.waitForFunction(
        () => document.querySelectorAll("#older-list li").length === 5,
      );
      await reader.locator("#close-older").click();
      await reader.locator("#older-history").waitFor({ state: "hidden" });
      console.log(
        "Passed offline archive search, clear and close after restart.",
      );
      console.log(
        "Passed encrypted sent history retention after eviction and restart.",
      );
      console.log(
        "Passed simultaneous first sends, recovery after reload and verified receipts.",
      );
    },
    async exchange(office) {
      // No preselected route, device grant or conversation approval.
      // These are the same pinned suggestions a paired desktop would save.
      await Promise.all(
        pages.map(async (page, i) => {
          await page.evaluate(
            async ({ office, account }) => {
              const { localPreference } = await import("./outbox.js");
              await localPreference(
                "paired-offices/" + account + "/" + account + "/automatic",
                true,
              );
              await localPreference(
                "paired-offices/" + account + "/" + account,
                [office],
              );
            },
            { office, account: grants[i].account },
          );
          await page.reload();
          await page.locator("#recent").click();
          await page.locator("#compose:visible").waitFor();
          await waitForCommit(() => page.evaluate(
            async ({ peer, key }) => {
              const { localPreference } = await import("./outbox.js");
              const route = await localPreference(
                "route/" + peer.account + "/" + peer.device,
              );
              return route?.backup?.key === key;
            },
            { peer: contacts[1 - i], key: office.key },
          ), "Missing committed account route");
        }),
      );
      console.log(
        "Passed automatic account access on two phones without mailbox grants.",
      );
      const [first, second] = pages;
      await first.evaluate(async ({ office, peer }) => {
        const { gatewayExchange, directoryExchange, accountOfficeKey, sameAddresses } = await import("./directory.js");
        const { savedBinding } = await import("./device.js");
        const { localPreference } = await import("./outbox.js");
        const routes = await localPreference(accountOfficeKey(await savedBinding()));
        if (!routes?.some(r => r.key === office.key && r.url === office.url))
          throw Error("Missing approved account route");
        const source = await savedBinding();
        const copy = {revision:Date.now(),hints:[{key:office.key,url:office.url}]};
        await gatewayExchange(source,office,copy,()=>{});
        const recovered = await gatewayExchange(source,office,undefined,()=>{});
        if (recovered?.hints[0]?.key !== office.key || recovered.revision !== copy.revision ||
            await gatewayExchange(source,office,copy,()=>{}))
          throw Error("Gateway-only recovery or revision check failed");
        const snapshot = { revision: Date.now(), contacts: [peer] };
        await directoryExchange([office], peer, snapshot, () => {});
        // Publishing an unchanged desktop roster is separate from recovery.
        // The second call must never reach an identity/nonce or data request.
        const fetchOffice = window.fetch;
        let repeated = 0;
        window.fetch = (...args) => {
          if (new URL(args[0], location.href).origin === new URL(office.url).origin)
            repeated++;
          return fetchOffice(...args);
        };
        try {
          await directoryExchange([office], peer, snapshot, () => {}, true);
          if (repeated) throw Error("Unchanged directory was published again");
        } finally {
          window.fetch = fetchOffice;
        }
        // Take the phone offline after a real challenge, before the signed
        // directory request. A missing reply alone cannot prove no HTTP send.
        const original = window.fetch;
        let dropped = false, late = false;
        window.fetch = async (input, ...args) => {
          const url = new URL(input.url ?? input, location.href);
          if (url.origin !== new URL(office.url).origin) return original(input, ...args);
          if (dropped && url.pathname === "/v1/directory") late = true;
          const response = await original(input, ...args);
          if (url.pathname === "/v1/challenge" && response.ok) {
            dropped = true;
            Object.defineProperty(navigator, "onLine", { value: false, configurable: true });
          }
          return response;
        };
        try {
          const offline = await directoryExchange([office], undefined, undefined, () => {});
          if (!dropped || late || offline) throw Error("Directory request escaped after disconnect");
        } finally {
          window.fetch = original;
          delete navigator.onLine;
        }
        const restored = await directoryExchange([office], undefined, undefined, () => {});
        if (restored?.contacts[0]?.device !== peer.device ||
            restored.revision !== snapshot.revision)
          throw Error("Account directory depends on the selected conversation");
        const contacts = Array.from({length: 2048}, (_, index) => ({
          ...peer, name: "Fixture " + index, account: index.toString(16).padStart(32, "0"),
        }));
        const renamed = contacts.map(p => ({...p, name: "Updated", avatarRevision:"4"})).reverse();
        if (!sameAddresses(contacts, renamed) || sameAddresses(contacts, renamed.slice(1)) ||
            sameAddresses([peer], [{...peer, public: {...peer.public, x25519_pub: []}}]))
          throw Error("Display changes and membership changes were conflated");
        const save = async (offset, stopAt = Infinity) => {
          let checks = 0;
          await directoryExchange([office], undefined, {
            revision: snapshot.revision + offset, contacts,
          }, () => {
            if (++checks >= stopAt) throw new DOMException("Paused", "AbortError");
          });
          return checks;
        };
        const read = () => directoryExchange([office], undefined, undefined, () => {});
        const full = await save(1);
        if ((await read())?.contacts[2047]?.name !== "Fixture 2047")
          throw Error("Missing final directory page");
        const previous = {revision: snapshot.revision + 1, contacts: structuredClone(contacts)};
        contacts[0].name = "Changed 0";
        contacts[0].avatar = "data:image/png;base64,AA==";
        contacts[0].avatarRevision = "3";
        await save(2, 10);
        if ((await read())?.contacts[0]?.name !== "Fixture 0")
          throw Error("Partial directory escaped before commit");
        const delta = await save(2);
        let incremental = 0, cold = 0;
        const updated = await directoryExchange([office], undefined, previous, () => incremental++);
        const complete = await directoryExchange([office], undefined, undefined, () => cold++);
        if (incremental >= cold || JSON.stringify(updated) !== JSON.stringify(complete))
          throw Error("Incremental fetch did not reuse verified pages");
        if (delta >= full || updated?.contacts.length !== 2048 ||
            updated.contacts[0].avatar !== contacts[0].avatar || updated.contacts[0].name !== "Changed 0")
          throw Error("Missing incremental directory update");
        await directoryExchange([office], undefined,
          {revision: snapshot.revision + 3, contacts: [peer]}, () => {});
        if ((await read())?.contacts.length !== 1)
          throw Error("Removed directory pages reappeared");
      }, { office, peer: contacts[1] });
      console.log("Passed 2048-contact directory, interrupted update, delta and removal without a selected chat.");
      await second.context().setOffline(true);
      // A desktop can publish a profile and a reaction before the mailbox
      // returns earlier text. Use independent native tags and real signatures.
      await first.evaluate(
        async ({ office, me, peer }) => {
          const { loadDevice, savedBinding } = await import("./device.js");
          const { federatedMailbox, wrapMail } = await import("./mailbox.js");
          const { mailRequest } = await import("./office.js");
          const { hex, join, digest, text, signEvent, u64 } =
            await import("./envelope.js");
          const { vec, parseSignedMessage } = await import("./message.js");
          const { sealCommand } = await import("./receipt.js");
          const { certificate } = await savedBinding();
          const device = { ...(await loadDevice()), certificate };
          const box = await federatedMailbox(device, peer);
          const ed = Uint8Array.from(me.public.ed25519_pub),
            other = Uint8Array.from(peer.public.ed25519_pub);
          const keys = hex(ed) < hex(other) ? [ed, other] : [other, ed];
          const conversation = await digest(
            join(text("mesh-talk-dm-conversation-v1"), ...keys),
          );
          for (const [seq, kind] of [
            [3, 8],
            [4, 3],
          ]) {
            const payload = await sealCommand(
              device,
              peer.public,
              text("not chat text"),
            );
            const fields = join(
              conversation,
              ed,
              u64(seq),
              u64(0),
              u64(seq),
              u64(Date.now()),
              Uint8Array.of(kind, 0, 0, 0),
              vec(payload),
            );
            const event = await signEvent(fields, device.signing.privateKey);
            const invalid = event.slice();
            invalid[invalid.length - 1] ^= 1;
            const error = await parseSignedMessage(invalid, me).then(
              () => "",
              (e) => e.message,
            );
            if (error !== "Invalid reply signature")
              throw Error("Control bypassed signature verification");
            await mailRequest(
              office,
              device,
              hex(certificate.account_ed25519_pub),
              hex(box.id),
              "deposit",
              await wrapMail(box, event),
            );
          }
        },
        { office, me: contacts[0], peer: contacts[1] },
      );
      await first.reload();
      await first.locator("#message-text").fill("Waiting for the other phone");
      await first.locator("#send").click();
      await first.locator('#reply-list [data-delivery="held"]').filter({hasText: "Held by post office"}).first().waitFor();
      await second.context().setOffline(false);
      await second.reload();
      const incoming = second.getByText("Waiting for the other phone", {
        exact: true,
      });
      await incoming.waitFor();
      await second.locator("#message-text").fill("Reply from the second phone");
      await second.locator("#send").click();
      const reply = first.getByText("Reply from the second phone", {
        exact: true,
      });
      await reply.waitFor();
      for (const page of pages) await page.getByText(/Delivered$/).waitFor();
      await second.reload();
      await incoming.waitFor();
      assert.equal(await incoming.count(), 1);
      assert.equal(await reply.count(), 1);
      await reply.click();
      await first.locator("#quote-message").click();
      await first.locator("#message-text").fill("Thanks!");
      await first.locator("#send").click();
      const quoted = second
        .locator("#reply-list button")
        .filter({ hasText: "Thanks!" });
      await quoted.waitFor();
      assert.equal(
        await quoted.textContent(),
        "> Reply from the second phone\nThanks!",
      );
      assert.ok(await first.locator("#quote").isHidden());
      await second.reload();
      await quoted.waitFor();
      assert.equal(await quoted.count(), 1);
      assert.equal(await second.getByText("not chat text").count(), 0);
      console.log(
        "Passed signed profile and reaction before out-of-order text, receipts, reply and reload.",
      );
      console.log(
        "Passed independent paired PWA profiles, offline first contact, reply, receipts and reload.",
      );
    },
    async close() {
      await Promise.all(pages.map((p) => p.context().close()));
    },
  };
}

// Keep the native recipient proof. A disposable paired computer supplies the
// private projection without changing the CLI gateway's host policy.
export async function verifyPhoneRemarks(page, capture) {
  await page.evaluate(async () => {
    const { listContacts, desktopSelector } = await import("./recipient.js");
    const { openCommand, sealCommand } = await import("./receipt.js");
    const { createExchangePair, utf8, hex, unhex, join } =
      await import("./wire.js");
    const original = window.fetch;
    let records;
    window.fetch = async (url, init) => {
      const response = await original(url, init);
      if (new URL(url).pathname === "/v1/contacts")
        records = (await response.clone().json()).records;
      return response;
    };
    await listContacts();
    const signing = await crypto.subtle.generateKey("Ed25519", false, [
      "sign",
      "verify",
    ]);
    const exchange = await createExchangePair();
    const raw = async (pair) => [
      ...new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey)),
    ];
    const source = {
      ed25519_pub: await raw(signing),
      x25519_pub: await raw(exchange),
    };
    const gateway = "https://remarks.invalid";
    desktopSelector(() => ({ gateway, source }));
    const sign = async (data) =>
      hex(
        new Uint8Array(
          await crypto.subtle.sign("Ed25519", signing.privateKey, data),
        ),
      );
    const proof = (data) => sign(utf8(JSON.stringify(data)));
    let value = "Desktop friend";
    window.simulateRemoval = () => { records = []; };
    window.simulateDesktopRename = (next) => {
      value = next;
    };
    window.fetch = async (url, init) => {
      if (new URL(url).origin !== gateway) return original(url, init);
      const body = JSON.parse(init.body);
      const path = new URL(url).pathname;
      if (path === "/v1/challenge") {
        const nonce = crypto.getRandomValues(new Uint8Array(32));
        const signature = await sign(
          join(
            utf8("mesh-talk-browser-challenge-v1"),
            Uint8Array.from(body),
            nonce,
          ),
        );
        return Response.json({ nonce: [...nonce], signature });
      }
      const nonce = hex(body.nonce);
      const seal = async (data) =>
        hex(await sealCommand({ exchange }, body.device, data));
      if (path === "/v1/contacts") {
        const ids = records.map((row) => row.user_id);
        const signed = await Promise.all(
          records.map(async (row) => ({
            ...row,
            profileProof: await proof([
              "mesh-talk-phone-profile-v1",
              nonce,
              row.user_id,
              row.online,
              row.avatarRevision,
              row.avatar,
            ]),
          })),
        );
        const remarks = await seal(
          utf8(
            JSON.stringify([
              "mesh-talk-phone-remarks-v1",
              nonce,
              ids,
              records.map(() => value || null),
            ]),
          ),
        );
        return Response.json({
          records: signed,
          remarks,
          gateways: [],
          offices: [],
          next: null,
          gatewayProof: await proof([
            "mesh-talk-phone-gateways-v2",
            nonce,
            [],
            [],
          ]),
          pageProof: await proof([
            "mesh-talk-phone-page-v1",
            nonce,
            null,
            null,
            ids,
          ]),
        });
      }
      if (path !== "/v1/account-chat")
        return new Response(null, { status: 404 });
      const prefix = utf8("mesh-talk-phone-account-v1");
      const bytes = await openCommand(
        { exchange },
        body.device,
        unhex(body.sealed, body.sealed.length / 2),
      );
      const request = JSON.parse(
        new TextDecoder().decode(bytes.slice(prefix.length)),
      );
      const answer = {
        nonce,
        account: request.account,
        online: true,
        delivered: false,
        messages: [],
      };
      if (request.remark) {
        if (request.send || request.copies || request.remark.previous !== value)
          return new Response(null, { status: 409 });
        value = request.remark.value;
        answer.remarkSaved = true;
      }
      return Response.json(
        await seal(join(prefix, utf8(JSON.stringify(answer)))),
      );
    };
  });
  await page.locator("#return").click();
  // The disposable gateway above only implements fetch. It cannot signal a
  // directory change over the original desktop's live subscription.
  await page.locator("#people-tab").click();
  await page.locator("#reload-contacts").click();
  await page
    .locator("#recent strong")
    .filter({ hasText: "Desktop friend" })
    .waitFor();
  await page.locator("#recent").click();
  const edit = async (name) => {
    await page.locator("#settings").click();
    assert.equal(
      await page.locator("#profile-name").textContent(),
      "Recipient",
    );
    await page.locator("#nickname").fill(name);
    await page.locator("#save-nickname").click();
    await page.waitForFunction(() => history.state?.view === "chat");
  };
  await page.locator("#settings").click();
  await page.locator("#nickname").fill("Stale phone edit");
  await page.evaluate(() => window.simulateDesktopRename("Updated elsewhere"));
  await page.locator("#save-nickname").click();
  await page
    .locator("#nickname-result")
    .filter({ hasText: "changed on another device" })
    .waitFor();
  assert.equal(
    await page.locator("#nickname").inputValue(),
    "Stale phone edit",
  );
  await page.locator("#close").click();
  await page
    .locator("#title")
    .filter({ hasText: "Updated elsewhere" })
    .waitFor();
  await edit("Phone friend");
  await page.locator("#return").click();
  await page.locator("#people-tab").click();
  for (const name of ["Phone friend", "Recipient"]) {
    await page.locator("#chat-search").fill(name);
    await page
      .locator("#recent strong")
      .filter({ hasText: "Phone friend" })
      .waitFor();
  }
  await page.locator("#recent").click();
  await edit("");
  assert.equal(await page.locator("#title").textContent(), "Recipient");
  await page.locator("#return").click();
  await page.locator("#people-tab").click();
  await page.evaluate(() => window.simulateRemoval());
  await page.locator("#reload-contacts").click();
  await page.getByText(/No contacts available/).waitFor();
  await capture("no-contacts");
  await page.locator("#chats-tab").click();
  await page.locator("#recent").waitFor();
  await page.locator("#people-tab").click();
  assert.ok(await page.locator("#recent").isHidden(), "A removed contact remained in Contacts");
  await page.locator("#chats-tab").click();
  await page.locator("#recent").waitFor();
  await page.locator("#chat-search").fill("other name");
  assert.ok(await page.locator("#no-results").isHidden());
  await page.locator("#clear-search").click();
  await page.locator("#recent").click();
  await page.reload();
  await page.locator("#compose:visible").waitFor();
  console.log(
    "Passed sealed desktop nickname, conflict recovery, phone edit, verified name search and removal.",
  );
}
