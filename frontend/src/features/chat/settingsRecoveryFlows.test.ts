// @vitest-environment jsdom
import { act, createElement, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
const mocks = vi.hoisted(() => ({
  driveCreate: vi.fn(),
  driveDisconnect: vi.fn(),
  driveConnections: [] as string[],
  policy: vi.fn(),
  global: vi.fn(),
  video: vi.fn(),
  contact: vi.fn(),
  group: vi.fn(),
  limit: vi.fn(),
  prepare: vi.fn(),
  setup: vi.fn(),
  confirmKey: vi.fn(),
  setDestination: vi.fn(),
  status: vi.fn(),
  create: vi.fn(),
  save: vi.fn(),
  state: {
    myAccountId: "alice",
    generation: 0,
    runEpoch: 0,
    identityEpoch: 0,
    ready: true,
  },
  dialog: { change: null as null | ((open: boolean) => void) },
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@/lib/api", () => ({
  chat: {
    attachmentReceivePolicy: mocks.policy,
    setAttachmentGlobalAuto: mocks.global,
    setVideoAuto: mocks.video,
    setAttachmentContactAuto: mocks.contact,
    setAttachmentGroupAuto: mocks.group,
    setAttachmentAutoLimit: mocks.limit,
  },
  recovery: {
    prepareKey: mocks.prepare,
    setup: mocks.setup,
    confirmKey: mocks.confirmKey,
    setDestination: mocks.setDestination,
    status: mocks.status,
    create: mocks.create,
  },
}));
vi.mock("@tauri-apps/plugin-dialog", () => ({ save: mocks.save }));
vi.mock("@/lib/api/googleDrive", () => ({
  googleDrive: { create: mocks.driveCreate, disconnect: mocks.driveDisconnect },
}));
vi.mock("@/features/recovery/GoogleDriveProgress", () => ({
  GoogleDriveProgress: () => null,
}));
vi.mock("@/features/recovery/GoogleDriveConnection", () => ({
  GoogleDriveConnection: ({
    connectionId,
    onConnected,
    onDisconnecting,
    onDisconnected,
  }: {
    connectionId: string;
    onConnected: (source: "connect" | "resume") => void;
    onDisconnecting: () => void;
    onDisconnected: () => void;
  }) => {
    if (!mocks.driveConnections.includes(connectionId))
      mocks.driveConnections.push(connectionId);
    return createElement(
      "div",
      null,
      createElement(
        "button",
        { onClick: () => onConnected("connect") },
        "connect-drive",
      ),
      createElement(
        "button",
        { onClick: () => onConnected("resume") },
        "resume-drive",
      ),
      createElement("button", { onClick: onDisconnecting }, "start-removal"),
      createElement("button", { onClick: onDisconnected }, "disconnect-drive"),
    );
  },
}));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (state: typeof mocks.state) => unknown) =>
    select(mocks.state),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (state: typeof mocks.state) => unknown) =>
    select(mocks.state),
  captureChatOwnership: () => {
    const snapshot = { ...mocks.state };
    return {
      current: () =>
        mocks.state.ready &&
        Object.keys(snapshot).every(
          (key) =>
            snapshot[key as keyof typeof snapshot] ===
            mocks.state[key as keyof typeof snapshot],
        ),
    };
  },
}));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => {
    const snapshot = { ...mocks.state };
    return {
      current: () =>
        (Object.keys(snapshot) as (keyof typeof snapshot)[])
          .filter((key) => key !== "ready")
          .every((key) => snapshot[key] === mocks.state[key]),
    };
  },
}));
vi.mock("@/components/ui/dialog", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return {
    Dialog: ({
      children,
      onOpenChange,
    }: {
      children: ReactNode;
      onOpenChange: (open: boolean) => void;
    }) => {
      mocks.dialog.change = onOpenChange;
      return createElement("div", null, children);
    },
    DialogContent: Wrap,
    DialogHeader: Wrap,
    DialogTitle: Wrap,
    DialogDescription: Wrap,
    DialogTrigger: Wrap,
  };
});
vi.mock("@/components/ui/popover", () => {
  const Wrap = ({ children }: { children: ReactNode }) =>
    createElement("div", null, children);
  return { Popover: Wrap, PopoverContent: Wrap, PopoverTrigger: Wrap };
});
import { AttachmentReceiveSettings } from "./AttachmentReceiveSettings";
import {
  DataRecoverySettings,
  BackupStatusSummary,
} from "./DataRecoverySettings";
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<T>((yes, no) => {
    resolve = yes;
    reject = no;
  });
  return { promise, resolve, reject };
}
let root: Root;
let host: HTMLDivElement;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.resetAllMocks();
  mocks.state = {
    myAccountId: "alice",
    generation: 0,
    runEpoch: 0,
    identityEpoch: 0,
    ready: true,
  };
  mocks.driveConnections = [];
  mocks.driveDisconnect.mockResolvedValue(undefined);
  mocks.policy.mockResolvedValue({ global_auto: false, contact_auto: null });
  mocks.prepare.mockResolvedValue("aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-hhhh");
  mocks.setup.mockResolvedValue({
    recovery_key: "aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-hhhh",
    confirmed: false,
    destination: "local",
  });
  mocks.confirmKey.mockResolvedValue(undefined);
  mocks.setDestination.mockResolvedValue(undefined);
  mocks.status.mockResolvedValue(null);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
