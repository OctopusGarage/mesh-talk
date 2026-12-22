// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { Composer } from "./Composer";
import { useChat } from "@/store/chat";
import { packMetadata, usePacks } from "@/store/packs";
import type { StickerPack } from "@/lib/pack";
const directList = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  invoke: directList,
}));
vi.mock("@/lib/motion", async (original) => ({
  ...(await original<typeof import("@/lib/motion")>()),
  useMotionOK: () => false,
}));
let root: Root;
let host: HTMLDivElement;
const send = vi.fn<(text: string) => boolean | Promise<boolean>>(() => true);
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((yes) => {
    resolve = yes;
  });
  return { promise, resolve };
}
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  send.mockReset().mockReturnValue(true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
async function render(key = "alice:peer", admissionPending = false) {
  await act(async () =>
    root.render(
      createElement(Composer, {
        key,
        onSend: send,
        admissionPending,
        initialDraft: "Please send the document tomorrow.",
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
}
async function click() {
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click(),
  );
}
async function edit(text: string) {
  await act(async () => {
    const input = host.querySelector("textarea")!;
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("retains the draft when durable admission rejects", async () => {
  const admission = deferred<boolean>();
  send.mockReturnValue(admission.promise);
  await render();
  await click();
  expect(send).toHaveBeenCalledTimes(1);
  expect(host.querySelector("textarea")!.value).toBe(
    "Please send the document tomorrow.",
  );
  expect(
    host.querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .disabled,
  ).toBe(true);
  await act(async () => admission.resolve(false));
  expect(host.querySelector("textarea")!.value).toBe(
    "Please send the document tomorrow.",
  );
  expect(
    host.querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .disabled,
  ).toBe(false);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(send).toHaveBeenCalledTimes(1);
  const retry = deferred<boolean>();
  send.mockReturnValueOnce(retry.promise);
  await click();
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.querySelector('[role="status"]')).not.toBeNull();
  await act(async () => retry.resolve(true));
  expect(host.querySelector("textarea")!.value).toBe("");
});
it("clears only after durable admission succeeds", async () => {
  const admission = deferred<boolean>();
  send.mockReturnValue(admission.promise);
  await render();
  await click();
  await click();
  expect(host.querySelector("textarea")!.value).not.toBe("");
  await act(async () => admission.resolve(true));
  expect(host.querySelector("textarea")!.value).toBe("");
  expect(send).toHaveBeenCalledTimes(1);
});
it("preserves edited drafts after an earlier admission succeeds", async () => {
  const admission = deferred<boolean>();
  send.mockReturnValue(admission.promise);
  await render();
  await click();
  await edit("Keep this new draft.");
  await act(async () => admission.resolve(true));
  expect(host.querySelector("textarea")!.value).toBe("Keep this new draft.");
});
it("reports an earlier rejection without replacing new edits", async () => {
  const admission = deferred<boolean>();
  send.mockReturnValue(admission.promise);
  await render();
  await click();
  await edit("Keep these edits.");
  await act(async () => admission.resolve(false));
  expect(host.querySelector("textarea")!.value).toBe("Keep these edits.");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
});
it("keeps a draft when durable admission throws", async () => {
  send.mockRejectedValueOnce(new Error("policy changed"));
  await render();
  await click();
  expect(host.querySelector("textarea")!.value).not.toBe("");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
});

it.each(["bob:peer", "alice:another-peer"])(
  "does not clear a replacement draft when durable admission resolves for %s",
  async (key) => {
    const admission = deferred<boolean>();
    send.mockReturnValue(admission.promise);
    await render();
    await click();
    await render(key);
    await act(async () => admission.resolve(true));
    expect(host.querySelector("textarea")!.value).toBe(
      "Please send the document tomorrow.",
    );
    expect(send).toHaveBeenCalledTimes(1);
  },
);

it("blocks re-admission when a remounted composer inherits a pending conversation send", async () => {
  await render("alice:peer", true);
  expect(
    host.querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .disabled,
  ).toBe(true);
  await click();
  expect(send).not.toHaveBeenCalled();
  expect(host.querySelector("textarea")!.value).toBe(
    "Please send the document tomorrow.",
  );
});
it("does not apply an external clear after its draft guard becomes stale", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "Replacement draft",
        placeholder: "Message",
        mentionNames: [],
        prefill: { text: "", n: 1, applyIf: () => false },
      }),
    ),
  );
  expect(host.querySelector("textarea")!.value).toBe("Replacement draft");
});

it.each([
  { isComposing: true, keyCode: 13 },
  { isComposing: false, keyCode: 229 },
])(
  "retains IME-confirmed text for $isComposing/$keyCode until a separate Enter",
  async (ime) => {
    await render();
    await edit("你好");
    const input = host.querySelector("textarea")!;
    await act(async () => {
      input.dispatchEvent(
        new CompositionEvent("compositionend", { bubbles: true, data: "你好" }),
      );
    });
    const confirm = new KeyboardEvent("keydown", {
      key: "Enter",
      code: "Enter",
      bubbles: true,
      cancelable: true,
      ...ime,
    });
    await act(async () => {
      input.dispatchEvent(confirm);
    });
    expect(send).not.toHaveBeenCalled();
    expect(input.value).toBe("你好");
    expect(confirm.defaultPrevented).toBe(false);

    await act(async () => {
      input.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Enter",
          code: "Enter",
          keyCode: 13,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
    expect(send).toHaveBeenCalledExactlyOnceWith("你好");
    expect(input.value).toBe("");
  },
);

it("retains protection on rejection and resets it after acceptance", async () => {
  await render();
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-protection"]')!
      .click(),
  );
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>(
        '[data-testid="composer-protection-authenticate"]',
      )!
      .click(),
  );
  const selected = () =>
    host.textContent?.includes("Text & images · hides after 30 seconds");
  send.mockReturnValueOnce(false);
  await click();
  expect(send).toHaveBeenLastCalledWith(
    "Please send the document tomorrow.",
    "authenticate",
  );
  expect(selected()).toBe(true);
  await click();
  expect(selected()).toBe(false);
});

it.each([true, false])(
  "synchronizes accepted clear after remount only while its owning revision is current (%s)",
  async (current) => {
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          initialDraft: "Accepted original",
          initialProtection: "click",
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
    if (!current) await edit("Replacement draft");
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          initialDraft: "",
          initialProtection: undefined,
          acceptedClear: { n: 1, applyIf: () => current },
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
    expect(host.querySelector("textarea")!.value).toBe(
      current ? "" : "Replacement draft",
    );
    expect(
      host.textContent?.includes("Text & images · hides after 30 seconds"),
    ).toBe(!current);
  },
);

it.each(["own admission", "parent admission", "same event loop"])(
  "prevents an already-open protection picker from changing mode during %s",
  async (kind) => {
    const admission = deferred<boolean>();
    const changed = vi.fn();
    send.mockReturnValue(admission.promise);
    const renderPicker = async (admissionPending = false) =>
      act(async () =>
        root.render(
          createElement(Composer, {
            onSend: send,
            initialDraft: "Private draft",
            initialProtection: "click",
            admissionPending,
            onProtectionChange: changed,
            placeholder: "Message",
            mentionNames: [],
          }),
        ),
      );
    await renderPicker();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[data-testid="composer-protection"]',
        )!
        .click(),
    );
    const choice = () =>
      document.querySelector<HTMLButtonElement>(
        '[data-testid="composer-protection-authenticate"]',
      )!;
    const openedChoice = choice();
    expect(openedChoice.disabled).toBe(false);
    if (kind === "parent admission") await renderPicker(true);
    else if (kind === "same event loop") {
      await act(async () => {
        host
          .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
          .click();
        choice().click();
      });
    } else await click();
    if (kind !== "same event loop") {
      const pendingChoice = choice();
      // Radix may dismiss the popover when its focused trigger becomes disabled.
      // Any radio still mounted must be disabled; a dismissed one cannot act.
      if (pendingChoice) expect(pendingChoice.disabled).toBe(true);
      else expect(openedChoice.isConnected).toBe(false);
      await act(async () => (pendingChoice ?? openedChoice).click());
    }
    expect(changed).not.toHaveBeenCalled();
    expect(host.querySelector("textarea")!.value).toBe("Private draft");
    if (kind === "parent admission") {
      await renderPicker(false);
      expect(choice().disabled).toBe(false);
      await act(async () => choice().click());
      expect(changed).toHaveBeenCalledExactlyOnceWith("authenticate");
    } else {
      expect(send).toHaveBeenCalledExactlyOnceWith("Private draft", "click");
      await act(async () => admission.resolve(true));
      expect(changed).toHaveBeenCalledExactlyOnceWith(undefined);
      expect(host.querySelector("textarea")!.value).toBe("");
    }
  },
);

