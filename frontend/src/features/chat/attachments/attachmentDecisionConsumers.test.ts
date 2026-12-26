// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
import type { ChatMessage } from "@/store/chat";

const fixture = vi.hoisted(() => ({
  current: true,
  manual: false,
  decide: vi.fn(),
  refresh: vi.fn(),
  setError: vi.fn(),
  readSettings: vi.fn(),
  readStatuses: vi.fn(),
  reveal: vi.fn(),
  copy: vi.fn(),
  save: vi.fn(),
  dismiss: vi.fn(),
  saved: {} as Record<string, string>,
  changeTrayOpen: undefined as ((open: boolean) => void) | undefined,
  statuses: { attachment: { consent: "pending", ready: false } },
  file: {
    fileConv: "attachment",
    name: "document.txt",
    mime: "text/plain",
    size: 12,
    media: false,
    fromName: "Alice",
  },
}));
vi.mock("@/lib/api", () => ({
  chat: { decideAttachment: fixture.decide },
  settings: { get: fixture.readSettings },
}));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({ current: () => fixture.current }),
  useChat: Object.assign(
    (
      selector: (state: {
        ready: boolean;
        incomingFiles: (typeof fixture.file)[];
        setError: typeof fixture.setError;
        dismissFile: () => void;
      }) => unknown,
    ) =>
      selector({
        ready: true,
        incomingFiles: [fixture.file],
        setError: fixture.setError,
        dismissFile: fixture.dismiss,
      }),
    { getState: () => ({ incomingFiles: [fixture.file] }) },
  ),
}));
vi.mock("@/store/fileAvailability", () => ({
  markUnavailableFileError: () => false,
  useFileStatus: () => fixture.statuses.attachment,
  useFileAvailability: Object.assign(
    (selector: (state: { statuses: typeof fixture.statuses }) => unknown) =>
      selector({
        get statuses() {
          fixture.readStatuses();
          return fixture.statuses;
        },
      }),
    { getState: () => ({ statuses: fixture.statuses }) },
  ),
  refreshFileAvailability: fixture.refresh,
  watchFileAvailability: () => () => {},
}));
vi.mock("@/lib/savedDownloads", () => ({
  manualRecovery: () => fixture.manual,
  useOriginals: () => new Set(["attachment"]),
  originalLocationLabel: () => "files.originalFolder",
  withOriginal: async (
    _id: string,
    _lease: unknown,
    activate: (path: string) => Promise<void>,
    unavailable: () => void,
  ) => {
    try {
      await activate("/work/document.txt");
    } catch {
      unavailable();
    }
  },
  useSavedDownloadPath: (key: string) => fixture.saved[key],
  useSavedDownloads: () => fixture.saved,
  savedDownloadPath: (key: string) => fixture.saved[key],
}));
vi.mock("@/lib/sensitiveClipboard", () => ({
  copySensitiveText: fixture.copy,
}));
vi.mock("@/lib/attachmentSave", async (original) => ({
  ...(await original<typeof import("@/lib/attachmentSave")>()),
  saveAttachment: fixture.save,
}));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: fixture.reveal,
}));
vi.mock("../TransferBar", () => ({ TransferBar: () => null }));
vi.mock("@/components/ui/dialog", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange?: (open: boolean) => void;
    }) => {
      if (onOpenChange) fixture.changeTrayOpen = onOpenChange;
      return createElement(Wrap, null, children);
    },
    DialogContent: Wrap,
    DialogHeader: Wrap,
    DialogTitle: Wrap,
    DialogDescription: Wrap,
    DialogTrigger: Wrap,
  };
});
import { MessageBubble } from "../MessageBubble";
import { FilesTray } from "../FilesTray";

