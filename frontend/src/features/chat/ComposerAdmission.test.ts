// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { useDrafts } from "@/store/drafts";
import { AttachmentBatchError } from "./attachments/attachmentBatch";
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
it("reaches later multi-word names while leaving URL fragments untouched", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: [
          "Alex A",
          "Alex B",
          "Alex C",
          "Alex D",
          "Alex E",
          "Alex F",
          "Alex Chen",
        ],
      }),
    ),
  );
  await edit("https://example.com/@al");
  expect(host.querySelector('[role="listbox"]')).toBeNull();
  await edit("@Alex ");
  const input = host.querySelector("textarea")!;
  const key = (key: string) =>
    act(async () =>
      input.dispatchEvent(
        new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }),
      ),
    );
  expect(
    host.querySelector<HTMLButtonElement>('[role="option"]')!.tabIndex,
  ).toBe(-1);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[aria-label="Next suggestions"]')!
      .click(),
  );
  expect(host.querySelector('[role="option"]')?.textContent).toContain(
    "Alex Chen",
  );
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[aria-label="Previous suggestions"]')!
      .click(),
  );
  await key("ArrowUp");
  expect(
    host.querySelector('[role="option"][aria-selected=true]')?.textContent,
  ).toContain("Alex Chen");
  await key("Enter");
  expect(input.value).toBe("@Alex Chen ");
  expect(send).not.toHaveBeenCalled();
});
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
  await act(async () =>
    host.querySelector<HTMLButtonElement>("details button")!.click(),
  );
  expect(host.querySelector("textarea")!.value).toBe(
    "Keep these edits.\nPlease send the document tomorrow.",
  );
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(send).toHaveBeenCalledOnce();
});
it("restores verification before appending a protected rejection to a normal draft", async () => {
  const old = useDrafts.getState();
  const onProtectionChange = vi.fn();
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    texts: { first: "new" },
    protections: {},
    recovery: new Map([
      [
        "first",
        {
          files: [],
          rejected: [{ text: "private", protection: "authenticate" }],
        },
      ],
    ]),
  });
  try {
    await act(async () =>
      root.render(
        createElement(Composer, {
          draftScope: ["me", 3, "first"],
          onProtectionChange,
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
    await act(async () =>
      host.querySelector<HTMLButtonElement>("details button")!.click(),
    );
    expect(onProtectionChange).toHaveBeenCalledWith("authenticate");
    expect(send).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.render(null));
    useDrafts.setState(old, true);
  }
});
it("clears the batch warning when just the offending file is removed", async () => {
  const upload = vi
    .fn()
    .mockRejectedValue(
      new AttachmentBatchError(
        new Error("invalid"),
        0,
        "protectedMessage.unsupported",
        1,
      ),
    );
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        onPasteFiles: upload,
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  const e = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(e, "clipboardData", {
    value: { files: [new File(["a"], "ok.txt"), new File(["b"], "bad.txt")] },
  });
  await act(async () => host.querySelector("textarea")!.dispatchEvent(e));
  await click();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[aria-label*="bad.txt"]')!.click(),
  );
  expect(host.textContent).toContain("ok.txt");
  expect(host.querySelector('[role="alert"]')).toBeNull();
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
it("renders refreshed text and protection together in the mounted owned editor", async () => {
  const old = useDrafts.getState();
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    texts: { peer: "earlier" },
    protections: {},
  });
  try {
    await act(async () =>
      root.render(
        createElement(Composer, {
          draftScope: ["me", 3, "peer"],
          placeholder: "Message",
          mentionNames: [],
          onSend: send,
          onDraftChange: vi.fn(),
          onProtectionChange: vi.fn(),
        }),
      ),
    );
    const input = host.querySelector("textarea")!;
    expect(input.value).toBe("earlier");
    await act(async () =>
      useDrafts.setState({
        texts: { peer: "linked edit" },
        protections: { peer: "authenticate" },
      }),
    );
    expect(host.querySelector("textarea")).toBe(input);
    expect(input.value).toBe("linked edit");
    await click();
    expect(send).toHaveBeenCalledWith("linked edit", "authenticate");
  } finally {
    await act(async () => useDrafts.setState(old, true));
  }
});
it("keeps unsent text until recalled content is explicitly appended", async () => {
  const update = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "Unsent",
        placeholder: "Message",
        mentionNames: [],
        onDraftChange: update,
        prefill: { text: "Recalled", n: 1 },
      }),
    ),
  );
  expect(host.querySelector("textarea")!.value).toBe("Unsent");
  expect(update).not.toHaveBeenCalled();
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>("[data-testid=append-recalled]")!
      .click(),
  );
  expect(host.querySelector("textarea")!.value).toBe("Unsent\nRecalled");
  expect(send).not.toHaveBeenCalled();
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

