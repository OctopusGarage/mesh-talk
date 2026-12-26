import "@/lib/i18n";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { expect, it, vi } from "vitest";
import type { ChatLayout } from "@/lib/chatLayout";
import type { ChatMessage } from "@/store/chat";
import type { FileStatus, ReactionInfo } from "@/lib/types";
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
const attachmentStatus = vi.hoisted(() => ({
  value: undefined as FileStatus | undefined,
}));
vi.mock("@/store/fileAvailability", async (original) => ({
  ...(await original<typeof import("@/store/fileAvailability")>()),
  useFileStatus: () => attachmentStatus.value,
}));

it("keeps an elapsed custody deadline distinct from file availability", () => {
  attachmentStatus.value = {
    file_conv: "file-a",
    total: 8,
    done: 3,
    ready: false,
    consent: "accepted",
    transfer_mode: "plainTcp",
    short_custody_deadline_ms: 1_800_000_000_000,
    short_custody_elapsed: true,
  };
  try {
    const html = renderReactions([], false, undefined, "", {
      file: {
        fileConv: "file-a",
        size: 70000000,
        name: "large.bin",
        mime: "application/octet-stream",
        media: false,
      },
    });
    expect(html).toContain("Unencrypted transfer");
    expect(html).toContain(
      "The deadline under the current short-custody policy has passed.",
    );
    expect(html).toContain('aria-valuenow="37"');
    expect(html).not.toContain("Attachment is unavailable");
  } finally {
    attachmentStatus.value = undefined;
  }
});

it("shows pending group custody and historical body confirmation independently", () => {
  attachmentStatus.value = {
    file_conv: "file-a",
    total: 8,
    done: 8,
    ready: true,
    transfer_mode: "encrypted",
    custody_confirmed: true,
    group_custody_pending: true,
  };
  try {
    const html = renderReactions([], false, undefined, "", {
      fromMe: true,
      file: {
        fileConv: "file-a",
        size: 70000000,
        name: "large.bin",
        mime: "application/octet-stream",
        media: false,
      },
    });
    expect(html).toContain("Transfer details · Encrypted transfer");
    expect(html).not.toMatch(/<details[^>]* open/);
    expect(html).toContain('data-testid="file-custody-confirmed"');
    expect(html).toContain('data-testid="group-file-custody-pending"');
  } finally {
    attachmentStatus.value = undefined;
  }
});

it.each([
  ["capacityUnavailable", "A post office reported insufficient space"],
  ["shortCustodyUnsupported", "A post office did not advertise support"],
  ["plainCustodyUnavailable", "A post office declined plaintext custody"],
] as const)(
  "shows the observed relay reply without treating the attachment as lost: %s",
  (notice, copy) => {
    attachmentStatus.value = {
      file_conv: "file-a",
      total: 8,
      done: 3,
      ready: false,
      consent: "accepted",
      relay_notice: notice,
    };
    try {
      const html = renderReactions([], false, undefined, "", {
        file: {
          fileConv: "file-a",
          size: 70000000,
          name: "large.bin",
          mime: "application/octet-stream",
          media: false,
        },
      });
      expect(html).toContain('aria-label="Transfer details"');
      expect(html).toContain(copy);
      expect(html).toContain('aria-valuenow="37"');
      expect(html).not.toContain("Attachment is unavailable");
    } finally {
      attachmentStatus.value = undefined;
    }
  },
);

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
  expect(chip).toContain("👍 · 1, including you");
  expect(chip).not.toContain("Remove your");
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

it("preserves the large video frame without opening pending bytes or changing attachment intent", () => {
  attachmentStatus.value = {
    file_conv: "clip",
    total: 10,
    done: 0,
    ready: false,
    consent: "pending",
    transfer_mode: "encrypted",
  };
  try {
    for (const media of [true, false]) {
      const html = renderReactions([], false, undefined, "", {
        fromMe: false,
        file: {
          fileConv: "clip",
          name: "movie.mp4",
          mime: "video/mp4",
          size: 60 << 20,
          media,
        },
      });
      expect(html.includes("large-video-frame")).toBe(media);
      expect(html).toContain("receive-file");
      expect(html).not.toContain("<video");
    }
  } finally {
    attachmentStatus.value = undefined;
  }
});

