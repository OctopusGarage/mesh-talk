// @vitest-environment jsdom
import { useStickerActions, signal } from "./useStickerActions";
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { ChatMessage } from "@/store/conversationModel";
import { usePacks } from "@/store/packs";
import { chat } from "@/lib/api/chat";
import { encodeStickerMediaName } from "@/lib/stickerMedia";
import { personal, identity } from "@/lib/personalStickers";
import { MessageStickerActions } from "./PersonalStickerActions";
import { webcrypto } from "node:crypto";

vi.mock("@/components/ui/context-menu", () => ({
  ContextMenuItem: ({
    onSelect,
    children,
    disabled,
  }: {
    onSelect: () => void;
    children: ReactNode;
    disabled: boolean;
  }) => createElement("button", { onClick: onSelect, disabled }, children),
}));
vi.mock("@/lib/packImages", () => ({ verifyPackImages: async () => {} }));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => ({ current: () => true }),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
const message: ChatMessage = {
  id: "a".repeat(64),
  text: "",
  wallClock: 1,
  fromMe: false,
  who: "Alice",
  replyTo: null,
  file: {
    media: true,
    fileConv: "b".repeat(64),
    name: encodeStickerMediaName("pack:cats:wave", "👋", "png", "Wave"),
    size: 3,
    mime: "image/png",
  },
};
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("crypto", webcrypto);
  usePacks.setState({ scope: { owner: "local", account: "me" }, packs: [] });
  vi.spyOn(chat, "readMedia").mockResolvedValue(
    new Uint8Array([1, 2, 3]).buffer,
  );
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function render(m: ChatMessage) {
  await act(async () =>
    root.render(createElement(MessageStickerActions, { message: m })),
  );
}
it("never requests a restricted, expired, pending or recalled body", async () => {
  for (const patch of [
    { expiresAtMs: Date.now() + 100000 },
    { expiresAtMs: 1 },
    { pending: true },
    { recalled: true },
    { protection: {} },
  ]) {
    await render({ ...message, ...patch } as ChatMessage);
    expect(host.textContent).toBe("");
  }
  expect(chat.readMedia).not.toHaveBeenCalled();
});
it.each([true, false])(
  "adds an eligible image without installing a pack (sticker=%s)",
  async (sticker) => {
    const m = sticker
      ? message
      : { ...message, file: { ...message.file!, name: "photo.png" } };
    await render(m);
    await vi.waitFor(async () => {
      await act(async () => {});
      expect(host.textContent).toContain("personalStickers.add");
    });
    await act(async () => {
      host.querySelector("button")!.click();
      await vi.waitFor(() =>
        expect(personal()!.snapshot().catalog.rows).toHaveLength(1),
      );
    });
    const row = personal()!.snapshot().catalog.rows[0];
    expect(identity(row).id).toBe(
      sticker ? "pack:cats:wave" : "image:" + row.hash,
    );
    expect(host.querySelector("button")!.disabled).toBe(true);
    expect(usePacks.getState().packs).toEqual([]);
  },
);
it("disables saving when the received image length differs from the message", async () => {
  vi.mocked(chat.readMedia).mockResolvedValueOnce(new ArrayBuffer(2));
  await render(message);
  expect(host.textContent).toBe("files.unavailable");
  expect(host.querySelector("button")!.disabled).toBe(true);
});
it("opens an uninstalled source, reports save failure and discards expired or stale notices", async () => {
  const lib = personal()!;
  const open = vi.fn();
  function Menu() {
    const notice = useStickerActions(open);
    return createElement(
      "div",
      null,
      notice,
      createElement(MessageStickerActions, {
        message: { ...message, file: undefined },
        legacy: {
          id: "pack:cats:wave",
          emoji: "👋",
          url: "data:image/png;base64,AQID",
        },
      }),
    );
  }
  vi.spyOn(lib, "add").mockRejectedValueOnce(new Error("storage full"));
  await act(async () => root.render(createElement(Menu)));
  const [save, source] = host.querySelectorAll("button");
  await act(async () => source.click());
  expect(open).toHaveBeenCalledWith(":source:cats");
  vi.useFakeTimers();
  try {
    await act(async () => save.click());
    expect(host.textContent).toContain("personalStickers.failed");
    await act(async () => vi.advanceTimersByTimeAsync(2500));
    expect(host.textContent).not.toContain("personalStickers.failed");
    await act(async () => {
      usePacks.setState({ scope: null });
      signal({ lib, pack: "stale" });
    });
    expect(open).toHaveBeenCalledOnce();
  } finally {
    vi.useRealTimers();
  }
});

it("requires a capable picker and hands a pack to only one listener", async () => {
  const lib = personal()!;
  const open = vi.fn();
  function Listener({ enabled }: { enabled: boolean }) {
    useStickerActions(open, enabled);
    return null;
  }
  await act(async () =>
    root.render(createElement(Listener, { enabled: false })),
  );
  expect(signal({ lib, pack: "cats" })).toBe(false);
  await act(async () =>
    root.render(
      createElement(
        "div",
        null,
        createElement(Listener, { enabled: true }),
        createElement(Listener, { enabled: true }),
      ),
    ),
  );
  expect(signal({ lib, pack: "cats" })).toBe(true);
  expect(open).toHaveBeenCalledOnce();
});
