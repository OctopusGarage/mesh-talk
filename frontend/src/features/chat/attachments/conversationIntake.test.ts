// @vitest-environment jsdom
import { Activity, act, createElement, type ComponentProps } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { useChat } from "@/store/chat";
import { useSettings } from "@/store/settings";
import { useAuth } from "@/store/auth";
import { useDrafts } from "@/store/drafts";
import type { Composer } from "../Composer";
import type { ScreenshotEditor } from "../ScreenshotEditor";
import i18n from "@/lib/i18n";
import { useAttachmentIntake } from "./useAttachmentIntake";
import { ConversationView } from "../ConversationView";

const originalAdmitImage = useChat.getState().admitImage;
const originalAdmitTextAndWait = useChat.getState().admitTextAndWait;
const originalRetry = useChat.getState().retry;

const native = vi.hoisted(() => ({
  invoke: vi.fn(),
  open: vi.fn(),
  register: vi.fn(),
  drop: null as
    | null
    | ((event: {
        payload: {
          type: "over" | "leave" | "drop";
          position?: { x: number; y: number };
          paths: string[];
        };
      }) => void),
}));
let editor: ComponentProps<typeof ScreenshotEditor> | null;
let composer: ComponentProps<typeof Composer>;
let actualComposer: typeof Composer | null = null;
vi.mock("@tauri-apps/api/core", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@tauri-apps/api/core")>()),
  invoke: native.invoke,
}));
vi.mock("@/lib/api/language", () => ({}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ open: native.open }));
vi.mock("@tauri-apps/api/webview", () => ({
  getCurrentWebview: () => ({
    onDragDropEvent: (callback: NonNullable<typeof native.drop>) => {
      native.drop = callback;
      return native.register(callback);
    },
  }),
}));
vi.mock("react-virtuoso", () => ({
  Virtuoso: ({
    data = [],
    itemContent,
  }: {
    data?: import("@/store/chat").ChatMessage[];
    itemContent: (
      index: number,
      message: import("@/store/chat").ChatMessage,
    ) => import("react").ReactNode;
  }) => data.map((message, index) => itemContent(index, message)),
}));
vi.mock("../MessageBubble", () => ({
  MessageBubble: ({
    m,
    onReply,
  }: {
    m: import("@/store/chat").ChatMessage;
    onReply: (message: import("@/store/chat").ChatMessage) => void;
  }) =>
    createElement(
      "button",
      { onClick: () => onReply(m), "data-testid": `reply-${m.id}` },
      "Reply",
    ),
}));
vi.mock("../Composer", () => ({
  Composer: (props: ComponentProps<typeof Composer>) => {
    composer = props;
    return actualComposer ? createElement(actualComposer, props) : null;
  },
}));
vi.mock("../ScreenshotEditor", () => ({
  ScreenshotEditor: (props: ComponentProps<typeof ScreenshotEditor>) => {
    editor = props;
    return null;
  },
}));
vi.mock("../ConversationHeaders", () => ({
  ConversationBio: () => null,
  ChannelHeader: () => null,
  DmHeader: () => null,
}));
vi.mock("../ConversationHistoryDialog", () => ({
  ConversationHistoryDialog: () => null,
}));
vi.mock("../AttachmentReceiveSettings", () => ({
  AttachmentReceiveSettings: () => null,
}));
vi.mock("../LinkDeviceDialog", () => ({ LinkDeviceDialog: () => null }));
vi.mock("../CallDialog", () => ({ CallButtons: () => null }));
vi.mock("../VerifyContactDialog", () => ({ VerifyContactDialog: () => null }));
vi.mock("../MemberProfileDialog", () => ({ MemberProfileDialog: () => null }));
vi.mock("../TransferBar", () => ({ TransferBar: () => null }));
vi.mock("@/lib/motion", () => ({ useMotionOK: () => false }));
let root: Root;
let container: HTMLDivElement;
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  editor = null;
  actualComposer = null;
  native.invoke.mockResolvedValue(false);
  native.register.mockResolvedValue(() => {});
  useAuth.setState({
    user: { id: "owner", username: "alice", display_name: "Alice" },
  });
  // This fixture mounts ConversationView directly, without ChatApp's loaders.
  useSettings.setState({
    owner: "owner",
    preferenceState: "loaded",
    expiryByChat: {},
  });
  useDrafts.setState({
    owner: "owner",
    generation: useAuth.getState().generation,
    texts: {},
    loaded: true,
    error: null,
  });
  useChat.setState({
    active: { kind: "account", id: "alice", name: "Alice" },
    ready: true,
    channels: [],
    messages: {},
    reactions: {},
    loading: false,
    error: null,
    sendFile: vi.fn().mockResolvedValue(undefined),
  });
  container = document.createElement("div");
  document.body.append(container);
  container.dataset.chatPane = "";
  root = createRoot(container);
  await act(async () => root.render(createElement(ConversationView)));
  const target = document.createElement("div");
  target.className = "conversation-canvas";
  target.getBoundingClientRect = () => new DOMRect(0, 0, 500, 700);
  container.prepend(target);
  Object.defineProperty(document, "elementFromPoint", {
    configurable: true,
    value: () => target,
  });
});
afterEach(async () => {
  await act(async () => root.unmount());
  useDrafts.getState().reset();
  container.remove();
  Reflect.deleteProperty(document, "elementFromPoint");
  vi.unstubAllGlobals();
});

it("cancelling a plaintext folder leaves the next file encrypted", async () => {
  native.open
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("/native/private.txt");
  const sendFile = vi.fn().mockResolvedValue(undefined);
  useChat.setState({ sendFile });
  await act(async () => {
    await composer.onAttachDirectory!("plainTcp");
    await composer.onAttach!();
  });
  expect(sendFile).toHaveBeenCalledOnce();
  expect(sendFile.mock.calls[0][0]).toBe("/native/private.txt");
  expect(sendFile.mock.calls[0][4]).toBeUndefined();
});

it.each(["onAttach", "onAttachDirectory"] as const)(
  "limits plaintext to %s and its retry",
  async (pick) => {
    await act(async () => {
      useChat.setState({
        myAccountId: "sender",
        sendFile: useChat.getInitialState().sendFile,
        intents: {},
        reload: vi.fn().mockResolvedValue(undefined),
      });
    });
    native.open
      .mockResolvedValueOnce("/native/plain.txt")
      .mockResolvedValueOnce("/native/encrypted.txt");
    let rejectPlain = true;
    native.invoke.mockImplementation(
      (command: string, args: { path?: string }) => {
        if (command !== "owner_enqueue_file") return Promise.resolve();
        if (args.path === "/native/plain.txt" && rejectPlain) {
          rejectPlain = false;
          return Promise.reject(new Error("temporarily unavailable"));
        }
        return Promise.resolve({ id: args.path, fileConv: args.path });
      },
    );
    await act(async () => {
      expect(composer.allowPlainTransfer).toBe(true);
      await composer[pick]!("plainTcp");
      expect(native.open).toHaveBeenCalledWith(
        pick === "onAttachDirectory"
          ? { multiple: false, directory: true }
          : { multiple: false },
      );
      await composer.onAttach!();
    });
    const [failed] = Object.values(useChat.getState().intents);
    expect(failed.message.failed).toBe(true);
    await act(async () => {
      await useChat.getState().retry(failed.message.clientId!);
    });
    const submissions = native.invoke.mock.calls
      .filter(([command]) => command === "owner_enqueue_file")
      .map(([, args]) => [args.path, args.transferMode]);
    expect(submissions).toEqual([
      ["/native/plain.txt", "plainTcp"],
      ["/native/encrypted.txt", undefined],
      ["/native/plain.txt", "plainTcp"],
    ]);
  },
);

it("deletes a pasted temp file when the conversation changes during staging", async () => {
  const path = deferred<string>();
  native.invoke.mockImplementation((command: string) =>
    command === "write_temp_file" ? path.promise : Promise.resolve(),
  );
  const file = new File(["image"], "photo.png", { type: "image/png" });
  Object.defineProperty(file, "arrayBuffer", {
    value: async () => new Uint8Array([1]).buffer,
  });
  let sending!: Promise<void>;
  await act(async () => {
    sending = composer.onPasteFiles!([file]);
  });
  await act(async () =>
    useChat.setState({ active: { kind: "account", id: "bob", name: "Bob" } }),
  );
  await act(async () => {
    path.resolve("/tmp/photo.png");
    await expect(sending).rejects.toMatchObject({ handedOffCount: 0 });
  });
  expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", {
    path: "/tmp/photo.png",
  });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

