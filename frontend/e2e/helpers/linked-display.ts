import type { Page } from "@playwright/test";
import type { LinkedAction } from "../../src/lib/api/calls";

// Only the fixture page receives this fixed interaction. Never send system input.
export async function installDisplayTarget(page: Page) {
  const origin = await page.evaluate(() => {
    const field = document.createElement("textarea");
    field.style.cssText =
      "position:fixed;inset:0;width:100%;height:100%;background:red";
    document.body.append(field);
    let start: number | undefined;
    field.onpointerdown = (e) => {
      if (
        e.isTrusted &&
        Math.abs(e.screenX - 512) < 3 &&
        Math.abs(e.screenY - 320) < 3
      )
        start = e.screenX;
    };
    field.onpointerup = (e) => {
      if (
        e.isTrusted &&
        start !== undefined &&
        Math.abs(e.screenX - start - 100) < 3 &&
        Math.abs(e.screenY - 320) < 3
      )
        field.style.background = "lime";
      start = undefined;
    };
    field.oninput = () => {
      if (field.value === "k") field.style.background = "blue";
    };
    return {
      x: window.screenX,
      y: window.screenY + window.outerHeight - window.innerHeight,
    };
  });
  let done = false;
  await page.exposeFunction(
    "__testDisplayInput",
    async (event: LinkedAction) => {
      if (done) return;
      if (event.kind === "key" && !event.command && event.key === "k") {
        done = true;
        await page.keyboard.press("k");
      } else if (
        event.kind === "point" &&
        (event.action === "down" || event.action === "up")
      ) {
        await page.mouse.move(
          event.x * 1024 - origin.x,
          event.y * 640 - origin.y,
        );
        if (event.action === "down") await page.mouse.down();
        else await page.mouse.up();
      }
    },
  );
}

export async function displayColor(
  page: Page,
  color: "red" | "green" | "blue",
) {
  return page.locator("video").evaluate((video: HTMLVideoElement, channel) => {
    if (video.videoWidth !== 1024 || video.videoHeight !== 640) return false;
    const ctx = document.createElement("canvas").getContext("2d")!;
    ctx.drawImage(video, 0, 0, 16, 16);
    const sample = ctx.getImageData(6, 8, 1, 1).data;
    return (
      sample[channel] > 180 &&
      sample[(channel + 1) % 3] < 70 &&
      sample[(channel + 2) % 3] < 70
    );
  }, { red: 0, green: 1, blue: 2 }[color]);
}