let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  await i18n.changeLanguage("en");
  fixture.current = true;
  fixture.saved = {};
  fixture.reveal.mockReset().mockResolvedValue(undefined);
  fixture.decide.mockReset().mockResolvedValue(undefined);
  fixture.refresh.mockReset().mockResolvedValue(undefined);
  fixture.setError.mockReset();
  fixture.readSettings.mockReset().mockResolvedValue({ download_dir: "" });
  fixture.readStatuses.mockClear();
  fixture.changeTrayOpen = undefined;
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
});
async function render(consumer: string, open = true) {
  await act(async () =>
    root.render(
      consumer === "tray"
        ? createElement(FilesTray)
        : createElement(MessageBubble, {
            m: {
              id: "message",
              fromMe: consumer === "sender",
              who: "Alice",
              text: "",
              wallClock: 1,
              replyTo: null,
              file: fixture.file,
            } as ChatMessage,
            parent: null,
            showAuthor: false,
            isChannel: false,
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
    ),
  );
  if (consumer === "tray" && open)
    await act(async () => fixture.changeTrayOpen!(true));
}

it.each(["close", "retire"] as const)(
  "ignores a pending folder read after %s and loads the current folder on reopen",
  async (action) => {
    let finish!: (settings: { download_dir: string }) => void;
    fixture.readSettings
      .mockImplementationOnce(
        () =>
          new Promise((resolve) => {
            finish = resolve;
          }),
      )
      .mockResolvedValueOnce({ download_dir: "/current/downloads" });
    await render("tray", false);
    await act(async () => fixture.changeTrayOpen!(true));
    expect(fixture.readSettings).toHaveBeenCalledOnce();
    if (action === "close") {
      await act(async () => fixture.changeTrayOpen!(false));
    } else {
      fixture.current = false;
    }
    await act(async () => finish({ download_dir: "/retired/downloads" }));
    expect(host.textContent).not.toContain("/retired/downloads");

    if (action === "retire") {
      await act(async () => fixture.changeTrayOpen!(false));
      fixture.current = true;
    }
    await act(async () => fixture.changeTrayOpen!(true));
    expect(host.textContent).toContain("/current/downloads");
  },
);

it("reads progress only while the file tray is open", async () => {
  await render("tray", false);
  expect(fixture.readStatuses).not.toHaveBeenCalled();
  await act(async () => fixture.changeTrayOpen!(true));
  expect(fixture.readStatuses).toHaveBeenCalled();
  fixture.readStatuses.mockClear();
  await act(async () => fixture.changeTrayOpen!(false));
  expect(fixture.readStatuses).not.toHaveBeenCalled();
});
it("filters received files by sender while the tray is open", async () => {
  await render("tray");
  const search = host.querySelector<HTMLInputElement>(
    '[data-testid="files-search"]',
  )!;
  const enter = (value: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(search, value);
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });

  expect(host.textContent).toContain("document.txt");
  await enter("bob");
  expect(host.textContent).not.toContain("document.txt");
  await enter(" ALICE ");
  expect(host.textContent).toContain("document.txt");
});
function expectFailure(consumer: string, message: string) {
  if (consumer === "tray") {
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(
      message,
    );
    expect(fixture.setError).not.toHaveBeenCalled();
  } else {
    expect(fixture.setError).toHaveBeenCalledWith(message);
  }
}
async function click(accept: boolean) {
  const label = i18n.t(accept ? "files.approve" : "files.decline");
  const button = [...host.querySelectorAll("button")].find(
    (candidate) => candidate.textContent === label,
  )!;
  expect(button).toBeTruthy();
  await act(async () => button.click());
}
it.each(["bubble", "tray"])(
  "%s approval buttons submit distinct accept and decline decisions",
  async (consumer) => {
    await render(consumer);
    await click(true);
    await click(false);
    expect(fixture.decide.mock.calls).toEqual([
      ["attachment", true],
      ["attachment", false],
    ]);
    expect(fixture.refresh.mock.calls).toEqual([
      [["attachment"]],
      [["attachment"]],
    ]);
    expect(fixture.setError).not.toHaveBeenCalled();
  },
);
it.each(["bubble", "tray"])(
  "%s translates approval refresh errors locally",
  async (consumer) => {
    fixture.refresh.mockRejectedValue(new Error("availability failed"));
    await render(consumer);
    await click(true);
    expectFailure(
      consumer,
      i18n.t("files.approvalFailed", { error: "availability failed" }),
    );
  },
);
it.each(["bubble", "tray"])(
  "%s ignores a stale native completion",
  async (consumer) => {
    let finish!: () => void;
    fixture.decide.mockImplementation(
      () =>
        new Promise<void>((resolve) => {
          finish = resolve;
        }),
    );
    await render(consumer);
    await click(true);
    fixture.current = false;
    await act(async () => finish());
    expect(fixture.refresh).not.toHaveBeenCalled();
    if (consumer === "tray")
      expect(host.querySelector('[role="alert"]')).toBeNull();
    expect(fixture.setError).not.toHaveBeenCalled();
  },
);

it.each(["bubble", "tray"])(
  "%s reveals a saved attachment and reports native errors",
  async (consumer) => {
    fixture.saved.attachment = "/Downloads/document.txt";
    await render(consumer);
    const button = [...host.querySelectorAll("button")].find(
      (item) =>
        item.getAttribute("aria-label") === i18n.t("files.reveal") ||
        item.textContent === i18n.t("files.reveal"),
    )!;
    await act(async () => button.click());
    expect(fixture.reveal).toHaveBeenCalledExactlyOnceWith(
      "/Downloads/document.txt",
    );
    fixture.reveal.mockRejectedValueOnce(new Error("File manager unavailable"));
    await act(async () => button.click());
    expectFailure(
      consumer,
      i18n.t("files.couldntOpen", { error: "File manager unavailable" }),
    );
  },
);

it("locates the sender's original before an exported copy without checking download readiness", async () => {
  fixture.saved.attachment = "/Downloads/document.txt";
  await render("sender");
  const button = host.querySelector<HTMLButtonElement>(
    `button[aria-label="${i18n.t("files.originalFolder")}"]`,
  )!;
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(fixture.reveal).toHaveBeenCalledExactlyOnceWith("/work/document.txt");
  fixture.reveal.mockRejectedValueOnce(new Error("moved"));
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('button[title="document.txt"]')!
      .click(),
  );
  expect(fixture.setError).toHaveBeenCalledWith(
    i18n.t("files.originalUnavailable"),
  );
});

