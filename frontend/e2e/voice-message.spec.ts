import type { Page } from "@playwright/test";
import { expect, test } from "./tauri-mock";
import { enterChat, openBobDm } from "./helpers/session";

async function fakeMicrophone(page: Page) {
  await page.addInitScript(() => {
    const NativeRecorder = window.MediaRecorder;
    window.MediaRecorder = class extends NativeRecorder {
      constructor(stream: MediaStream, options?: MediaRecorderOptions) {
        super(stream, options);
        document.documentElement.dataset.voiceBytes = "0";
        this.addEventListener("stop", (event) => {
          if (!document.documentElement.dataset.holdStop) return;
          event.stopImmediatePropagation();
          window.addEventListener(
            "flush-stop",
            () => this.dispatchEvent(new Event("stop")),
            { once: true },
          );
        });
        this.addEventListener("dataavailable", ({ data }) => {
          if (data.size) document.documentElement.dataset.voiceBytes = "1";
        });
      }
    };
    // Keep the patched wrapper alive. WebKit can recreate MediaDevices
    // between the init script and the first recording gesture.
    Object.defineProperty(navigator, "mediaDevices", {
      value: navigator.mediaDevices,
    });
    Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
      value: async () => {
        const data = document.documentElement.dataset;
        data.micRequests = String(Number(data.micRequests ?? 0) + 1);
        if (data.micDenied) throw new DOMException("Denied", "NotAllowedError");
        const context = new AudioContext();
        const output = context.createMediaStreamDestination();
        const tone = context.createOscillator();
        tone.connect(output);
        tone.start();
        await context.resume();
        const track = output.stream.getAudioTracks()[0];
        const stop = track.stop.bind(track);
        track.stop = () => {
          stop();
          void context.close();
          document.documentElement.dataset.voiceTrack = track.readyState;
        };
        document.documentElement.dataset.voiceTrack = track.readyState;
        return output.stream;
      },
    });
  });
}
test("voice recording supports cancel, failed replacement, review and explicit send", async ({
  page,
}) => {
  await fakeMicrophone(page);
  await enterChat(page);
  await openBobDm(page);
  const openVoice = async () => {
    await page.getByTestId("composer-voice").click();
  };
  const input = page.getByTestId("composer-input");
  await input.fill("keep this draft");
  await page.getByTestId("composer-voice").hover();
  await page.getByTestId("composer-voice").focus();
  await expect(page.getByTestId("voice-capture-dialog")).toHaveCount(0);
  await expect(page.locator("html")).not.toHaveAttribute(
    "data-voice-track",
    "live",
  );
  await expect(page.locator("html")).not.toHaveAttribute(
    "data-mic-requests",
    /.+/,
  );
  await openVoice();
  await expect(page.locator("html")).toHaveAttribute("data-mic-requests", "1");
  await expect(input).toBeHidden();
  const voice = page.getByTestId("voice-capture-dialog");

  await expect(
    voice.getByRole("button", { name: "Stop recording" }),
  ).toBeVisible();
  await expect(voice.getByRole("timer")).toHaveText("0:01");
  await voice.getByRole("button", { name: "Cancel" }).click();
  await voice.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(voice).toHaveCount(0);
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );

  await openVoice();

  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await expect(voice.getByRole("timer")).toHaveText("0:02");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await voice.getByTestId("voice-message").click();
  const preview = voice.locator("audio");
  await expect(preview).toHaveAttribute("src", /^blob:/u);
  await expect
    .poll(() => preview.evaluate((audio: HTMLAudioElement) => audio.readyState))
    .toBeGreaterThan(0);
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
  await expect(page.getByText(/^voice-note[.-]/u)).toHaveCount(0);
  await page.evaluate(
    () => (document.documentElement.dataset.micDenied = "yes"),
  );
  await voice.getByRole("button", { name: "Record again" }).click();
  await expect(voice.getByRole("alert")).toContainText("Allow microphone");
  await voice.getByRole("button", { name: "Discard", exact: true }).click();
  await voice.getByRole("button", { name: "Cancel" }).click();
  await voice.getByRole("button", { name: "Send voice message" }).click();
  await expect(input).toHaveValue("keep this draft");
  await expect(voice).toHaveCount(0);
  const bubble = page.getByTestId("voice-message");
  await expect(bubble).toBeEnabled();
  await expect(bubble.locator("audio")).toHaveCount(0);
  await bubble.focus();
  await page.keyboard.press("Enter");
  await expect(bubble).toHaveAccessibleName(/Pause/);
  await expect(bubble).toBeFocused();
  await page.keyboard.press("Space");
  await expect(bubble).toHaveAccessibleName(/Play/);
  await expect(bubble.locator("audio")).toHaveAttribute("src", /^blob:/u);
  await expect(page.getByText(/^voice-note[.-]/u)).toHaveCount(0);
  await page.evaluate(() => {
    delete document.documentElement.dataset.micDenied;
  });
  await openVoice();
  await expect(voice.getByRole("timer")).toHaveText("0:01");
  await expect(
    voice.getByRole("button", { name: "Send voice message" }),
  ).toBeDisabled();
  await voice.getByRole("button", { name: "Stop recording" }).press("Enter");
  await expect(voice.getByTestId("voice-message")).toBeFocused();
  await voice.getByRole("button", { name: "Record again" }).click();
  await expect(voice.getByRole("timer")).toHaveText("0:02");
  await page.evaluate(
    () => (document.documentElement.dataset.holdStop = "yes"),
  );
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await page.getByTestId("conversation-row-acc_self_aaaa1111").click();
  await expect(voice).toHaveCount(0);
  await openBobDm(page);
  await page.evaluate(() => {
    delete document.documentElement.dataset.holdStop;
    window.dispatchEvent(new Event("flush-stop"));
  });
  await expect(voice.getByTestId("voice-message")).toHaveCount(2);
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
  await page.keyboard.press("Enter");
  const takes = voice.getByTestId("voice-message");
  await expect(takes).toHaveCount(2);
  await takes.first().press("Enter");
  await expect(takes.first()).toHaveAccessibleName(/Pause/);
  await takes.last().press("Enter");
  await expect(takes.last()).toHaveAccessibleName(/Pause/);
  await expect(voice.locator("audio")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(takes).toHaveCount(2);
  await expect(voice.locator("audio")).toHaveCount(0);
  await voice.getByRole("button", { name: "Restore previous" }).click();
  await expect(voice.getByTestId("voice-message")).toBeFocused();
  await expect(voice.getByTestId("voice-message")).toContainText("1″");
  await page.evaluate(() => {
    const original = File.prototype.arrayBuffer;
    File.prototype.arrayBuffer = function () {
      File.prototype.arrayBuffer = original;
      return new Promise<ArrayBuffer>((_, reject) => {
        window.addEventListener(
          "reject-voice",
          () => reject(new Error("read failed")),
          { once: true },
        );
      });
    };
  });
  const micCount = await page.locator("html").getAttribute("data-mic-requests");
  await voice.getByRole("button", { name: "Send voice message" }).click();
  await page.getByTestId("conversation-row-acc_self_aaaa1111").click();
  await openBobDm(page);
  await page.evaluate(() => window.dispatchEvent(new Event("reject-voice")));
  await expect(voice.getByTestId("voice-message")).toContainText("1″");
  await expect(page.locator("html")).toHaveAttribute(
    "data-mic-requests",
    micCount!,
  );
  await voice.getByRole("button", { name: "Send voice message" }).click();
  await expect(voice).toHaveCount(0);
  await expect(bubble).toHaveCount(2);
  await openVoice();
  await expect(voice.getByRole("timer")).toHaveText("0:01");
  await page.getByTestId("conversation-row-acc_self_aaaa1111").click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
  await openBobDm(page);
  await expect(voice.getByTestId("voice-message")).toHaveCount(1);
  await expect(page.getByTestId("voice-message")).toHaveCount(3);
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
});

