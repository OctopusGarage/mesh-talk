import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import i18n from "@/lib/i18n";
import { MessageBubble } from "./MessageBubble";
import type { ChatMessage } from "@/store/chat";

const base: ChatMessage = {
  id: "stable",
  clientId: "client",
  fromMe: true,
  who: "me",
  text: "text",
  wallClock: 1,
  replyTo: null,
  delivery: "awaiting",
};
const render = (m: ChatMessage, isChannel = false, isPersonal = false) =>
  renderToStaticMarkup(
    createElement(MessageBubble, {
      m,
      parent: null,
      showAuthor: false,
      isChannel,
      isPersonal,
      reactions: [],
      selfReactionId: "me",
      myName: "Me",
      onReply: () => {},
      onReact: () => {},
      onRetry: () => {},
      onDelete: () => {},
      onRecall: () => {},
      onReEdit: () => {},
    }),
  );

it.each(["photo.png", "sticker.webp", "document.pdf"])(
  "shows member and post-office record custody for outgoing group file %s",
  async (name) => {
    await i18n.changeLanguage("en");
    const html = render(
      {
        ...base,
        replicas: 1,
        postOfficeCopies: 1,
        file: {
          fileConv: "file",
          name,
          size: 12,
          mime: "image/png",
          media: true,
        },
      },
      true,
    );
    expect(html).toContain('data-custody="1"');
    expect(html).toContain('aria-label="Last confirmed: 1 member copy"');
    expect(html).toContain('aria-label="Post office confirmed a stored copy"');
  },
);

it("distinguishes exact relay custody from recipient confirmation", async () => {
  await i18n.changeLanguage("en");
  for (const custody of [
    "post_office",
    "recipient_registered_office",
  ] as const) {
    const message = {
      ...base,
      delivery: "awaiting" as const,
      deliveryCustody: custody,
    };
    const html = render(message);
    expect(html).toContain(`data-delivery-custody="${custody}"`);
    expect(html).toContain('data-delivery="awaiting"');
    expect(render({ ...message, delivery: "delivered" })).not.toContain(
      "data-delivery-custody",
    );
  }
});

