import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import * as outgoingIntent from "@/store/outgoingIntent";
import { resetOutgoingMediaPreviews } from "@/store/outgoingMediaPreviews";
import {
  renderWhiteboardSnapshot,
  saveWhiteboardSnapshot,
  sendWhiteboardSnapshot,
} from "./whiteboardSnapshot";

const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const data = [137, 80, 78, 71, 13, 10, 26, 10];
const png = new Blob([new Uint8Array(data)], { type: "image/png" });
const other = { kind: "account", id: "other", name: "Other" } as const;

beforeEach(() => {
  invoke.mockReset();
  useAuth.setState({
    user: { id: "host", username: "alice", display_name: "Alice" },
  });
  useChat.setState({
    ready: true,
    active: other,
    myId: "alice-device",
    myAccountId: "alice-account",
    intents: {},
    messages: {},
    refreshStatuses: vi.fn().mockResolvedValue(undefined),
  });
});
afterEach(() => {
  resetOutgoingMediaPreviews();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

it("enqueues the previewed bytes in the captured peer's DM while another chat stays open", async () => {
  invoke.mockImplementation(async (cmd) => {
    if (cmd === "write_temp_file") return "/cache/whiteboard.png";
    if (cmd === "owner_enqueue_file") return { id: "event", fileConv: "file" };
  });
  expect(await sendWhiteboardSnapshot(png, "bob-account", () => true)).toBe(
    true,
  );
  expect(invoke).toHaveBeenCalledWith("write_temp_file", {
    bytes: data,
    ext: "png",
    name: "whiteboard.png",
  });
  expect(invoke).toHaveBeenCalledWith(
    "owner_enqueue_file",
    expect.objectContaining({
      owner: "host",
      account: "bob-account",
      media: true,
      path: "/cache/whiteboard.png",
    }),
  );
  expect(useChat.getState().active).toBe(other);
  expect(invoke).not.toHaveBeenCalledWith(
    "delete_temp_file",
    expect.anything(),
  );
});

it.each(["board closed", "owner replaced"])(
  "reclaims staging when %s during native writing",
  async (reason) => {
    let boardCurrent = true;
    invoke.mockImplementation(async (cmd) => {
      if (cmd === "write_temp_file") {
        if (reason === "board closed") boardCurrent = false;
        else useAuth.setState((s) => ({ generation: s.generation + 1 }));
        return "/staged.png";
      }
    });
    expect(
      await sendWhiteboardSnapshot(png, "bob-account", () => boardCurrent),
    ).toBe(false);
    expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
      "write_temp_file",
      "delete_temp_file",
    ]);
  },
);

it("releases a rejected PNG and leaves the preview as its single retry owner", async () => {
  invoke.mockImplementation(async (cmd) => {
    if (cmd === "write_temp_file") return "/staged.png";
    if (cmd === "owner_enqueue_file") throw Error("refused");
  });
  await expect(
    sendWhiteboardSnapshot(png, "bob-account", () => true),
  ).rejects.toThrow();
  expect(invoke).toHaveBeenCalledWith("delete_temp_file", {
    path: "/staged.png",
  });
  expect(useChat.getState().intents).toEqual({});
  expect(Object.values(useChat.getState().messages).flat()).toEqual([]);
});

it("saves the preview locally under the current owner and rejects stale or oversized inputs", async () => {
  invoke.mockResolvedValue("/Downloads/whiteboard.png");
  expect(await saveWhiteboardSnapshot(png, () => false)).toBeNull();
  const tooLarge = new Blob([new Uint8Array(6 * 1024 ** 2 + 1)], {
    type: "image/png",
  });
  await expect(saveWhiteboardSnapshot(tooLarge, () => true)).rejects.toThrow();
  expect(invoke).not.toHaveBeenCalled();
  expect(await saveWhiteboardSnapshot(png, () => true)).toBe(
    "/Downloads/whiteboard.png",
  );
  expect(invoke).toHaveBeenCalledWith("save_whiteboard_snapshot", {
    owner: "host",
    bytes: data,
  });
});

it("preserves an admission refusal when staged-file cleanup also fails", async () => {
  vi.spyOn(outgoingIntent, "beginSendIntent").mockReturnValueOnce(null);
  invoke.mockImplementation(async (command) => {
    if (command === "write_temp_file") return "/staged.png";
    if (command === "delete_temp_file") throw Error("cleanup failed");
  });
  await expect(sendWhiteboardSnapshot(png, "bob", () => true)).rejects.toThrow(
    "Whiteboard image was not accepted",
  );
  expect(invoke.mock.calls.map(([cmd]) => cmd)).toEqual([
    "write_temp_file",
    "delete_temp_file",
  ]);
});

it("requires a current board and a known recipient before staging PNG bytes", async () => {
  expect(await sendWhiteboardSnapshot(png, "", () => false)).toBe(false);
  await expect(sendWhiteboardSnapshot(png, "", () => true)).rejects.toThrow(
    "Call recipient unavailable",
  );
  await expect(
    sendWhiteboardSnapshot(new Blob(), "bob", () => true),
  ).rejects.toThrow("Invalid whiteboard PNG");
  expect(invoke).not.toHaveBeenCalled();
});

it.each(["save", "send"])(
  "cancels %s when ownership changes during blob reading",
  async (action) => {
    const snapshot = new Blob([png], { type: "image/png" });
    vi.spyOn(snapshot, "arrayBuffer").mockImplementation(async () => {
      useAuth.setState((s) => ({ generation: s.generation + 1 }));
      return png.arrayBuffer();
    });
    if (action === "save") {
      expect(await saveWhiteboardSnapshot(snapshot, () => true)).toBeNull();
    } else {
      expect(await sendWhiteboardSnapshot(snapshot, "bob", () => true)).toBe(
        false,
      );
    }
    expect(invoke).not.toHaveBeenCalled();
  },
);

it.each(["success", "encoding failure", "missing canvas context"])(
  "releases the SVG URL and canvas backing on %s",
  async (outcome) => {
    const svg = {
      cloneNode: () => ({ setAttribute: vi.fn() }),
    } as unknown as SVGSVGElement;
    vi.stubGlobal(
      "XMLSerializer",
      class {
        serializeToString() {
          return "<svg/>";
        }
      },
    );
    vi.stubGlobal(
      "Image",
      class {
        decode() {
          return Promise.resolve();
        }
      },
    );
    const drawImage = vi.fn();
    const canvas = {
      width: 0,
      height: 0,
      getContext: () =>
        outcome === "missing canvas context" ? null : { drawImage },
      toBlob: (callback: (blob: Blob | null) => void) =>
        callback(outcome === "success" ? png : null),
    };
    vi.stubGlobal("document", { createElement: () => canvas });
    vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:whiteboard");
    const revoke = vi
      .spyOn(URL, "revokeObjectURL")
      .mockImplementation(() => {});
    const result = renderWhiteboardSnapshot(svg);
    if (outcome === "success") expect(await result).toBe(png);
    else
      await expect(result).rejects.toThrow(
        outcome === "encoding failure"
          ? "PNG encoding failed"
          : "Canvas unavailable",
      );
    if (outcome === "missing canvas context")
      expect(drawImage).not.toHaveBeenCalled();
    else
      expect(drawImage).toHaveBeenCalledWith(
        expect.anything(),
        0,
        0,
        1600,
        900,
      );
    expect([canvas.width, canvas.height]).toEqual([0, 0]);
    expect(revoke).toHaveBeenCalledWith("blob:whiteboard");
  },
);
