import { describe, beforeEach, expect, it, vi } from "vitest";
const m = vi.hoisted(() => ({
  sound: vi.fn(),
  favoriteAvailable: vi.fn(),
  saveFavorite: vi.fn(),
  save: vi.fn(),
  open: vi.fn(),
  saveFile: vi.fn(),
  saveAndOpenVideo: vi.fn(),
  saveFileToDir: vi.fn(),
  remember: vi.fn(),
  savedPath: vi.fn(),
  reveal: vi.fn(),
  probe: vi.fn(),
  confirm: vi.fn(),
  native: false,
  refresh: vi.fn(),
  ready: true as boolean | undefined,
  dir: "/configured",
}));
vi.mock("./ringtones", () => ({ playActionSound: m.sound }));
vi.mock("@tauri-apps/plugin-opener", () => ({ revealItemInDir: m.reveal }));
vi.mock("@tauri-apps/plugin-dialog", () => ({
  save: m.save,
  open: m.open,
  confirm: m.confirm,
}));
vi.mock("@/lib/api/messageFavorites", () => ({
  messageFavorites: {
    fileAvailable: m.favoriteAvailable,
    saveFile: m.saveFavorite,
  },
}));
vi.mock("@/lib/api", () => ({
  chat: {
    saveAndOpenVideo: m.saveAndOpenVideo,
    saveFile: m.saveFile,
    saveFileToDir: m.saveFileToDir,
  },
}));
vi.mock("./downloadProjection", () => ({ nativeDownloads: () => m.native }));
vi.mock("./download", () => ({
  effectiveDownloadDir: async () => m.dir,
  defaultSavePath: async (name: string) => `${m.dir}/${name}`,
}));
vi.mock("./savedDownloads", () => ({
  rememberSavedDownload: m.remember,
  savedDownloadPath: m.savedPath,
  checkSavedDestination: m.probe,
}));
vi.mock("@/store/fileAvailability", () => ({
  refreshFileAvailability: m.refresh,
  useFileAvailability: {
    getState: () => ({
      statuses: m.ready === undefined ? {} : { fc: { ready: m.ready } },
    }),
  },
}));
import { revealSavedAttachment, saveAttachment } from "./attachmentSave";
import { encodeStickerMediaName } from "./stickerMedia";
const file = { fileConv: "fc", name: "report.txt", mime: "text/plain" };
beforeEach(() => {
  vi.clearAllMocks();
  m.savedPath.mockReset();
  m.native = false;
  m.probe.mockReset();
  m.confirm.mockReset().mockResolvedValue(true);
  m.reveal.mockReset().mockResolvedValue(undefined);
  m.ready = true;
  m.favoriteAvailable.mockResolvedValue(true);
  m.saveFavorite.mockResolvedValue("/chosen/report.txt");
  m.dir = "/configured";
  m.refresh.mockResolvedValue(undefined);
  m.save.mockResolvedValue("/chosen/report.txt");
  m.saveFileToDir.mockResolvedValue("/configured/report (2).txt");
});
it("returns quietly if attachment availability is reclaimed", async () => {
  m.ready = undefined;
  const lease = { current: () => true };
  expect(await saveAttachment(file, lease, { mode: "as" })).toBeNull();
  expect(m.save).not.toHaveBeenCalled();

  m.ready = true;
  m.refresh.mockImplementationOnce(async () => {
    m.ready = undefined;
  });
  expect(await saveAttachment(file, lease, { mode: "as" })).toBeNull();
  expect(m.save).toHaveBeenCalledOnce();
  expect(m.saveFile).not.toHaveBeenCalled();
});