it("composes literal code without Enter sending and retains it after rejection", async () => {
  send.mockReturnValue(false);
  await render();
  const entry = host.querySelector<HTMLButtonElement>(
    '[data-testid="composer-code"]',
  )!;
  await act(async () => entry.click());
  expect(
    host.querySelector('[data-testid="composer-code-exit"]'),
  ).not.toBeNull();
  const input = host.querySelector<HTMLTextAreaElement>("textarea")!;
  const code = "  @alice\n\t<script>https://example.com</script>\n\n```\n";
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, code);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    input.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Enter",
        bubbles: true,
        cancelable: true,
      }),
    ),
  );
  expect(send).not.toHaveBeenCalled();
  await click();
  expect(send.mock.calls[0][0]).toBe("````\n" + code + "\n````");
  expect(input.value).toBe(code);
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
});

it("does not send an empty code block", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "```\n  \n```",
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  await click();
  expect(send).not.toHaveBeenCalled();
});

it("restores code mode and language from the existing draft and clears after acceptance", async () => {
  const changed = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "```rust\n  fn main() {}\n\n```",
        onDraftChange: changed,
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  expect(host.querySelector("textarea")!.value).toBe("  fn main() {}\n");
  const language = host.querySelector<HTMLSelectElement>("select")!;
  expect(language.value).toBe("rust");
  await act(async () => {
    language.value = "python";
    language.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(changed).toHaveBeenLastCalledWith("```python\n  fn main() {}\n\n```");
  await click();
  expect(send).toHaveBeenCalledWith("```python\n  fn main() {}\n\n```");
  expect(host.querySelector("textarea")!.value).toBe("");
  expect(host.querySelector("select")).toBeNull();
});

it("returns to ordinary text without losing the code draft", async () => {
  const changed = vi.fn();
  const code = "  first\n\tsecond\n";
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "```rust\n" + code + "\n```",
        onDraftChange: changed,
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-code-exit"]')!
      .click(),
  );
  expect(host.querySelector("textarea")!.value).toBe(code);
  expect(host.querySelector("select")).toBeNull();
  expect(changed).toHaveBeenLastCalledWith(code);
  expect(document.activeElement).toBe(host.querySelector("textarea"));
});

it("keeps code paste on the native text path instead of staging clipboard files", async () => {
  const pasteFiles = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "```\nx\n```",
        onPasteFiles: pasteFiles,
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: { files: [new File(["x"], "code.png", { type: "image/png" })] },
  });
  await act(async () => host.querySelector("textarea")!.dispatchEvent(event));
  expect(event.defaultPrevented).toBe(false);
  expect(pasteFiles).not.toHaveBeenCalled();
  expect(host.querySelector("textarea")!.value).toBe("x");
});

