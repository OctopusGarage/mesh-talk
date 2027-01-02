import { openSidebarMenuAction } from "./helpers/sidebar-actions";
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
  // A busy renderer or a late observer can skip a whole second.
  const waitForRecording = async (minimumSeconds: number) => {
    const timer = voice.getByRole("timer");
    await expect
      .poll(async () => {
        const readings = await timer.allInnerTexts();
        if (readings.length !== 1) return -1;
        const text = readings[0];
        if (text === "1:00") return 60;
        return /^0:[0-5]\d$/u.test(text) ? Number(text.slice(2)) : -1;
      })
      .toBeGreaterThanOrEqual(minimumSeconds);
  };

  await expect(
    voice.getByRole("button", { name: "Stop recording" }),
  ).toBeVisible();
  await waitForRecording(1);
  await voice.getByRole("button", { name: "Cancel" }).click();
  await voice.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(voice).toHaveCount(0);
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );

  await openVoice();

  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await waitForRecording(2);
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
  await waitForRecording(1);
  await expect(
    voice.getByRole("button", { name: "Send voice message" }),
  ).toBeDisabled();
  await voice.getByRole("button", { name: "Stop recording" }).press("Enter");
  await expect(voice.getByTestId("voice-message")).toBeFocused();
  // The recorder rounds elapsed time, while the live timer shows whole seconds.
  const originalTake = await voice.getByTestId("voice-message").innerText();
  expect(originalTake).toMatch(/^[1-9]\d*″$/u);
  const originalSeconds = Number.parseInt(originalTake, 10);
  await voice.getByRole("button", { name: "Record again" }).click();
  await waitForRecording(originalSeconds + 1);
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
  await expect(takes.first()).toHaveAccessibleName(/Previous recording.*Play/);
  await expect(takes.last()).toHaveAccessibleName(/New recording.*Play/);
  await expect(takes.first()).toHaveText(originalTake);
  const replacementTake = await takes.last().innerText();
  expect(replacementTake).toMatch(/^[1-9]\d*″$/u);
  expect(Number.parseInt(replacementTake, 10)).toBeGreaterThan(originalSeconds);
  await takes.first().press("Enter");
  await expect(takes.first()).toHaveAccessibleName(/Previous recording.*Pause/);
  await takes.last().press("Enter");
  await expect(takes.last()).toHaveAccessibleName(/Pause/);
  await expect(voice.locator("audio")).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(takes).toHaveCount(2);
  await expect(voice.locator("audio")).toHaveCount(0);
  await voice.getByRole("button", { name: "Restore previous" }).click();
  await expect(voice.getByTestId("voice-message")).toBeFocused();
  await expect(voice.getByTestId("voice-message")).toHaveText(originalTake);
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
  await expect(voice.getByTestId("voice-message")).toHaveText(originalTake);
  await expect(page.locator("html")).toHaveAttribute(
    "data-mic-requests",
    micCount!,
  );
  await voice.getByRole("button", { name: "Send voice message" }).click();
  await expect(voice).toHaveCount(0);
  await expect(bubble).toHaveCount(2);
  await openVoice();
  await waitForRecording(1);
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
      if (args.action === "finish") {
        if (document.documentElement.dataset.delaySpeech) {
          await new Promise<void>((resolve) => {
            window.addEventListener("resolve-speech", () => resolve(), {
              once: true,
            });
            document.documentElement.dataset.delaySpeech = "waiting";
          });
        }
        return "final speech";
      }
      return "";
    };
  });
  const input = page.getByTestId("composer-input");
  await page.getByTestId("composer-voice").click();
  const first = page.getByTestId("voice-capture-dialog");
  await expect(
    first.getByRole("button", { name: "Transcribe this take" }),
  ).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await first.getByRole("button", { name: "Stop recording" }).click();
  await first.getByRole("button", { name: "Transcribe recording" }).click();
  await expect(input).toHaveValue("final speech");
  await first.getByRole("combobox").selectOption("zh-CN");
  await first.getByRole("button", { name: "Transcribe again" }).click();
  await expect(
    first.getByRole("button", { name: "Send original audio" }),
  ).toBeEnabled();
  await expect(input).toHaveValue("final speech");
  await input.fill("keep edits");
  await input.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(0, 4));
  await first.getByRole("button", { name: "Transcribe again" }).click();
  await first.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(input).toHaveValue("keep edits");
  await first.getByRole("button", { name: "Transcribe again" }).click();
  await first.getByRole("button", { name: "Insert at cursor" }).click();
  await expect(input).toHaveValue("keep final speech edits");
  await first.getByRole("button", { name: "Send original audio" }).click();
  await expect(input).toHaveValue("keep edits");
  await expect(first).toHaveCount(0);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await page.getByTestId("settings-nav-general").click();
  await expect(page.locator("#setting-speech-auto")).toHaveAttribute(
    "aria-checked",
    "false",
  );
  await page.locator("#setting-speech-language").selectOption("en-US");
  await expect(page.locator("#setting-speech-language")).toHaveValue("en-US");
  await page.locator("#setting-speech-auto").click();
  await expect(page.locator("#setting-speech-auto")).toHaveAttribute(
    "aria-checked",
    "true",
  );
  await page.keyboard.press("Escape");
  await input.fill("hello");
  await page.getByTestId("composer-voice").click();
  const voice = page.getByTestId("voice-capture-dialog");

  await expect(voice).toContainText("partial speech");
  await expect(input).toHaveValue("hello");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(input).toHaveValue("hello final speech");
  await expect(input).toBeFocused();
  await input.dispatchEvent("keydown", {
    key: "Enter",
    code: "Enter",
    repeat: true,
    bubbles: true,
    cancelable: true,
  });
  await expect(input).toHaveValue("hello final speech");
  await expect(page.locator("html")).toHaveAttribute("data-mic-requests", "2");
  await expect(page.locator("html")).toHaveAttribute(
    "data-voice-track",
    "ended",
  );
  await page.getByTestId("conversation-row-acc_self_aaaa1111").click();
  await expect(voice).toHaveCount(0);
  await openBobDm(page);
  await expect(input).toHaveValue("hello final speech");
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
  await input.evaluate((el) => {
    const data = new DataTransfer();
    data.items.add(new File(["staged"], "keep.txt", { type: "text/plain" }));
    el.dispatchEvent(
      new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        clipboardData: data,
      }),
    );
  });
  const pending = page.getByTestId("composer-pending-files");
  await expect(pending).toContainText("keep.txt");
  await expect(page.getByTestId("composer-send")).toHaveAccessibleName(
    "Send text",
  );
  await input.press("Enter");
  await expect(voice).toHaveCount(0);
  await expect(pending).toContainText("keep.txt");
  await pending.getByRole("button").click();
  await expect(input).toHaveValue("");
  await expect(
    page.getByText("hello final speech", { exact: true }).first(),
  ).toBeVisible();

  await input.fill("before after");
  await input.evaluate((el: HTMLTextAreaElement) => el.setSelectionRange(0, 7));
  await page.getByTestId("composer-voice").click();
  await expect(voice).toContainText("partial speech");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(input).toHaveValue("before final speech after");
  await voice
    .getByRole("button", { name: "Send original audio" })
    .press("Escape");
  await expect(input).toHaveValue("before final speech after");
  await expect(voice.getByTestId("voice-message")).toBeVisible();
  const remove = voice.getByRole("button", { name: "Remove audio, keep text" });
  await remove.click();
  await expect(page.getByTestId("composer-send")).toBeDisabled();
  await input.press("Enter");
  await expect(input).toHaveValue("before final speech after");
  await voice.getByRole("button", { name: "Cancel" }).press("Escape");
  await expect(remove).toBeFocused();
  await remove.click();
  await voice.getByRole("button", { name: "Cancel" }).click();
  await expect(remove).toBeFocused();
  await input.press("Meta+z");
  await expect(input).toHaveValue("before after");
  await voice.getByRole("button", { name: "Remove audio, keep text" }).click();
  await expect(input).toHaveValue("before after");
  await voice.getByRole("button", { name: "Remove audio, keep text" }).click();
  await expect(voice).toHaveCount(0);
  await expect(input).toBeFocused();
  await page.getByTestId("composer-voice").click();
  await expect(voice).toContainText("partial speech");
  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await page.keyboard.press("Escape");
  await voice.getByRole("button", { name: "Discard", exact: true }).click();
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
  await voice.getByRole("button", { name: "Transcribe recording" }).click();
  await expect(input).toHaveValue("before after final speech");
  await expect(page.locator("html")).toHaveAttribute(
    "data-mic-requests",
    requests!,
  );

  await input.fill("independent edit");
  await voice.getByRole("button", { name: "Record again" }).click();
  await expect(voice.getByRole("timer")).toBeVisible();
  await expect(input).toBeHidden();
  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(voice.getByTestId("voice-message")).toHaveCount(2);
  await voice
    .getByRole("button", { name: "Restore previous", exact: true })
    .press("Enter");
  await expect(remove).toBeFocused();
  await expect(input).toBeVisible();
  await expect(input).toHaveValue("independent edit");
  await voice.getByRole("button", { name: "Record again" }).click();
  await expect(voice.getByRole("timer")).toBeVisible();
  await expect(page.locator("html")).toHaveAttribute("data-voice-bytes", "1");
  await voice.getByRole("button", { name: "Stop recording" }).click();
  await expect(voice).toContainText("The other recording will be removed");
  await voice
    .getByRole("button", { name: "Keep new", exact: true })
    .press("Enter");
  await expect(voice.getByTestId("voice-message")).toBeFocused();
  await page.evaluate(() => {
    document.documentElement.dataset.delaySpeech = "1";
  });
  await voice.getByRole("button", { name: "Transcribe recording" }).click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-delay-speech",
    "waiting",
  );
  await expect(
    voice.getByRole("button", { name: "Send voice message" }),
  ).toBeDisabled();
  const preview = voice.getByTestId("voice-message");
  await preview.focus();
  await page.evaluate(() => {
    window.dispatchEvent(new Event("resolve-speech"));
  });
  await expect(input).toHaveValue("independent edit final speech");
  await expect(preview).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(preview).toHaveAccessibleName(/Pause/);
  await expect(input).toHaveValue("independent edit final speech");
  await input.evaluate((el) => {
    el.parentElement!.style.maxWidth = "320px";
    document.documentElement.style.fontSize = "20px";
  });
  await expect(input).toBeVisible();
  await expect(page.getByTestId("composer-send")).toBeInViewport();
  expect(
    await input.evaluate(
      (el) =>
        el.parentElement!.scrollWidth <= el.parentElement!.clientWidth &&
        el.clientWidth >= 100,
    ),
  ).toBe(true);
  const include = voice.getByRole("checkbox", { name: "Include text" });
  await input.fill("unrelated to transcript");
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await expect(preview).toBeVisible();
  await include.check();
  const caption = voice.getByRole("textbox", { name: "Include text" });
  const original = await caption.inputValue();
  await input.fill("separate draft");
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await expect(include).toBeChecked();
  await expect(caption).toHaveValue(original);
  await caption.fill("corrected caption");
  await input.fill("unrelated message");
  await page.getByTestId("composer-send").click();
  await expect(input).toHaveValue("");
  await expect(caption).toHaveValue("corrected caption");
  await include.uncheck();
  await input.fill("edited after transcription");
  await voice.getByRole("button", { name: "Send original audio" }).click();
  await expect(input).toHaveValue("edited after transcription");
});
