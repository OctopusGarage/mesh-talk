// Isolated, pre-paired profiles. Enrollment itself runs in the parent fixture.
// No desktop endpoint exists during this independent phone-to-phone exchange.
import assert from "node:assert/strict";

export async function phoneProfiles(browser, origin) {
  const pages = await Promise.all(
    [0, 1].map(async () => {
      const page = await browser.newPage({
        ignoreHTTPSErrors: true,
        viewport: { width: 390, height: 844 },
        locale: "en-US",
      });
      page.setDefaultTimeout(20000);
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
        await saveBinding({
          gateway: "https://offline.invalid",
          source: { ed25519_pub: [...root] },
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
    async exchange(office) {
      await Promise.all(
        pages.map((page, i) =>
          page.evaluate(
            async ({ office, peer }) => {
              const { localPreference } = await import("./outbox.js");
              await localPreference(
                "route/" + peer.account + "/" + peer.device,
                { office },
              );
            },
            { office, peer: contacts[1 - i] },
          ),
        ),
      );
      const [first, second] = pages;
      await first.reload();
      await first.locator("#message-text").fill("Waiting for the other phone");
      await first.locator("#send").click();
      await first.getByText(/Held by post office/).waitFor();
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
      console.log(
        "Passed independent paired PWA profiles, offline first contact, reply, receipts and reload.",
      );
    },
    async close() {
      await Promise.all(pages.map((p) => p.context().close()));
    },
  };
}