it("lets a writer edit active protection without changing the draft", async () => {
  const changeExpiry = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "Keep this draft",
        placeholder: "Message",
        mentionNames: [],
        initialProtection: "authenticate",
        expiryDurationMs: 60_000,
        onExpiryDurationChange: changeExpiry,
      }),
    ),
  );
  const buttonWithText = (text: string) =>
    Array.from(host.querySelectorAll("button")).find((button) =>
      button.textContent?.includes(text),
    )!;
  await act(async () => buttonWithText("Verify to view").click());
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>(
        '[data-testid="composer-protection-click"]',
      )!
      .click(),
  );
  expect(buttonWithText("Click to view")).toBeDefined();
  expect(host.querySelector("textarea")!.value).toBe("Keep this draft");
});

it("reopens an active expiry and clears it without disturbing the draft", async () => {
  const changeExpiry = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "Keep this draft",
        placeholder: "Message",
        mentionNames: [],
        expiryDurationMs: 60_000,
        onExpiryDurationChange: changeExpiry,
      }),
    ),
  );
  const summary = Array.from(host.querySelectorAll("button")).find((button) =>
    button.textContent?.includes("1 min"),
  );
  await act(async () => summary!.click());
  const choices = Array.from(
    document.querySelectorAll<HTMLButtonElement>(
      "fieldset button[aria-pressed]",
    ),
  );
  expect(
    choices.map((choice) => choice.getAttribute("aria-pressed") === "true"),
  ).toEqual([false, true, false, false, false]);
  await act(async () => choices[0].click());
  expect(changeExpiry).toHaveBeenCalledExactlyOnceWith(null);
  expect(host.querySelector("textarea")!.value).toBe("Keep this draft");
});

