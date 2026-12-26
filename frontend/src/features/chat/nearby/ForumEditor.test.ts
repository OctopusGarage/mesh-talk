// @vitest-environment jsdom
import { Activity, act, createElement, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { nearbyApi } from "@/lib/api/nearby";
import { invoke } from "@tauri-apps/api/core";
import { ForumEditor, type ForumDraft } from "./ForumEditor";
import { prepareForumImage, packForumBody } from "./forumContent";
import i18n from "@/lib/i18n";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));
const native = vi.hoisted(() => ({ listen: vi.fn(), stop: vi.fn() }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({ onDragDropEvent: native.listen }),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("./forumContent", async (original) => ({
  ...(await original<typeof import("./forumContent")>()),
  prepareForumImage: vi.fn(),
}));

const image = { digest: "a".repeat(64), bytes: 3, data: "YWJj" };
const busy = vi.fn(),
  error = vi.fn();
let host: HTMLDivElement, root: Root;
function Editor() {
  const [draft, change] = useState<ForumDraft>({
    id: "post",
    revision: 1,
    title: "",
    text: "before after",
    images: [],
    markdown: false,
  });
  return createElement(ForumEditor, {
    api: nearbyApi("owner", "view"),
    draft,
    onChange: change,
    onError: error,
    disabled: false,
    onBusy: busy,
  });
}
beforeEach(async () => {
  Object.assign(globalThis, { IS_REACT_ACT_ENVIRONMENT: true });
  vi.clearAllMocks();
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  native.listen.mockResolvedValue(native.stop);
  vi.mocked(prepareForumImage).mockResolvedValue(image);
  await i18n.changeLanguage("en");
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(createElement(Editor)));
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
function transfer(type: string, files: File[]) {
  const event = new Event(type, { bubbles: true, cancelable: true });
  Object.assign(
    event,
    type === "paste"
      ? { clipboardData: { files } }
      : { dataTransfer: { files, types: ["Files"] } },
  );
  host.querySelector("textarea")!.dispatchEvent(event);
  return event;
}

it("inserts a pasted image at the selection, previews the signed image once, and rejects excess files", async () => {
  const field = host.querySelector("textarea")!;
  field.setSelectionRange(7, 7);
  const file = new File(["abc"], "photo[1].jpg");
  await act(async () => {
    expect(transfer("paste", [file]).defaultPrevented).toBe(true);
  });
  const tag = `![photo 1 .jpg](photo-1)`;
  expect(field.value).toBe("before " + tag + "after");
  expect(field.value).not.toContain(image.digest);
  expect(host.querySelector("img")?.src).toBe("data:image/jpeg;base64,YWJj");
  expect(
    host.querySelector<HTMLInputElement>("[type=checkbox]")!.disabled,
  ).toBe(true);
  await act(async () => {
    transfer("drop", [file]);
  });
  expect(field.value.split(tag)).toHaveLength(3);
  await act(async () => {
    host.querySelector<HTMLButtonElement>("[aria-pressed]")!.click();
  });
  expect(host.querySelectorAll("img")).toHaveLength(1);
  expect(host.querySelector("img")?.src).toBe("data:image/jpeg;base64,YWJj");
  await act(async () => {
    host.querySelector<HTMLButtonElement>("[aria-pressed]")!.click();
  });
  await act(async () => {
    expect(transfer("dragover", []).defaultPrevented).toBe(true);
    transfer("drop", [file, file]);
  });
  expect(error).toHaveBeenCalledWith(i18n.t("nearby.imageLimit"));
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[aria-label^="Remove "]')!.click(),
  );
  expect(field.value).toBe("before after");
  expect(document.activeElement).toBe(field);
  expect(host.querySelector("img")).toBeNull();
  expect(busy.mock.calls.flat()).toEqual([true, false, true, false]);
});

it("reads native dropped paths only inside the editor and releases its listener on exit", async () => {
  const drop = native.listen.mock.calls[0][0];
  vi.mocked(invoke).mockResolvedValue(new Uint8Array([1]).buffer);
  const send = (x: number) =>
    drop({
      payload: {
        type: "drop",
        paths: ["/photos/local.png"],
        position: { x, y: 0 },
      },
    });
  await act(async () => send(50));
  expect(invoke).not.toHaveBeenCalled();
  const previous = Object.getOwnPropertyDescriptor(
    document,
    "elementFromPoint",
  );
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: vi
      .fn()
      .mockReturnValueOnce(host)
      .mockReturnValue(host.querySelector("textarea")),
  });
  try {
    await act(async () => send(0));
    expect(invoke).not.toHaveBeenCalled();
    await act(async () => send(0));
  } finally {
    if (previous) Object.defineProperty(document, "elementFromPoint", previous);
    else Reflect.deleteProperty(document, "elementFromPoint");
  }
  expect(invoke).toHaveBeenCalledWith("nearby_dropped_image", {
    owner: "owner",
    view: "view",
    path: "/photos/local.png",
  });
  expect(host.querySelector("textarea")?.value).toContain("![local.png]");
  await act(async () => root.render(null));
  expect(native.stop).toHaveBeenCalledOnce();
  await act(async () => send(0));
  expect(invoke).toHaveBeenCalledTimes(1);
});