test("Mac voice input keeps partial text local, inserts once and sends only the chosen form", async ({
  page,
}) => {
  await fakeMicrophone(page);
  await page.addInitScript(() =>
    Object.defineProperty(navigator, "userAgent", {
      value: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)",
    }),
  );
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      if (cmd !== "voice_input") return invoke(cmd, args);
      if (
        document.documentElement.dataset.unsupported &&
        String(args.action).startsWith("start:")
      )
        return "!unsupported";
      if (
        args.action === "append" &&
        Array.isArray(args.pcm) &&
        args.pcm.length > 0
      )
        return "partial speech";
      if (args.action === "finish") return "final speech";
      return "";
    };
  });
  const input = page.getByTestId("composer-input");
  await input.fill("hello");
  await page.getByTestId("composer-voice").click();
  const voice = page.getByTestId("voice-capture-dialog");
  await voice.getByRole("button", { name: "Voice input", exact: true }).click();
  await expect(voice).toContainText("partial speech");
  await expect(input).toHaveValue("hello");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(input).toHaveValue("hello final speech");
  await expect(input).toBeFocused();
  await expect(page.locator("html")).toHaveAttribute("data-mic-requests", "1");
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
  await voice.getByRole("button", { name: "Send original audio" }).click();
  await expect(input).toHaveValue("hello");
  await expect(voice).toHaveCount(0);
  await input.focus();
  await expect(input).toBeFocused();
  await page.keyboard.down("Meta");
  await page.keyboard.down("Shift");
  await page.keyboard.down("KeyM");
  await expect(voice).toContainText("partial speech");
  await page.keyboard.up("KeyM");
  await page.keyboard.up("Shift");
  await page.keyboard.up("Meta");
  await expect(input).toHaveValue("hello final speech");
  await input.press("Enter");
  await expect(voice).toHaveCount(0);
  await expect(input).toHaveValue("");
  await expect(
    page.getByText("hello final speech", { exact: true }).first(),
  ).toBeVisible();

  await input.fill("before after");
  await input.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(7, 7));
  await page.getByTestId("composer-voice").click();
  await expect(voice).toContainText("partial speech");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(input).toHaveValue("before final speech after");
  await input.press("Meta+z");
  await expect(input).toHaveValue("before after");
  await voice.getByRole("button", { name: "Remove audio, keep text" }).click();
  await expect(voice).toHaveCount(0);
  await page.getByTestId("composer-voice").click();
  await expect(voice).toContainText("partial speech");
  await page.keyboard.press("Escape");
  await expect(voice).toHaveCount(0);
  await expect(input).toHaveValue("before after");
  await page.evaluate(() => {
    document.documentElement.dataset.unsupported = "1";
  });
  await page.getByTestId("composer-voice").click();
  await expect(voice.getByRole("alert")).toContainText(
    "On-device recognition is unavailable",
  );
  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(
    voice.getByRole("button", { name: "Send voice message" }),
  ).toBeEnabled();
  await expect(input).toHaveValue("before after");
  const requests = await page.locator("html").getAttribute("data-mic-requests");
  await page.evaluate(() => {
    delete document.documentElement.dataset.unsupported;
  });
  await voice.getByRole("button", { name: /Voice input.*Retry/ }).click();
  await expect(input).toHaveValue("before after final speech");
  await expect(page.locator("html")).toHaveAttribute(
    "data-mic-requests",
    requests!,
  );
});