it("refreshes cached readiness after the dialog before exporting", async () => {
  m.refresh.mockImplementationOnce(async () => {
    m.ready = false;
  });
  await saveAttachment(file, { current: () => true }, { mode: "as" });
  expect(m.refresh).toHaveBeenCalledWith(["fc"]);
  expect(m.saveFile).not.toHaveBeenCalled();
});
it("passes the originating owner to native directory exports", async () => {
  await saveAttachment(
    file,
    { current: () => true, owner: "alice" },
    { mode: "default" },
  );
  expect(m.saveFileToDir).toHaveBeenCalledWith("fc", "/configured", "alice");
});
it("Save as prompts at the configured directory and remembers the selected path", async () => {
  await saveAttachment(file, { current: () => true }, { mode: "as" });
  expect(m.save).toHaveBeenCalledWith({
    defaultPath: "/configured/report.txt",
  });
  expect(m.saveFile).toHaveBeenCalledWith("fc", "/chosen/report.txt");
  expect(m.remember).toHaveBeenCalledWith("fc", "/chosen/report.txt");
});
it("suggests distinct names for generic images saved in the same millisecond", async () => {
  vi.useFakeTimers();
  try {
    vi.setSystemTime(new Date("2026-12-08T04:26:38.123Z"));
    for (const name of [
      "image.png",
      "image.png",
      "Screenshot.JPG",
      "diagram.png",
    ]) {
      await saveAttachment(
        {
          ...file,
          name,
          mime: name.endsWith("JPG") ? "image/jpeg" : "image/png",
        },
        { current: () => true },
        { mode: "as" },
      );
    }
    const paths = m.save.mock.calls.map(([options]) => options.defaultPath);
    expect(paths[0]).toMatch(
      /^\/configured\/MeshTalk-2026-12-08_04-26-38-123Z-[a-f0-9]{8}\.png$/,
    );
    expect(paths[1]).toMatch(/^\/configured\/MeshTalk-.*\.png$/);
    expect(paths[1]).not.toBe(paths[0]);
    expect(paths[2]).toMatch(/^\/configured\/MeshTalk-.*\.JPG$/);
    expect(paths[3]).toBe("/configured/diagram.png");
  } finally {
    vi.useRealTimers();
  }
});
it("suggests a safe readable sticker export name instead of its transport marker", async () => {
  const name = encodeStickerMediaName("calm", "🙂", "png", "静下心");
  await saveAttachment(
    { ...file, name, mime: "image/png", media: true, size: 42 },
    { current: () => true },
    { mode: "as" },
  );
  expect(m.save).toHaveBeenCalledWith({
    defaultPath: "/configured/静下心.png",
  });
});
it.each([
  ["../静/心", "_静_心.png"],
  ["CON", "_CON.png"],
  ["...", "sticker.png"],
])(
  "keeps sticker export label %s inside a legal filename",
  async (label, expected) => {
    const name = encodeStickerMediaName("calm", "🙂", "png", label);
    await saveAttachment(
      { ...file, name, mime: "image/png", media: true, size: 42 },
      { current: () => true },
      { mode: "as" },
    );
    expect(m.save).toHaveBeenCalledWith({
      defaultPath: `/configured/${expected}`,
    });
  },
);
it("Save default remembers the actual collision-resolved path", async () => {
  await saveAttachment(file, { current: () => true }, { mode: "default" });
  expect(m.save).not.toHaveBeenCalled();
  expect(m.saveFileToDir).toHaveBeenCalledWith("fc", "/configured", undefined);
  expect(m.remember).toHaveBeenCalledWith("fc", "/configured/report (2).txt");
});
it.each(["owner", "availability"])(
  "does not save after a pending dialog loses %s",
  async (lost) => {
    let current = true;
    m.save.mockImplementationOnce(async () => {
      if (lost === "owner") current = false;
      else m.ready = false;
      return "/chosen/report.txt";
    });
    await saveAttachment(file, { current: () => current }, { mode: "as" });
    expect(m.saveFile).not.toHaveBeenCalled();
    expect(m.remember).not.toHaveBeenCalled();
  },
);
it("does not remember a result after ownership changes during native save", async () => {
  let current = true;
  m.saveFile.mockImplementationOnce(async () => {
    current = false;
  });
  await saveAttachment(file, { current: () => current }, { mode: "as" });
  expect(m.remember).not.toHaveBeenCalled();
  expect(m.sound).not.toHaveBeenCalled();
});
it("Save default falls back to a dialog when no directory resolves", async () => {
  m.dir = "";
  await saveAttachment(file, { current: () => true }, { mode: "default" });
  expect(m.save).toHaveBeenCalledOnce();
  expect(m.saveFileToDir).not.toHaveBeenCalled();
  expect(m.saveFile).toHaveBeenCalledWith("fc", "/chosen/report.txt");
  expect(m.sound).toHaveBeenCalledExactlyOnceWith("ready");
});
it("canceling Save as leaves the attachment and remembered downloads unchanged", async () => {
  m.save.mockResolvedValueOnce(null);
  await saveAttachment(file, { current: () => true }, { mode: "as" });
  expect(m.sound).not.toHaveBeenCalled();
  expect(m.saveFile).not.toHaveBeenCalled();
  expect(m.remember).not.toHaveBeenCalled();
});
it("a directory Save as prompts even with a configured default and remembers its actual path", async () => {
  m.open.mockResolvedValueOnce("/chosen");
  m.saveFileToDir.mockResolvedValueOnce("/chosen/folder (2)");
  await saveAttachment(
    { ...file, mime: "application/x-mesh-talk-directory-tar" },
    { current: () => true },
    { mode: "as" },
  );
  expect(m.open).toHaveBeenCalledWith({
    directory: true,
    defaultPath: "/configured/report.txt",
  });
  expect(m.saveFileToDir).toHaveBeenCalledWith("fc", "/chosen", undefined);
  expect(m.remember).toHaveBeenCalledWith("fc", "/chosen/folder (2)");
});