it("keeps the draft and re-enables the picker after a conversion error", async () => {
  vi.mocked(prepareForumImage).mockRejectedValueOnce(Error("invalid image"));
  const picker = host.querySelector<HTMLInputElement>("[type=file]")!;
  const open = vi.spyOn(picker, "click");
  await act(async () => {
    host.querySelectorAll("button")[1].click();
  });
  expect(open).toHaveBeenCalledOnce();
  Object.defineProperty(picker, "files", {
    value: [new File(["bad"], "bad.png")],
  });
  await act(async () => {
    picker.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(error).toHaveBeenCalledWith(i18n.t("nearby.imageError"));
  expect(host.querySelector("textarea")?.value).toBe("before after");
  expect(busy.mock.calls.flat()).toEqual([true, false]);
});

it("edits the optional title, switches formats and ignores non-file drags and pastes", async () => {
  const title = host.querySelector<HTMLInputElement>("input[maxlength]")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(title, "Field notes");
    title.dispatchEvent(new Event("input", { bubbles: true }));
    host.querySelector<HTMLInputElement>("input[type=checkbox]")!.click();
  });
  await act(async () =>
    host.querySelector<HTMLButtonElement>("[aria-pressed]")!.click(),
  );
  expect(host.querySelector("h2")?.textContent).toBe("Field notes");
  await act(async () =>
    host.querySelector<HTMLButtonElement>("[aria-pressed]")!.click(),
  );
  for (const type of ["dragover", "drop", "paste"]) {
    const event = Object.assign(
      new Event(type, { bubbles: true, cancelable: true }),
      { dataTransfer: { types: ["text/plain"] }, clipboardData: { files: [] } },
    );
    host.querySelector("textarea")!.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(false);
  }
  expect(prepareForumImage).not.toHaveBeenCalled();
});

it("ignores a second file while preparing a dropped image and never writes into a closed editor", async () => {
  let finish!: (value: typeof image) => void;
  vi.mocked(prepareForumImage).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const file = new File(["abc"], "late.jpg");
  await act(async () => {
    transfer("paste", [file]);
    transfer("drop", [file]);
  });
  expect(prepareForumImage).toHaveBeenCalledOnce();
  await act(async () => root.render(null));
  await act(async () => finish(image));
  expect(error).not.toHaveBeenCalled();
  expect(busy.mock.calls.flat()).toEqual([true, false]);
});

it("retires pending image preparation across a hidden and resumed editor", async () => {
  const show = (mode: "visible" | "hidden") =>
    act(async () =>
      root.render(
        createElement(Activity, { mode, children: createElement(Editor) }),
      ),
    );
  await show("visible");
  let finish!: (value: typeof image) => void;
  vi.mocked(prepareForumImage).mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await act(async () => {
    transfer("paste", [new File(["abc"], "late.jpg")]);
  });
  await show("hidden");
  expect(busy.mock.calls.flat()).toEqual([true, false]);
  await show("visible");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "late.jpg",
  );
  const input = host.querySelector<HTMLInputElement>("input[type=file]")!;
  const pick = vi.spyOn(input, "click").mockImplementation(() => {});
  const actions = host.querySelectorAll<HTMLButtonElement>(
    "[role=alert] button",
  );
  await act(async () => actions[0].click());
  expect(pick).toHaveBeenCalledOnce();
  await act(async () => actions[1].click());
  expect(host.querySelector("[role=alert]")).toBeNull();
  await act(async () => finish(image));
  expect(host.querySelector("textarea")!.value).toBe("before after");
  expect(busy.mock.calls.flat()).toEqual([true, false]);
});

it("keeps paste available after native drop registration fails, then removes only the selected photo", async () => {
  native.listen.mockRejectedValueOnce(Error("no native drops"));
  await act(async () => root.render(createElement(Editor, { key: "retry" })));
  expect(host.querySelector("[role=alert]")?.textContent).toContain(
    i18n.t("nearby.addImage"),
  );
  vi.mocked(prepareForumImage)
    .mockResolvedValueOnce(image)
    .mockResolvedValueOnce({ ...image, digest: "b".repeat(64) });
  await act(async () => {
    transfer("paste", [new File(["a"], "one.jpg"), new File(["b"], "two.jpg")]);
  });
  const remove = host.querySelector<HTMLButtonElement>(
    '[aria-label="Remove one.jpg"]',
  )!;
  await act(async () => remove.click());
  const field = host.querySelector("textarea")!;
  expect(field.value).not.toContain("one.jpg");
  expect(field.value).toContain("two.jpg");
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(field, "No images left");
    field.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(host.querySelector("img")).toBeNull();
});

it("retries opening a Markdown link without navigating the editor", async () => {
  const opener = await import("@tauri-apps/plugin-opener");
  const launch = vi
    .mocked(opener.openUrl)
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(undefined);
  try {
    const { ForumBody } = await import("./ForumBody");
    await act(async () =>
      root.render(
        createElement(ForumBody, {
          body: packForumBody("[Docs](https://example.org/help)", true, [])
            .body,
          markdown: true,
        }),
      ),
    );
    const link = host.querySelector("button")!;
    await act(async () => link.click());
    expect(host.textContent).toContain(i18n.t("nearby.linkFailed"));
    await act(async () => link.click());
    expect(host.querySelector("[role=alert]")).toBeNull();
    expect(launch).toHaveBeenLastCalledWith("https://example.org/help");
  } finally {
    launch.mockReset();
  }
});
