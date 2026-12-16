import { expect, test } from "./tauri-mock";
import { enterChat, openBobDm } from "./helpers/session";

test("voice recording supports cancel, failed replacement, review and explicit send", async ({
  page,
}) => {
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
