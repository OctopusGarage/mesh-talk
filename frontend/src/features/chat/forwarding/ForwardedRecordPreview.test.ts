// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
const state = vi.hoisted(() => ({
  readMedia: vi.fn(),
  readFile: vi.fn(),
  save: vi.fn(),
  exportAttachment: vi.fn(),
  current: true,
  generation: 1,
}));
vi.mock("react-i18next", async (importOriginal) => ({
  ...(await importOriginal<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@/lib/api/chat", () => ({
  chat: { readMedia: state.readMedia, readFile: state.readFile },
}));
vi.mock("@/lib/api/messageForwarding", () => ({
  messageForwarding: { exportAttachment: state.exportAttachment },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: state.save }));
vi.mock("@/store/auth", () => ({
  useAuth: (selector: (value: unknown) => unknown) =>
    selector({ user: { id: "owner" }, generation: state.generation }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (selector: (value: unknown) => unknown) =>
    selector({ runEpoch: 1, identityEpoch: 1, ready: true }),
  captureChatOwnership: () => ({
    owner: "owner",
    current: () => state.current,
  }),
}));
vi.mock("@/store/fileAvailability", () => ({
  useFileStatus: () => ({ ready: true }),
}));
import { ForwardedCollectionPreview } from "./ForwardedCollectionPreview";
import { ForwardedRecordPreview } from "./ForwardedRecordPreview";
let root: Root, host: HTMLDivElement;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("TextDecoder", globalThis.TextDecoder);
  state.current = true;
  state.generation = 1;
  state.save.mockReset().mockResolvedValue(null);
  state.exportAttachment.mockReset().mockResolvedValue("/tmp/export.bin");
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = vi.fn(() => "blob:attachment");
      static revokeObjectURL = vi.fn();
    },
  );
  state.readMedia
    .mockReset()
    .mockRejectedValue(new Error("not retained media"));
  state.readFile.mockReset().mockResolvedValue(
    new TextEncoder().encode(
      JSON.stringify({
        format: "MTCHAT1",
        title: "History",
        created_at_ms: 1,
        messages: [
          {
            sender_name: "Alice",
            wall_clock: 1,
            text: "<script>literal text</script>",
            file: null,
          },
        ],
      }),
    ).buffer,
  );
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
it("shows the collection count and a localized empty row", async () => {
  await act(async () =>
    root.render(
      createElement(ForwardedCollectionPreview, {
        collection: {
          title: "History",
          messages: [
            {
              sender_id: "a",
              sender_name: "Alice",
              wall_clock: 1,
              text: "",
              sticker: null,
            },
          ],
        },
      }),
    ),
  );
  expect(host.textContent).toContain("messageForwarding.recordCount");
  await act(async () =>
    host.querySelector<HTMLButtonElement>("button")!.click(),
  );
  expect(
    document.querySelector('[data-testid="forwarded-collection-messages"]')
      ?.textContent,
  ).toContain("composer.message");
});

async function renderRecord(fileConv = "archive", ready = true) {
  await act(async () =>
    root.render(
      createElement(ForwardedRecordPreview, {
        fileConv,
        ready,
        name: "history.mtchat",
        size: 100,
        mime: "application/octet-stream",
      }),
    ),
  );
}
async function open() {
  await renderRecord();
  await act(async () =>
    host.querySelector<HTMLButtonElement>("button")!.click(),
  );
}
it.each(["owner", "file", "availability"])(
  "requires a fresh click after a change of %s",
  async (change) => {
    await open();
    if (change === "owner") state.generation++;
    if (change === "availability") await renderRecord("archive", false);
    await renderRecord(change === "file" ? "replacement" : "archive");
    expect(state.readMedia).toHaveBeenCalledTimes(1);
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    await act(async () =>
      host.querySelector<HTMLButtonElement>("button")!.click(),
    );
    expect(state.readMedia).toHaveBeenCalledTimes(2);
  },
);
it("uses durable-first fallback and renders historical text without HTML", async () => {
  await open();
  expect(state.readMedia).toHaveBeenCalledWith("archive");
  expect(state.readFile).toHaveBeenCalledWith("archive");
  expect(
    document.querySelector('[data-testid="forwarded-record-messages"]')
      ?.textContent,
  ).toContain("<script>literal text</script>");
  expect(
    document.querySelector('[data-testid="forwarded-record-messages"] script'),
  ).toBeNull();
});
it("shows an explicit decoding failure for corrupt records", async () => {
  state.readFile.mockResolvedValue(new TextEncoder().encode("{}").buffer);
  await open();
  expect(document.querySelector('[role="alert"]')?.textContent).toBe(
    "messageForwarding.recordInvalid",
  );
});
it("does not initiate fallback after the source session retires", async () => {
  state.readMedia.mockImplementation(async () => {
    state.current = false;
    throw new Error("retired");
  });
  await open();
  expect(state.readFile).not.toHaveBeenCalled();
  expect(
    document.querySelector('[data-testid="forwarded-record-messages"]'),
  ).toBeNull();
});