it.each([0, 2, 4])(
  "keeps literal code and language when inserting emoji at %i",
  async (position) => {
    const changed = vi.fn();
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: send,
          onDraftChange: changed,
          initialDraft: "```rust\nabcd\n```",
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
    const input = host.querySelector("textarea")!;
    input.setSelectionRange(position, position);
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>('[data-testid="composer-emoji"]')!
        .click(),
    );
    const option = host.querySelector<HTMLButtonElement>(
      '[data-testid^="emoji-option-"]',
    )!;
    const emoji = option.dataset.testid!.slice("emoji-option-".length);
    await act(async () => option.click());
    expect(changed).toHaveBeenLastCalledWith(
      "```rust\n" +
        "abcd".slice(0, position) +
        emoji +
        "abcd".slice(position) +
        "\n```",
    );
    expect(
      host.querySelector('[data-testid="composer-code-exit"]'),
    ).not.toBeNull();
  },
);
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
      await import("./stickers/StickerPicker");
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

it("does not silently post as ordinary text while a restored reply is unavailable", async () => {
  const cancel = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "retained",
        pendingReplyId: "original",
        onCancelReply: cancel,
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  const input = host.querySelector("textarea")!;
  expect(host.textContent).toContain("Original message unavailable");
  await click();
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
  expect(input.value).toBe("retained");
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>(
        '[data-testid="composer-reply-banner"] button',
      )!
      .click(),
  );
  expect(cancel).toHaveBeenCalledOnce();
});
it("drops only capture failure feedback on editor retirement", async () => {
  const before = useDrafts.getState();
  const ordinary = { file: new File(["a"], "kept.txt"), key: 2 };
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    recovery: new Map([
      [
        "first",
        {
          files: [
            { file: new File(["b"], "shot.png"), capture: true, key: 1 },
            ordinary,
          ],
          rejected: [],
          fileFailure: { keys: [1], partial: false },
        },
      ],
    ]),
  });
  try {
    await act(async () =>
      root.render(
        createElement(Composer, {
          draftScope: ["me", 3, "first"],
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
    await act(async () => root.render(null));
    const row = useDrafts.getState().recovery.get("first");
    expect(row?.files).toEqual([ordinary]);
    expect(row?.fileFailure).toBeUndefined();
  } finally {
    useDrafts.setState(before, true);
  }
});
it("requires consent to retry an ordinary attachment under a different protection selection", async () => {
  const upload = vi.fn(async () => {});
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        onPasteFiles: upload,
        initialProtection: "authenticate",
        retainedPolicy: () => ({ expiryDurationMs: null }),
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: { files: [new File(["a"], "a.png", { type: "image/png" })] },
  });
  await act(async () => host.querySelector("textarea")!.dispatchEvent(event));
  await click();
  expect(upload).not.toHaveBeenCalled();
  const check = host.querySelector<HTMLInputElement>(
    '[data-testid="composer-pending-files"] input',
  )!;
  expect(document.activeElement).toBe(check);
  await act(async () => check.click());
  await click();
  expect(upload).toHaveBeenCalledOnce();
});
it("keeps a late file failure with its original chat until the attachment is dismissed", async () => {
  const old = useDrafts.getState();
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    recovery: new Map(),
  });
  let reject!: (error: Error) => void;
  const task = new Promise<void>((_, fail) => {
    reject = fail;
  });
  const show = async (key: string) =>
    act(async () =>
      root.render(
        createElement(Composer, {
          key,
          draftScope: ["me", 3, key],
          onSend: send,
          onPasteFiles: () => task,
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
  try {
    await show("first");
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", {
      value: { files: [new File(["x"], "one.txt")] },
    });
    await act(async () => host.querySelector("textarea")!.dispatchEvent(event));
    await click();
    await show("other");
    await act(async () => reject(new Error("disk full")));
    expect(host.querySelector('[role="alert"]')).toBeNull();
    await show("first");
    expect(host.querySelector('[role="alert"]')).not.toBeNull();
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[aria-label*="one.txt"]')!.click(),
    );
    expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(useDrafts.getState().recovery.size).toBe(0);
  } finally {
    await act(async () => root.render(null));
    useDrafts.setState(old, true);
  }
});
it("bounds staged files across chats and retires only the handed-off batch after navigation", async () => {
  const old = useDrafts.getState();
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    recovery: new Map(),
  });
  const pending = deferred<void>();
  const upload = vi.fn(() => pending.promise);
  const show = async (key: string) =>
    act(async () =>
      root.render(
        createElement(Composer, {
          key,
          draftScope: ["me", 3, key],
          onSend: send,
          onPasteFiles: upload,
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
  const paste = async (files: File[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", { value: { files } });
    await act(async () => host.querySelector("textarea")!.dispatchEvent(event));
  };
  try {
    await show("first");
    const file = new File(["one"], "one.txt");
    await paste([file]);
    await click();
    await show("other");
    expect(host.textContent).not.toContain("one.txt");
    await paste(Array.from({ length: 64 }, () => file));
    expect(host.textContent).toContain("Paste limit reached");
    const large = new File([], "big.dat");
    Object.defineProperty(large, "size", { value: 2 * 1024 ** 3 });
    await paste([large]);
    expect(host.textContent).not.toContain("big.dat");
    await paste([new File(["two"], "two.txt")]);
    expect(host.textContent).not.toContain("Paste limit reached");
    await show("first");
    expect(host.textContent).toContain("one.txt");
    await click();
    expect(upload).toHaveBeenCalledOnce();
    await show("other");
    await act(async () => pending.resolve());
    expect(host.textContent).toContain("two.txt");
    await show("first");
    expect(host.textContent).not.toContain("one.txt");
    expect(useDrafts.getState().recovery.size).toBe(1);
  } finally {
    await act(async () => root.render(null));
    useDrafts.setState(old, true);
  }
});

it("clears accepted text without losing a file pasted during admission", async () => {
  const admission = deferred<boolean>();
  send.mockReturnValueOnce(admission.promise);
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        initialDraft: "Accepted text",
        onPasteFiles: vi.fn(),
        placeholder: "Message",
        mentionNames: [],
      }),
    ),
  );
  await click();
  const event = new Event("paste", { bubbles: true, cancelable: true });
  Object.defineProperty(event, "clipboardData", {
    value: { files: [new File(["x"], "later.txt")] },
  });
  await act(async () => host.querySelector("textarea")!.dispatchEvent(event));
  await act(async () => admission.resolve(true));
  expect(host.querySelector("textarea")!.value).toBe("");
  expect(host.textContent).toContain("later.txt");
});
it("inserts a pointer-selected mention and never submits on repeated Enter", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: ["Alex Chen"],
      }),
    ),
  );
  await edit("@Alex");
  const input = host.querySelector("textarea")!;
  const option = host.querySelector<HTMLButtonElement>('[role="option"]')!;
  const down = new MouseEvent("mousedown", { bubbles: true, cancelable: true });
  await act(async () => {
    option.dispatchEvent(down);
    option.click();
  });
  expect(down.defaultPrevented).toBe(true);
  expect(input.value).toContain("Alex Chen");
  const repeat = new KeyboardEvent("keydown", {
    key: "Enter",
    repeat: true,
    bubbles: true,
    cancelable: true,
  });
  await act(async () => {
    input.dispatchEvent(repeat);
  });
  expect(repeat.defaultPrevented).toBe(true);
  expect(send).not.toHaveBeenCalled();
});
it("dismisses a rejected send without appending to the newer draft", async () => {
  const pending = deferred<boolean>();
  send.mockReturnValue(pending.promise);
  await render();
  await click();
  await edit("new");
  await act(async () => pending.resolve(false));
  const previous = host.querySelector<HTMLTextAreaElement>("details textarea")!;
  previous.focus();
  expect(previous.selectionEnd).toBe(previous.value.length);
  const fields = host.querySelectorAll<HTMLButtonElement>("details button");
  await act(async () => fields[fields.length - 1].click());
  expect(host.querySelector("textarea")!.value).toBe("new");
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(document.activeElement).toBe(host.querySelector("textarea"));
});
it("dismisses a recall without modifying or sending the current draft", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: send,
        placeholder: "Message",
        mentionNames: [],
        initialDraft: "existing",
        prefill: { text: "older", n: 1 },
      }),
    ),
  );
  const append = host.querySelector<HTMLButtonElement>(
    "[data-testid=append-recalled]",
  )!;
  await act(async () =>
    (append.nextElementSibling as HTMLButtonElement).click(),
  );
  expect(append.isConnected).toBe(false);
  expect(host.querySelector("textarea")!.value).toBe("existing");
  expect(send).not.toHaveBeenCalled();
});

