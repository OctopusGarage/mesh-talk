// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { VoiceMessage } from "./VoiceMessage";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./mediaFile", () => ({
  useFileObjectUrl: (id: string, enabled: boolean) =>
    enabled ? "blob:" + id : null,
}));
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("only plays on request, pauses, resumes, switches exclusively and retries a failed decode", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  const play = vi
    .spyOn(HTMLMediaElement.prototype, "play")
    .mockImplementation(async function (this: HTMLMediaElement) {
      this.dispatchEvent(new Event("playing"));
    });
  const pause = vi
    .spyOn(HTMLMediaElement.prototype, "pause")
    .mockImplementation(function (this: HTMLMediaElement) {
      this.dispatchEvent(new Event("pause"));
    });
  const row = (id: string, seconds: number) =>
    createElement(VoiceMessage, {
      key: id,
      fileConv: id,
      seconds,
      mime: "audio/mp4",
      onRight: id === "a",
      incoming: id === "b",
      waiting: false,
      unavailable: false,
    });
  await act(async () => root.render([row("a", 4), row("b", 60)]));
  const [first, second] = host.querySelectorAll("button");
  expect(play).not.toHaveBeenCalled();
  expect(host.querySelector("audio")).toBeNull();
  expect(parseFloat(first.parentElement!.style.width)).toBeLessThan(
    parseFloat(second.parentElement!.style.width),
  );
  await act(async () => first.click());
  const player = host.querySelector("audio")!;
  expect(player.src).toBe("blob:a");
  await act(async () => {
    player.dispatchEvent(new Event("waiting"));
  });
  expect(first.textContent).toContain("common.loading");
  await act(async () => first.click());
  await act(async () => {
    player.dispatchEvent(new Event("playing"));
  });
  expect(first.getAttribute("aria-label")).toContain("voiceCapture.play");
  await act(async () => first.click());
  await act(async () => {
    player.currentTime = 2;
    player.dispatchEvent(new Event("timeupdate"));
  });
  expect(first.textContent).toContain("2″");
  expect(host.querySelector("progress")?.value).toBe(2);
  await act(async () => first.click());
  expect(pause).toHaveBeenCalled();
  await act(async () => first.click());
  expect(play).toHaveBeenCalledTimes(3);
  expect(player.currentTime).toBe(2);
  Object.defineProperty(player, "paused", { value: false });
  await act(async () => {
    player.dispatchEvent(new Event("pause"));
  });
  expect(first.getAttribute("aria-label")).toContain("voiceCapture.pause");
  expect(second.getAttribute("aria-label")).toContain("voiceCapture.unplayed");
  await act(async () => second.click());
  expect(second.getAttribute("aria-label")).not.toContain(
    "voiceCapture.unplayed",
  );
  const rate = host.querySelector<HTMLButtonElement>(
    '[aria-label^="voiceCapture.speed"]',
  )!;
  for (const speed of [1.5, 2, 1]) {
    await act(async () => rate.click());
    expect(host.querySelector("audio")?.playbackRate).toBe(speed);
  }
  expect(host.querySelectorAll("audio")).toHaveLength(1);
  expect(host.querySelector("audio")?.src).toBe("blob:b");
  await act(async () => {
    host.querySelector("audio")!.dispatchEvent(new Event("error"));
  });
  expect(second.getAttribute("aria-label")).toContain("common.retry");
  expect(
    second.parentElement?.querySelector('[role="status"]')?.textContent,
  ).toContain("common.retry");
  await act(async () => first.click());
  expect(second.getAttribute("aria-label")).toContain("common.retry");
  expect(host.querySelector("audio")?.src).toBe("blob:a");
  await act(async () => second.click());
  expect(host.querySelectorAll("audio")).toHaveLength(1);
  expect(host.querySelector("audio")?.src).toBe("blob:b");
  await act(async () => {
    host.querySelector("audio")!.dispatchEvent(new Event("ended"));
  });
  expect(host.querySelector("audio")).toBeNull();
  expect(second.textContent).toBe("60″");
  await act(async () => root.unmount());
});

it("keeps paused replacements silent and returns focus from speed to the bubble", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const play = vi
    .spyOn(HTMLMediaElement.prototype, "play")
    .mockImplementation(async function (this: HTMLMediaElement) {
      this.dispatchEvent(new Event("playing"));
    });
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(function (
    this: HTMLMediaElement,
  ) {
    this.dispatchEvent(new Event("pause"));
  });
  const render = (url: string) =>
    act(async () =>
      root.render(
        createElement(VoiceMessage, {
          fileConv: "clip",
          previewUrl: url,
          seconds: 30,
          mime: "audio/mp4",
          onRight: false,
          waiting: false,
          unavailable: false,
        }),
      ),
    );
  await render("blob:a");
  const primary = host.querySelector("button")!;
  await act(async () => primary.click());
  await act(async () => primary.click());
  await render("blob:b");
  expect(play).toHaveBeenCalledOnce();
  await act(async () => primary.click());
  host.querySelectorAll("button")[1].focus();
  await act(async () => {
    host.querySelector("audio")!.dispatchEvent(new Event("ended"));
  });
  expect(document.activeElement).toBe(primary);
  await act(async () => root.unmount());
  host.remove();
});

it("cancels loading, releases blocked playback and retries initial and resume errors", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div"),
    root = createRoot(host);
  const play = vi
    .spyOn(HTMLMediaElement.prototype, "play")
    .mockImplementation(() => new Promise<void>(() => {}));
  vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(() => {});
  document.body.append(host);
  const render = async (waiting = false, unavailable = false) =>
    act(async () =>
      root.render(
        createElement(VoiceMessage, {
          fileConv: "waiting",
          size: 256,
          seconds: 4,
          mime: "audio/mp4",
          onRight: false,
          waiting,
          unavailable,
        }),
      ),
    );
  const click = async () =>
    act(async () => host.querySelector("button")!.click());
  try {
    await render();
    await click();
    expect(host.querySelector("audio")).toBeTruthy();
    await click();
    expect(host.querySelector("audio")).toBeNull();
    play.mockRejectedValueOnce(new Error("blocked"));
    await click();
    expect(host.textContent + host.innerHTML).toContain(
      "voiceCapture.playFailed",
    );
    await click();
    await render(true);
    await click();
    expect(host.querySelector("audio")).toBeNull();
    expect(host.querySelector("audio")).toBeNull();
    const primary = host.querySelector("button")!;
    primary.focus();
    await render(false, true);
    expect(host.innerHTML).toContain("recovery.mediaUnavailable");
    await render();
    expect(host.querySelector("[data-voice-caption]")).toBeTruthy();
    expect(document.activeElement).toBe(primary);
    expect(host.querySelector("button")).toBe(primary);
    expect(host.querySelector("audio")).toBeNull();
    await click();
    await act(async () => {
      host.querySelector("audio")!.dispatchEvent(new Event("playing"));
    });
    await click();
    const paused = host.querySelector("audio")!;
    await act(async () => {
      paused.dispatchEvent(new Event("waiting"));
      paused.dispatchEvent(new Event("playing"));
    });
    expect(host.querySelector("button")?.getAttribute("aria-label")).toContain(
      "voiceCapture.play",
    );
    play.mockRejectedValueOnce(new Error("resume"));
    await click();
    expect(host.innerHTML).toContain("voiceCapture.playFailed");
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});