function file(name = "photo.png", type = "image/png") {
  const value = new File(["bytes"], name, { type });
  Object.defineProperty(value, "arrayBuffer", {
    value: vi.fn(async () => new Uint8Array([1, 2]).buffer),
    configurable: true,
  });
  return value;
}
async function switchConversation() {
  await act(async () =>
    useChat.setState({ active: { kind: "account", id: "bob", name: "Bob" } }),
  );
}
it.each(["owner", "runtime", "identity", "unmount"])(
  "cleans a delayed staged file after %s invalidation",
  async (kind) => {
    const path = deferred<string>();
    native.invoke.mockImplementation((command: string) =>
      command === "write_temp_file" ? path.promise : Promise.resolve(),
    );
    let sending!: Promise<void>;
    await act(async () => {
      sending = composer.onPasteFiles!([file()]);
    });
    await act(async () => {
      if (kind === "owner")
        useAuth.setState({ generation: useAuth.getState().generation + 1 });
      if (kind === "runtime")
        useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 });
      if (kind === "identity")
        useChat.setState({
          identityEpoch: useChat.getState().identityEpoch + 1,
        });
      if (kind === "unmount") {
        root.unmount();
        root = createRoot(document.createElement("div"));
      }
    });
    await act(async () => {
      path.resolve("/tmp/stale");
      await expect(sending).rejects.toMatchObject({ handedOffCount: 0 });
    });
    expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", {
      path: "/tmp/stale",
    });
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  },
);
it("retains the interrupted suffix for an explicit retry only in its original chat", async () => {
  const original = useChat.getState().active;
  const first = file("first.png"),
    second = file("second.png");
  const read = deferred<ArrayBuffer>();
  vi.mocked(second.arrayBuffer).mockReturnValueOnce(read.promise);
  native.invoke.mockResolvedValue("/tmp/photo.png");
  let pending!: Promise<void>;
  await act(async () => {
    pending = composer.onPasteFiles!([first, second]);
  });
  expect(useChat.getState().sendFile).toHaveBeenCalledOnce();
  await switchConversation();
  await act(async () => {
    read.resolve(new Uint8Array([1]).buffer);
    await expect(pending).rejects.toMatchObject({ handedOffCount: 1 });
    await expect(composer.onPasteFiles!([second])).rejects.toMatchObject({
      handedOffCount: 0,
    });
  });
  await act(async () => useChat.setState({ active: original }));
  await act(async () => composer.onPasteFiles!([second]));
  expect(useChat.getState().sendFile).toHaveBeenCalledTimes(2);
  expect(first.arrayBuffer).toHaveBeenCalledOnce();
  expect(second.arrayBuffer).toHaveBeenCalledTimes(2);
});
it("checks the lease after browser reads before materializing IPC bytes", async () => {
  const bytes = deferred<ArrayBuffer>();
  const value = file();
  Object.defineProperty(value, "arrayBuffer", {
    value: () => bytes.promise,
    configurable: true,
  });
  let sending!: Promise<void>;
  await act(async () => {
    sending = composer.onPasteFiles!([value]);
  });
  await switchConversation();
  await act(async () => {
    bytes.resolve(new Uint8Array([1]).buffer);
    await expect(sending).rejects.toMatchObject({ handedOffCount: 0 });
  });
  expect(native.invoke).not.toHaveBeenCalledWith(
    "write_temp_file",
    expect.anything(),
  );
});
it.each(["onAttach", "onAttachDirectory", "onImage"] as const)(
  "refuses stale native %s picker results even after returning to the original chat",
  async (action) => {
    const path = deferred<string>();
    native.open.mockReturnValue(path.promise);
    let pending!: unknown;
    await act(async () => {
      pending = composer[action]!();
    });
    await switchConversation();
    await act(async () =>
      useChat.setState({
        active: { kind: "account", id: "alice", name: "Alice" },
      }),
    );
    await act(async () => {
      path.resolve("/native/photo.png");
      await pending;
    });
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  },
);
it("awaits the real ConversationView picker consumer after its transport resolves and navigation retires it", async () => {
  vi.useFakeTimers();
  const transport = deferred<string>();
  const delivery = deferred<void>();
  let delivered = false;
  let settled = false;
  let pending!: Promise<void>;
  const enqueues: Array<{ path: string; destination: unknown }> = [];
  useChat.setState({
    sendFile: vi.fn(async (path) => {
      enqueues.push({ path, destination: useChat.getState().active });
    }),
  });
  native.open.mockImplementation(async () => {
    const path = await transport.promise;
    delivered = true;
    await delivery.promise;
    return path;
  });
  try {
    await act(async () => {
      pending = (composer.onAttach!() as unknown as Promise<void>).finally(
        () => {
          settled = true;
        },
      );
    });
    await switchConversation();
    await act(async () => transport.resolve("/native/stale.txt"));
    expect(delivered).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(enqueues).toEqual([]);
    expect(settled).toBe(false); // An elapsed-time zero count does not prove task completion.
    await act(async () => {
      delivery.resolve();
      await pending;
    });
    expect(settled).toBe(true);
    expect(enqueues).toEqual([]);
    expect(useChat.getState().active?.id).toBe("bob");
    expect(
      native.invoke.mock.calls.filter(([cmd]) => cmd === "owner_enqueue_file"),
    ).toEqual([]);
  } finally {
    await act(async () => {
      transport.resolve("/native/stale.txt");
      delivery.resolve();
      await pending;
    });
    vi.useRealTimers();
  }
});
it("keeps native paths and directory/media intent without byte staging", async () => {
  native.open.mockResolvedValue("/native/photo.png");
  await act(async () => {
    await composer.onAttach!();
    await composer.onImage!();
    await composer.onAttachDirectory!();
  });
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    1,
    "/native/photo.png",
    false,
    null,
  );
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    2,
    "/native/photo.png",
    true,
    null,
  );
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    3,
    "/native/photo.png",
    false,
    null,
  );
  expect(native.open).toHaveBeenCalledWith({
    multiple: false,
    directory: true,
  });
  expect(native.open).toHaveBeenCalledWith(
    expect.objectContaining({
      filters: [
        expect.objectContaining({
          extensions: expect.arrayContaining(["png", "mp4"]),
        }),
      ],
    }),
  );
  expect(native.invoke).not.toHaveBeenCalledWith(
    "write_temp_file",
    expect.anything(),
  );
});
it("preserves paste filenames and MIME/extension classification", async () => {
  native.invoke.mockResolvedValue("/tmp/staged");
  await act(async () => {
    await composer.onPasteFiles!([
      file("Holiday.MP4", "application/octet-stream"),
      file("image.bin", "image/png"),
      file("notes.txt", "text/plain"),
    ]);
  });
  expect(native.invoke).toHaveBeenCalledWith("write_temp_file", {
    bytes: [1, 2],
    ext: "MP4",
    name: "Holiday.MP4",
  });
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    1,
    "/tmp/staged",
    true,
    null,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    2,
    "/tmp/staged",
    true,
    null,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    3,
    "/tmp/staged",
    false,
    null,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
});
it("rejects files above the IPC limit before reading and reports the original message", async () => {
  const value = file();
  Object.defineProperty(value, "size", { value: 64 * 1024 * 1024 + 1 });
  await act(async () => {
    await expect(composer.onPasteFiles!([value])).rejects.toThrow(
      "Pasted files must be 64 MiB or smaller. Use Attach for larger files.",
    );
  });
  expect(value.arrayBuffer).not.toHaveBeenCalled();
  expect(useChat.getState().error).toContain(
    "Pasted files must be 64 MiB or smaller. Use Attach for larger files.",
  );
});
it("retries only the remaining batch after a later staging failure and allows a new completed batch", async () => {
  const first = file("first.png");
  const second = file("second.png");
  const files = [first, second];
  native.invoke
    .mockResolvedValueOnce("/tmp/first")
    .mockRejectedValueOnce(new Error("disk full"));
  await act(async () => {
    await expect(composer.onPasteFiles!(files)).rejects.toThrow("disk full");
  });
  native.invoke.mockResolvedValue("/tmp/second");
  await act(async () => {
    await composer.onPasteFiles!(files.slice(1));
  });
  expect(useChat.getState().sendFile).toHaveBeenCalledTimes(2);
  await act(async () => {
    await composer.onPasteFiles!([first]);
  });
  expect(useChat.getState().sendFile).toHaveBeenCalledTimes(3);
});
it("does not publish a delayed capture into a different conversation", async () => {
  const capture = deferred<number[]>();
  native.invoke.mockReturnValue(capture.promise);
  let pending!: unknown;
  await act(async () => {
    pending = composer.onScreenshot!(true);
  });
  await switchConversation();
  await act(async () => {
    capture.resolve([1]);
    await pending;
  });
  expect(editor).toBeNull();
});
it("retains the editor's originating lease when its send callback outlives a conversation switch", async () => {
  native.invoke.mockResolvedValue([1]);
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  expect(editor).not.toBeNull();
  const send = editor!.onSend;
  await switchConversation();
  await act(async () => {
    await send(new Uint8Array([1]));
  });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  expect(native.invoke).not.toHaveBeenCalledWith(
    "write_temp_file",
    expect.anything(),
  );
});
it("discards screenshot confirmation after the owning account changes", async () => {
  native.invoke.mockResolvedValue([1]);
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  const confirm = editor!.onSend;
  await act(async () =>
    useAuth.setState({ generation: useAuth.getState().generation + 1 }),
  );
  await act(async () => {
    await confirm(new Uint8Array([1]));
  });
  expect(composer.stagedScreenshot).toBeNull();
  expect(native.invoke).not.toHaveBeenCalledWith(
    "write_temp_file",
    expect.anything(),
  );
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});
it("guides Mac screen access without recapturing or opening settings automatically", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  const ua = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("Macintosh");
  try {
    native.invoke
      .mockClear()
      .mockRejectedValueOnce(Error("screen-recording-permission"))
      .mockResolvedValue([]);
    await act(async () => {
      await composer.onScreenshot!(false);
    });
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      i18n.t("permissions.help"),
    );
    expect(
      native.invoke.mock.calls
        .map(([command]) => command)
        .filter(
          (command) =>
            command === "capture_screen" || command.includes("permission"),
        ),
    ).toEqual(["capture_screen", "device_permissions"]);
    native.invoke.mockResolvedValue({ screen: "granted" });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(document.querySelector('[role="dialog"]')?.textContent).toContain(
      i18n.t("notificationPermission.granted"),
    );
    expect(editor).toBeNull();
    await act(async () =>
      useAuth.setState({ generation: useAuth.getState().generation + 1 }),
    );
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  } finally {
    ua.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("retries hidden capture only on explicit confirmation after access returns", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  const ua = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("Macintosh");
  try {
    native.invoke
      .mockClear()
      .mockRejectedValueOnce(Error("screen-recording-permission"))
      .mockResolvedValue([]);
    await act(async () => {
      await composer.onScreenshot!(true);
    });
    native.invoke.mockResolvedValue({ screen: "granted" });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    const captures = () =>
      native.invoke.mock.calls.filter(
        ([command]) => command === "capture_screen",
      );
    expect(captures()).toHaveLength(1);
    const retry = Array.from(
      document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button'),
    ).find((button) => button.textContent === i18n.t("screenshot.now"));
    native.invoke.mockResolvedValue([]);
    await act(async () => retry!.click());
    expect(captures()).toHaveLength(2);
    expect(captures()[1][1]).toEqual({ hideWindow: true });
    expect(document.querySelector('[role="dialog"]')).toBeNull();
  } finally {
    ua.mockRestore();
    vi.unstubAllGlobals();
  }
});