it("favorite exports use retained-file authority independently of ordinary history readiness", async () => {
  m.ready = false;
  await saveAttachment(
    file,
    { current: () => true, owner: "alice" },
    { mode: "as", source: "favorite" },
  );
  expect(m.favoriteAvailable).toHaveBeenCalledWith("alice", "fc");
  expect(m.saveFavorite).toHaveBeenCalledWith(
    "alice",
    "fc",
    "/chosen/report.txt",
    false,
  );
  expect(m.saveFile).not.toHaveBeenCalled();
});
it("favorite export rechecks retained reference after the dialog", async () => {
  m.favoriteAvailable.mockResolvedValueOnce(true).mockResolvedValueOnce(false);
  await saveAttachment(
    file,
    { current: () => true, owner: "alice" },
    { mode: "as", source: "favorite" },
  );
  expect(m.saveFavorite).not.toHaveBeenCalled();
});

it("reveals only a path resolved for the current saved attachment", async () => {
  const reportError = vi.fn();
  m.savedPath.mockReturnValueOnce("/Current/download.pdf");
  await revealSavedAttachment(file, { current: () => true }, reportError);
  expect(m.savedPath).toHaveBeenCalledExactlyOnceWith("fc");
  expect(m.reveal).toHaveBeenCalledExactlyOnceWith("/Current/download.pdf");
  await revealSavedAttachment(file, { current: () => true }, reportError);
  m.savedPath.mockReturnValueOnce("/Retired/download.pdf");
  await revealSavedAttachment(file, { current: () => false }, reportError);
  expect(m.savedPath).toHaveBeenCalledTimes(2);
  expect(m.reveal).toHaveBeenCalledOnce();
  expect(reportError).not.toHaveBeenCalled();
});

it("reports a native reveal failure only to the session that initiated it", async () => {
  let current = true;
  const lease = { current: () => current };
  const reportError = vi.fn();
  const denied = new Error("native reveal denied");
  m.savedPath.mockReturnValue("/Current/download.pdf");
  m.reveal.mockRejectedValueOnce(denied);
  await revealSavedAttachment(file, lease, reportError);
  expect(reportError).toHaveBeenCalledExactlyOnceWith(denied);

  m.reveal.mockImplementationOnce(async () => {
    current = false;
    throw denied;
  });
  await revealSavedAttachment(file, lease, reportError);
  expect(m.reveal).toHaveBeenCalledTimes(2);
  expect(reportError).toHaveBeenCalledOnce();
});

it("drops the returned path when the lease retires during receipt persistence", async () => {
  let active = true;
  m.remember.mockImplementationOnce(async () => {
    active = false;
  });
  expect(
    await saveAttachment(file, { current: () => active }, { mode: "as" }),
  ).toBeNull();
});