it("separates original path actions from a verified sent copy", async () => {
  document.body.append(host);
  try {
    await render("sender");
    const select = async (key: string) => {
      const label = host.querySelector<HTMLButtonElement>(
        'button[title="document.txt"]',
      )!;
      await act(async () => {
        label.dispatchEvent(
          new MouseEvent("contextmenu", {
            bubbles: true,
            cancelable: true,
            button: 2,
          }),
        );
      });
      const action = Array.from(
        document.querySelectorAll<HTMLElement>('[role="menuitem"]'),
      ).find((el) => el.textContent === i18n.t(key));
      expect(action, key).toBeTruthy();
      await act(async () => action!.click());
    };
    await select("files.originalFolder");
    expect(fixture.reveal).toHaveBeenCalledWith("/work/document.txt");
    await select("files.copyOriginalPath");
    expect(fixture.copy).toHaveBeenCalledWith(
      "/work/document.txt",
      expect.any(String),
    );
    await select("files.saveSentCopy");
    expect(fixture.setError).toHaveBeenCalledWith(i18n.t("files.unavailable"));
    expect(fixture.save).not.toHaveBeenCalled();
    fixture.statuses.attachment.ready = true;
    await select("files.saveSentCopy");
    expect(fixture.save).toHaveBeenCalledWith(
      expect.objectContaining({ fileConv: "attachment" }),
      expect.anything(),
      { mode: "as" },
    );
    fixture.refresh.mockImplementationOnce(async () => {
      fixture.current = false;
    });
    await select("files.saveSentCopy");
    expect(fixture.save).toHaveBeenCalledOnce();
    fixture.current = true;
    fixture.save.mockRejectedValueOnce(new Error("denied"));
    await select("files.saveSentCopy");
    expect(fixture.setError).toHaveBeenLastCalledWith(
      expect.stringContaining("denied"),
    );
  } finally {
    fixture.statuses.attachment.ready = false;
    host.remove();
  }
});