it("cancels attachment export without writing, then exports the exact message index", async () => {
  state.readFile.mockResolvedValue(
    new TextEncoder().encode(
      JSON.stringify({
        format: "MTCHAT1",
        title: "History",
        created_at_ms: 1,
        messages: [
          {
            sender_name: "Alice",
            wall_clock: 1,
            text: "",
            file: {
              name: "image.png",
              mime: "image/png",
              size: 1,
              data_base64: "YQ==",
            },
          },
        ],
      }),
    ).buffer,
  );
  await open();
  const button = [
    ...document.querySelectorAll<HTMLButtonElement>("button"),
  ].find((button) => button.textContent === "messageForwarding.recordSave")!;
  await act(async () => button.click());
  expect(state.save).toHaveBeenCalledWith({
    defaultPath: expect.stringMatching(/^MeshTalk-.*\.png$/),
  });
  expect(state.exportAttachment).not.toHaveBeenCalled();
  state.save.mockResolvedValue("/tmp/export.bin");
  await act(async () => button.click());
  expect(state.exportAttachment).toHaveBeenCalledWith(
    "owner",
    "archive",
    0,
    "/tmp/export.bin",
  );
});

it("zooms forwarded images, keeps movies playable, and releases every embedded attachment on close", async () => {
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  const attachments = [
    { name: "frame.png", mime: "image/png", bytes: [1] },
    { name: "movie.mp4", mime: "video/mp4", bytes: [2] },
    { name: "empty.jpg", mime: "image/jpeg", bytes: [] },
    { name: "note.txt", mime: "text/plain", bytes: [3] },
  ];
  await act(async () =>
    root.render(
      createElement(ForwardedCollectionPreview, {
        collection: {
          title: "Archive",
          messages: attachments.map((attachment, i) => ({
            sender_id: "a",
            sender_name: "Alice",
            wall_clock: i + 1,
            text: "",
            sticker: null,
            attachment,
          })),
        },
      }),
    ),
  );
  await act(async () => host.querySelector("button")!.click());
  expect(document.querySelector("video")?.controls).toBe(true);
  expect(document.body.textContent).toContain("empty.jpg");
  expect(document.body.textContent).toContain("note.txt");
  await act(async () =>
    document.querySelector("img[alt='frame.png']")!.closest("button")!.click(),
  );
  const stage = document.querySelector<HTMLElement>(
    '[data-testid="forwarded-image-stage"]',
  )!;
  const img = stage.querySelector("img")!;
  vi.spyOn(stage, "getBoundingClientRect").mockReturnValue(
    new DOMRect(0, 0, 320, 240),
  );
  Object.defineProperties(img, {
    clientWidth: { value: 320 },
    clientHeight: { value: 240 },
  });
  const zoom = async (label: string) =>
    act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          'button[aria-label="files.' + label + '"]',
        )!
        .click(),
    );
  await zoom("zoomIn");
  expect(img.style.transform).toContain("scale(1.25)");
  await zoom("zoomOut");
  expect(img.style.transform).toContain("scale(1)");
  await zoom("zoomIn");
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('button[title="files.fitToWindow"]')!
      .click(),
  );
  expect(img.style.transform).toContain("scale(1)");
  await act(async () => root.render(null));
  expect(URL.revokeObjectURL).toHaveBeenCalledTimes(4);
  vi.restoreAllMocks();
});
