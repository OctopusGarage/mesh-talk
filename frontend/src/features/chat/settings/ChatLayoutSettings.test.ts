// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { AppSettings } from "@/lib/types";
import { ChatLayoutSettings } from "./ChatLayoutSettings";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string, args?: { pending: string; current: string }) =>
      args?.pending ? [key, args.pending, args.current].join(" ") : key,
  }),
}));

it("previews a pending layout choice and restores the saved layout if the write fails", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  let finish!: (accepted: boolean) => void;
  const update = vi.fn(() => new Promise<boolean>((done) => (finish = done)));
  const radio = (value: string) =>
    host.querySelector<HTMLInputElement>(`input[value="${value}"]`)!;
  try {
    await act(async () =>
      root.render(
        createElement(ChatLayoutSettings, {
          settings: {} as AppSettings,
          update,
        }),
      ),
    );
    expect(
      ["right", "comfortable", "standard"].every(
        (value) => radio(value).checked,
      ),
    ).toBe(true);
    const sample = host.querySelector("figure")!;
    expect(sample.textContent).toContain("settings.chatLayout.previewOutgoing");
    for (const sender of ["previewAlex", "previewYou", "previewSam"]) {
      expect(sample.textContent).toContain("settings.chatLayout." + sender);
    }
    expect(sample.querySelectorAll("p")).toHaveLength(3);
    const saved = sample.innerHTML;
    await act(async () => radio("left").click());
    expect(update).toHaveBeenCalledWith(
      { chat_message_side: "left" },
      "appearance",
    );
    expect(radio("left").checked).toBe(true);
    expect(sample.innerHTML).not.toBe(saved);
    const description = host.querySelector(
      "#" + radio("left").getAttribute("aria-describedby"),
    )!;
    expect(description.textContent).toContain(
      "settings.layoutPending settings.chatLayout.left settings.chatLayout.right",
    );
    expect(host.querySelector('[role="status"]')?.textContent).toContain(
      "settings.chatLayout.right",
    );
    await act(async () => finish(false));
    expect(description.textContent).toBe("");
    expect(radio("right").checked).toBe(true);
    expect(sample.innerHTML).toBe(saved);
    expect(host.querySelector('[role="status"]')).toBeNull();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("keeps later choices visible as queued saves across groups and reversals settle", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const writes: ((accepted: boolean) => void)[] = [];
  const update = vi.fn(
    () => new Promise<boolean>((resolve) => writes.push(resolve)),
  );
  const radio = (value: string) =>
    host.querySelector<HTMLInputElement>(`input[value="${value}"]`)!;
  const render = (settings: Partial<AppSettings>) =>
    root.render(
      createElement(ChatLayoutSettings, {
        settings: settings as AppSettings,
        update,
      }),
    );
  try {
    await act(async () => render({}));
    await act(async () => radio("left").click());
    await act(async () => radio("compact").click());
    expect(radio("compact").checked).toBe(true);
    expect(radio("left").checked).toBe(true);
    await act(async () => radio("right").click());
    expect(update.mock.calls).toEqual([
      [{ chat_message_side: "left" }, "appearance"],
      [{ chat_message_spacing: "compact" }, "appearance"],
      [{ chat_message_side: "right" }, "appearance"],
    ]);
    await act(async () => {
      render({ chat_message_side: "left" });
      writes[0](true);
    });
    expect(radio("right").checked).toBe(true);
    expect(radio("compact").checked).toBe(true);
    await act(async () => writes[1](false));
    expect(radio("comfortable").checked).toBe(true);
    expect(radio("right").checked).toBe(true);
    await act(async () => writes[2](false));
    expect(radio("left").checked).toBe(true);
    await act(async () => radio("right").click());
    await act(async () => radio("compact").click());
    await act(async () => {
      render({ chat_message_side: "right" });
      writes[3](true);
    });
    await act(async () => {
      render({ chat_message_side: "right", chat_message_spacing: "compact" });
      writes[4](true);
    });
    expect(host.textContent?.match(/settings.saved/g)).toHaveLength(2);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("moves keyboard focus to the preview and scrolls it into view", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(ChatLayoutSettings, {
          settings: {} as AppSettings,
          update: vi.fn(),
        }),
      ),
    );
    const jump = host.querySelector<HTMLButtonElement>(
      "button[aria-controls]",
    )!;
    const preview = document.getElementById(
      jump.getAttribute("aria-controls")!,
    )!;
    const scroll = vi.fn();
    preview.scrollIntoView = scroll;
    jump.focus();
    await act(async () => jump.click());
    expect(document.activeElement).toBe(preview);
    await act(async () => preview.querySelector("button")!.click());
    expect(document.activeElement).toBe(jump);
    expect(scroll).toHaveBeenCalledExactlyOnceWith({ block: "nearest" });
  } finally {
    await act(async () => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});
