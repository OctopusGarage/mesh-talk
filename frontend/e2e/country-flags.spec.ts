import { test, expect } from "./tauri-mock";
import { enterChat, openBobDm } from "./helpers/session";

// A Windows UA exercises selection on every CI host. Native Windows visual
// acceptance remains separate; this verifies the actual bundled font shaper.
test.use({
  userAgent:
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/130.0.0.0 Safari/537.36",
});

test("country flags load locally and retain Unicode through the composer", async ({
  page,
}) => {
  const fonts: string[] = [];
  page.on("request", (request) => {
    if (request.url().includes("MeshTalkCountryFlags"))
      fonts.push(request.url());
  });
  await enterChat(page);
  await openBobDm(page);
  const text = "日本 🇯🇵 Україна 🇺🇦 hello 😀";
  const input = page.getByTestId("composer-input");
  await input.fill(text);
  await expect(input).toHaveValue(text);
  expect(
    await input.evaluate((element) => getComputedStyle(element).fontFamily),
  ).toMatch(/^"?Mesh Talk Country Flags/);
  // This inventory is independent of the font and its editable drawing sheet.
  const regions = `
    AC AD AE AF AG AI AL AM AO AQ AR AS AT AU AW AX AZ BA BB BD BE BF BG BH BI BJ BL BM BN BO BQ BR BS BT BV BW BY BZ
    CA CC CD CF CG CH CI CK CL CM CN CO CP CR CU CV CW CX CY CZ DE DG DJ DK DM DO DZ EA EC EE EG EH ER ES ET EU
    FI FJ FK FM FO FR GA GB GD GE GF GG GH GI GL GM GN GP GQ GR GS GT GU GW GY HK HM HN HR HT HU
    IC ID IE IL IM IN IO IQ IR IS IT JE JM JO JP KE KG KH KI KM KN KP KR KW KY KZ LA LB LC LI LK LR LS LT LU LV LY
    MA MC MD ME MF MG MH MK ML MM MN MO MP MQ MR MS MT MU MV MW MX MY MZ NA NC NE NF NG NI NL NO NP NR NU NZ
    OM PA PE PF PG PH PK PL PM PN PR PS PT PW PY QA RE RO RS RU RW SA SB SC SD SE SG SH SI SJ SK SL SM SN SO SR SS ST SV SX SY SZ
    TA TC TD TF TG TH TJ TK TL TM TN TO TR TT TV TW TZ UA UG UM UN US UY UZ VA VC VE VG VI VN VU WF WS XK YE YT ZA ZM ZW
  `
    .trim()
    .split(/\s+/);
  const flags = regions.map((region) =>
    String.fromCodePoint(
      ...[...region].map((c) => 0x1f1e6 + c.charCodeAt(0) - 65),
    ),
  );
  for (const tag of ["gbeng", "gbsct", "gbwls"]) {
    flags.push(
      String.fromCodePoint(
        0x1f3f4,
        ...[...tag].map((c) => 0xe0000 + c.charCodeAt(0)),
        0xe007f,
      ),
    );
  }
  const unpainted = await page.evaluate(async (sequences) => {
    await document.fonts.load(
      '48px "Mesh Talk Country Flags"',
      sequences.join(""),
    );
    const canvas = document.createElement("canvas");
    canvas.width = 80;
    canvas.height = 64;
    const ctx = canvas.getContext("2d", { willReadFrequently: true })!;
    ctx.font = '48px "Mesh Talk Country Flags"';
    return sequences.filter((flag) => {
      ctx.clearRect(0, 0, 80, 64);
      ctx.fillText(flag, 0, 48);
      const pixels = ctx.getImageData(0, 0, 80, 64).data;
      const colors = new Set<number>();
      for (let i = 0; i < pixels.length; i += 4) {
        if (pixels[i + 3] === 255)
          colors.add((pixels[i] << 16) | (pixels[i + 1] << 8) | pixels[i + 2]);
      }
      const rgbAt = (x: number, y: number) => {
        const offset = (y * canvas.width + x) * 4;
        return (
          (pixels[offset] << 16) |
          (pixels[offset + 1] << 8) |
          pixels[offset + 2]
        );
      };
      if (
        flag === "🇯🇵" &&
        (rgbAt(4, 22) !== 0xffffff || rgbAt(24, 30) !== 0xbc002d)
      )
        return true;
      if (
        flag === "🇺🇦" &&
        (rgbAt(24, 20) !== 0x0057b7 || rgbAt(24, 38) !== 0xffdd00)
      )
        return true;
      return (
        Math.abs(ctx.measureText(flag).width - 48) > 0.1 || colors.size < 2
      );
    });
  }, flags);
  expect(unpainted).toEqual([]);
  expect(fonts.length).toBeGreaterThan(0);
  expect(
    fonts.every((url) => new URL(url).origin === new URL(page.url()).origin),
  ).toBe(true);
  await page.getByTestId("composer-send").click();
  await expect(
    page.getByTestId("message-bubble").filter({ hasText: text }),
  ).toBeVisible();
});

test("font failure preserves readable message text and sending", async ({
  page,
}) => {
  await page.route("**/*MeshTalkCountryFlags*.woff2*", (route) =>
    route.abort(),
  );
  await enterChat(page);
  await openBobDm(page);
  const text = "Fallback 🇯🇵🇺🇦 中文";
  await page.getByTestId("composer-input").fill(text);
  await page.getByTestId("composer-send").click();
  await expect(
    page.getByTestId("message-bubble").filter({ hasText: text }),
  ).toBeVisible();
});

for (const [platform, userAgent] of [
  ["macOS", "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_0) AppleWebKit/537.36"],
  ["Linux", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36"],
]) {
  test.describe(platform, () => {
    test.use({ userAgent });
    test("keeps native fonts without requesting the Windows font", async ({
      page,
    }) => {
      const fonts: string[] = [];
      page.on("request", (request) => {
        if (request.url().includes("MeshTalkCountryFlags"))
          fonts.push(request.url());
      });
      await enterChat(page);
      await openBobDm(page);
      const input = page.getByTestId("composer-input");
      await input.fill("🇯🇵🇺🇦");
      await input.evaluate(() => document.fonts.ready);
      expect(
        await input.evaluate((element) => getComputedStyle(element).fontFamily),
      ).not.toContain("Mesh Talk Country Flags");
      expect(fonts).toEqual([]);
    });
  });
}
