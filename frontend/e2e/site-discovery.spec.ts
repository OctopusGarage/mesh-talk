import { test, expect } from "@playwright/test";
import { servePublicSite } from "./helpers/public-site";

let hosted: Awaited<ReturnType<typeof servePublicSite>>;
test.use({ javaScriptEnabled: false });
test.beforeAll(async () => {
  hosted = await servePublicSite();
});
test.afterAll(async () => {
  await hosted?.close();
});

test("published HTML exposes working AI discovery without JavaScript", async ({
  page,
  request,
}) => {
  const base = new URL("./", hosted.url).href;
  await page.goto(hosted.url);
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(
    "Serverless LAN chat Decentralized. Encrypted.",
  );
  await expect(page.locator(".hero__sub")).toContainText(
    "even when the internet goes down",
  );
  await expect(page.locator(".hero__details")).toContainText(
    /end-to-end encrypted by default.*reach each other on the LAN.*existing network routes/s,
  );
  const description = page.locator('meta[name="description"]');
  await expect(description).toHaveAttribute(
    "content",
    /Decentralized.*end-to-end encrypted.*across subnets/,
  );
  await expect(page.locator('meta[property="og:description"]')).toHaveAttribute(
    "content",
    (await description.getAttribute("content"))!,
  );
  const crossNetwork = page.locator("#faq-networks");
  await crossNetwork.locator("summary").click();
  await expect(crossNetwork).toContainText("an existing route");
  await crossNetwork
    .getByRole("link", { name: "Explore cross-site connections." })
    .click();
  expect(new URL(page.url()).hash).toBe("#networks");
  await expect(
    page.locator("#networks").getByRole("link", {
      name: "Read the cross-network setup guide.",
    }),
  ).toHaveAttribute("href", "help/routed-networks.html");
  await expect(
    page.locator('link[rel="alternate"][type="text/markdown"]'),
  ).toHaveAttribute("href", "index.md");
  await expect(page.locator('link[rel="describedby"]')).toHaveAttribute(
    "href",
    "llms.txt",
  );
  const schema = JSON.parse(
    (await page.locator('script[type="application/ld+json"]').textContent()) ??
      "{}",
  );
  expect(schema.name).toBe("Mesh-Talk");
  expect(schema.description).toMatch(
    /decentralized LAN messenger.*end-to-end encrypted.*across subnets over existing routes/,
  );
  expect(schema.softwareVersion).toBeUndefined();
  for (const name of ["index.md", "llms.txt", "llms-full.txt", "sitemap.xml"]) {
    const response = await request.get(base + name);
    expect(response.status(), name).toBe(200);
    expect(await response.text()).not.toContain("<!doctype html>");
  }
  const markdown = await request.get(base + "index.md");
  expect(markdown.headers()["content-type"]).toContain("text/markdown");
  const markdownText = await markdown.text();
  expect(markdownText).toContain("You create a local account");
  expect(markdownText).toContain("Connect across subnets or offices");
  expect(markdownText).toContain("still hold the required message and keys");
  expect(markdownText).toContain(
    "Can our office keep group chat working when the internet goes down?",
  );
  const officeGuide = page.locator("#faq-offline");
  await officeGuide.locator("summary").click();
  await expect(officeGuide).toContainText("private group channels");
  await expect(
    officeGuide.getByRole("link", { name: "Set up an offline office." }),
  ).toHaveAttribute("href", "help/offline-office.html");
  const officePage = await request.get(base + "help/offline-office.html");
  expect(officePage.status()).toBe(200);
  expect(await officePage.text()).toContain(
    'id="test-with-the-internet-uplink-disconnected"',
  );
  const evidenceLinks = [
    "help/favorites.html#save-one-message-or-a-discussion",
    "help/history.html#keep-an-unfinished-message",
    "help/notifications.html#mute-a-group",
    "help/calls.html#sketch-together-on-a-whiteboard",
  ];
  for (const href of evidenceLinks) {
    await expect(page.locator(`#features a[href="${href}"]`)).toHaveCount(0);
    const [path, anchor] = href.split("#");
    const response = await request.get(base + path);
    expect(response.status(), path).toBe(200);
    expect(await response.text()).toContain(`id="${anchor}"`);
  }
  await expect(
    page.getByRole("link", { name: "More ways to use Mesh-Talk" }),
  ).toHaveAttribute(
    "href",
    "help/about-mesh-talk.html#what-can-a-team-do-inside-a-conversation",
  );
  await page.getByRole("link", { name: "More ways to use Mesh-Talk" }).click();
  for (const href of evidenceLinks) {
    await expect(
      page.locator(`article a[href$="${href.slice(5)}"]`).first(),
    ).toBeVisible();
  }
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(
    "About Mesh-Talk",
  );
  await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
    "href",
    "https://octopusgarage.github.io/mesh-talk/help/about-mesh-talk.html",
  );
  await expect(page.locator('meta[name="description"]')).toHaveAttribute(
    "content",
    /local accounts/,
  );
  await expect(page.locator("article")).toContainText(
    "not guaranteed permanent storage",
  );
  await expect(
    page.locator("#what-can-a-team-do-inside-a-conversation"),
  ).toHaveText("What can a team do inside a conversation?");
  const version = await (await request.get(base + "help/version.json")).json();
  await page.goto(base + `help/v/${version.version}/about-mesh-talk.html`);
  await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
    "href",
    `https://octopusgarage.github.io/mesh-talk/help/v/${version.version}/about-mesh-talk.html`,
  );
});