describe("automatic delivery footer", () => {
  it("keeps the local receipt time in the expandable message details", async () => {
    await i18n.changeLanguage("en");
    const receivedAt = Date.UTC(2026, 11, 24, 4, 1, 20);
    const html = render({
      ...base,
      fromMe: false,
      wallClock: receivedAt - 60_000,
      receivedAt,
      delivery: undefined,
    });
    expect(html).not.toContain("Received on this device");
    const { MessageTimes } = await import("./DeliveryDetails");
    const details = renderToStaticMarkup(
      createElement(MessageTimes, {
        message: {
          ...base,
          fromMe: false,
          wallClock: receivedAt - 60_000,
          receivedAt,
          delivery: undefined,
        },
      }),
    );
    expect(details).toContain("Received on this device");
    expect(details).toContain(
      new Date(receivedAt).toLocaleString("en", {
        dateStyle: "medium",
        timeStyle: "medium",
      }),
    );
  });

  it("names a received file offer without claiming file delivery", async () => {
    await i18n.changeLanguage("en");
    const html = render({
      ...base,
      delivery: "delivered",
      file: {
        fileConv: "file",
        name: "photo.png",
        size: 12,
        mime: "image/png",
        media: true,
      },
    });
    expect(html).toContain('aria-label="File offer received"');
    expect(html).not.toContain('role="tooltip"');
    expect(html).not.toContain('aria-label="Delivered"');
  });
  it("distinguishes personal file metadata from bytes and external upload progress", async () => {
    await i18n.changeLanguage("en");
    const html = render(
      {
        ...base,
        file: {
          fileConv: "personal-file",
          name: "note.txt",
          size: 12,
          mime: "text/plain",
          media: false,
        },
      },
      false,
      true,
    );
    expect(html).toContain("File card saved on this device");
    expect(html).not.toContain('role="progressbar"');
    expect(html).not.toContain("data-delivery=");
  });
  it("labels personal messages as locally saved without claiming external delivery", async () => {
    await i18n.changeLanguage("en");
    const html = render(base, false, true);
    expect(html).toContain("Saved on this device");
    expect(html).not.toContain("data-delivery=");
    expect(render({ ...base, pending: true }, false, true)).not.toContain(
      "Saved on this device",
    );
    expect(render({ ...base, failed: true }, false, true)).not.toContain(
      "Saved on this device",
    );
  });
  it("renders compact inline disclosure buttons for text, sticker and file cards", async () => {
    await i18n.changeLanguage("en");
    for (const m of [
      base,
      { ...base, sticker: "unknown", text: "🙂" },
      {
        ...base,
        metadataPending: true,
        file: {
          name: "file.png",
          size: 0,
          mime: "",
          fileConv: "",
          media: true,
        },
      },
    ]) {
      expect(render(m)).toContain('data-delivery="awaiting"');
      expect(render({ ...m, delivery: "delivered" })).toContain(
        'data-delivery="delivered"',
      );
      expect(render(m)).toContain('data-testid="delivery-details-trigger"');
      expect(render(m)).toContain('aria-expanded="false"');
      expect(render({ ...m, delivery: "delivered" })).toContain(
        'aria-expanded="false"',
      );
    }
  });
  it("never shows a receipt claim for groups, incoming or untracked messages", () => {
    expect(render(base, true)).not.toContain("data-delivery=");
    expect(render({ ...base, fromMe: false })).not.toContain("data-delivery=");
    expect(render({ ...base, delivery: undefined })).not.toContain(
      "data-delivery=",
    );
  });
  it("shows channel custody separately from delivery", async () => {
    await i18n.changeLanguage("en");
    for (const copies of [0, 1, 2]) {
      const markup = render({ ...base, replicas: copies }, true);
      expect(markup).toContain(`data-custody="${copies}"`);
      expect(markup).not.toContain("data-delivery=");
      expect(markup).not.toContain('role="tooltip"');
      expect(markup).toContain('aria-expanded="false"');
      if (copies > 0) expect(markup).toContain("Last confirmed");
      else expect(markup).toContain("No member copy confirmed");
    }
  });
  it("keeps known-zero copy meaning accessible without mounting its explanation", async () => {
    await i18n.changeLanguage("en");
    const html = render({ ...base, replicas: 0, postOfficeCopies: 0 }, true);
    expect(html).toContain("No member copy confirmed");
    expect(html).not.toContain("A confirmed copy means");
    expect(html).not.toContain("An external member reported durable storage;");
  });
  it("does not turn missing linked-device copy status into a zero-copy claim", async () => {
    await i18n.changeLanguage("en");
    const html = render({ ...base, replicas: undefined }, true);
    expect(html).not.toContain("No member copy confirmed");
    expect(html).not.toContain('data-custody="0"');
    expect(html).toContain('data-custody="unknown"');
    expect(html).toContain("Copy status unavailable");
    expect(html).not.toContain(
      "Another linked device may have newer information.",
    );
    expect(html).not.toContain("✓");
    expect(html).not.toContain("data-delivery=");
  });
  it("has explicit automatic-receipt wording in all locales and hides guessed file metadata", async () => {
    for (const language of [
      "en",
      "es",
      "ja",
      "ko",
      "pt-BR",
      "yue",
      "zh-Hans",
      "zh-Hant",
    ]) {
      await i18n.changeLanguage(language);
      for (const key of [
        "awaiting",
        "delivered",
        "help",
        "fileHelp",
        "fileAwaiting",
        "fileDelivered",
        "metadataPending",
        "detailsTitle",
        "attempted",
        "retryScheduled",
        "noDetails",
        "automaticRetry",
        "awaitingFileHelp",
      ])
        expect(
          i18n.getResource(language, "translation", `message.delivery.${key}`),
        ).toBeTruthy();
      for (const key of ["unknown", "unknownHelp", "help", "fileRecordHelp"])
        expect(
          i18n.getResource(language, "translation", `message.custody.${key}`),
        ).toBeTruthy();
      const markup = render({
        ...base,
        metadataPending: true,
        file: {
          name: "photo.png",
          size: 0,
          mime: "",
          fileConv: "",
          media: true,
        },
      });
      expect(markup).not.toContain("0 B");
      expect(markup).not.toContain('data-testid="file-image"');
      expect(markup).not.toContain('aria-label="Save"');
    }
    await i18n.changeLanguage("en");
  });
});

it("keeps authored time distinct from local receipt detail for recovered content", async () => {
  await i18n.changeLanguage("en");
  const html = render(
    { ...base, fromMe: false, arrivalKind: "catch_up", receivedAt: 500000 },
    true,
  );
  expect(html).toContain("Received later");
  expect(html).toContain("Received on this device:");
  expect(html).toContain('data-testid="message-time"');
  expect(html).not.toContain("synchronized");
  expect(
    render({ ...base, fromMe: false, receivedAt: 500000 }, true),
  ).not.toContain("Received later");
});

it("shows a countdown for each expiring message, including grouped incoming messages", async () => {
  await i18n.changeLanguage("en");
  const html = render({
    ...base,
    fromMe: false,
    expiresAtMs: Date.now() + 299_000,
  });
  expect(html).toContain('data-testid="message-expiry"');
  expect(html).toMatch(/4:5[89]/);
});

it("shows confirmed post-office custody without claiming member delivery", async () => {
  await i18n.changeLanguage("en");
  const html = render({ ...base, replicas: 0, postOfficeCopies: 1 }, true);
  expect(html).toContain('data-custody="1"');
  expect(html).toContain("Post office confirmed a stored copy");
  expect(html).not.toContain("No member copy confirmed");
  expect(html).not.toContain("sending…");
});