it("tracks a manual save failure in the tray and clears the failed filter on retry", async () => {
  const old = fixture.statuses.attachment;
  fixture.statuses.attachment = { consent: "accepted", ready: true };
  fixture.file.media = true;
  fixture.save
    .mockReset()
    .mockRejectedValueOnce(new Error("disk full"))
    .mockResolvedValueOnce(true);
  const byLabel = (label: string) =>
    [...host.querySelectorAll("button")].find(
      (b) =>
        b.textContent?.trim().split(" ")[0] === label || b.ariaLabel === label,
    )!;
  try {
    await render("tray");
    await act(async () => byLabel("Save").click());
    expect(host.textContent).toContain("disk full");
    await act(async () => byLabel("Failed").click());
    expect(byLabel("Failed").ariaPressed).toBe("true");
    await act(async () => byLabel("Save").click());
    expect(host.textContent).not.toContain("disk full");
    expect(host.textContent).not.toContain("document.txt");
    await act(async () => byLabel("Clear").click());
    expect(host.textContent).toContain("document.txt");
    await act(async () => byLabel("Dismiss").click());
    expect(fixture.dismiss).toHaveBeenCalledWith("attachment");
  } finally {
    fixture.file.media = false;
    fixture.statuses.attachment = old;
  }
});

it("keeps focus in search when retry removes an automatic failure from the filtered tray", async () => {
  const { useAutomaticDownloads } = await import("@/lib/automaticDownloads");
  const { useAuth } = await import("@/store/auth");
  const before = useAutomaticDownloads.getState(),
    auth = useAuth.getState(),
    old = fixture.statuses.attachment;
  fixture.statuses.attachment = { consent: "accepted", ready: true };
  useAutomaticDownloads.setState({ failures: { attachment: "offline" } });
  document.body.append(host);
  const button = (text: string) =>
    [...host.querySelectorAll("button")].find((b) =>
      b.textContent?.trim().startsWith(text),
    )!;
  try {
    await render("tray");
    await act(async () => button("Failed").click());
    expect(host.textContent).toContain("document.txt");
    await act(async () => button("Retry").click());
    expect(useAutomaticDownloads.getState().failures).toEqual({});
    expect(host.textContent).not.toContain("document.txt");
    expect(
      document.activeElement ===
        host.querySelector('[data-testid="files-search"]'),
    ).toBe(true);
    await act(async () =>
      useAuth.setState({ generation: auth.generation + 1 }),
    );
    expect(host.textContent).not.toContain("offline");
  } finally {
    host.remove();
    fixture.statuses.attachment = old;
    await act(async () => {
      useAutomaticDownloads.setState(before, true);
      useAuth.setState(auth, true);
    });
  }
});

it("switches from automatic retry to manual save without revealing a stale path", async () => {
  const { useAutomaticDownloads } = await import("@/lib/automaticDownloads");
  const before = useAutomaticDownloads.getState(),
    old = fixture.statuses.attachment;
  fixture.statuses.attachment = { consent: "accepted", ready: true };
  fixture.save.mockReset().mockResolvedValue(true);
  useAutomaticDownloads.setState({ failures: { attachment: "no space" } });
  try {
    await render("bubble");
    await act(async () =>
      host.querySelector<HTMLButtonElement>("[data-download-error]")!.click(),
    );
    expect(useAutomaticDownloads.getState().failures).toEqual({});
    expect(fixture.save).not.toHaveBeenCalled();
    fixture.manual = true;
    await render("bubble");
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[aria-label="Save"]')!.click(),
    );
    expect(fixture.save).toHaveBeenCalledOnce();
    expect(fixture.reveal).not.toHaveBeenCalled();
  } finally {
    fixture.manual = false;
    fixture.statuses.attachment = old;
    await act(async () => useAutomaticDownloads.setState(before, true));
  }
});

it("offers the record viewer for small forwarded media only after consent", async () => {
  const old = fixture.statuses.attachment;
  const file = { ...fixture.file };
  Object.assign(fixture.file, { media: true, name: "history.mtchat" });
  try {
    fixture.statuses.attachment = { consent: "accepted", ready: true };
    await render("bubble");
    expect(
      host.querySelector<HTMLButtonElement>(
        '[data-testid="forwarded-record-open"]',
      )?.disabled,
    ).toBe(false);
    fixture.statuses.attachment = old;
    await render("bubble");
    expect(
      host.querySelector('[data-testid="forwarded-record-open"]'),
    ).toBeNull();
  } finally {
    fixture.statuses.attachment = old;
    Object.assign(fixture.file, file);
  }
});