const render = async (component: ReactNode) => {
  await act(async () => root.render(component));
};
const select = () => host.querySelector("select")!;
const exportButton = () =>
  host.querySelector<HTMLButtonElement>('[data-testid="recovery-export"]')!;
async function openBackup() {
  await render(createElement(DataRecoverySettings));
  await act(async () => mocks.dialog.change?.(true));
  await act(async () => {
    host
      .querySelector<HTMLInputElement>('[data-testid="recovery-key-saved"]')!
      .click();
  });
}
it("keeps receive policy unknown while loading and allows retry after failure", async () => {
  const pending = deferred<unknown>();
  mocks.policy.mockReturnValueOnce(pending.promise);
  await render(createElement(AttachmentReceiveSettings));
  expect(select().value).toBe("");
  expect(select().disabled).toBe(true);
  await act(async () => pending.reject(new Error("offline")));
  expect(select().value).toBe("");
  expect(select().disabled).toBe(true);
  const retry = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "contactVisibility.retry",
  );
  expect(retry).toBeDefined();
  await act(async () => retry!.click());
  expect(select().value).toBe("ask");
  expect(select().disabled).toBe(false);
});
it("persists video reception separately and preserves the preference on failure", async () => {
  await render(createElement(AttachmentReceiveSettings));
  const video = host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  expect(video.checked).toBe(true);
  await act(async () => video.click());
  expect(mocks.video).toHaveBeenCalledWith(false);
  expect(video.checked).toBe(false);
  mocks.video.mockRejectedValueOnce(new Error("offline"));
  await act(async () => video.click());
  expect(video.checked).toBe(false);
  expect(select().value).toBe("ask");
  expect(mocks.global).not.toHaveBeenCalled();
});
it("waits for a retired editor's write before reading consent on reopen", async () => {
  const pending = deferred<void>();
  mocks.global.mockReturnValueOnce(pending.promise);
  await render(createElement(AttachmentReceiveSettings));
  await act(async () => {
    select().value = "auto";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  await render(createElement("div"));
  const reads = mocks.policy.mock.calls.length;
  await render(createElement(AttachmentReceiveSettings));
  expect(select().disabled).toBe(true);
  expect(mocks.policy).toHaveBeenCalledTimes(reads);
  mocks.policy.mockResolvedValueOnce({ global_auto: true, contact_auto: null });
  await act(async () => pending.resolve());
  expect(select().value).toBe("auto");
  expect(mocks.policy).toHaveBeenCalledTimes(reads + 1);
});
it("ignores contact save completions across an account ABA transition", async () => {
  const pending = deferred<void>();
  mocks.contact.mockReturnValueOnce(pending.promise);
  await render(createElement(AttachmentReceiveSettings, { account: "alice" }));
  await act(async () => {
    select().value = "auto";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  await render(createElement(AttachmentReceiveSettings, { account: "bob" }));
  await render(createElement(AttachmentReceiveSettings, { account: "alice" }));
  await act(async () => pending.resolve());
  expect(select().value).toBe("inherit");
});
it("reports native picker rejection and releases the busy state", async () => {
  mocks.save.mockRejectedValue(new Error("picker unavailable"));
  await openBackup();
  await act(async () => exportButton().click());
  expect(host.textContent).toContain("picker unavailable");
  expect(exportButton().disabled).toBe(false);
});
it("admits one picker synchronously and does not export after ownership changes", async () => {
  const pending = deferred<string>();
  mocks.save.mockReturnValue(pending.promise);
  await openBackup();
  await act(async () => {
    exportButton().click();
    exportButton().click();
  });
  expect(mocks.save).toHaveBeenCalledTimes(1);
  mocks.state.generation++;
  await act(async () => pending.resolve("/tmp/stale.mtbackup"));
  expect(mocks.create).not.toHaveBeenCalled();
});
it("checks the cloud receipt again when the backup dialog reopens", async () => {
  const cloud = { account_id: "alice", created_at_ms: 20 };
  mocks.status.mockResolvedValueOnce(null).mockResolvedValueOnce({
    preview: cloud,
    destination: "Google Drive / current",
  });
  await render(createElement(DataRecoverySettings, { cloud, open: true }));
  expect(host.textContent).toContain("drive.recordUnavailable");
  await click("contactVisibility.retry");
  expect(host.textContent).toContain("recovery.lastBackup");
});
it("reports canceled verification and keeps retry available", async () => {
  mocks.driveCreate.mockRejectedValueOnce({
    kind: "authentication-canceled",
    message: "canceled",
  });
  await openBackup();
  await chooseDrive();
  await act(async () => exportButton().click());
  expect(document.activeElement?.textContent).toBe(
    "recovery.verificationCanceled",
  );
  expect(exportButton().disabled).toBe(false);
  expect(host.textContent).not.toContain("drive.complete");
});
it("does not present stale local history after a confirmed cloud backup", async () => {
  const cloud = { account_id: "alice", created_at_ms: 20 };
  mocks.status
    .mockResolvedValueOnce({
      preview: { ...cloud, created_at_ms: 10 },
      destination: "old",
    })
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce({
      preview: cloud,
      destination: "Google Drive / current",
    });
  await render(createElement(BackupStatusSummary, { cloud }));
  expect(host.textContent).toContain("drive.recordUnavailable");
  expect(host.textContent).not.toContain("recovery.lastBackup");
  await click("contactVisibility.retry");
  expect(host.textContent).not.toContain("recovery.noBackup");
  await click("contactVisibility.retry");
  expect(host.textContent).toContain("recovery.lastBackup");
});
it("reads backup status on the history page without preparing a key", async () => {
  await render(createElement(BackupStatusSummary));
  expect(mocks.status).toHaveBeenCalledTimes(1);
  expect(mocks.prepare).not.toHaveBeenCalled();
  expect(host.textContent).toContain("recovery.noBackup");
  expect(host.textContent).toContain("recovery.restoreHint");
});

it("does not admit a stale backup export after the settings view closes and reopens", async () => {
  const pending = deferred<string>();
  mocks.save.mockReturnValue(pending.promise);
  await openBackup();
  await act(async () => exportButton().click());
  await render(createElement(DataRecoverySettings, { enabled: false }));
  await render(createElement(DataRecoverySettings, { enabled: true }));
  await act(async () => pending.resolve("/tmp/stale.mtbackup"));
  expect(mocks.create).not.toHaveBeenCalled();
  expect(host.querySelector('[data-testid="recovery-export-key"]')).toBeNull();
});

it("ignores a backup key prepared by an earlier owner even after an owner ABA transition", async () => {
  const pending = deferred<{
    recovery_key: string;
    confirmed: boolean;
    destination: string;
  }>();
  mocks.setup.mockReturnValueOnce(pending.promise);
  await render(createElement(DataRecoverySettings));
  await act(async () => mocks.dialog.change?.(true));
  mocks.state.generation++;
  await render(createElement(DataRecoverySettings));
  mocks.state.generation++;
  await render(createElement(DataRecoverySettings));
  await act(async () =>
    pending.resolve({
      recovery_key: "private-old-owner-key",
      confirmed: false,
      destination: "local",
    }),
  );
  expect(host.textContent).not.toContain("private-old-owner-key");
});

it("retries unavailable backup status without generating a key", async () => {
  mocks.status.mockRejectedValueOnce(new Error("unavailable"));
  await render(createElement(BackupStatusSummary));
  expect(host.textContent).toContain("recovery.statusUnavailable");
  const retry = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "contactVisibility.retry",
  )!;
  await act(async () => retry.click());
  expect(host.textContent).toContain("recovery.noBackup");
  expect(mocks.prepare).not.toHaveBeenCalled();
});

it("keeps the saved-key acknowledgement after cancelling the picker", async () => {
  mocks.save.mockResolvedValue(null);
  await openBackup();
  await act(async () => exportButton().click());
  expect(mocks.create).not.toHaveBeenCalled();
  expect(exportButton().disabled).toBe(false);
  expect(mocks.confirmKey).toHaveBeenCalledTimes(1);
  await act(async () => exportButton().click());
  expect(mocks.confirmKey).toHaveBeenCalledTimes(1);
});

it("confirms the key once and exports using the native saved key", async () => {
  mocks.save.mockResolvedValue("/tmp/current.mtbackup");
  mocks.create.mockResolvedValue({
    archive_bytes: 1024,
    preview: { messages: 2, created_at_ms: 1 },
  });
  await openBackup();
  await act(async () => exportButton().click());
  expect(mocks.confirmKey).toHaveBeenCalledWith(
    "aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-hhhh",
  );
  expect(mocks.create).toHaveBeenCalledWith("/tmp/current.mtbackup");
  expect(host.textContent).toContain("recovery.backupComplete");
  expect(exportButton()).toBeNull();
});

it("ignores stale receive policy reads and writes when runtime ownership expires", async () => {
  const pending = deferred<unknown>();
  mocks.policy.mockReturnValueOnce(pending.promise);
  await render(createElement(AttachmentReceiveSettings));
  mocks.state.runEpoch++;
  await act(async () =>
    pending.resolve({ global_auto: true, contact_auto: null }),
  );
  expect(select().value).toBe("");
  await render(createElement(AttachmentReceiveSettings));
  const write = deferred<void>();
  mocks.global.mockReturnValueOnce(write.promise);
  await act(async () => {
    select().value = "auto";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  mocks.state.identityEpoch++;
  await act(async () => write.resolve());
  expect(select().value).toBe("ask");
});

it("notifies the history page after a current backup succeeds", async () => {
  const onBackupCreated = vi.fn();
  mocks.save.mockResolvedValue("/tmp/current.mtbackup");
  mocks.create.mockResolvedValue({
    archive_bytes: 1024,
    preview: { messages: 2, created_at_ms: 1 },
  });
  await render(createElement(DataRecoverySettings, { onBackupCreated }));
  await act(async () => mocks.dialog.change?.(true));
  await act(async () =>
    host
      .querySelector<HTMLInputElement>('[data-testid="recovery-key-saved"]')!
      .click(),
  );
  await act(async () => exportButton().click());
  expect(onBackupCreated).toHaveBeenCalledTimes(1);
});

it("loads one-time setup when opened by its history page", async () => {
  const onOpenChange = vi.fn();
  await render(
    createElement(DataRecoverySettings, { open: false, onOpenChange }),
  );
  expect(mocks.prepare).not.toHaveBeenCalled();
  await render(
    createElement(DataRecoverySettings, { open: true, onOpenChange }),
  );
  expect(mocks.setup).toHaveBeenCalledTimes(1);
  expect(mocks.prepare).not.toHaveBeenCalled();
  expect(host.textContent).toContain("aaaa-bbbb-cccc-dddd-eeee-ffff-gggg-hhhh");
});

it("invalidates a pending picker when the controlling history page closes the dialog", async () => {
  const pending = deferred<string>();
  mocks.save.mockReturnValue(pending.promise);
  await render(createElement(DataRecoverySettings, { open: true }));
  await act(async () =>
    host
      .querySelector<HTMLInputElement>('[data-testid="recovery-key-saved"]')!
      .click(),
  );
  await act(async () => exportButton().click());
  await render(createElement(DataRecoverySettings, { open: false }));
  await act(async () => pending.resolve("/tmp/stale.mtbackup"));
  expect(mocks.create).not.toHaveBeenCalled();
  expect(host.querySelector('[data-testid="recovery-export-key"]')).toBeNull();
});

it("publishes a verified backup and releases busy state while messaging restarts", async () => {
  const pending = deferred<unknown>();
  mocks.save.mockResolvedValue("/tmp/current.mtbackup");
  mocks.create.mockReturnValue(pending.promise);
  await openBackup();
  await act(async () => exportButton().click());
  mocks.state.ready = false;
  await act(async () =>
    pending.resolve({
      archive_bytes: 1024,
      preview: { messages: 2, created_at_ms: 1 },
    }),
  );
  expect(host.textContent).toContain("recovery.backupComplete");
  const done = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "common.done",
  )!;
  expect(done.disabled).toBe(false);
});

it("reopens confirmed setup without revealing the key or asking for another acknowledgement", async () => {
  mocks.setup.mockResolvedValue({
    recovery_key: "saved-private-key",
    confirmed: true,
    destination: "local",
  });
  mocks.save.mockResolvedValue("/tmp/current.mtbackup");
  mocks.create.mockResolvedValue({
    archive_bytes: 1024,
    preview: { messages: 2, created_at_ms: 1 },
  });
  await render(createElement(DataRecoverySettings, { open: true }));
  expect(host.querySelector('[data-testid="recovery-key-saved"]')).toBeNull();
  expect(host.textContent).not.toContain("saved-private-key");
  expect(exportButton().disabled).toBe(false);
  await act(async () => exportButton().click());
  expect(mocks.confirmKey).not.toHaveBeenCalled();
  expect(mocks.prepare).not.toHaveBeenCalled();
  expect(mocks.create).toHaveBeenCalledWith("/tmp/current.mtbackup");
});

it("requires the one-time acknowledgement and does not create a backup when saving it fails", async () => {
  mocks.confirmKey.mockRejectedValue(new Error("Could not save setup"));
  await render(createElement(DataRecoverySettings, { open: true }));
  expect(exportButton().disabled).toBe(true);
  await act(async () =>
    host
      .querySelector<HTMLInputElement>('[data-testid="recovery-key-saved"]')!
      .click(),
  );
  await act(async () => exportButton().click());
  expect(host.textContent).toContain("Could not save setup");
  expect(mocks.create).not.toHaveBeenCalled();
  expect(mocks.save).not.toHaveBeenCalled();
  expect(exportButton().disabled).toBe(false);
});

it("remembers the chosen destination before admitting a backup", async () => {
  await openBackup();
  await act(async () => exportButton().click());
  expect(mocks.setDestination).toHaveBeenCalledWith("local");
});

it("does not admit backup creation after a key confirmation completes for an old owner", async () => {
  const pending = deferred<void>();
  mocks.confirmKey.mockReturnValue(pending.promise);
  await openBackup();
  await act(async () => exportButton().click());
  mocks.state.generation++;
  await act(async () => pending.resolve());
  expect(mocks.save).not.toHaveBeenCalled();
  expect(mocks.create).not.toHaveBeenCalled();
});

it("explains unavailable clipboard access without losing the key or crashing", async () => {
  await render(createElement(DataRecoverySettings, { open: true }));
  const copy = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "recovery.copyKey",
  )!;
  await act(async () => copy.click());
  expect(host.textContent).toContain("recovery.keyCopyFailed");
  expect(
    host.querySelector('[data-testid="recovery-export-key"]')?.textContent,
  ).toContain("aaaa-bbbb");
});

it("retains the previous destination when saving a destination fails", async () => {
  mocks.setDestination.mockRejectedValue(
    new Error("Could not save destination"),
  );
  await openBackup();
  await act(async () => {
    select().value = "drive";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(select().value).toBe("local");
  expect(host.textContent).toContain("Could not save destination");
  expect(exportButton().disabled).toBe(false);
});

const button = (label: string) =>
  Array.from(host.querySelectorAll("button")).find(
    (item) => item.textContent === label,
  )!;
const click = (label: string) => act(async () => button(label).click());
async function chooseDrive() {
  await act(async () => {
    select().value = "drive";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  await click("connect-drive");
}
it("offers transfer cancellation only after the native upload workflow starts", async () => {
  await openBackup();
  await chooseDrive();
  const preparation = deferred<void>(),
    upload = deferred<unknown>();
  mocks.setDestination.mockReturnValueOnce(preparation.promise);
  mocks.driveCreate.mockReturnValueOnce(upload.promise);
  await act(async () => exportButton().click());
  expect(button("drive.cancel")).toBeUndefined();
  await act(async () => preparation.resolve());
  expect(button("drive.cancel")).toBeDefined();
  await act(async () => upload.reject(new Error("offline")));
});
it("blocks backup from the instant grant removal starts", async () => {
  await openBackup();
  await chooseDrive();
  await act(async () => {
    button("start-removal").click();
    exportButton().click();
  });
  expect(exportButton().disabled).toBe(true);
  expect(mocks.driveCreate).not.toHaveBeenCalled();
});
it("exports to Drive with the native saved key and reports completion to history", async () => {
  const onBackupCreated = vi.fn();
  mocks.setup.mockResolvedValue({
    recovery_key: "saved-key",
    confirmed: true,
    destination: "drive",
  });
  mocks.driveCreate.mockResolvedValue({
    archive_bytes: 2048,
    preview: { messages: 4 },
  });
  await render(
    createElement(DataRecoverySettings, { open: true, onBackupCreated }),
  );
  expect(exportButton().disabled).toBe(true);
  await click("connect-drive");
  expect(document.activeElement).toBe(exportButton());
  await act(async () => exportButton().click());
  expect(document.activeElement?.textContent).toContain("drive.complete");
  expect(mocks.driveCreate).toHaveBeenCalledWith(expect.any(String));
  expect(mocks.confirmKey).not.toHaveBeenCalled();
  expect(mocks.save).not.toHaveBeenCalled();
  expect(host.textContent).toContain("drive.complete");
  expect(
    host.querySelector('[data-testid="backup-status-summary"]'),
  ).toBeNull();
  expect(onBackupCreated).toHaveBeenCalledOnce();
  await click("common.done");
});
it("retries a failed key acknowledgement before allowing Drive upload", async () => {
  mocks.confirmKey.mockRejectedValueOnce(new Error("setup unavailable"));
  mocks.driveCreate.mockResolvedValue({
    archive_bytes: 2048,
    preview: { messages: 4 },
  });
  await openBackup();
  await chooseDrive();
  await act(async () => exportButton().click());
  expect(host.textContent).toContain("setup unavailable");
  expect(mocks.driveCreate).not.toHaveBeenCalled();
  expect(mocks.save).not.toHaveBeenCalled();
  await act(async () => exportButton().click());
  expect(mocks.confirmKey).toHaveBeenCalledTimes(2);
  expect(mocks.driveCreate).toHaveBeenCalledOnce();
});
it("rolls back a failed destination save and allows selecting Drive again", async () => {
  await openBackup();
  mocks.setDestination.mockRejectedValueOnce(
    new Error("destination unavailable"),
  );
  await act(async () => {
    select().value = "drive";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(select().value).toBe("local");
  expect(host.textContent).toContain("destination unavailable");
  await chooseDrive();
  expect(select().value).toBe("drive");
  expect(exportButton().disabled).toBe(false);
});
it("keeps focus during resume and moves it on explicit authorization and failure", async () => {
  await openBackup();
  await act(async () => {
    select().value = "drive";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  select().focus();
  await click("resume-drive");
  expect(document.activeElement).toBe(select());
  await click("disconnect-drive");
  await click("connect-drive");
  expect(document.activeElement).toBe(
    host.querySelector('[data-testid="recovery-key-saved"]'),
  );
  mocks.driveCreate.mockRejectedValueOnce(new Error("upload failed"));
  await act(async () => exportButton().click());
  expect(document.activeElement?.textContent).toBe("upload failed");
});
it("retires the focused cancellation notice on a successful switch to local", async () => {
  const pending = deferred<unknown>();
  mocks.driveCreate.mockReturnValueOnce(pending.promise);
  await openBackup();
  await chooseDrive();
  await act(async () => exportButton().click());
  await click("drive.cancel");
  await act(async () => pending.reject(new Error("cancelled")));
  expect(document.activeElement?.textContent).toBe("drive.cancelOutcome");
  await act(async () => {
    select().value = "local";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(host.textContent).not.toContain("drive.cancelOutcome");
  expect(host.textContent).not.toContain("drive.complete");
});
it("waits for a cancelled Drive snapshot to settle before creating a reconnect view", async () => {
  const pending = deferred<unknown>();
  mocks.driveCreate.mockReturnValueOnce(pending.promise);
  await openBackup();
  await chooseDrive();
  const connection = mocks.driveConnections[mocks.driveConnections.length - 1];
  await act(async () => exportButton().click());
  await click("drive.cancel");
  expect(mocks.driveDisconnect).toHaveBeenCalledWith(connection);
  expect(exportButton().disabled).toBe(true);
  expect(mocks.driveConnections[mocks.driveConnections.length - 1]).toBe(
    connection,
  );
  await act(async () => pending.reject(new Error("cancelled")));
  expect(mocks.driveConnections[mocks.driveConnections.length - 1]).not.toBe(
    connection,
  );
  expect(exportButton().disabled).toBe(true);
  await click("connect-drive");
  expect(exportButton().disabled).toBe(false);
});
it("reports cancellation failure while keeping the snapshot owned until completion", async () => {
  const pending = deferred<unknown>();
  mocks.driveCreate.mockReturnValueOnce(pending.promise);
  mocks.driveDisconnect.mockRejectedValueOnce(new Error("disconnect failed"));
  await openBackup();
  await chooseDrive();
  await act(async () => exportButton().click());
  await click("drive.cancel");
  expect(host.textContent).toContain("disconnect failed");
  expect(exportButton().disabled).toBe(true);
  await act(async () => pending.reject(new Error("snapshot stopped")));
  expect(host.textContent).toContain("snapshot stopped");
});
it("does not apply a destination save after its dialog closes and reopens", async () => {
  const pending = deferred<void>();
  await render(createElement(DataRecoverySettings, { open: true }));
  mocks.setDestination.mockReturnValueOnce(pending.promise);
  await act(async () => {
    select().value = "drive";
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
  await render(createElement(DataRecoverySettings, { open: false }));
  await render(createElement(DataRecoverySettings, { open: true }));
  await act(async () => pending.resolve());
  expect(select().value).toBe("local");
  expect(button("connect-drive")).toBeUndefined();
});
it("retries setup loading without generating or replacing a key", async () => {
  mocks.setup.mockRejectedValueOnce(new Error("setup unavailable"));
  await render(createElement(DataRecoverySettings, { open: true }));
  expect(host.textContent).toContain("setup unavailable");
  expect(exportButton().disabled).toBe(true);
  await click("contactVisibility.retry");
  expect(host.textContent).toContain("aaaa-bbbb");
  expect(mocks.prepare).not.toHaveBeenCalled();
});
it("allows viewing, copying and hiding a confirmed key", async () => {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  mocks.setup.mockResolvedValue({
    recovery_key: "saved-private-key",
    confirmed: true,
    destination: "local",
  });
  await render(createElement(DataRecoverySettings, { open: true }));
  expect(host.textContent).not.toContain("saved-private-key");
  await click("recovery.viewKey");
  expect(host.textContent).toContain("saved-private-key");
  await click("recovery.copyKey");
  expect(writeText).toHaveBeenCalledWith("saved-private-key");
  expect(host.textContent).toContain("recovery.keyCopied");
  await click("recovery.hideKey");
  expect(host.textContent).not.toContain("saved-private-key");
  Reflect.deleteProperty(navigator, "clipboard");
});
it("signals the controlling history page when a completed backup is dismissed", async () => {
  const onOpenChange = vi.fn();
  mocks.setup.mockResolvedValue({
    recovery_key: "saved",
    confirmed: true,
    destination: "local",
  });
  mocks.save.mockResolvedValue("/tmp/current.mtbackup");
  mocks.create.mockResolvedValue({
    archive_bytes: 1,
    preview: { messages: 1 },
  });
  await render(
    createElement(DataRecoverySettings, { open: true, onOpenChange }),
  );
  await act(async () => exportButton().click());
  await click("common.done");
  expect(onOpenChange).toHaveBeenCalledWith(false);
});
it.each(["resolve", "reject"] as const)(
  "does not publish a Drive backup %s after its owner is replaced",
  async (outcome) => {
    const pending = deferred<unknown>();
    const onBackupCreated = vi.fn();
    mocks.driveCreate.mockReturnValueOnce(pending.promise);
    mocks.setup.mockResolvedValue({
      recovery_key: "saved",
      confirmed: true,
      destination: "drive",
    });
    await render(
      createElement(DataRecoverySettings, { open: true, onBackupCreated }),
    );
    await click("connect-drive");
    await act(async () => exportButton().click());
    mocks.state.generation++;
    await render(
      createElement(DataRecoverySettings, { open: true, onBackupCreated }),
    );
    await act(async () =>
      outcome === "resolve"
        ? pending.resolve({ archive_bytes: 1, preview: { messages: 1 } })
        : pending.reject(new Error("old upload failed")),
    );
    expect(onBackupCreated).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("old upload failed");
    expect(host.textContent).not.toContain("drive.complete");
  },
);

it("requires reconnection after explicitly disconnecting the backup destination", async () => {
  await openBackup();
  await chooseDrive();
  expect(exportButton().disabled).toBe(false);
  await click("disconnect-drive");
  expect(exportButton().disabled).toBe(true);
  expect(mocks.driveCreate).not.toHaveBeenCalled();
  await click("connect-drive");
  expect(exportButton().disabled).toBe(false);
});

it.each(["migration", "split_migration"] as const)(
  "includes local attachment contents only by explicit request (%s)",
  async (mode) => {
    mocks.save.mockResolvedValue("/tmp/move.mtbackup");
    mocks.create.mockResolvedValue({
      archive_bytes: 128,
      parts: mode === "split_migration" ? 3 : 1,
      preview: {
        migration: true,
        messages: 1,
        media_files: 1,
        missing_media: 1,
        missing_favorite_files: 1,
      },
    });
    await openBackup();
    const option = host.querySelector<HTMLInputElement>(
      'input[type="checkbox"]:not([data-testid])',
    )!;
    expect(option.checked).toBe(false);
    await act(async () => option.click());
    const split = host.querySelectorAll<HTMLInputElement>(
      'input[type="checkbox"]:not([data-testid])',
    )[1];
    expect(split.checked).toBe(false);
    if (mode === "split_migration") await act(async () => split.click());
    await act(async () => exportButton().click());
    expect(mocks.create).toHaveBeenCalledWith(
      "/tmp/move.mtbackup",
      undefined,
      mode,
    );
    expect(host.textContent).toContain("recovery.missingMedia");
    expect(host.textContent).toContain("recovery.missingFavoriteFiles");
    expect(host.textContent).toContain("recovery.portableCounts");
    expect(host.textContent?.includes("recovery.parts")).toBe(
      mode === "split_migration",
    );
  },
);

it("keeps split migration local when switching to Drive", async () => {
  mocks.driveCreate.mockResolvedValue({
    archive_bytes: 2048,
    preview: { messages: 4 },
  });
  await openBackup();
  const options = () =>
    host.querySelectorAll<HTMLInputElement>(
      'input[type="checkbox"]:not([data-testid])',
    );
  await act(async () => options()[0].click());
  await act(async () => options()[1].click());
  await chooseDrive();
  expect(host.textContent).not.toContain("recovery.migrationHint");
  await act(async () => exportButton().click());
  expect(mocks.driveCreate).toHaveBeenCalledWith(expect.any(String));
  expect(mocks.create).not.toHaveBeenCalled();
  expect(mocks.save).not.toHaveBeenCalled();
  expect(host.textContent).not.toContain("recovery.portableCounts");
});

it("clears idle media previews without changing either receive preference", async () => {
  await render(createElement(AttachmentReceiveSettings));
  const clear = Array.from(host.querySelectorAll("button")).find(
    (button) => button.textContent === "files.clearPreviews",
  )!;
  await act(async () => clear.click());
  expect(host.querySelector('[role="status"]')?.textContent).toBe(
    "files.previewsCleared",
  );
  expect(mocks.video).not.toHaveBeenCalled();
  expect(mocks.global).not.toHaveBeenCalled();
});
it("discards a late video preference save after navigating back to global settings", async () => {
  const pending = deferred<void>();
  mocks.video.mockReturnValueOnce(pending.promise);
  await render(createElement(AttachmentReceiveSettings));
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await render(createElement(AttachmentReceiveSettings, { account: "bob" }));
  await render(createElement(AttachmentReceiveSettings));
  await act(async () => pending.resolve());
  expect(
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.checked,
  ).toBe(true);
});

it("keeps file approval local to the selected group and restores inheritance", async () => {
  mocks.policy.mockResolvedValue({
    global_auto: true,
    group_auto: null,
    contact_auto: false,
  });
  await render(createElement(AttachmentReceiveSettings, { group: "group-a" }));
  expect(mocks.policy).toHaveBeenCalledWith(undefined, "group-a");
  expect(select().value).toBe("inherit");
  for (const [value, auto] of [
    ["ask", false],
    ["auto", true],
    ["inherit", null],
  ] as const) {
    await act(async () => {
      select().value = value;
      select().dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(mocks.group).toHaveBeenLastCalledWith("group-a", auto);
    expect(select().value).toBe(value);
  }
  expect(mocks.contact).not.toHaveBeenCalled();
  expect(mocks.global).not.toHaveBeenCalled();
});
it("keeps the file size limit separate and restores the acknowledged limit after failure", async () => {
  mocks.policy.mockResolvedValue({ global_auto: false, max_mib: 100 });
  await render(createElement(AttachmentReceiveSettings));
  const limit = host.querySelector<HTMLSelectElement>(
    '[data-testid="attachment-auto-limit"]',
  )!;
  expect(limit?.value).toBe("100");
  mocks.limit.mockRejectedValueOnce(new Error("failed"));
  await act(async () => {
    limit.value = "10";
    limit.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(limit.value).toBe("100");
  await act(async () => {
    limit.value = "all";
    limit.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.limit).toHaveBeenLastCalledWith(null);
  expect(limit.value).toBe("all");
  expect(mocks.global).not.toHaveBeenCalled();
});

it("opens the size menu with the keyboard and commits a pointer choice", async () => {
  const load = deferred<{ global_auto: boolean; max_mib: number }>();
  mocks.policy.mockReturnValue(load.promise);
  await render(createElement(AttachmentReceiveSettings));
  const limit = host.querySelector<HTMLSelectElement>(
    "#setting-attachment-limit",
  )!;
  expect(limit?.disabled).toBe(true);
  expect(limit.value).toBe("");
  await act(async () => load.resolve({ global_auto: false, max_mib: 50 }));
  await act(async () => {
    limit.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "ArrowUp",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  const rows = document.querySelectorAll<HTMLElement>('[role="menuitemradio"]');
  expect(rows).toHaveLength(5);
  expect(rows[1].getAttribute("aria-checked")).toBe("true");
  await act(async () => {
    rows[1].focus();
    rows[1].dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "ArrowDown",
        bubbles: true,
        cancelable: true,
      }),
    );
    await vi.waitFor(() => expect(document.activeElement).toBe(rows[2]));
  });
  expect(mocks.limit).not.toHaveBeenCalled();
  await act(async () => rows[2].click());
  expect(mocks.limit).toHaveBeenCalledWith(100);
  expect(limit.value).toBe("100");
});