it.each([true, false])(
  "restores the expression trigger on Escape when visible=%s",
  async (visible) => {
    await render();
    const trigger = host.querySelector<HTMLButtonElement>(
      '[data-testid="composer-emoji"]',
    )!;
    const field = host.querySelector("textarea")!;
    trigger.getClientRects = () =>
      (visible ? [new DOMRect(0, 0, 30, 30)] : []) as unknown as DOMRectList;
    await act(async () => trigger.click());
    const tab = host.querySelector<HTMLButtonElement>(
      '[data-testid="composer-emoji-tab"]',
    )!;
    tab.focus();
    await act(async () => {
      tab.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
      );
    });
    expect(host.querySelector("#composer-expression-panel")).toBeNull();
    expect(document.activeElement === (visible ? trigger : field)).toBe(true);
  },
);
it("applies a current detached restore over an unsent draft and appends recalls to an emptied field", async () => {
  const show = async (n: number, guarded: boolean) =>
    act(async () =>
      root.render(
        createElement(Composer, {
          placeholder: "Message",
          mentionNames: [],
          onSend: send,
          initialDraft: "old",
          prefill: {
            n,
            text: "saved" + n,
            applyIf: guarded ? () => true : undefined,
          },
        }),
      ),
    );
  await show(1, true);
  const field = host.querySelector("textarea")!;
  expect(field.value).toBe("saved1");
  expect(field.selectionStart).toBe(6);
  await show(2, false);
  await edit("");
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="append-recalled"]')!
      .click(),
  );
  expect(field.value).toBe("saved2");
  expect(send).not.toHaveBeenCalled();
});
it("retains failed text only for the currently mounted draft scope", async () => {
  const old = useDrafts.getState();
  useDrafts.setState({
    owner: "me",
    generation: 3,
    loaded: true,
    recovery: new Map(),
  });
  const show = async (key: string) =>
    act(async () =>
      root.render(
        createElement(Composer, {
          key,
          draftScope: ["me", 3, key],
          initialDraft: "unsent",
          onSend: send,
          placeholder: "Message",
          mentionNames: [],
        }),
      ),
    );
  try {
    await show("peer");
    send.mockReturnValueOnce(false);
    await click();
    expect(useDrafts.getState().recovery.get("peer")?.sendFailed).toBe(true);
    const pending = deferred<boolean>();
    send.mockReturnValueOnce(pending.promise);
    await show("other");
    await click();
    await show("third");
    await act(async () => pending.resolve(false));
    expect(useDrafts.getState().recovery.has("other")).toBe(false);
    expect(host.querySelector('[role="alert"]')).toBeNull();
  } finally {
    await act(async () => root.render(null));
    useDrafts.setState(old, true);
  }
});

