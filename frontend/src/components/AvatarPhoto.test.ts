// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { GroupAvatar } from "./GroupAvatar";
import { IdentityGlyph } from "./identity";
const photo = vi.hoisted(() => ({ value: "" }));
vi.mock("@/store/chat", () => ({
  useChat: (select: (state: unknown) => unknown) =>
    select({
      channelMembersById: {},
      peers: [],
      channels: [],
      myId: "me",
      myAccountId: "self",
    }),
}));
vi.mock("@/store/avatars", () => ({
  useAvatar: (id: string) => (id === "photo" ? photo.value : undefined),
}));
it.each(["person", "group"])(
  "falls back after a broken %s image and accepts its replacement",
  async (kind) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const host = document.createElement("div"),
      root = createRoot(host);
    const render = () =>
      act(async () =>
        root.render(
          kind === "group"
            ? createElement(GroupAvatar, { channelId: "photo" })
            : createElement(IdentityGlyph, { seed: "photo" }),
        ),
      );
    try {
      photo.value = "data:image/png;base64,AAAA";
      await render();
      await act(async () => {
        host.querySelector("img")!.dispatchEvent(new Event("error"));
      });
      expect(host.querySelector("img")).toBeNull();
      expect(host.querySelector("svg")).not.toBeNull();
      photo.value = "data:image/png;base64,BBBB";
      await render();
      expect(host.querySelector("img")!.src).toBe(photo.value);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  },
);