it("moves keyboard focus through tools, both expression tabs and screenshot choices", async () => {
  const captureScreenshot = vi.fn();
  const openCamera = vi.fn();
  const chooseImage = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        onSendSticker: vi.fn(),
        onScreenshot: captureScreenshot,
        onCamera: openCamera,
        onImage: chooseImage,
        screenshotAvailable: true,
        initialProtection: "click",
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  const button = (id: string) =>
    host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
  const activate = async (id: string, detail = 0) => {
    await act(async () => {
      button(id).dispatchEvent(
        new MouseEvent("click", { bubbles: true, detail }),
      );
    });
  };
  const key = async (id: string, value: string) => {
    await act(async () => {
      button(id).dispatchEvent(
        new KeyboardEvent("keydown", { bubbles: true, key: value }),
      );
    });
  };
  const restoredFocus = async (id: string) => {
    // Radix restores focus asynchronously after removing a popover. Opening the
    // next one first lets that stale restoration dismiss the new popover.
    await vi.waitFor(() => expect(document.activeElement).toBe(button(id)));
  };
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[aria-label="Normal"]')!
      .click(),
  );
  expect(document.activeElement).toBe(host.querySelector("textarea"));
  await activate("composer-more-tools");
  expect(button("composer-screenshot")).not.toBeNull();
  expect(button("composer-camera-menu")).not.toBeNull();
  await activate("composer-screenshot");
  expect(
    document.querySelector('[data-testid="screenshot-now"]'),
  ).not.toBeNull();
  expect(
    document.querySelector('[data-testid="screenshot-hidden"]'),
  ).not.toBeNull();
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="screenshot-now"]')!
      .click(),
  );
  expect(captureScreenshot).toHaveBeenCalledExactlyOnceWith(false);
  await restoredFocus("composer-screenshot");
  await activate("composer-screenshot");
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="screenshot-hidden"]')!
      .click(),
  );
  expect(captureScreenshot).toHaveBeenNthCalledWith(2, true);
  await restoredFocus("composer-screenshot");
  await activate("composer-camera-menu");
  await vi.waitFor(() =>
    expect(
      document.querySelector('[data-testid="composer-camera"]'),
    ).not.toBeNull(),
  );
  await vi.waitFor(() =>
    expect(
      document.querySelector('[data-testid="composer-image"]'),
    ).not.toBeNull(),
  );
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="composer-image"]')!
      .click(),
  );
  expect(chooseImage).toHaveBeenCalledOnce();
  await vi.waitFor(() =>
    expect(document.querySelector('[data-testid="composer-image"]')).toBeNull(),
  );
  await restoredFocus("composer-camera-menu");
  await activate("composer-camera-menu");
  await vi.waitFor(() =>
    expect(
      document.querySelector('[data-testid="composer-camera"]'),
    ).not.toBeNull(),
  );
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="composer-camera"]')!
      .click(),
  );
  expect(openCamera).toHaveBeenCalledOnce();
  await restoredFocus("composer-camera-menu");
  await activate("composer-emoji");
  await key("composer-emoji-tab", "Shift");
  await key("composer-emoji-tab", "ArrowLeft");
  expect(button("composer-stickers").getAttribute("aria-selected")).toBe(
    "true",
  );
  await key("composer-stickers", "Shift");
  await key("composer-stickers", "ArrowRight");
  expect(button("composer-emoji-tab").getAttribute("aria-selected")).toBe(
    "true",
  );
  await activate("composer-emoji");
  await activate("composer-emoji", 1);
  expect(button("composer-emoji").getAttribute("aria-expanded")).toBe("true");
});

it.each(["protection", "expiry"])(
  "restores the %s trigger when a writer dismisses its choices",
  async (tool) => {
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
          onExpiryDurationChange: vi.fn(),
        }),
      ),
    );
    const byId = (id: string) =>
      host.querySelector<HTMLButtonElement>(`[data-testid="composer-${id}"]`)!;
    await act(async () => byId(tool).click());
    await act(async () =>
      document.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      ),
    );
    await vi.waitFor(() => expect(document.activeElement).toBe(byId(tool)));
    expect(byId(tool).getAttribute("aria-expanded")).toBe("false");
  },
);