it("preserves capture cancellation and permission-specific errors", async () => {
  native.invoke.mockResolvedValue([]);
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  expect(editor).toBeNull();
  expect(useChat.getState().error).toBeNull();
  native.invoke.mockRejectedValue(new Error("screen-recording-permission"));
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  expect(useChat.getState().error).toBe(i18n.t("screenshot.permission"));
  native.invoke.mockRejectedValue(new Error("capture failed"));
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  expect(useChat.getState().error).toBe(
    i18n.t("screenshot.failed", { error: "capture failed" }),
  );
});
it("classifies native drops and stops a pending batch at a conversation switch", async () => {
  const sending = deferred<void>();
  vi.mocked(useChat.getState().sendFile).mockReturnValueOnce(sending.promise);
  await act(async () => {
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/native/clip.mp4", "/native/notes.txt"],
      },
    });
  });
  await switchConversation();
  await act(async () => sending.resolve());
  expect(useChat.getState().sendFile).toHaveBeenCalledExactlyOnceWith(
    "/native/clip.mp4",
    true,
    null,
  );
});
it("does not enqueue the accepted prefix again when a later pasted file cannot be staged", async () => {
  useChat.setState({
    sendFile: useChat.getInitialState().sendFile,
    intents: {},
    reload: vi.fn().mockResolvedValue(undefined),
  });
  let stages = 0;
  native.invoke.mockImplementation(
    (command: string, args: { path?: string }) => {
      if (command === "write_temp_file") {
        stages++;
        if (stages === 2) return Promise.reject(new Error("disk full"));
        return Promise.resolve(stages === 1 ? "/tmp/first" : "/tmp/second");
      }
      if (command === "owner_enqueue_file")
        return Promise.resolve({
          id: args.path,
          fileConv: "file-conversation",
        });
      return Promise.resolve();
    },
  );
  const files = [file("first.png"), file("second.png")];
  await act(async () => {
    await expect(composer.onPasteFiles!(files)).rejects.toThrow("disk full");
  });
  await act(async () => {
    await composer.onPasteFiles!(files.slice(1));
  });
  const enqueued = native.invoke.mock.calls.filter(
    ([command]) => command === "owner_enqueue_file",
  );
  expect(enqueued.map(([, args]) => args.path)).toEqual([
    "/tmp/first",
    "/tmp/second",
  ]);
  expect(
    useChat.getState().messages["account:alice"].map((message) => message.id),
  ).toEqual(["/tmp/first", "/tmp/second"]);
});
it("keeps a store-owned failed intent for its existing retry instead of reporting a staging failure", async () => {
  useChat.setState({
    sendFile: useChat.getInitialState().sendFile,
    intents: {},
    reload: vi.fn().mockResolvedValue(undefined),
  });
  native.invoke.mockImplementation((command: string) =>
    command === "write_temp_file"
      ? Promise.resolve("/tmp/photo.png")
      : Promise.reject(new Error("enqueue unavailable")),
  );
  await act(async () => {
    await composer.onPasteFiles!([file()]);
  });
  const intent = Object.values(useChat.getState().intents)[0];
  expect(intent.message.failed).toBe(true);
  expect(intent.payload).toEqual({
    kind: "file",
    path: "/tmp/photo.png",
    media: true,
    expiresAtMs: null,
  });
  expect(native.invoke).not.toHaveBeenCalledWith(
    "delete_temp_file",
    expect.anything(),
  );
});
it("suppresses picker and capture errors after owner invalidation", async () => {
  let rejectPicker!: (error: Error) => void;
  let rejectCapture!: (error: Error) => void;
  native.open.mockReturnValue(
    new Promise((_, reject) => {
      rejectPicker = reject;
    }),
  );
  native.invoke.mockReturnValue(
    new Promise((_, reject) => {
      rejectCapture = reject;
    }),
  );
  let picker: unknown;
  let capture: unknown;
  await act(async () => {
    picker = composer.onAttach!();
    capture = composer.onScreenshot!(false);
  });
  await act(async () =>
    useAuth.setState({ generation: useAuth.getState().generation + 1 }),
  );
  await act(async () => {
    rejectPicker(new Error("old picker"));
    rejectCapture(new Error("old capture"));
    await Promise.all([picker, capture]);
  });
  expect(useChat.getState().error).toBeNull();
});
it("rejects native drop acquisition for a read-only channel", async () => {
  await act(async () =>
    useChat.setState({
      active: { kind: "channel", id: "team", name: "Team" },
      channels: [
        {
          channel_id: "team",
          name: "Team",
          owner: "owner",
          member_count: 1,
          archived: true,
        },
      ],
    }),
  );
  await act(async () =>
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/native/file"],
      },
    }),
  );
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("allows a new intentional batch to reuse a File from an abandoned partial batch", async () => {
  const first = file("first.png");
  const second = file("second.png");
  native.invoke
    .mockResolvedValueOnce("/tmp/first")
    .mockRejectedValueOnce(new Error("disk full"));
  await act(async () => {
    await expect(composer.onPasteFiles!([first, second])).rejects.toThrow(
      "disk full",
    );
  });
  native.invoke.mockResolvedValue("/tmp/intentional-resend");
  await act(async () => {
    await composer.onPasteFiles!([first]);
  });
  expect(useChat.getState().sendFile).toHaveBeenNthCalledWith(
    2,
    "/tmp/intentional-resend",
    true,
    null,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
});
function IntakeProbe({ translate }: { translate: typeof i18n.t }) {
  useAttachmentIntake(translate);
  return null;
}
it("ignores retired native callbacks while their registration is still pending", async () => {
  const registered = deferred<() => void>();
  native.register.mockReturnValueOnce(registered.promise);
  await act(async () =>
    root.render(createElement(IntakeProbe, { translate: i18n.t })),
  );
  const oldDrop = native.drop!;
  await act(async () =>
    root.render(createElement(IntakeProbe, { translate: i18n.t.bind(i18n) })),
  );
  const currentDrop = native.drop!;
  await act(async () => {
    oldDrop({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/native/file"],
      },
    });
    currentDrop({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/native/file"],
      },
    });
  });
  const stop = vi.fn();
  await act(async () => registered.resolve(stop));
  expect(stop).toHaveBeenCalledOnce();
  expect(useChat.getState().sendFile).toHaveBeenCalledExactlyOnceWith(
    "/native/file",
    false,
  );
});

it("removes the handed-off prefix in the real Composer and preserves files pasted during staging", async () => {
  const { Composer: ActualComposer } =
    await vi.importActual<typeof import("../Composer")>("../Composer");
  function ComposedIntake() {
    const intake = useAttachmentIntake(i18n.t);
    return createElement(ActualComposer, {
      onSend: () => true,
      onPasteFiles: intake.pasteFiles,
      placeholder: "Message",
      mentionNames: [],
    });
  }
  await act(async () => root.render(createElement(ComposedIntake)));
  const paste = (files: File[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", {
      value: { files, items: [] },
    });
    container.querySelector("textarea")!.dispatchEvent(event);
  };
  const first = file("first.png");
  const second = file("second.png");
  const later = file("later.png");
  const failedStage = deferred<string>();
  native.invoke
    .mockResolvedValueOnce("/tmp/first")
    .mockReturnValueOnce(failedStage.promise);
  await act(async () => paste([first, second]));
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click(),
  );
  await act(async () => paste([later]));
  // Delayed failure must retire only the prefix already handed to the store.
  await act(async () => failedStage.reject(new Error("disk full")));
  const pending = container.querySelector(
    '[data-testid="composer-pending-files"]',
  )!;
  expect(pending.textContent).not.toContain("first.png");
  expect(pending.textContent).toContain("second.png");
  expect(pending.textContent).toContain("later.png");
  native.invoke.mockResolvedValue("/tmp/rest");
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click(),
  );
  expect(useChat.getState().sendFile).toHaveBeenCalledTimes(3);
  expect(
    container.querySelector('[data-testid="composer-pending-files"]'),
  ).toBeNull();
  await act(async () => paste([first]));
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click(),
  );
  expect(useChat.getState().sendFile).toHaveBeenCalledTimes(4);
});
it.each([false, true])(
  "consumes native registration rejection (retired: %s)",
  async (retired) => {
    const registration = deferred<() => void>();
    native.register.mockReturnValueOnce(registration.promise);
    await act(async () =>
      root.render(createElement(IntakeProbe, { translate: i18n.t })),
    );
    if (retired)
      await act(async () =>
        root.render(
          createElement(IntakeProbe, { translate: i18n.t.bind(i18n) }),
        ),
      );
    await act(async () =>
      registration.reject(new Error("drag listener unavailable")),
    );
    if (retired) expect(useChat.getState().error).toBeNull();
    else
      expect(useChat.getState().error).toContain("drag listener unavailable");
  },
);
it("preserves files pasted into the real Composer while an earlier batch succeeds", async () => {
  const { Composer: ActualComposer } =
    await vi.importActual<typeof import("../Composer")>("../Composer");
  function ComposedIntake() {
    const intake = useAttachmentIntake(i18n.t);
    return createElement(ActualComposer, {
      onSend: () => true,
      onPasteFiles: intake.pasteFiles,
      placeholder: "Message",
      mentionNames: [],
    });
  }
  await act(async () => root.render(createElement(ComposedIntake)));
  const paste = (files: File[]) => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", {
      value: { files, items: [] },
    });
    container.querySelector("textarea")!.dispatchEvent(event);
  };
  const staging = deferred<string>();
  native.invoke.mockReturnValueOnce(staging.promise);
  await act(async () => paste([file("first.png")]));
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click(),
  );
  await act(async () => paste([file("later.png")]));
  await act(async () => staging.resolve("/tmp/first"));
  const pending = container.querySelector(
    '[data-testid="composer-pending-files"]',
  )!;
  expect(pending.textContent).toBe("later.png");
  expect(useChat.getState().sendFile).toHaveBeenCalledExactlyOnceWith(
    "/tmp/first",
    true,
    undefined,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
});

it("defaults new messages to Keep", () => {
  expect(composer.expiryDurationMs).toBeNull();
});

