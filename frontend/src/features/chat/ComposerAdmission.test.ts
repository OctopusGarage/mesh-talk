// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { Composer } from "./Composer";
vi.mock("@/lib/motion", () => ({ useMotionOK: () => false }));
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
  const tools = entry.closest('[role="toolbar"]')!;
  expect(tools).not.toBeNull();
  expect(tools.classList.contains("hidden")).toBe(true);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="composer-more-tools"]')!
      .click(),
  );
  await act(async () => entry.click());
  expect(tools.classList.contains("hidden")).toBe(true);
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