it("can revert protection to normal from the picker", async () => {
  const changed = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: [],
        initialProtection: "click",
        onProtectionChange: changed,
      }),
    ),
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-protection"]')!
      .click(),
  );
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>(
        '[data-testid="composer-protection-normal"]',
      )!
      .click(),
  );
  expect(changed).toHaveBeenCalledExactlyOnceWith(undefined);
});

it("keeps stickers open during IME Escape and refocuses the draft after sending", async () => {
  const previous = usePacks.getState();
  const cats: StickerPack = {
    format: 1,
    id: "cats",
    name: "Cats",
    kind: "sticker",
    version: "1.0.0",
    stickers: [{ id: "wave", label: "Wave", fallback: "👋", url: "" }],
  };
  const onSendSticker = vi.fn();
  usePacks.setState({
    packs: [packMetadata(cats)],
    readPack: async () => cats,
  });
  try {
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          onSendSticker,
          initialDraft: "Keep writing",
          mentionNames: [],
          placeholder: "Message",
        }),
      ),
    );
    const button = (id: string) =>
      host.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
    await act(async () => button("composer-emoji").click());
    await act(async () => button("composer-stickers").click());
    await act(async () => {
      await import("./StickerPicker");
    });
    const option = button("sticker-option-pack:cats:wave");
    option.focus();
    await act(async () =>
      option.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          isComposing: true,
        }),
      ),
    );
    expect(document.activeElement).toBe(option);
    await act(async () => option.click());
    expect(onSendSticker).toHaveBeenCalledExactlyOnceWith(
      "pack:cats:wave",
      "👋",
    );
    expect(host.querySelector('[data-testid="sticker-panel"]')).toBeNull();
    const input = host.querySelector("textarea")!;
    expect(document.activeElement).toBe(input);
    expect(input.value).toBe("Keep writing");
  } finally {
    await act(async () => usePacks.setState(previous, true));
  }
});

it("keeps voice beside Send and scopes plaintext to one file or folder choice", async () => {
  const file = vi.fn();
  const folder = vi.fn();
  const voice = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: [],
        onAttach: file,
        onAttachDirectory: folder,
        allowPlainTransfer: true,
        onVoice: voice,
        onCamera: vi.fn(),
        onImage: vi.fn(),
      }),
    ),
  );
  const control = (id: string) =>
    document.querySelector<HTMLElement>(`[data-testid="composer-${id}"]`)!;
  const press = (id: string) => act(async () => control(id).click());
  expect(control("voice").nextElementSibling).toBe(control("send"));
  await press("voice");
  expect(voice).toHaveBeenCalledOnce();
  await press("more-tools");
  for (const action of ["attachments", "attach-directory", "attach"]) {
    await press("attachments");
    expect(control("camera")).toBeNull();
    expect(control("image")).toBeNull();
    expect(control("transfer-settings").textContent).toContain(
      "Standard · Encrypted",
    );
    expect(control("mode-encrypted")).toBeNull();
    await press("transfer-settings");
    expect((control("mode-encrypted") as HTMLInputElement).checked).toBe(true);
    await press("mode-plain");
    await press("transfer-settings");
    expect(control("transfer-settings").textContent).toContain(
      "Standard · Unencrypted",
    );
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Public data only",
    );
    await press(action);
    await vi.waitFor(() =>
      expect(document.activeElement).toBe(control("attachments")),
    );
  }
  expect(folder).toHaveBeenCalledExactlyOnceWith("plainTcp");
  expect(file).toHaveBeenCalledExactlyOnceWith("plainTcp");
  await press("attachments");
  await press("attach");
  expect(file).toHaveBeenLastCalledWith();
});