it("preserves the selected expiry through picker and paste intake after merging expiry controls", async () => {
  const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
  try {
    await act(async () => composer.onExpiryDurationChange!(3_600_000));
    native.open.mockResolvedValue("/tmp/picked.txt");
    await act(async () => composer.onAttach!());
    expect(useChat.getState().sendFile).toHaveBeenLastCalledWith(
      "/tmp/picked.txt",
      false,
      4_600_000,
    );
    expect(composer.expiryDurationMs).toBe(3_600_000);
    await act(async () => composer.onExpiryDurationChange!(null));
    native.invoke.mockImplementation((command: string) =>
      Promise.resolve(
        command === "write_temp_file" ? "/tmp/pasted.png" : false,
      ),
    );
    await act(async () => composer.onPasteFiles!([file()]));
    expect(useChat.getState().sendFile).toHaveBeenLastCalledWith(
      "/tmp/pasted.png",
      true,
      null,
      undefined,
      undefined,
      { imageDimensions: undefined },
    );
    expect(composer.expiryDurationMs).toBeNull();
  } finally {
    now.mockRestore();
  }
});

it("confirms a screenshot into the composer without writing or sending until explicit send", async () => {
  native.invoke.mockResolvedValue([1]);
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  native.invoke.mockClear();
  await act(async () => {
    await editor!.onSend(new Uint8Array([137, 80, 78, 71]));
  });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  expect(native.invoke).not.toHaveBeenCalledWith(
    "write_temp_file",
    expect.anything(),
  );
  expect(composer.stagedScreenshot).toBeInstanceOf(File);
  expect(composer.stagedScreenshot?.type).toBe("image/png");
});

it("names screenshots by acquisition timestamp rather than editor confirmation time", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  native.invoke.mockResolvedValue([1]);
  const now = vi.spyOn(Date, "now");
  try {
    for (const timestamp of [1794465000000, 1794465001000]) {
      now.mockReturnValue(timestamp);
      await act(async () => intake.captureScreenshot(false));
      now.mockReturnValue(timestamp + 60000);
      await act(async () =>
        intake.sendScreenshot(new Uint8Array([137, 80, 78, 71])),
      );
      expect(intake.stagedScreenshot?.name).toBe(`screenshot-${timestamp}.png`);
      expect(intake.stagedScreenshot?.type).toBe("image/png");
    }
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  } finally {
    now.mockRestore();
  }
});

it.each(["none", "before", "after"])(
  "resets only unchanged protection after staging a screenshot (edit: %s)",
  async (edit) => {
    const { Composer: ActualComposer } =
      await vi.importActual<typeof import("../Composer")>("../Composer");
    await act(async () => composer.onProtectionChange!("authenticate"));
    const admitImage = vi.fn().mockResolvedValue("accepted");
    useChat.setState({ admitImage });
    native.invoke.mockResolvedValue([1]);
    await act(async () => {
      await composer.onScreenshot!(false);
    });
    if (edit === "before")
      await act(async () => composer.onProtectionChange!("click"));
    await act(async () => editor!.onSend(new Uint8Array([1])));
    Object.defineProperty(composer.stagedScreenshot!, "arrayBuffer", {
      value: async () => new Uint8Array([1]).buffer,
    });
    actualComposer = ActualComposer;
    await act(async () => root.render(createElement(ConversationView)));
    if (edit === "after")
      await act(async () => composer.onProtectionChange!("click"));
    // A changed selection needs explicit consent to the original policy.
    const consent = container.querySelector<HTMLInputElement>(
      '[data-testid="composer-pending-files"] input[type="checkbox"]',
    );
    if (consent) await act(async () => consent.click());
    native.invoke.mockResolvedValue("/tmp/screenshot.png");
    await act(async () =>
      container
        .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
        .click(),
    );
    expect(admitImage).toHaveBeenCalledWith(
      "/tmp/screenshot.png",
      "authenticate",
      null,
      expect.any(Function),
    );
    expect(composer.protectionReset?.applyIf()).toBe(
      edit === "none" ? true : undefined,
    );
  },
);

it("clears an already staged screenshot when its owning account changes", async () => {
  native.invoke.mockResolvedValue([1]);
  await act(async () => {
    await composer.onScreenshot!(false);
  });
  await act(async () => {
    await editor!.onSend(new Uint8Array([1]));
  });
  expect(composer.stagedScreenshot).toBeInstanceOf(File);
  await act(async () =>
    useAuth.setState({ generation: useAuth.getState().generation + 1 }),
  );
  // Resume the composer after ChatApp would finish loading the new session's drafts.
  await act(async () =>
    useDrafts.setState({ generation: useAuth.getState().generation }),
  );
  expect(composer.stagedScreenshot).toBeNull();
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("admits only one native screenshot acquisition at a time", async () => {
  const result = deferred<number[]>();
  native.invoke.mockImplementation((command: string) =>
    command === "capture_screen" ? result.promise : Promise.resolve(true),
  );
  let first!: unknown;
  await act(async () => {
    first = composer.onScreenshot!(false);
  });
  let second!: unknown;
  await act(async () => {
    second = composer.onScreenshot!(true);
  });
  const acquisitions = native.invoke.mock.calls.filter(
    ([command]) => command === "capture_screen",
  );
  await act(async () => {
    result.resolve([1]);
    await Promise.all([first, second]);
  });
  expect(acquisitions).toHaveLength(1);
  expect(editor).not.toBeNull();
});

it("does not reopen a cancelled screenshot when an acquisition completes late", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  const result = deferred<number[]>();
  native.invoke.mockImplementation((command: string) =>
    command === "capture_screen" ? result.promise : Promise.resolve(true),
  );
  let first!: Promise<void>;
  await act(async () => {
    first = intake.captureScreenshot(false);
  });
  await act(async () => intake.cancelScreenshot());
  await act(async () => {
    result.resolve([1]);
    await first;
  });
  expect(intake.screenshotBytes).toBeNull();
});

it("snapshots image-picker protection and preserves a later mode selection", async () => {
  const picked = deferred<string>();
  native.open.mockReturnValueOnce(picked.promise);
  const admitImage = vi.fn().mockResolvedValue("accepted");
  useChat.setState({ admitImage });
  await act(async () => composer.onProtectionChange!("click"));
  let selecting!: Promise<void>;
  await act(async () => {
    selecting = composer.onImage!() as unknown as Promise<void>;
  });
  await act(async () => composer.onProtectionChange!("authenticate"));
  await act(async () => {
    picked.resolve("/tmp/private.png");
    await selecting;
  });
  expect(admitImage).toHaveBeenCalledWith(
    "/tmp/private.png",
    "click",
    null,
    expect.any(Function),
  );
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  await act(async () =>
    useChat.setState({
      active: { kind: "account", id: "other", name: "Other" },
    }),
  );
  await act(async () =>
    useChat.setState({
      active: { kind: "account", id: "alice", name: "Alice" },
    }),
  );
  expect(composer.initialProtection).toBe("authenticate");
});

it("rejects a protected mixed attachment batch before any handoff", async () => {
  await act(async () => composer.onProtectionChange!("click"));
  const admitImage = vi.fn().mockResolvedValue("accepted");
  useChat.setState({ admitImage });
  await expect(
    composer.onPasteFiles!([
      new File(["image"], "photo.png", { type: "image/png" }),
      new File(["video"], "clip.mp4", { type: "video/mp4" }),
    ]),
  ).rejects.toThrow("support text and images only");
  expect(useChat.getState().error).toContain("support text and images only");
  expect(admitImage).not.toHaveBeenCalled();
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("keeps failed image protection and rejects oversized protected image bytes before writing", async () => {
  await act(async () => composer.onProtectionChange!("authenticate"));
  const admitImage = vi.fn().mockResolvedValue("refused");
  useChat.setState({ admitImage });
  native.invoke.mockImplementation((command: string) =>
    command === "write_temp_file"
      ? Promise.resolve("/tmp/photo.png")
      : Promise.resolve(false),
  );
  const small = new File(["image"], "photo.png", { type: "image/png" });
  Object.defineProperty(small, "arrayBuffer", {
    value: async () => new Uint8Array([1]).buffer,
  });
  await act(async () => {
    await expect(composer.onPasteFiles!([small])).rejects.toThrow(
      "Image not accepted",
    );
  });
  expect(admitImage).toHaveBeenCalledWith(
    "/tmp/photo.png",
    "authenticate",
    null,
    expect.any(Function),
  );
  const huge = new File([], "large.png", { type: "image/png" });
  Object.defineProperty(huge, "size", { value: 16 * 1024 * 1024 + 1 });
  await act(async () => {
    await expect(composer.onPasteFiles!([huge])).rejects.toThrow("16 MiB");
  });
  expect(
    native.invoke.mock.calls.filter(
      ([command]) => command === "write_temp_file",
    ),
  ).toHaveLength(1);
});

it("applies protected image policy to dropped images and rejects dropped videos explicitly", async () => {
  await act(async () => composer.onProtectionChange!("click"));
  const admitImage = vi.fn().mockResolvedValue("accepted");
  useChat.setState({ admitImage });
  await act(async () =>
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/tmp/photo.png"],
      },
    }),
  );
  expect(admitImage).toHaveBeenCalledWith(
    "/tmp/photo.png",
    "click",
    null,
    expect.any(Function),
  );
  await act(async () => composer.onProtectionChange!("authenticate"));
  await act(async () =>
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/tmp/clip.mp4"],
      },
    }),
  );
  expect(admitImage).toHaveBeenCalledTimes(1);
  expect(useChat.getState().error).toContain("support text and images only");
});

it.each([false, true])(
  "retains verification for a partial retry (repeated File: %s)",
  async (repeat) => {
    await act(async () => composer.onProtectionChange!("authenticate"));
    const admitImage = vi
      .fn()
      .mockResolvedValueOnce("accepted")
      .mockResolvedValueOnce("refused")
      .mockResolvedValueOnce("accepted");
    useChat.setState({ admitImage });
    native.invoke.mockImplementation(
      (command: string, args: { name?: string }) =>
        command === "write_temp_file"
          ? Promise.resolve(`/tmp/${args.name}`)
          : Promise.resolve(false),
    );
    const first = file("one.png");
    const images = [first, repeat ? first : file("two.png")];
    await act(async () => {
      await expect(composer.onPasteFiles!(images)).rejects.toThrow(
        "Image not accepted",
      );
    });
    await act(async () => {
      composer.onProtectionChange!(undefined);
    });
    await act(async () => {
      await composer.onPasteFiles!([images[1]]);
    });
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
    expect(admitImage.mock.calls.map(([, mode]) => mode)).toEqual([
      "authenticate",
      "authenticate",
      "authenticate",
    ]);
  },
);