test("localized release links reach the published changelog without scripts", async ({
  page,
}) => {
  await page.goto(new URL("zh-hans/", hosted.url).href);
  await page
    .locator('.release-summary a[href$="reference/changelog.html"]')
    .click();
  await expect(page).toHaveURL(/\/mesh-talk\/reference\/changelog\.html$/);
  await expect(page.locator("h1")).toHaveText("Changelog");
  await expect(page.locator("h2").first()).toContainText(/\d+\.\d+\.\d+/);
  await expect(page.locator('a[href="../#download"]')).toBeVisible();
  await expect(
    page.locator('a[href*="/commit/"],a[href*="/blob/"]'),
  ).toHaveCount(0);
});

test("language links open translated HTML without scripts", async ({
  page,
}) => {
  await page.goto(hosted.url);
  await page.locator('a[hreflang="zh-Hans"]').click();
  await expect(page).toHaveURL(/\/zh-hans\/$/);
  await expect(page).toHaveTitle(/局域网聊天/);
  await expect(page.locator(".hero__sub")).toContainText("即使断网");
  await expect(page.locator(".hero h1")).toContainText("局域网");
  await expect(page.locator("html")).toHaveAttribute("lang", "zh-Hans");
  await page.locator('a[hreflang="ja"]').click();
  await expect(page).toHaveURL(/\/ja\/$/);
  await expect(page.locator(".hero__sub")).toContainText("インターネット");
});

test("English blog works from translated landing pages without JavaScript", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 720 });
  await page.goto(new URL("es/", hosted.url).href);
  await page.locator('footer a[href="../blog/"]').click();
  await expect(page).toHaveURL(/\/blog\/$/);
  await expect(page.locator("html")).toHaveAttribute("lang", "en");
  const total = await page.locator(".story").count();
  expect(total).toBeGreaterThan(0);
  await expect(page.locator(".lead")).toHaveCount(1);
  await page.getByRole("link", { name: "Archive", exact: true }).click();
  await expect(page.locator(".archive-entry")).toHaveCount(total);
  await page.getByRole("link", { name: "Overview", exact: true }).click();
  await expect(page.locator("nav [aria-current]")).toHaveText("Overview");
  await page.locator('.story[href="../one-person/"]').click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(
    "One person, two computers and a conversation that follows them",
  );
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(320);
  await page.locator(".contents summary").click();
  await page.locator(".contents a").first().click();
  await expect(page).toHaveURL(/#first-decide-whose-computer-this-is$/);
  await expect(page.getByRole("table")).toContainText(
    "The same public nickname and photo",
  );
  await expect(page.locator(".paths figcaption")).toContainText(
    "Three exchanges involving the same account",
  );
  const next = page.locator("aside a");
  const nextURL = new URL((await next.getAttribute("href"))!, page.url());
  await next.click();
  await expect(page).toHaveURL(nextURL.href);
  await page.getByRole("link", { name: "All articles" }).click();
  await expect(page).toHaveURL(/\/blog\/$/);
});