it("offers direct transfer only for eligible private files and resets on dismissal", async () => {
  const control = (id: string) =>
    document.querySelector<HTMLInputElement>(`[data-testid="composer-${id}"]`);
  const press = (id: string) => act(async () => control(id)!.click());
  directList.mockReset().mockResolvedValue([{ id: "device", name: "Bob" }]);
  for (const eligible of [true, false]) {
    await act(async () =>
      root.render(
        createElement(Composer, {
          key: String(eligible),
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
          onAttach: vi.fn(),
          onAttachDirectory: vi.fn(),
          allowPlainTransfer: true,
          directRecipient: eligible
            ? { owner: "me", account: "peer", name: "Bob" }
            : undefined,
        }),
      ),
    );
    await press("more-tools");
    await press("attachments");
    expect(control("mode-direct")).toBeNull();
    if (eligible) expect(directList).not.toHaveBeenCalled();
    await press("transfer-settings");
    if (eligible) {
      await press("mode-direct");
      expect(control("mode-direct")!.checked).toBe(true);
      expect(control("attach-directory")).toBeNull();
      const previous = useChat.getState().peers;
      directList.mockResolvedValue([]);
      await act(async () =>
        useChat.setState({
          peers: [
            {
              user_id: "device",
              account_id: "peer",
              name: "Bob",
              post_office: false,
              addr: "relay",
              directly_reachable: false,
            },
          ],
        }),
      );
      expect(control("mode-direct")!.disabled).toBe(true);
      expect(control("attach")).toBeNull();
      await press("mode-standard");
      expect(control("attach")!.disabled).toBe(false);
      await press("attachments");
      await act(async () => useChat.setState({ peers: previous }));
      await press("attachments");
      await press("transfer-settings");
      expect(control("mode-encrypted")!.checked).toBe(true);
      expect(control("mode-direct")!.disabled).toBe(true);
      await press("mode-direct");
      expect(control("mode-encrypted")!.checked).toBe(true);
    } else expect(control("mode-direct")).toBeNull();
    await press("attachments");
  }
});

it("offers direct transfer to another linked device without ordinary plaintext", async () => {
  directList.mockResolvedValue([{ id: "other", name: "My PC" }]);
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: [],
        onAttach: vi.fn(),
        allowPlainTransfer: false,
        directRecipient: {
          owner: "me",
          account: "my-account",
          name: "My devices",
        },
      }),
    ),
  );
  const control = (id: string) =>
    document.querySelector<HTMLInputElement>(`[data-testid="composer-${id}"]`);
  for (const id of ["more-tools", "attachments"])
    await act(async () => control(id)!.click());
  expect(control("mode-standard")).toBeNull();
  expect(control("mode-encrypted")).toBeNull();
  expect(control("mode-direct")?.disabled).toBe(false);
  await act(async () => control("mode-direct")!.click());
  expect(control("mode-encrypted")?.checked).toBe(true);
});

it("keeps direct controls mounted but requires a fresh result even after a route changes back", async () => {
  const { peers: previous, runEpoch } = useChat.getState();
  const peer = {
    account_id: "peer",
    name: "Bob",
    post_office: false,
    addr: "first",
    user_id: "one",
  };
  const other = { ...peer, user_id: "two" };
  const devices = [{ id: "one", name: "Laptop" }];
  const stale = deferred<typeof devices>();
  const current = deferred<typeof devices>();
  const control = (id: string) =>
    document.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!;
  try {
    useChat.setState({ peers: [peer, other] });
    directList
      .mockReset()
      .mockResolvedValueOnce(devices)
      .mockReturnValueOnce(stale.promise)
      .mockReturnValueOnce(current.promise);
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
          onAttach: vi.fn(),
          allowPlainTransfer: true,
          directRecipient: { owner: "me", account: "peer", name: "Bob" },
        }),
      ),
    );
    for (const id of [
      "composer-more-tools",
      "composer-attachments",
      "composer-transfer-settings",
      "composer-mode-direct",
    ])
      await act(async () => control(id).click());
    const pick = control("direct-pick");
    expect(pick.disabled).toBe(false);
    await act(async () => useChat.setState({ peers: [other, peer] }));
    expect(directList).toHaveBeenCalledTimes(1);
    await act(async () =>
      useChat.setState({ peers: [other, { ...peer, addr: "second" }] }),
    );
    expect(control("direct-pick")).toBe(pick);
    expect(pick.disabled).toBe(true);
    await act(async () => useChat.setState({ peers: [peer, other] }));
    await act(async () => stale.resolve([]));
    expect(control("direct-pick")).toBe(pick);
    expect(pick.disabled).toBe(true);
    await act(async () => pick.click());
    expect(directList).toHaveBeenCalledTimes(3);
    await act(async () => current.resolve(devices));
    expect(control("direct-pick")).toBe(pick);
    expect(pick.disabled).toBe(false);
    const replacement = deferred<typeof devices>();
    directList.mockReturnValueOnce(replacement.promise);
    await act(async () => useChat.setState({ runEpoch: runEpoch + 1 }));
    expect(control("direct-pick")).toBeNull();
    await act(async () => replacement.resolve([]));
    expect(control("composer-mode-direct").disabled).toBe(true);
  } finally {
    await act(async () => root.render(null));
    useChat.setState({ peers: previous, runEpoch });
  }
});