it("does not consume protected text or staged image policy when an unrelated picker succeeds", async () => {
  await act(async () => {
    composer.onProtectionChange!("authenticate");
    composer.onDraftChange!("Keep this protected text");
    composer.onAttachmentDraftChange!(1);
  });
  const admitImage = vi.fn().mockResolvedValue("accepted");
  useChat.setState({ admitImage });
  native.open.mockResolvedValueOnce("/tmp/picked.png");
  await act(async () => {
    await composer.onImage!();
  });
  await act(async () =>
    useChat.setState({
      active: { kind: "account", id: "other", name: "Other" },
    }),
  );
  await act(async () =>
    useChat.setState({
      active: { kind: "account", id: "alice", name: "Alice" },
    }),
  );
  expect(composer.initialProtection).toBe("authenticate");
  expect(composer.initialDraft).toBe("Keep this protected text");
});

it.each(["none", "mode", "attachment", "replacement"])(
  "transfers retry ownership and consumes only unchanged protection (later edit: %s)",
  async (laterEdit) => {
    const { Composer: ActualComposer } =
      await vi.importActual<typeof import("../Composer")>("../Composer");
    useChat.setState({
      admitImage: originalAdmitImage,
      retry: originalRetry,
      intents: {},
      reload: vi.fn().mockResolvedValue(true),
    });
    await act(async () => composer.onProtectionChange!("authenticate"));
    actualComposer = ActualComposer;
    await act(async () => root.render(createElement(ConversationView)));
    let attempts = 0;
    native.invoke.mockImplementation((command: string) => {
      if (command === "write_temp_file")
        return Promise.resolve("/tmp/private.png");
      if (command === "owner_enqueue_file")
        return ++attempts === 1
          ? Promise.reject(new Error("offline"))
          : Promise.resolve({ id: "accepted-image", fileConv: "image-conv" });
      return Promise.resolve([]);
    });
    await act(async () => {
      const event = new Event("paste", { bubbles: true, cancelable: true });
      Object.defineProperty(event, "clipboardData", {
        value: { files: [file("private.png")], items: [] },
      });
      container.querySelector("textarea")!.dispatchEvent(event);
    });
    const send = () =>
      container
        .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
        .click();
    await act(async () => send());
    expect(
      container.querySelector('[data-testid="composer-pending-files"]'),
    ).toBeNull();
    const intents = Object.values(useChat.getState().intents);
    expect(intents).toHaveLength(1);
    expect(intents[0].message.failed).toBe(true);
    expect(intents[0].payload).toMatchObject({
      path: "/tmp/private.png",
      protection: "authenticate",
    });
    await act(async () => send());
    expect(attempts).toBe(1);
    expect(container.textContent).toContain(
      "Text & images · hides after 30 seconds",
    );
    if (laterEdit === "mode") {
      document.body.append(container);
      await act(async () =>
        container
          .querySelector<HTMLButtonElement>(
            '[data-testid="composer-protection"]',
          )!
          .click(),
      );
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>(
            '[data-testid="composer-protection-click"]',
          )!
          .click(),
      );
    }
    if (laterEdit === "attachment" || laterEdit === "replacement") {
      const paste = async (name: string) =>
        act(async () => {
          const event = new Event("paste", { bubbles: true, cancelable: true });
          Object.defineProperty(event, "clipboardData", {
            value: { files: [file(name)], items: [] },
          });
          container.querySelector("textarea")!.dispatchEvent(event);
        });
      await paste("new.png");
      if (laterEdit === "replacement") {
        await act(async () =>
          container
            .querySelector<HTMLButtonElement>(
              '[aria-label="Dismiss new.png (1/1)"]',
            )!
            .click(),
        );
        await paste("replacement.png");
      }
    }
    await act(async () =>
      useChat.getState().retry(intents[0].message.clientId!),
    );
    expect(composer.protectionReset?.applyIf()).toBe(
      laterEdit !== "none" ? undefined : true,
    );
    if (laterEdit === "none")
      expect(container.textContent).not.toContain(
        "Text & images · hides after 30 seconds",
      );
    else
      expect(container.textContent).toContain(
        "Text & images · hides after 30 seconds",
      );
    if (laterEdit === "mode")
      expect(container.textContent).toContain("Click to view");
    expect(attempts).toBe(2);
    expect(Object.values(useChat.getState().intents)).toHaveLength(1);
    expect(Object.values(useChat.getState().intents)[0].payload).toMatchObject({
      path: "",
      protection: "authenticate",
    });
  },
);

it("does not retarget a refused remainder into a replacement conversation", async () => {
  await act(async () => composer.onProtectionChange!("authenticate"));
  const admitImage = vi.fn().mockResolvedValue("refused");
  useChat.setState({ admitImage });
  native.invoke.mockImplementation((command: string) =>
    command === "write_temp_file"
      ? Promise.resolve("/tmp/private.png")
      : Promise.resolve(false),
  );
  const image = file("private.png");
  await act(async () => {
    await expect(composer.onPasteFiles!([image])).rejects.toThrow(
      "Image not accepted",
    );
  });
  expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", {
    path: "/tmp/private.png",
  });
  await switchConversation();
  await act(async () => {
    await expect(composer.onPasteFiles!([image])).rejects.toMatchObject({
      handedOffCount: 0,
    });
  });
  expect(admitImage).toHaveBeenCalledTimes(1);
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("consumes unchanged protection after a locally refused partial batch finally succeeds", async () => {
  const { Composer: ActualComposer } =
    await vi.importActual<typeof import("../Composer")>("../Composer");
  await act(async () => composer.onProtectionChange!("authenticate"));
  useChat.setState({
    admitImage: originalAdmitImage,
    intents: {},
    reload: vi.fn().mockResolvedValue(true),
  });
  actualComposer = ActualComposer;
  await act(async () => root.render(createElement(ConversationView)));
  let stages = 0;
  native.invoke.mockImplementation(
    (command: string, args: { name?: string }) => {
      if (command === "write_temp_file")
        return ++stages === 2
          ? Promise.reject(new Error("disk full"))
          : Promise.resolve(`/tmp/${args.name}`);
      if (command === "owner_enqueue_file")
        return Promise.resolve({
          id: `image-${stages}`,
          fileConv: `conv-${stages}`,
        });
      return Promise.resolve([]);
    },
  );
  await act(async () => {
    const event = new Event("paste", { bubbles: true, cancelable: true });
    Object.defineProperty(event, "clipboardData", {
      value: { files: [file("one.png"), file("two.png")], items: [] },
    });
    container.querySelector("textarea")!.dispatchEvent(event);
  });
  const send = () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click();
  await act(async () => send());
  expect(
    container.querySelector('[data-testid="composer-pending-files"]')!
      .textContent,
  ).toContain("two.png");
  expect(container.textContent).toContain(
    "Text & images · hides after 30 seconds",
  );
  await act(async () => send());
  expect(
    container.querySelector('[data-testid="composer-pending-files"]'),
  ).toBeNull();
  expect(container.textContent).not.toContain(
    "Text & images · hides after 30 seconds",
  );
  expect(
    native.invoke.mock.calls
      .filter(([command]) => command === "owner_enqueue_file")
      .map(([, args]) => args.protection),
  ).toEqual(["authenticate", "authenticate"]);
});

it.each(["drop", "picker"])(
  "keeps failed %s protection and consumes it only when its bubble retry succeeds",
  async (source) => {
    const { Composer: ActualComposer } =
      await vi.importActual<typeof import("../Composer")>("../Composer");
    await act(async () => composer.onProtectionChange!("authenticate"));
    useChat.setState({
      admitImage: originalAdmitImage,
      retry: originalRetry,
      intents: {},
      reload: vi.fn().mockResolvedValue(true),
    });
    actualComposer = ActualComposer;
    await act(async () => root.render(createElement(ConversationView)));
    let attempts = 0;
    native.invoke.mockImplementation((command: string) =>
      command === "owner_enqueue_file"
        ? ++attempts === 1
          ? Promise.reject(new Error("offline"))
          : Promise.resolve({ id: "accepted-image", fileConv: "image-conv" })
        : Promise.resolve([]),
    );
    native.open.mockResolvedValue("/native/private.png");
    await act(async () => {
      if (source === "drop")
        native.drop!({
          payload: {
            type: "drop",
            position: { x: 40, y: 50 },
            paths: ["/native/private.png"],
          },
        });
      else await composer.onImage!();
    });
    const intent = Object.values(useChat.getState().intents)[0];
    expect(intent.message.failed).toBe(true);
    expect(container.textContent).toContain(
      "Text & images · hides after 30 seconds",
    );
    expect(composer.protectionReset).toBeUndefined();
    await act(async () => useChat.getState().retry(intent.message.clientId!));
    expect(attempts).toBe(2);
    expect(container.textContent).not.toContain(
      "Text & images · hides after 30 seconds",
    );
  },
);