it("keeps post-office confirmation visible alongside member copies", async () => {
  await i18n.changeLanguage("en");
  for (const replicas of [1, 2, 8]) {
    const html = render({ ...base, replicas, postOfficeCopies: 1 }, true);
    expect(html).toContain(
      replicas === 1
        ? "Last confirmed: 1 member copy"
        : "Last confirmed: 2+ member copies",
    );
    expect(html).toContain('aria-label="Post office confirmed a stored copy"');
    expect(html).toContain("lucide-copy");
    expect(html).toContain("lucide-inbox");
    expect(html).not.toContain("data-delivery=");
  }
});

it("never infers post-office confirmation from member copies", async () => {
  await i18n.changeLanguage("en");
  for (const postOfficeCopies of [undefined, 0]) {
    const html = render({ ...base, replicas: 1, postOfficeCopies }, true);
    expect(html).toContain("Last confirmed: 1 member copy");
    expect(html).not.toContain("Post office confirmed a stored copy");
    expect(html).not.toContain("lucide-inbox");
  }
});

it("excludes details for recalled, pending, failed and unaccepted messages", () => {
  for (const message of [
    { ...base, recalled: true },
    { ...base, pending: true },
    { ...base, failed: true },
    { ...base, id: null },
  ]) {
    expect(render(message)).not.toContain(
      'data-testid="delivery-details-trigger"',
    );
  }
});

it.each([true, false])(
  "conceals protected image filenames from accessible summaries (optimistic: %s)",
  async (pending) => {
    await i18n.changeLanguage("en");
    const html = render({
      ...base,
      id: pending ? null : "history-image",
      protection: "authenticate",
      text: "",
      pending,
      metadataPending: pending,
      file: {
        name: "confidential-medical-results.png",
        size: 10,
        mime: "image/png",
        fileConv: pending ? "" : "file-conv",
        media: true,
      },
    });
    expect(html).not.toContain("confidential-medical-results.png");
    expect(html).toMatch(/aria-label="[^"]*Protected message/);
  },
);

it("shows file-card ingress without claiming byte-download provenance", async () => {
  await i18n.changeLanguage("en");
  const html = render(
    {
      ...base,
      fromMe: false,
      receivedVia: "post_office",
      file: {
        fileConv: "incoming",
        name: "document.pdf",
        size: 12,
        mime: "application/pdf",
        media: false,
      },
    },
    true,
  );
  expect(html).toContain('aria-label="Received from a post office"');
  expect(html).not.toContain("data-custody=");
});

it("lets a pending file's transfer surface own its sending label", async () => {
  await i18n.changeLanguage("en");
  const html = render({
    ...base,
    id: null,
    pending: true,
    metadataPending: true,
    file: {
      name: "report.pdf",
      size: 0,
      mime: "application/pdf",
      fileConv: "",
      media: false,
    },
  });
  expect(html).toContain(">sending…</span>");
  expect(html).not.toContain('role="progressbar"');
  expect(html).not.toContain("> · sending");
  const pendingText = render({ ...base, id: null, pending: true });
  expect(pendingText).not.toContain("> · sending");
  expect(pendingText).toContain('role="status" aria-label="sending…"');
});

it("keeps times collapsed and separates the two clocks", async () => {
  const { MessageTimes } = await import("./DeliveryDetails");
  const message = {
    ...base,
    delivery: "delivered" as const,
    deliveryTiming: { confirmed_at: 2000, receipt_received_at: 3000 },
  };
  const closed = render(message);
  expect(closed).toContain("message-info-trigger");
  expect(closed).not.toContain(new Date(3000).toISOString());
  const info = (m: ChatMessage) =>
    renderToStaticMarkup(createElement(MessageTimes, { message: m }));
  expect(info(message)).toContain(new Date(2000).toISOString());
  expect(info(message)).toContain(new Date(3000).toISOString());
  expect(info({ ...message, fromMe: false, receivedAt: 4000 })).toContain(
    new Date(4000).toISOString(),
  );
  expect(info({ ...message, fromMe: false })).not.toContain(
    new Date(3000).toISOString(),
  );
  expect(info({ ...base, receivedAt: 0, fromMe: false })).not.toContain(
    new Date(0).toISOString(),
  );
});

it("shows delayed local arrival and suppresses estimates when clocks disagree", async () => {
  const { MessageTimes } = await import("./DeliveryDetails");
  const m = { ...base, fromMe: false, wallClock: 1000000, receivedAt: 1300001 };
  expect(render(m)).toContain("delayed-message");
  expect(render({ ...m, receivedAt: 1000010 })).not.toContain(
    "delayed-message",
  );
  const skew = renderToStaticMarkup(
    createElement(MessageTimes, { message: { ...m, receivedAt: 999999 } }),
  );
  expect(skew).toContain(i18n.t("message.delivery.skew"));
  expect(skew).not.toContain("≈");
});
