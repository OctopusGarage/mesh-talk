import "@/lib/i18n";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import type { ChatLayout } from "@/lib/chatLayout";
import type { ChatMessage } from "@/store/chat";
import type { ReactionInfo } from "@/lib/types";
import { MessageBubble } from "./MessageBubble";

const concealment = vi.hoisted(() => ({ hidden: false }));
vi.mock("@/store/messageConcealment", async (original) => ({
  ...(await original<typeof import("@/store/messageConcealment")>()),
  useConcealed: () => ({ key: "local", hidden: concealment.hidden }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/store/packs", () => ({
  usePacks: (select: (state: { packs: [] }) => unknown) =>
    select({ packs: [] }),
}));
vi.mock("./DeliveryFooter", () => ({ DeliveryFooter: () => null }));

function renderReactions(
  reactions: ReactionInfo[],
  readOnly = false,
  onMoreReactions?: () => void,
  text = "Message",
  content: Partial<ChatMessage> = {},
  layout?: ChatLayout,
) {
  return renderToStaticMarkup(
    createElement(MessageBubble, {
      m: {
        id: "target",
        who: "author",
        text,
        wallClock: Date.now(),
        fromMe: false,
        replyTo: null,
        ...content,
      },
      layout,
      parent: null,
      showAuthor: false,
      isChannel: true,
      readOnly,
      reactions,
      onMoreReactions,
      selfReactionId: "local-device",
      myName: "Me",
      onReply: vi.fn(),
      onReact: vi.fn(),
      onRetry: vi.fn(),
      onDelete: vi.fn(),
      onRecall: vi.fn(),
      onReEdit: vi.fn(),
    }),
  );
}

it.each([
  { from_me: true, count: 1, mine: true },
  { from_me: false, count: 1, mine: false },
  { from_me: true, count: 100000, mine: true },
])(
  "uses certified ownership consistently for chip styling and accessible actions: %j",
  ({ mine, ...ownership }) => {
    const reaction: ReactionInfo = {
      target: "target",
      emoji: "👍",
      ...ownership,
    };
    const html = renderReactions([reaction]);
    expect(html).toContain(
      mine ? "Remove your 👍 reaction" : "Add 👍 reaction",
    );
    const chip = html.match(
      /<button[^>]*data-testid="reaction-chip"[^>]*>/,
    )?.[0];
    expect(chip).toBeDefined();
    if (mine) expect(chip).toContain("border-signal");
    else expect(chip).toContain("border-border");
  },
);

it("keeps inline reactions read-only without adding a summary button", () => {
  const html = renderReactions(
    [{ target: "target", emoji: "👍", from_me: true, count: 1 }],
    true,
    vi.fn(),
  );
  const chip = html.match(/<button[^>]*data-testid="reaction-chip"[^>]*>/)?.[0];
  expect(chip).toBeDefined();
  expect(chip).toMatch(/\sdisabled(?:=|\s|>)/);
  expect(html).not.toContain('aria-label="More reactions"');
  expect(html).not.toContain("lucide-smile-plus");
});

it.each([false, true])(
  "never renders an inline summary action for unloaded or empty reactions (readOnly=%s)",
  (readOnly) => {
    const html = renderReactions([], readOnly, vi.fn());
    expect(html).not.toContain('aria-label="More reactions"');
    expect(html).not.toContain("lucide-smile-plus");
  },
);

it.each([true, false])(
  "keeps pending image metadata in its media stage (fromMe=%s)",
  (fromMe) => {
    const html = renderToStaticMarkup(
      createElement(MessageBubble, {
        m: {
          id: null,
          clientId: "pending-image",
          who: "author",
          text: "",
          wallClock: Date.now(),
          fromMe,
          replyTo: null,
          pending: true,
          metadataPending: true,
          file: {
            name: "photo.png",
            size: 0,
            mime: "image/png",
            fileConv: "",
            media: true,
          },
        },
        parent: null,
        showAuthor: false,
        isChannel: false,
        reactions: [],
        selfReactionId: "me",
        myName: "Me",
        onReply: vi.fn(),
        onReact: vi.fn(),
        onRetry: vi.fn(),
        onDelete: vi.fn(),
        onRecall: vi.fn(),
        onReEdit: vi.fn(),
      }),
    );
    expect(html).toContain('data-inline-media=""');
    expect(html).not.toContain('aria-label="Save"');
    if (fromMe) {
      expect(html).toContain("Preparing");
      expect(html).not.toContain("opacity-75");
      expect(html).not.toContain("Waiting for file");
    }
  },
);

it.each([false, true])(
  "preserves loading feedback for a historical outgoing image (readOnly=%s)",
  (readOnly) => {
    const html = renderToStaticMarkup(
      createElement(MessageBubble, {
        m: {
          id: "old-image",
          who: "author",
          text: "",
          wallClock: 1,
          fromMe: true,
          replyTo: null,
          file: {
            name: "photo.png",
            size: 100,
            mime: "image/png",
            fileConv: "old-file",
            media: true,
          },
        },
        parent: null,
        showAuthor: false,
        isChannel: false,
        readOnly,
        reactions: [],
        selfReactionId: "me",
        myName: "Me",
        onReply: vi.fn(),
        onReact: vi.fn(),
        onRetry: vi.fn(),
        onDelete: vi.fn(),
        onRecall: vi.fn(),
        onReEdit: vi.fn(),
      }),
    );
    expect(html).toContain('data-inline-media=""');
    expect(html).toContain('role="status"');
    expect(html).not.toContain("backdrop-blur-md");
  },
);

it("routes fenced messages to literal code cards rather than mention/link rendering", () => {
  const html = renderReactions(
    [],
    false,
    undefined,
    "```html\n  <b>@alice https://example.com</b>\n```",
  );
  expect(html).toContain('data-testid="message-code-block"');
  expect(html).toContain("&lt;b&gt;@alice https://example.com&lt;/b&gt;");
  expect(html).not.toContain('href="https://example.com');
  expect(html).toContain('data-testid="code-copy"');
});

it.each<[string, string, boolean]>([
  ["secret.pdf", "application/pdf", false],
  ["secret.mov", "video/quicktime", true],
  ["secret.png", "image/png", true],
  ["secret-folder.tar", "application/x-mesh-talk-directory-tar", false],
  ["secret.mtchat", "application/vnd.mesh-talk.chat+json", false],
])(
  "conceals %s before rendering its file card or accessible label",
  (name, mime, media) => {
    concealment.hidden = true;
    try {
      const html = renderReactions(
        [],
        false,
        undefined,
        "confidential caption",
        {
          file: { name, mime, media, size: 128, fileConv: "file-secret" },
        },
      );
      expect(html).toContain("Hidden message");
      expect(html).not.toContain(name);
      expect(html).not.toContain("confidential caption");
      expect(html).not.toMatch(/<(?:img|video)\b/);
    } finally {
      concealment.hidden = false;
    }
  },
);

it.each([true, false])(
  "places each sender on the selected side without changing authorship (%s)",
  (fromMe) => {
    const html = renderReactions(
      [],
      false,
      undefined,
      "Example",
      { fromMe },
      {
        chat_message_side: "left",
        chat_message_spacing: "compact",
        chat_text_size: "larger",
      },
    );
    const article =
      html.match(/<div[^>]*data-testid="message-bubble"[^>]*>/)?.[0] ?? "";
    expect(article.includes("flex-row-reverse")).toBe(!fromMe);
    expect(html.includes("bg-bubble-own")).toBe(fromMe);
    expect(html).toContain("text-[1.125rem]");
    expect(html).toContain(fromMe ? "rounded-bl-sm" : "rounded-br-sm");
  },
);