it("keeps rejected protected text solely in its quoted composer draft before a single successful resubmission", async () => {
  const { Composer: ActualComposer } =
    await vi.importActual<typeof import("../Composer")>("../Composer");
  const quoted = {
    id: "quoted",
    text: "Original message",
    fromMe: false,
    who: "peer",
    wallClock: 1,
    replyTo: null,
  };
  useChat.setState({
    admitTextAndWait: originalAdmitTextAndWait,
    intents: {},
    messages: { "account:alice": [quoted] },
    reload: vi.fn().mockResolvedValue(true),
  });
  await act(async () => composer.onProtectionChange!("authenticate"));
  actualComposer = ActualComposer;
  await act(async () => root.render(createElement(ConversationView)));
  await act(async () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="reply-quoted"]')!
      .click(),
  );
  await act(async () => {
    const input = container.querySelector("textarea")!;
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, "Private reply");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  let attempts = 0;
  native.invoke.mockImplementation((command: string) =>
    command === "owner_enqueue_text"
      ? ++attempts === 1
        ? Promise.reject(new Error("offline"))
        : Promise.resolve("accepted-text")
      : Promise.resolve([]),
  );
  const send = () =>
    container
      .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
      .click();
  await act(async () => send());
  expect(container.querySelector("textarea")!.value).toBe("Private reply");
  expect(composer.replyTo?.id).toBe("quoted");
  expect(container.textContent).toContain(
    "Text & images · hides after 30 seconds",
  );
  expect(Object.values(useChat.getState().intents)).toHaveLength(0);
  expect(useChat.getState().messages["account:alice"]).toEqual([quoted]);
  await act(async () => send());
  expect(attempts).toBe(2);
  expect(container.querySelector("textarea")!.value).toBe("");
  expect(composer.replyTo).toBeNull();
  expect(container.textContent).not.toContain(
    "Text & images · hides after 30 seconds",
  );
  expect(
    useChat
      .getState()
      .messages["account:alice"].filter((message) => message.fromMe),
  ).toHaveLength(1);
  expect(
    native.invoke.mock.calls
      .filter(([command]) => command === "owner_enqueue_text")
      .map(([, args]) => ({
        text: args.text,
        replyTo: args.replyTo,
        protection: args.protection,
      })),
  ).toEqual([
    { text: "Private reply", replyTo: "quoted", protection: "authenticate" },
    { text: "Private reply", replyTo: "quoted", protection: "authenticate" },
  ]);
});

it("rejects native drop acquisition and overlay for a shared reference with no other read-only flags", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () =>
    useChat.setState({
      active: { kind: "channel", id: "team", name: "Team" },
      channels: [
        {
          channel_id: "team",
          name: "Team",
          owner: "owner",
          member_count: 1,
          shared_reference: true,
          archived: false,
          dissolved: false,
          left: false,
          pending_invite: false,
        },
      ],
    }),
  );
  await act(async () =>
    native.drop!({
      payload: { type: "over", position: { x: 40, y: 50 }, paths: [] },
    }),
  );
  expect(intake.dragOver).toBe(false);
  await act(async () =>
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 40, y: 50 },
        paths: ["/native/file"],
      },
    }),
  );
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("cleans up a staged attachment if the same group becomes a shared reference before handoff", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  const channel = {
    channel_id: "team",
    name: "Team",
    owner: "owner",
    member_count: 1,
  };
  await act(async () =>
    useChat.setState({
      active: { kind: "channel", id: "team", name: "Team" },
      channels: [channel],
    }),
  );
  const staged = deferred<string>();
  native.invoke.mockImplementation((command: string) =>
    command === "write_temp_file" ? staged.promise : Promise.resolve(),
  );
  let sending!: Promise<void>;
  await act(async () => {
    sending = intake.pasteFiles([file()]);
  });
  expect(native.invoke).toHaveBeenCalledWith(
    "write_temp_file",
    expect.any(Object),
  );
  await act(async () =>
    useChat.setState({ channels: [{ ...channel, shared_reference: true }] }),
  );
  await act(async () => {
    staged.resolve("/tmp/reference-photo.png");
    await expect(sending).rejects.toMatchObject({ handedOffCount: 0 });
  });
  expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", {
    path: "/tmp/reference-photo.png",
  });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it.each(["picker", "staging"] as const)(
  "retires pending %s acquisition across same-group reference and restoration",
  async (kind) => {
    let intake!: ReturnType<typeof useAttachmentIntake>;
    function Probe() {
      intake = useAttachmentIntake(i18n.t);
      return null;
    }
    await act(async () => root.render(createElement(Probe)));
    const channel = {
      channel_id: "team",
      name: "Team",
      owner: "owner",
      member_count: 1,
    };
    await act(async () =>
      useChat.setState({
        active: { kind: "channel", id: "team", name: "Team" },
        channels: [channel],
      }),
    );
    const prepared = deferred<string>();
    native.open.mockReturnValue(prepared.promise);
    native.invoke.mockImplementation((command: string) =>
      command === "write_temp_file" ? prepared.promise : Promise.resolve(),
    );
    let sending!: Promise<void>;
    await act(async () => {
      sending =
        kind === "picker" ? intake.attachFile() : intake.pasteFiles([file()]);
    });
    await act(async () =>
      useChat.setState({ channels: [{ ...channel, shared_reference: true }] }),
    );
    await act(async () => useChat.setState({ channels: [channel] }));
    await act(async () => {
      prepared.resolve("/tmp/retired-reference.png");
      if (kind === "picker") await sending;
      else await expect(sending).rejects.toMatchObject({ handedOffCount: 0 });
    });
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
    if (kind === "staging")
      expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", {
        path: "/tmp/retired-reference.png",
      });
  },
);

it.each([
  "shared_reference",
  "archived",
  "dissolved",
  "left",
  "pending_invite",
] as const)(
  "clears screenshot and native drag state immediately when the active group becomes %s",
  async (flag) => {
    let intake!: ReturnType<typeof useAttachmentIntake>;
    function Probe() {
      intake = useAttachmentIntake(i18n.t);
      return null;
    }
    await act(async () => root.render(createElement(Probe)));
    const channel = {
      channel_id: "team",
      name: "Team",
      owner: "owner",
      member_count: 1,
    };
    await act(async () =>
      useChat.setState({
        active: { kind: "channel", id: "team", name: "Team" },
        channels: [channel],
      }),
    );
    native.invoke.mockImplementation((command: string) =>
      Promise.resolve(command === "capture_screen" ? [1, 2] : false),
    );
    await act(async () => intake.captureScreenshot(false));
    await act(async () =>
      native.drop!({
        payload: { type: "over", position: { x: 40, y: 50 }, paths: [] },
      }),
    );
    expect(intake.screenshotBytes).not.toBeNull();
    expect(intake.dragOver).toBe(true);
    await act(async () =>
      useChat.setState({ channels: [{ ...channel, [flag]: true }] }),
    );
    expect(intake.screenshotBytes).toBeNull();
    expect(intake.dragOver).toBe(false);
    await act(async () => useChat.setState({ channels: [channel] }));
    expect(intake.screenshotBytes).toBeNull();
    expect(intake.dragOver).toBe(false);
  },
);

it.each(["member", "owner"] as const)(
  "allows certified reference-only %s File intake through existing handoff",
  async (role) => {
    let intake!: ReturnType<typeof useAttachmentIntake>;
    function Probe() {
      intake = useAttachmentIntake(i18n.t);
      return null;
    }
    await act(async () => root.render(createElement(Probe)));
    await act(async () =>
      useChat.setState({
        active: { kind: "channel", id: "team", name: "Team" },
        channels: [
          {
            channel_id: "team",
            name: "Team",
            owner: "sibling",
            member_count: 1,
            shared_reference: true,
            account_access: {
              account_id: useChat.getState().myAccountId,
              role,
              execution: { kind: "waiting_for_device" },
            },
          },
        ],
      }),
    );
    await act(async () =>
      native.drop!({
        payload: { type: "over", position: { x: 40, y: 50 }, paths: [] },
      }),
    );
    expect(intake.dragOver).toBe(true);
    await act(async () =>
      native.drop!({
        payload: {
          type: "drop",
          position: { x: 40, y: 50 },
          paths: ["/native/file"],
        },
      }),
    );
    expect(useChat.getState().sendFile).toHaveBeenCalledWith(
      "/native/file",
      false,
    );
  },
);

it("stages a confirmed camera photo without sending it", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () => intake.openCamera());
  expect(intake.cameraOpen).toBe(true);
  const photo = file("camera.jpg", "image/jpeg");
  await act(async () => intake.confirmCamera(photo));
  expect(intake.cameraOpen).toBe(false);
  expect(intake.stagedScreenshot).toBe(photo);
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});
it.each(["conversation", "auth"])(
  "invalidates camera confirmation after %s changes",
  async (kind) => {
    let intake!: ReturnType<typeof useAttachmentIntake>;
    function Probe() {
      intake = useAttachmentIntake(i18n.t);
      return null;
    }
    await act(async () => root.render(createElement(Probe)));
    await act(async () => intake.openCamera());
    const staleConfirm = intake.confirmCamera;
    await act(async () => {
      if (kind === "conversation")
        useChat.setState({
          active: { kind: "account", id: "bob", name: "Bob" },
        });
      else useAuth.setState({ generation: useAuth.getState().generation + 1 });
    });
    await act(async () => staleConfirm(file("camera.jpg", "image/jpeg")));
    expect(intake.cameraOpen).toBe(false);
    expect(intake.stagedScreenshot).toBeNull();
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  },
);

it("reuses staged image bytes for the optimistic preview without another native read", async () => {
  native.invoke.mockClear();
  native.invoke.mockResolvedValue("/tmp/exact.png");
  const selected = new File([], "exact.png", { type: "image/png" });
  const header = new Uint8Array([
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 32,
    0, 0, 0, 32,
  ]);
  Object.defineProperty(selected, "arrayBuffer", {
    configurable: true,
    value: async () => header.buffer,
  });
  await act(async () => composer.onPasteFiles!([selected]));
  const calls = vi.mocked(useChat.getState().sendFile).mock.calls;
  const args = calls[calls.length - 1];
  expect(args[5]).toEqual({ imageDimensions: [32, 32] });
  const preview = args[3]!;
  expect(preview.type).toBe("image/png");
  expect(preview.size).toBe(header.length);
  expect(native.invoke.mock.calls.map(([command]) => command)).toEqual([
    "write_temp_file",
  ]);
});

it("sends oversized-pixel images without creating an optimistic original decode", async () => {
  native.invoke.mockResolvedValue("/tmp/large-pixels.png");
  const bytes = new Uint8Array([
    137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 23, 112,
    0, 0, 15, 160,
  ]);
  const selected = new File([], "large-pixels.png", { type: "image/png" });
  Object.defineProperty(selected, "arrayBuffer", {
    value: async () => bytes.buffer,
  });
  await act(async () => composer.onPasteFiles!([selected]));
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/tmp/large-pixels.png",
    true,
    null,
    undefined,
    undefined,
    { imageDimensions: undefined },
  );
});