describe("missing exports", () => {
  const report = vi.fn();
  const run = (item = file) =>
    revealSavedAttachment(
      item,
      { current: () => true, owner: "alice" },
      report,
    );
  beforeEach(() => {
    m.native = true;
    m.savedPath.mockReturnValueOnce("/old");
    m.probe.mockResolvedValueOnce("missing");
  });
  it("offers a new folder destination instead of reopening or overwriting the removed one", async () => {
    m.probe.mockResolvedValueOnce("retired");
    m.open.mockResolvedValueOnce("/new");
    await run({ ...file, mime: "application/x-mesh-talk-directory-tar" });
    expect(m.reveal).not.toHaveBeenCalled();
    expect(m.probe).toHaveBeenLastCalledWith("fc", "/old", true);
    expect(m.saveFileToDir).toHaveBeenCalledWith("fc", "/new", "alice");
    expect(report).not.toHaveBeenCalled();
  });
  it("preserves the current export when a newer save wins during refresh", async () => {
    m.probe.mockResolvedValueOnce("retired");
    m.savedPath.mockReturnValueOnce("/later");
    await run();
    expect(m.save).not.toHaveBeenCalled();
    expect(m.refresh).toHaveBeenCalledOnce();
  });
  it("does not open a superseded path or duplicate a concurrent probe", async () => {
    m.probe.mockReset().mockResolvedValue("changed");
    await Promise.all([run(), run()]);
    expect(m.probe).toHaveBeenCalledOnce();
    expect(m.reveal).not.toHaveBeenCalled();
    expect(m.confirm).not.toHaveBeenCalled();
  });
  it("leaves a cancelled recovery untouched", async () => {
    m.confirm.mockResolvedValueOnce(false);
    await run();
    expect(m.probe).toHaveBeenCalledOnce();
    expect(m.refresh).not.toHaveBeenCalled();
  });
  it("reveals a remounted copy and ignores a superseding receipt", async () => {
    m.probe.mockResolvedValueOnce("present");
    await run();
    expect(m.reveal).toHaveBeenCalledWith("/old");
    m.savedPath.mockReturnValueOnce("/old");
    m.probe.mockResolvedValueOnce("missing").mockResolvedValueOnce("changed");
    await run();
    expect(m.reveal).toHaveBeenCalledOnce();
    expect(m.save).not.toHaveBeenCalled();
  });
  it("detects deletion between the native check and Finder launch", async () => {
    m.probe
      .mockReset()
      .mockResolvedValueOnce("present")
      .mockResolvedValueOnce("missing")
      .mockResolvedValueOnce("retired");
    m.reveal.mockRejectedValueOnce(new Error("gone"));
    await run();
    expect(m.saveFile).toHaveBeenCalledWith("fc", "/chosen/report.txt");
    expect(report).not.toHaveBeenCalled();
  });
  it("does not discard a valid receipt on opener failure", async () => {
    m.probe.mockReset().mockResolvedValue("present");
    const error = new Error("denied");
    m.reveal.mockRejectedValueOnce(error);
    await run();
    expect(report).toHaveBeenCalledWith(error);
    expect(m.confirm).not.toHaveBeenCalled();
  });
  it("never exports absent bytes or assumes that a source exists", async () => {
    m.probe.mockResolvedValueOnce("retired");
    m.ready = undefined;
    await run();
    expect(m.save).not.toHaveBeenCalled();
    expect(report).toHaveBeenCalledOnce();
  });
});

it("opens only a confirmed video export after rechecking readiness", async () => {
  const video = {
    fileConv: "fc",
    name: "clip.mp4",
    mime: "video/mp4",
    media: true,
  };
  const lease = { current: () => true };
  const action = () =>
    saveAttachment(video, lease, { mode: "as", openVideo: true });
  m.save.mockResolvedValueOnce(null);
  expect(await action()).toBeNull();
  expect(m.saveAndOpenVideo).not.toHaveBeenCalled();
  m.save.mockResolvedValue("/chosen/clip.mp4");
  expect(await action()).toBe("/chosen/clip.mp4");
  expect(m.saveAndOpenVideo).toHaveBeenCalledExactlyOnceWith(
    "fc",
    "/chosen/clip.mp4",
  );
  expect(m.saveFile).not.toHaveBeenCalled();
});
