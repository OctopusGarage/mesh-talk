import "@/lib/i18n";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { beforeEach, expect, it, vi } from "vitest";
import type { ChatMessage } from "@/store/chat";
import type { Transfer } from "@/store/transfers";
import { encodeStickerMediaName } from "@/lib/stickerMedia";

const download = vi.hoisted(() => ({
  saved: {} as Record<string, string>,
  errors: {} as Record<string, string>,
}));
vi.mock("@/lib/savedDownloads", async (original) => ({
  ...(await original<typeof import("@/lib/savedDownloads")>()),
  useSavedDownloadPath: (fileConv: string) => download.saved[fileConv],
}));
vi.mock("@/lib/automaticDownloads", async (original) => ({
  ...(await original<typeof import("@/lib/automaticDownloads")>()),
  useAutomaticDownloads: (
    select: (state: { failures: Record<string, string> }) => unknown,
  ) => select({ failures: download.errors }),
}));

const transfer = vi.hoisted(() => ({
  value: undefined as Transfer | undefined,
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/store/packs", () => ({
  usePacks: (select: (state: { packs: [] }) => unknown) =>
    select({ packs: [] }),
}));
vi.mock("@/store/transfers", () => ({
  useTransfer: () => transfer.value,
  useTransfers: (
    select: (state: {
      transfers: Record<string, Transfer | undefined>;
    }) => unknown,
  ) => select({ transfers: { queued: transfer.value } }),
}));
vi.mock("./DeliveryFooter", () => ({
  DeliveryFooter: () => createElement("span", { "data-message-footer": "" }),
}));
import { MessageBubble } from "./MessageBubble";

beforeEach(() => {
  transfer.value = undefined;
  download.saved = {};
  download.errors = {};
});
function render(m: Partial<ChatMessage>, readOnly = false) {
  return renderToStaticMarkup(
    createElement(MessageBubble, {
      m: {
        id: "queued",
        who: "me",
        text: "",
        wallClock: 1,
        fromMe: true,
        replyTo: null,
        ...m,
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
}
const photo = {
  name: "photo.png",
  mime: "image/png",
  size: 8,
  fileConv: "file",
  media: true,
};
const sticker = {
  ...photo,
  name: encodeStickerMediaName("pack:test:wave", "👋", "png"),
};

it.each([photo, sticker])("keeps preparing media unobscured: $name", (file) => {
  const html = render({
    id: null,
    clientId: "preparing",
    pending: true,
    metadataPending: true,
    file,
  });
  expect(html).not.toContain("backdrop-blur-md");
  expect(html).not.toContain('role="progressbar"');
  expect(html).toContain("data-message-footer");
});
it.each([0, 4, 8])(
  "only shows active transfer progress on photos and keeps stickers clear (%s bytes)",
  (done) => {
    transfer.value = { fileConv: "file", direction: "send", done, total: 8 };
    for (const file of [photo, sticker]) {
      const html = render({ file });
      expect(html).not.toContain("backdrop-blur-md");
      if (file === photo && done === 4)
        expect(html).toContain('aria-valuenow="50"');
      else expect(html).not.toContain('role="progressbar"');
      expect(html).toContain("data-message-footer");
    }
  },
);
it.each([true, false])(
  "preserves full-size sticker artwork without a text bubble (fromMe=%s)",
  (fromMe) => {
    for (const m of [
      { file: sticker },
      { sticker: "legacy:missing", text: "👋" },
    ]) {
      const html = render({ ...m, fromMe });
      expect(html).not.toContain("bg-bubble-own");
      expect(html).not.toContain("rounded-xl px-3.5 py-2.5");
      expect(html).toContain("h-32 w-32");
      expect(html).not.toContain('role="progressbar"');
    }
  },
);
it("keeps actual file transfer progress available", () => {
  transfer.value = { fileConv: "file", direction: "send", done: 4, total: 8 };
  const html = render({
    file: {
      ...photo,
      name: "document.pdf",
      mime: "application/pdf",
      media: false,
    },
  });
  expect(html).toContain('role="progressbar"');
  expect(html).toContain("50%");
});
it("keeps read-only media free of outgoing preparation controls", () => {
  expect(
    render({ file: photo, pending: true, metadataPending: true }, true),
  ).not.toContain("backdrop-blur-md");
});

it("announces a photo as image content rather than a file card", () => {
  const html = render({ file: photo });
  expect(html).toContain("[Photo]");
  expect(html).not.toContain("Sent a file");
});

it("keeps ordinary Unicode emoji in the text bubble without sticker geometry", () => {
  const html = render({ text: "👍", fromMe: true });
  expect(html).toContain("👍");
  expect(html).toContain("bg-bubble-own");
  expect(html).not.toContain("h-32 w-32");
});

it("clears the attachment's stale write error after Save as succeeds", () => {
  const file = {
    ...photo,
    name: "report.pdf",
    mime: "application/pdf",
    media: false,
  };
  download.errors.file = "disk full";
  expect(render({ file, fromMe: false })).toContain("disk full");

  download.saved.file = "/new/report.pdf";
  const saved = render({ file, fromMe: false });
  expect(saved).toContain("Reveal");
  expect(saved).toContain("/new/report.pdf");
  expect(saved).not.toContain("disk full");
});

it("offers pack details only on eligible chat stickers", () => {
  const title = 'title="View sticker pack"';
  expect(render({ file: sticker, fromMe: false })).toContain(title);
  expect(render({ file: sticker })).toContain(title);
  expect(render({ file: sticker }, true)).not.toContain(title);
  expect(
    render({ file: sticker, expiresAtMs: Date.now() + 60000 }),
  ).not.toContain(title);
  expect(render({ file: sticker, pending: true })).not.toContain(title);
  expect(render({ file: photo })).not.toContain(title);
});