it("sends a voice clip as encrypted media and closes capture only after handoff", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () => intake.openVoice());
  expect(intake.voiceOpen).toBe(true);
  native.invoke.mockResolvedValue("/tmp/voice.m4a");
  let accepted: boolean | undefined;
  await act(async () => {
    accepted = await intake.sendVoice(file("voice.m4a", "audio/mp4"));
  });
  expect(accepted).toBe(true);
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/tmp/voice.m4a",
    true,
  );
  expect(intake.voiceOpen).toBe(false);
});
it("retains failed voice capture for retry and rejects stale submissions", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () => intake.openVoice());
  native.invoke.mockRejectedValueOnce(new Error("disk unavailable"));
  let accepted: boolean | undefined;
  await act(async () => {
    accepted = await intake.sendVoice(file("voice.m4a", "audio/mp4"));
  });
  expect(accepted).toBe(false);
  expect(intake.voiceOpen).toBe(true);
  expect(useChat.getState().error).toContain("disk unavailable");
  const stale = intake.sendVoice;
  await switchConversation();
  await act(async () => {
    accepted = await stale(file("voice.m4a", "audio/mp4"));
  });
  expect(accepted).toBe(false);
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  await act(async () => intake.openVoice());
  await act(async () => intake.cancelVoice());
  expect(intake.voiceOpen).toBe(false);
});

it("keeps confirmed videos in the draft and submits the binary payload as media", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () => intake.openCamera());
  expect(intake.cameraVideoAllowed).toBe(true);
  const video = file("video-1.mp4", "video/mp4");
  await act(async () => intake.confirmCamera(video));
  expect(intake.stagedScreenshot).toBe(video);
  await act(async () => intake.consumeCapture(video));
  expect(intake.stagedScreenshot).toBeNull();
  expect(intake.captureActive).toBe(true);
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  native.invoke.mockResolvedValueOnce("/cache/video-1.mp4");
  await act(async () => {
    await intake.pasteFiles([video]);
  });
  expect(native.invoke).toHaveBeenCalledWith(
    "write_camera_video",
    new Uint8Array([1, 2]),
    { headers: { "x-video-name": "video-1.mp4" } },
  );
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/cache/video-1.mp4",
    true,
    undefined,
    video,
    undefined,
    { imageDimensions: undefined },
  );
});

it("does not admit video into a protected capture", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t, { protection: "authenticate" });
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  await act(async () => intake.openCamera());
  expect(intake.cameraVideoAllowed).toBe(false);
  await act(async () => intake.confirmCamera(file("video-1.mp4", "video/mp4")));
  expect(intake.stagedScreenshot).toBeNull();
  expect(intake.cameraOpen).toBe(true);
});

it("leaves native file drops to the open nearby board", async () => {
  const modal = document.createElement("div");
  modal.dataset.nearbyBoard = "";
  document.body.append(modal);
  try {
    await act(async () =>
      native.drop!({
        payload: {
          type: "drop",
          position: { x: 40, y: 50 },
          paths: ["/native/forum.jpg"],
        },
      }),
    );
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  } finally {
    modal.remove();
  }
});

function macPicker(result: Promise<string[] | null>) {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("navigator", { userAgent: "Macintosh; Mac OS X" });
  native.invoke.mockImplementation(async (command: string) =>
    command === "pick_mac_media" ? result : undefined,
  );
}

it("opens filtered local files by default on Mac without consulting Photos", async () => {
  macPicker(Promise.resolve([]));
  native.open
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce("/native/movie.mov");
  await act(async () => {
    await composer.onImage!();
  });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
  await act(async () => {
    await composer.onImage!();
  });
  expect(native.open).toHaveBeenCalledTimes(2);
  expect(native.open.mock.calls[0][0].filters[0].extensions).toEqual(
    expect.arrayContaining(["png", "mov"]),
  );
  expect(native.invoke).not.toHaveBeenCalledWith(
    "pick_mac_media",
    expect.anything(),
  );
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/native/movie.mov",
    true,
    null,
  );
});

it("hands the Mac photo batch to the media pipeline in order without reopening Files", async () => {
  macPicker(Promise.resolve(["/cache/a.heic", "/cache/b.mov"]));
  await act(async () => {
    await composer.onPhotoLibrary!();
  });
  expect(native.invoke).toHaveBeenCalledWith(
    "pick_mac_media",
    expect.objectContaining({ owner: "owner", imagesOnly: false }),
  );
  const labels = native.invoke.mock.calls.find(
    ([command]) => command === "pick_mac_media",
  )![1].labels;
  expect(Object.keys(labels).length).toBeLessThanOrEqual(24);
  expect(labels.clearHint).toBe(i18n.t("cameraCapture.picker.clearHint"));
  expect(labels.recent).toBe(i18n.t("cameraCapture.picker.recent"));
  expect(labels).not.toHaveProperty("devicePhoto");
  expect(labels).not.toHaveProperty("camera");
  expect(labels).not.toHaveProperty("phone");
  expect(labels).not.toHaveProperty("connect");
  expect(native.open).not.toHaveBeenCalled();
  expect(
    vi
      .mocked(useChat.getState().sendFile)
      .mock.calls.map((args) => args.slice(0, 2)),
  ).toEqual([
    ["/cache/a.heic", true],
    ["/cache/b.mov", true],
  ]);
  expect(native.invoke).not.toHaveBeenCalledWith(
    "delete_temp_file",
    expect.anything(),
  );
});
it("retires the Mac media sheet and discards all late paths on conversation replacement", async () => {
  const pending = deferred<string[]>();
  macPicker(pending.promise);
  await act(async () => {
    const choosing = composer.onPhotoLibrary!();
    useChat.setState({ active: { kind: "account", id: "bob", name: "Bob" } });
    pending.resolve([
      "/cache/pasted/media-session/a.jpg",
      "/cache/pasted/media-session/b.mov",
    ]);
    await choosing;
  });
  expect(native.invoke).toHaveBeenCalledWith(
    "cancel_mac_media",
    expect.objectContaining({ id: expect.any(String) }),
  );
  for (const path of [
    "/cache/pasted/media-session/a.jpg",
    "/cache/pasted/media-session/b.mov",
  ])
    expect(native.invoke).toHaveBeenCalledWith("delete_temp_file", { path });
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});
it("keeps handed-off paths and deletes refused and remaining imports", async () => {
  macPicker(Promise.resolve(["/a.jpg", "/b.mov", "/c.jpg"]));
  vi.mocked(useChat.getState().sendFile)
    .mockResolvedValueOnce(undefined)
    .mockRejectedValueOnce(new Error("refused"));
  await act(async () => {
    await composer.onPhotoLibrary!();
  });
  expect(
    native.invoke.mock.calls
      .filter(([cmd]) => cmd === "delete_temp_file")
      .map(([, args]) => args.path),
  ).toEqual(["/b.mov", "/c.jpg"]);
});
it("distinguishes cancelling the picker from explicitly browsing local files", async () => {
  macPicker(Promise.resolve([]));
  await act(async () => {
    await composer.onPhotoLibrary!();
  });
  expect(native.open).not.toHaveBeenCalled();
  macPicker(Promise.resolve(null));
  native.open.mockResolvedValueOnce("/local.png");
  await act(async () => {
    await composer.onPhotoLibrary!();
  });
  expect(native.open).toHaveBeenCalledOnce();
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/local.png",
    true,
    null,
  );
});

it("admits one Mac picker at a time and allows a new attempt after import failure", async () => {
  const pending = deferred<string[]>();
  macPicker(pending.promise);
  await act(async () => {
    const choosing = composer.onPhotoLibrary!();
    await composer.onPhotoLibrary!();
    pending.reject(new Error("disconnected"));
    await choosing;
  });
  expect(
    native.invoke.mock.calls.filter(([cmd]) => cmd === "pick_mac_media"),
  ).toHaveLength(1);
  expect(useChat.getState().error).toContain(
    i18n.t("cameraCapture.picker.failed"),
  );
  macPicker(Promise.resolve(["/cache/retry.jpg"]));
  await act(async () => {
    await composer.onPhotoLibrary!();
  });
  expect(useChat.getState().sendFile).toHaveBeenCalledWith(
    "/cache/retry.jpg",
    true,
    null,
  );
});
it("never opens a local picker for a retired Mac selection", async () => {
  const pending = deferred<null>();
  macPicker(pending.promise);
  await act(async () => {
    const choosing = composer.onPhotoLibrary!();
    useChat.setState({ active: null });
    pending.resolve(null);
    await choosing;
  });
  expect(native.open).not.toHaveBeenCalled();
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("allows an unsupported paste to be resubmitted after explicitly choosing Normal", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe({ protectedMode }: { protectedMode: boolean }) {
    intake = useAttachmentIntake(i18n.t, {
      protection: protectedMode ? "authenticate" : undefined,
    });
    return null;
  }
  const video = file("video.mp4", "video/mp4");
  await act(async () =>
    root.render(createElement(Probe, { protectedMode: true })),
  );
  await act(async () => {
    await expect(intake.pasteFiles([video])).rejects.toMatchObject({
      reason: "protectedMessage.unsupported",
      handedOffCount: 0,
    });
  });
  expect(intake.retainedPolicy(video)).toBeUndefined();
  expect(video.arrayBuffer).not.toHaveBeenCalled();
  await act(async () =>
    root.render(createElement(Probe, { protectedMode: false })),
  );
  native.invoke.mockResolvedValue("/tmp/video.mp4");
  await act(async () => intake.pasteFiles([video]));
  expect(video.arrayBuffer).toHaveBeenCalledOnce();
});
it("resumes screenshot editing and retries a rejected attachment only in the original chat", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  const show = (mode: "visible" | "hidden") =>
    act(async () =>
      root.render(
        createElement(Activity, { mode, children: createElement(Probe) }),
      ),
    );
  await show("visible");
  native.invoke.mockResolvedValue([1]);
  await act(async () => intake.captureScreenshot(false));
  expect(intake.screenshotBytes).toBeTruthy();
  const image = file("retry.png", "image/png");
  vi.mocked(image.arrayBuffer).mockRejectedValueOnce(new Error("read failed"));
  native.invoke.mockResolvedValue("/tmp/retry.png");
  await act(async () => {
    await expect(intake.pasteFiles([image])).rejects.toThrow();
  });
  await show("hidden");
  await show("visible");
  expect(intake.screenshotBytes).toBeTruthy();
  await act(async () => {
    await intake.pasteFiles([image]);
  });
  expect(image.arrayBuffer).toHaveBeenCalledTimes(2);
  const other = file("other.png");
  vi.mocked(other.arrayBuffer).mockRejectedValueOnce(new Error("read failed"));
  await act(async () => {
    await expect(intake.pasteFiles([other])).rejects.toThrow();
  });
  await show("hidden");
  await switchConversation();
  await show("visible");
  await act(async () => {
    await expect(intake.pasteFiles([other])).rejects.toMatchObject({
      handedOffCount: 0,
    });
  });
  expect(other.arrayBuffer).toHaveBeenCalledTimes(1);
});
it("settles an encoder reservation while chat is hidden and restores the take on return", async () => {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  const show = (mode: "visible" | "hidden") =>
    act(async () =>
      root.render(
        createElement(Activity, { mode, children: createElement(Probe) }),
      ),
    );
  await show("visible");
  await act(async () => intake.openVoice());
  const settle = intake.reserveVoiceDraft()!;
  const clip = file("voice-note-2s.m4a", "audio/mp4");
  await show("hidden");
  await act(async () => settle(clip));
  await show("visible");
  expect(intake.voiceTake?.clip).toBe(clip);
  const retry = intake.reserveVoiceDraft()!;
  await show("hidden");
  await act(async () => retry(null));
  await show("visible");
  expect(intake.voiceTake?.clip).toBe(clip);
});
async function voiceIntake() {
  let intake!: ReturnType<typeof useAttachmentIntake>;
  function Probe() {
    intake = useAttachmentIntake(i18n.t);
    return null;
  }
  await act(async () => root.render(createElement(Probe)));
  return () => intake;
}
const visitVoiceChat = async (id: string) =>
  act(async () =>
    useChat.setState({ active: { kind: "account", id, name: id } }),
  );