it("clears active suggestions on Escape or range selection without losing the IME draft", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        placeholder: "Message",
        mentionNames: Array.from({ length: 7 }, (_, n) => "Alice" + n),
        onSend: send,
      }),
    ),
  );
  const field = host.querySelector("textarea")!;
  field.focus();
  await act(async () => {
    field.dispatchEvent(
      new CompositionEvent("compositionstart", { bubbles: true }),
    );
  });
  await edit("@A");
  await act(async () => {
    field.dispatchEvent(
      new CompositionEvent("compositionend", { bubbles: true }),
    );
  });
  const down = new MouseEvent("mousedown", { cancelable: true, bubbles: true });
  host.querySelector('[aria-label="Next suggestions"]')!.dispatchEvent(down);
  expect(down.defaultPrevented).toBe(true);
  document.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  expect(host.querySelector('[role="listbox"]')).toBeNull();
  await edit("@Al");
  expect(host.querySelector('[role="listbox"]')).not.toBeNull();
  await act(async () => {
    field.focus();
    field.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    field.setSelectionRange(0, 2);
    document.dispatchEvent(new Event("selectionchange"));
    field.dispatchEvent(
      new KeyboardEvent("keyup", { key: "ArrowLeft", bubbles: true }),
    );
  });
  expect(host.querySelector('[role="listbox"]')).toBeNull();
  expect(field.value).toBe("@Al");
});
it("replaces a plain-text selection with one emoji and keeps the caret after it", async () => {
  await render();
  const field = host.querySelector("textarea")!;
  const old = field.value;
  field.setSelectionRange(2, 5);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-emoji"]')!
      .click(),
  );
  const option = host.querySelector<HTMLButtonElement>(
    '[data-testid^="emoji-option-"]',
  )!;
  const emoji = option.dataset.testid!.slice("emoji-option-".length);
  await act(async () => option.click());
  expect(field.value).toBe(old.slice(0, 2) + emoji + old.slice(5));
  expect(field.selectionStart).toBe(2 + emoji.length);
});