it("only opens the sender's large chat video reader after local publication", () => {
  try {
    for (const ready of [false, true]) {
      attachmentStatus.value = {
        file_conv: "clip",
        total: 10,
        done: ready ? 10 : 0,
        ready,
        consent: "accepted",
        transfer_mode: "encrypted",
      };
      for (const media of [false, true]) {
        const html = renderReactions([], false, undefined, "", {
          fromMe: true,
          file: {
            fileConv: "clip",
            name: "camera.MOV",
            mime: "video/quicktime",
            size: 60 << 20,
            media,
          },
        });
        expect(html.includes("data-video-reader")).toBe(ready && media);
      }
    }
  } finally {
    attachmentStatus.value = undefined;
  }
});

it("keeps the recall marker on eligible history and clears it on tombstones", () => {
  const marker = 'aria-label="The sender can recall this message at any time"';
  const render = (content: Partial<ChatMessage>) =>
    renderReactions([], false, undefined, "history", {
      wallClock: 1,
      ...content,
    });
  expect(render({})).not.toContain(marker);
  expect(render({ unlimitedRecall: true })).toContain(marker);
  expect(render({ unlimitedRecall: true, recalled: true })).not.toContain(
    marker,
  );
});

it("does not offer the original of a concealed recall to the composer", () => {
  const render = () =>
    renderReactions([], false, undefined, "private original", {
      fromMe: true,
      recalled: true,
      recalledText: "private original",
    });
  expect(render()).toContain("msg-reedit");
  try {
    concealment.hidden = true;
    expect(render()).not.toContain("msg-reedit");
  } finally {
    concealment.hidden = false;
  }
});

it("reports a recall request without claiming remote removal or exposing the original", () => {
  const html = renderReactions([], false, undefined, "private original", {
    fromMe: true,
    recalled: true,
    recalledText: "private original",
  });
  const notice = "Recall requested. Others may still see the message.";
  expect(html).toContain(`aria-label="${notice}"`);
  expect(html).toContain(`>${notice}</span>`);
  expect(html).not.toContain("private original");
});

it.each([true, false])(
  "renders a silent voice bubble without file controls (mine=%s)",
  (fromMe) => {
    const file = {
      fileConv: "voice",
      name: "voice-note-12s.webm",
      mime: "audio/webm",
      media: true,
      size: 1024,
    };
    try {
      for (const ready of [false, true]) {
        attachmentStatus.value = {
          file_conv: "voice",
          consent: "accepted",
          ready,
          done: ready ? 1 : 0,
          total: 1,
        };
        const html = renderReactions([], false, undefined, "", {
          fromMe,
          file,
        });
        expect(html).toContain('data-testid="voice-message"');
        expect(html).toContain("12″");
        expect(html).not.toContain(file.name);
        expect(html).not.toMatch(/<audio|<video|role="progressbar"/);
      }
      attachmentStatus.value = {
        file_conv: "voice",
        consent: "accepted",
        ready: false,
        done: 0,
        total: 1,
        receive_space_shortfall: 200,
      };
      expect(
        renderReactions([], false, undefined, "", { fromMe, file }),
      ).toContain("Download paused");
    } finally {
      attachmentStatus.value = undefined;
    }
  },
);

it("only exposes ordinary text to selection and copy translation", () => {
  const render = (row: Partial<ChatMessage>) =>
    renderReactions([], false, undefined, "hello", row);
  expect(render({})).toContain("data-selection-source");
  for (const row of [
    { protection: "click" },
    { protection: "authenticate" },
    { expiresAtMs: Date.now() + 60000 },
    { metadataPending: true },
  ] as const) {
    expect(render(row)).not.toContain("data-selection-source");
  }
});

it("identifies a pending record before asking for file consent", () => {
  attachmentStatus.value = {
    file_conv: "pending",
    total: 1,
    done: 0,
    ready: false,
    consent: "pending",
  };
  try {
    const html = renderReactions([], false, undefined, "", {
      file: {
        name: "meeting.mtchat",
        mime: "application/octet-stream",
        size: 100,
        media: false,
        fileConv: "pending",
      },
    });
    expect(html).toContain(">meeting.mtchat<");
    expect(html).not.toContain("forwarded-record-open");
  } finally {
    attachmentStatus.value = undefined;
  }
});

it.each([true, false])(
  "keeps oversized records savable (media=%s)",
  (media) => {
    attachmentStatus.value = {
      file_conv: "large",
      total: 1,
      done: 1,
      ready: true,
    };
    try {
      const html = renderReactions([], false, undefined, "", {
        file: {
          name: "large.mtchat",
          mime: "application/octet-stream",
          size: 70000000,
          media,
          fileConv: "large",
        },
      });
      expect(html).toContain(">large.mtchat<");
      expect(html).toContain('aria-label="Save"');
      expect(html).not.toContain("forwarded-record-open");
    } finally {
      attachmentStatus.value = undefined;
    }
  },
);