it("restores finished voice drafts only to their original chat, preserving the prior take on failure", async () => {
  const current = await voiceIntake();
  const clip = file("voice-note-2s.m4a", "audio/mp4"),
    other = file("voice-note-3s.m4a", "audio/mp4");
  expect(current().reserveVoiceDraft()).toBeUndefined();
  await act(async () => current().openVoice());
  const complete = current().reserveVoiceDraft()!;
  expect(current().reserveVoiceDraft()).toBeUndefined();
  expect(await current().sendVoice(clip)).toBe(false);
  await switchConversation();
  await visitVoiceChat("alice");
  expect(current().voiceOpen).toBe(false);
  await act(async () => complete(clip));
  expect(current().voiceTake?.clip).toBe(clip);
  const failed = current().reserveVoiceDraft()!;
  await act(async () => failed(null));
  await act(async () => complete(other));
  await switchConversation();
  expect(current().voiceOpen).toBe(false);
  await visitVoiceChat("alice");
  expect(current().voiceTake?.clip).toBe(clip);
  const replace = current().reserveVoiceDraft()!;
  await act(async () => replace(other));
  await switchConversation();
  await visitVoiceChat("alice");
  expect(current().voiceTake).toEqual({ clip: other, previous: clip });
  expect(await current().sendVoice(other)).toBe(false);
  current().retainVoice(other, null);
  expect(await current().sendVoice(clip)).toBe(false);
  native.invoke.mockResolvedValue("/tmp/voice-note-3s.m4a");
  await act(async () => {
    expect(await current().sendVoice(other)).toBe(true);
  });
  await switchConversation();
  await visitVoiceChat("alice");
  expect(current().voiceOpen).toBe(false);
  expect(useChat.getState().sendFile).toHaveBeenCalledOnce();
});

it("bounds voice drafts and reclaims a slot after cancellation", async () => {
  const current = await voiceIntake();
  for (const id of ["a", "b", "c", "d"]) {
    await visitVoiceChat(id);
    await act(async () => current().openVoice());
    expect(current().voiceOpen).toBe(true);
    current().retainVoice(file("voice-note-1s.m4a", "audio/mp4"), null);
  }
  await visitVoiceChat("e");
  await act(async () => current().openVoice());
  expect(current().voiceOpen).toBe(false);
  expect(useChat.getState().error).toBe(i18n.t("voiceCapture.limit"));
  await visitVoiceChat("a");
  await act(async () => current().cancelVoice());
  await visitVoiceChat("e");
  await act(async () => current().openVoice());
  expect(current().voiceOpen).toBe(true);
  current().reserveVoiceDraft()!(null);
  await visitVoiceChat("a");
  await visitVoiceChat("e");
  expect(current().voiceOpen).toBe(false);
});

it("keeps one in-flight submission and restores an unsent take after returning to its chat", async () => {
  const current = await voiceIntake();
  await act(async () => current().openVoice());
  const clip = file("voice-note-1s.m4a", "audio/mp4");
  let reject!: () => void;
  Object.defineProperty(clip, "arrayBuffer", {
    value: () =>
      new Promise((_, fail) => {
        reject = () => fail(new Error("read failed"));
      }),
  });
  current().retainVoice(clip, null);
  const sending = current().sendVoice(clip);
  expect(await current().sendVoice(clip)).toBe(false);
  await switchConversation();
  await visitVoiceChat("alice");
  expect(current().voiceOpen).toBe(false);
  await act(async () => {
    reject();
    expect(await sending).toBe(false);
  });
  expect(current().voiceTake?.clip).toBe(clip);
  expect(useChat.getState().error).toBe(i18n.t("voiceCapture.sendFailed"));
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});

it("stages a caption and audio as one encrypted media intent", async () => {
  const { readVoiceCaption } = await import("@/lib/voiceCaption");
  const current = await voiceIntake();
  const audio = new Uint8Array(512).fill(42);
  const clip = new File([audio], "voice-note-3s.m4a", { type: "audio/mp4" });
  Object.defineProperty(clip, "arrayBuffer", {
    value: async () => audio.buffer,
  });
  await act(async () => current().openVoice());
  current().retainVoice(clip, null);
  native.invoke.mockResolvedValue("/tmp/voice-note-3s.m4a");
  await act(async () => {
    expect(await current().sendVoice(clip, "晚点见")).toBe(true);
  });
  const writes = native.invoke.mock.calls.filter(
    ([op]) => op === "write_temp_file",
  );
  expect(writes).toHaveLength(1);
  const sent = new Uint8Array(writes[0][1].bytes);
  expect(readVoiceCaption(sent.buffer, clip.type)).toBe("晚点见");
  expect(sent.slice(0, audio.length)).toEqual(audio);
  expect(useChat.getState().sendFile).toHaveBeenCalledExactlyOnceWith(
    "/tmp/voice-note-3s.m4a",
    true,
  );
});

it("rejects a native drop without pointer coordinates even in single-pane Chat", async () => {
  await act(async () =>
    native.drop!({ payload: { type: "drop", paths: ["/native/file"] } }),
  );
  expect(useChat.getState().sendFile).not.toHaveBeenCalled();
});
it("accepts only unobstructed native drops when the conversation list overlays chat", async () => {
  container.removeAttribute("data-chat-pane");
  const pane = document.body.appendChild(document.createElement("div"));
  pane.dataset.chatPane = "";
  pane.dataset.list = "overlay";
  const canvas = pane.appendChild(document.createElement("div"));
  canvas.className = "conversation-canvas";
  canvas.getBoundingClientRect = () => new DOMRect(0, 0, 500, 700);
  const covered = pane.appendChild(document.createElement("aside"));
  const original = Object.getOwnPropertyDescriptor(
    document,
    "elementFromPoint",
  );
  const hit = vi.fn().mockReturnValueOnce(covered).mockReturnValueOnce(canvas);
  Object.defineProperty(document, "elementFromPoint", {
    value: hit,
    configurable: true,
  });
  const drop = () =>
    native.drop!({
      payload: {
        type: "drop",
        position: { x: 80, y: 150 },
        paths: ["/native/file"],
      },
    });
  try {
    await act(async () => drop());
    expect(useChat.getState().sendFile).not.toHaveBeenCalled();
    await act(async () => drop());
    expect(useChat.getState().sendFile).toHaveBeenCalledTimes(1);
  } finally {
    pane.remove();
    if (original) Object.defineProperty(document, "elementFromPoint", original);
    else Reflect.deleteProperty(document, "elementFromPoint");
  }
});

it("allows one voice dialog per opening and reclaims a retained take on remount", async () => {
  const current = await voiceIntake();
  await act(async () => current().openVoice());
  const first = current();
  expect(first.voiceCurrent()).toBe(true);
  expect(first.claimVoice?.()).toBe(true);
  const clip = file("voice-note-1s.m4a", "audio/mp4");
  first.retainVoice(clip, null);
  await act(async () => {
    expect(first.claimVoice?.()).toBe(false);
  });
  expect(first.voiceCurrent()).toBe(false);
  expect(first.claimVoice?.()).toBe(false);
  expect(current().voiceTake?.clip).toBe(clip);
  expect(current().claimVoice?.()).toBe(true);
  await switchConversation();
  expect(current().voiceCurrent()).toBe(false);
  expect(first.claimVoice?.()).toBe(false);
});

it("discards an encoder result when the runtime retires before completion", async () => {
  const current = await voiceIntake();
  await act(async () => current().openVoice());
  const finish = current().reserveVoiceDraft()!;
  await act(async () => {
    useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 });
    finish(file("voice-note-1s.m4a", "audio/mp4"));
  });
  await switchConversation();
  await visitVoiceChat("alice");
  expect(current().voiceOpen).toBe(false);
  await act(async () => current().openVoice());
  expect(current().voiceOpen).toBe(true);
  expect(current().voiceTake).toBeUndefined();
});
