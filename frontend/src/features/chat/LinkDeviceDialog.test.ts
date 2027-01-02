// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { openUrl } from "@tauri-apps/plugin-opener";
import {
  chat,
  type DeviceSyncPolicy,
  type DeviceSyncStatus,
} from "@/lib/api/chat";
import { QRCodeSVG } from "./chatViews";
import { accountDocuments } from "@/lib/api/accountDocuments";
import { draftsApi } from "@/lib/api/drafts";
import i18n, { setLanguage } from "@/lib/i18n";
import { publishAppearanceBeforeLink } from "@/lib/linkedDevices/appearance";
import { publishContactsBeforeLink } from "@/lib/linkedDevices/contacts";
import { publishDraftsBeforeLink, useDrafts } from "@/store/drafts";
import { useAuth } from "@/store/auth";
import {
  notifySyncInvalidation,
  setPushStateSupport,
} from "@/lib/syncInvalidation";
import { useChat } from "@/store/chat";
import { PairingFeedbackProvider, LinkDeviceDialog } from "./LinkDeviceDialog";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn() }));

vi.mock("@/lib/api/accountDocuments", async (original) => ({
  ...(await original<typeof import("@/lib/api/accountDocuments")>()),
  accountDocuments: {
    ...(await original<typeof import("@/lib/api/accountDocuments")>())
      .accountDocuments,
    publishLegacyControls: vi.fn().mockResolvedValue(undefined),
  },
}));

vi.mock("@/lib/linkedDevices/appearance", () => ({
  publishAppearanceBeforeLink: vi.fn().mockResolvedValue(undefined),
}));

vi.mock("@/lib/linkedDevices/contacts", () => ({
  publishContactsBeforeLink: vi.fn().mockResolvedValue(undefined),
}));
vi.mock("@/store/drafts", async (original) => ({
  ...(await original<typeof import("@/store/drafts")>()),
  publishDraftsBeforeLink: vi
    .fn()
    .mockResolvedValue({ imported: 0, unmapped: 0 }),
}));

const policy = (history = false): DeviceSyncPolicy => ({
  history,
  attachments: false,
  profile: false,
  appearance: false,
  contacts: false,
});
const status = (device_id: string): DeviceSyncStatus => ({
  device_id,
  phase: "up_to_date",
  pending_attachments: 0,
  error: null,
});
function deferred<T>() {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((done, fail) => {
    resolve = done;
    reject = fail;
  });
  return { promise, resolve, reject };
}

let host: HTMLDivElement;
let root: Root;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  setLanguage("en");
  useDrafts.getState().reset();
  vi.mocked(accountDocuments.publishLegacyControls)
    .mockReset()
    .mockResolvedValue(undefined);
  vi.mocked(publishDraftsBeforeLink)
    .mockReset()
    .mockResolvedValue({ imported: 0, unmapped: 0 });
  useAuth.setState({
    user: { id: "owner-a" } as NonNullable<
      ReturnType<typeof useAuth.getState>["user"]
    >,
    generation: 1,
  });
  useChat.setState({
    myId: "this-device",
    myAccountId: "our-account",
    peers: [],
    ready: true,
    error: null,
  });
  vi.mocked(publishAppearanceBeforeLink)
    .mockReset()
    .mockResolvedValue(undefined);
  vi.mocked(publishContactsBeforeLink).mockReset().mockResolvedValue(undefined);
  vi.spyOn(chat, "getAccountLoginSyncStatus").mockResolvedValue({
    account_id: "our-account",
    available_revision: null,
    applied_revision: null,
    devices: [],
  });
  vi.spyOn(chat, "getDeviceDirectory").mockResolvedValue({
    names: {},
    info: {},
    revoked: [],
    phones: [],
  });
  vi.spyOn(chat, "getDeviceSyncPolicy").mockResolvedValue(policy());
  vi.spyOn(chat, "getDeviceSyncStatus").mockResolvedValue([
    status("new-device"),
  ]);
  vi.spyOn(chat, "setDeviceSyncCategory").mockResolvedValue(policy(true));
  vi.spyOn(chat, "startLinking").mockResolvedValue("new-code");
  vi.spyOn(chat, "stopLinking").mockResolvedValue(undefined);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  setPushStateSupport(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
const dialog = () =>
  document.querySelector<HTMLElement>('[data-testid="link-device-dialog"]');
function testPhoneInvitation(origin: string) {
  return (
    origin +
    "/mesh-talk/pwa/#link=" +
    "ab".repeat(16) +
    ("." + "cd".repeat(32)).repeat(3) +
    ".https://desktop.local:8877"
  );
}
const phoneInvitation = testPhoneInvitation("https://app.test");

async function render(phoneGrant?: string, key?: string) {
  await act(async () =>
    root.render(
      createElement(PairingFeedbackProvider, {
        children: createElement(LinkDeviceDialog, { phoneGrant, key }),
      }),
    ),
  );
}
async function open(pane: "web" | "computer" | "sync" = "computer") {
  const trigger = host.querySelector<HTMLButtonElement>(
    '[data-testid="sidebar-action-link"]',
  );
  expect(trigger).not.toBeNull();
  await act(async () => trigger!.click());
  expect(dialog()).not.toBeNull();
  if (pane !== "web")
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("#link-view-" + pane)!
        .click(),
    );
}
function historySwitch() {
  const button = dialog()?.querySelector<HTMLButtonElement>(
    '[role="switch"][aria-label="Message history"]',
  );
  expect(button).not.toBeNull();
  return button!;
}
async function replaceSession(
  owner: string,
  generation: number,
  pane: "computer" | "sync" = "computer",
) {
  await act(async () =>
    useAuth.setState({
      user: { id: owner } as NonNullable<
        ReturnType<typeof useAuth.getState>["user"]
      >,
      generation,
    }),
  );
  expect(dialog()).toBeNull();
  await open(pane);
}
async function chooseFullSync() {
  const sync = dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!;
  expect(sync.checked).toBe(false);
  await act(async () => sync.click());
}
async function showCode() {
  const button = dialog()?.querySelector<HTMLButtonElement>(
    '[data-testid="link-show-code"]',
  );
  expect(button).not.toBeNull();
  await act(async () => button!.click());
}

function pairingPeer(directly_reachable?: boolean) {
  useChat.setState({
    peers: [
      {
        user_id: "pairing-device",
        account_id: "other-account",
        name: "Duncan",
        addr: "127.0.0.1:47479",
        post_office: false,
        discovered_on_lan: false,
        directly_reachable,
      },
    ],
  });
}

function signOutToPair() {
  return dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=sign-out-to-pair]",
  )!;
}

it("offers an invitation for this login without a signed-in account replacement form", async () => {
  useAuth.setState({
    user: {
      id: "owner-a",
      username: "SourceLogin",
      display_name: "Shared Nickname",
    },
  });
  pairingPeer(true);
  const link = vi.spyOn(chat, "linkDevice");
  const logout = vi
    .spyOn(useAuth.getState(), "logout")
    .mockResolvedValue(undefined);
  await render();
  await open();
  const identity = dialog()!.querySelector(
    "[data-testid=link-source-identity]",
  )!;
  expect(identity.textContent).toContain("Login name: SourceLogin");
  expect(identity.textContent).toContain("Nickname: Shared Nickname");
  expect(identity.textContent).toContain("this-dev");
  expect(
    dialog()!.querySelector(
      "#link-device-code, #link-device-peer, #link-account-consent",
    ),
  ).toBeNull();
  expect(signOutToPair().closest("details")!.open).toBe(false);
  await showCode();
  expect(dialog()!.querySelector("[data-testid=sign-out-to-pair]")).toBeNull();
  expect(link).not.toHaveBeenCalled();
  expect(logout).not.toHaveBeenCalled();
  logout.mockRestore();
});

async function startDraft() {
  vi.spyOn(draftsApi, "load").mockResolvedValue({
    session: "chat-session",
    drafts: {},
  });
  const drafts = useDrafts.getState();
  await drafts.start("owner-a", 1, "our-account");
  drafts.edit("owner-a", 1, "chat", "outgoing");
  return drafts;
}

it("keeps the composer when an accepted send queues a newer draft write during sign-out", async () => {
  const drafts = await startDraft();
  const sent = deferred<boolean>();
  const first = deferred<void>();
  const clear = deferred<void>();
  const save = vi
    .spyOn(draftsApi, "save")
    .mockReturnValueOnce(first.promise)
    .mockReturnValueOnce(clear.promise)
    .mockResolvedValue(undefined);
  const logout = vi
    .spyOn(useAuth.getState(), "logout")
    .mockResolvedValue(undefined);
  const admission = drafts.admit(
    "owner-a",
    1,
    "chat",
    "outgoing",
    () => sent.promise,
  )!;
  await render();
  await open();
  await act(async () => signOutToPair().click());
  expect(save).toHaveBeenCalledOnce();
  await act(async () => {
    sent.resolve(true);
    await admission;
    first.resolve();
  });
  expect(save).toHaveBeenCalledTimes(2);
  expect(save.mock.calls[1][5]?.chat.text).toBe("");
  expect(useDrafts.getState().pending).toEqual({});
  expect(logout).not.toHaveBeenCalled();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.draftsChanged"));
  await act(async () => clear.reject(new Error("disk full")));
  expect(useDrafts.getState().error).toBe("save");
  expect(logout).not.toHaveBeenCalled();
  expect(signOutToPair().disabled).toBe(false);
  await act(async () => signOutToPair().click());
  expect(save).toHaveBeenCalledTimes(3);
  expect(logout).toHaveBeenCalledExactlyOnceWith("pair");
  logout.mockRestore();
});

it.each(["closed", "replaced", "failed", "saved"])(
  "signs out to pair only after drafts are saved in the active visit (%s)",
  async (outcome) => {
    const pending = deferred<void>();
    await startDraft();
    const flush = vi
      .spyOn(draftsApi, "save")
      .mockReturnValueOnce(pending.promise);
    const logout = vi
      .spyOn(useAuth.getState(), "logout")
      .mockResolvedValue(undefined);
    try {
      await render();
      await open();
      const action = signOutToPair();
      await act(async () => {
        action.click();
        action.click();
      });
      expect(flush).toHaveBeenCalledOnce();
      expect(action.disabled).toBe(true);
      expect(logout).not.toHaveBeenCalled();
      if (outcome === "closed") {
        await closePairing();
        await open();
      }
      if (outcome === "replaced") await replaceSession("owner-b", 2);
      await act(async () =>
        outcome === "failed"
          ? pending.reject(new Error("offline"))
          : pending.resolve(),
      );
      if (outcome === "saved")
        expect(logout).toHaveBeenCalledExactlyOnceWith("pair");
      else expect(logout).not.toHaveBeenCalled();
      if (outcome === "failed") {
        expect(dialog()!.textContent).toContain(i18n.t("drafts.saveFailed"));
        expect(action.disabled).toBe(false);
      }
      expect(chat.startLinking).not.toHaveBeenCalled();
    } finally {
      flush.mockRestore();
      logout.mockRestore();
    }
  },
);

it("canceled source verification does not publish data or enable synchronization", async () => {
  vi.mocked(chat.startLinking).mockRejectedValueOnce({
    kind: "authentication-canceled",
    message: "Verification canceled",
  });
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(chat.setDeviceSyncCategory).not.toHaveBeenCalled();
  expect(publishAppearanceBeforeLink).not.toHaveBeenCalled();
  expect(accountDocuments.publishLegacyControls).not.toHaveBeenCalled();
});

it.each(["stale read", "replaced launcher"])(
  "reloads the committed sync policy after full-sync issuance with a %s",
  async (race) => {
    const read = deferred<DeviceSyncPolicy>();
    const issuance = deferred<string>();
    const expanded = {
      history: true,
      attachments: true,
      profile: true,
      appearance: true,
      contacts: true,
    };
    vi.mocked(chat.getDeviceSyncPolicy).mockReturnValueOnce(read.promise);
    vi.mocked(chat.startLinking).mockReturnValueOnce(issuance.promise);
    await render();
    await open();
    await chooseFullSync();
    await showCode();
    expect(chat.startLinking).toHaveBeenCalledWith(
      true,
      expect.any(Function),
      expect.any(Function),
    );
    if (race === "replaced launcher") {
      await closePairing();
      await render(undefined, "second-launcher");
      await open("sync");
    }
    vi.mocked(chat.getDeviceSyncPolicy).mockResolvedValue(expanded);
    await act(async () => issuance.resolve("retired-code"));
    if (race === "stale read") {
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
          .click(),
      );
      await act(async () =>
        dialog()!.querySelector<HTMLButtonElement>("#link-view-sync")!.click(),
      );
    }
    await act(async () => read.resolve(policy()));
    expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(historySwitch().disabled).toBe(false);
    expect(
      dialog()!.querySelectorAll('[role="switch"][aria-checked="true"]'),
    ).toHaveLength(5);
    expect(chat.getDeviceSyncPolicy).toHaveBeenLastCalledWith("owner-a");
  },
);

it("authenticates source sync expansion before publishing snapshots", async () => {
  const pending = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(pending.promise);
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(chat.startLinking).toHaveBeenCalledWith(
    true,
    expect.any(Function),
    expect.any(Function),
  );
  expect(chat.setDeviceSyncCategory).not.toHaveBeenCalled();
  expect(publishAppearanceBeforeLink).not.toHaveBeenCalled();
  await act(async () => pending.resolve("new-code"));
  expect(publishAppearanceBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(
    dialog()
      ?.querySelector('[data-testid="pairing-code"]')
      ?.textContent?.replace(/ /g, ""),
  ).toBe("new-code");
  expect(dialog()!.querySelector("#link-sync-all")).toBeNull();
  const cancel = Array.from(dialog()!.querySelectorAll("button")).find(
    (b) => b.textContent === "Cancel pairing code",
  );
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
  await act(async () => cancel!.click());
  expect(dialog()!.querySelector('[data-testid="pairing-code"]')).toBeNull();
  expect(dialog()!.querySelector('[role="alert"]')?.textContent).toContain(
    "Could not cancel",
  );
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
      .click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledTimes(2);
  expect(dialog()!.querySelector('[data-testid="pairing-code"]')).toBeNull();
  expect(
    dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!.disabled,
  ).toBe(false);
  expect(document.activeElement).toBe(
    dialog()!.querySelector('[data-testid="link-show-code"]'),
  );
});

it("closes only the identity confirmation when Escape arrives during its initial focus", async () => {
  const rotate = vi.spyOn(chat, "rekeyAccount").mockResolvedValue("unused");
  await render();
  await open("sync");
  const review = dialog()!.querySelector<HTMLButtonElement>(
    '[data-testid="review-rekey"]',
  )!;
  review.focus();
  let escaped = false;
  const onFocus = (event: FocusEvent) => {
    if (
      !(event.target instanceof HTMLElement) ||
      event.target.id !== "cancel-rekey" ||
      escaped
    )
      return;
    escaped = true;
    event.target.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  };
  document.addEventListener("focusin", onFocus);
  try {
    await act(async () => review.click());
  } finally {
    document.removeEventListener("focusin", onFocus);
  }
  expect(escaped).toBe(true);
  expect(rotate).not.toHaveBeenCalled();
  expect(dialog()).not.toBeNull();
  expect(document.getElementById("cancel-rekey")).toBeNull();
  await vi.waitFor(() => expect(document.activeElement).toBe(review));
});

it("requires an explicit decision before changing account identity", async () => {
  const rotate = vi
    .spyOn(chat, "rekeyAccount")
    .mockResolvedValue("replacement");
  await render();
  await open("sync");
  const review = dialog()!.querySelector<HTMLButtonElement>(
    '[data-testid="review-rekey"]',
  )!;
  review.focus();
  await act(async () => review.click());
  expect(document.activeElement?.id).toBe("cancel-rekey");
  await act(async () => document.getElementById("cancel-rekey")!.click());
  expect(rotate).not.toHaveBeenCalled();
  await vi.waitFor(() => expect(document.activeElement).toBe(review));
  await act(async () => review.click());
  await act(async () =>
    document
      .querySelector<HTMLButtonElement>('[data-testid="confirm-rekey"]')!
      .click(),
  );
  expect(rotate).toHaveBeenCalledOnce();
});

it.each(["done", "failed", "signed out"] as const)(
  "keeps late identity rotation feedback in its initiating login (%s)",
  async (outcome) => {
    const rotation = deferred<string>();
    vi.spyOn(chat, "rekeyAccount").mockReturnValueOnce(rotation.promise);
    await render();
    await open("sync");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=review-rekey]")!
        .click(),
    );
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("[data-testid=confirm-rekey]")!
        .click(),
    );
    expect(chat.rekeyAccount).toHaveBeenCalledOnce();
    await closePairing();
    await render(undefined, "new-launcher");
    await open("web");
    if (outcome === "signed out")
      await act(async () => useAuth.setState({ generation: 2 }));
    await act(async () => {
      if (outcome === "failed")
        rotation.reject(new Error("private command error"));
      else rotation.resolve("private-new-id");
    });
    const result = document.querySelector("[data-testid=rotation-notice]");
    if (outcome === "signed out") expect(result).toBeNull();
    else {
      expect(result?.getAttribute("role")).toBe(
        outcome === "failed" ? "alert" : "status",
      );
      expect(result?.textContent).not.toContain("private");
      expect(dialog()!.querySelector("[data-testid=link-phone]")).toBeTruthy();
      await act(async () => useAuth.setState({ generation: 2 }));
      expect(
        document.querySelector("[data-testid=rotation-notice]"),
      ).toBeNull();
    }
  },
);

it.each(["cancel", "expire"])(
  "does not reuse the sync opt-in after %s",
  async (action) => {
    await render();
    await open();
    vi.useFakeTimers();
    await chooseFullSync();
    await showCode();
    if (action === "expire")
      await act(async () => vi.advanceTimersByTimeAsync(120001));
    else
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
          .click(),
      );
    expect(
      dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!.checked,
    ).toBe(false);
    await showCode();
    expect(chat.startLinking).toHaveBeenNthCalledWith(
      1,
      true,
      expect.any(Function),
      expect.any(Function),
    );
    expect(chat.startLinking).toHaveBeenNthCalledWith(
      2,
      false,
      expect.any(Function),
      expect.any(Function),
    );
  },
);

it("hides the desktop pairing code at its original deadline, including snapshot time", async () => {
  await render();
  await open();
  vi.useFakeTimers();
  try {
    const pending = deferred<void>();
    vi.mocked(publishContactsBeforeLink).mockReturnValueOnce(pending.promise);
    await chooseFullSync();
    await showCode();
    await act(async () => vi.advanceTimersByTimeAsync(60000));
    await act(async () => pending.resolve());
    expect(
      dialog()?.querySelector('[data-testid="pairing-code"]'),
    ).toBeTruthy();
    Array.from(dialog()!.querySelectorAll("button"))
      .find((b) => b.textContent === "Cancel pairing code")!
      .focus();
    await act(async () => vi.advanceTimersByTimeAsync(60000));
    expect(document.activeElement).toBe(
      dialog()!.querySelector('[data-testid="link-show-code"]'),
    );
    expect(dialog()?.querySelector('[data-testid="pairing-code"]')).toBeNull();
    expect(
      dialog()?.querySelector('[data-testid="link-show-code"]'),
    ).toBeTruthy();
  } finally {
    vi.useRealTimers();
  }
});
it("conceals the authenticated source code until all snapshots are ready", async () => {
  const pending = deferred<void>();
  vi.mocked(publishContactsBeforeLink).mockReturnValue(pending.promise);
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(chat.startLinking).toHaveBeenCalledWith(
    true,
    expect.any(Function),
    expect.any(Function),
  );
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  await act(async () => pending.resolve());
  expect(publishAppearanceBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(publishContactsBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(publishDraftsBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(vi.mocked(chat.startLinking).mock.invocationCallOrder[0]).toBeLessThan(
    vi.mocked(publishAppearanceBeforeLink).mock.invocationCallOrder[0],
  );
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]'),
  ).not.toBeNull();
});

it("requires saved choices before issuing a computer code and prepares the recovered categories", async () => {
  const first = deferred<DeviceSyncPolicy>();
  vi.mocked(chat.getDeviceSyncPolicy)
    .mockReturnValueOnce(first.promise)
    .mockResolvedValueOnce({
      ...policy(true),
      appearance: true,
      contacts: true,
    });
  await render();
  await open();
  const action = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-show-code]")!;
  expect(action().disabled).toBe(true);
  await showCode();
  await act(async () => first.reject(Error("choices offline")));
  await showCode();
  expect(chat.startLinking).not.toHaveBeenCalled();
  const retry = dialog()!.querySelector<HTMLButtonElement>(
    "[data-retry-policy]",
  )!;
  expect(retry).not.toBeNull();
  await act(async () => retry.click());
  expect(action().disabled).toBe(false);
  await showCode();
  expect(chat.startLinking).toHaveBeenCalledWith(
    false,
    expect.any(Function),
    expect.any(Function),
  );
  expect(publishAppearanceBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(publishContactsBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(publishDraftsBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).not.toBeNull();
});

it("prepares historical account controls before drafts or a source code", async () => {
  const pending = deferred<void>();
  vi.mocked(accountDocuments.publishLegacyControls).mockReturnValueOnce(
    pending.promise,
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(accountDocuments.publishLegacyControls).toHaveBeenCalledWith(
    "owner-a",
    "our-account",
  );
  expect(publishDraftsBeforeLink).not.toHaveBeenCalled();
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  expect(vi.mocked(chat.startLinking).mock.invocationCallOrder[0]).toBeLessThan(
    vi.mocked(accountDocuments.publishLegacyControls).mock
      .invocationCallOrder[0],
  );
  await act(async () => pending.resolve());
  expect(publishDraftsBeforeLink).toHaveBeenCalledWith("owner-a");
  expect(chat.startLinking).toHaveBeenCalledOnce();
});

it("blocks a source code when historical account controls cannot be prepared", async () => {
  vi.mocked(accountDocuments.publishLegacyControls).mockRejectedValueOnce(
    new Error("Could not prepare historical controls"),
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  expect(publishDraftsBeforeLink).not.toHaveBeenCalled();
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()!.textContent).toContain(
    "Could not prepare historical controls",
  );
});

it("does not import historical controls when source History sharing is off", async () => {
  await render();
  await open();
  await chooseFullSync();
  await act(async () =>
    dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!.click(),
  );
  await showCode();
  expect(accountDocuments.publishLegacyControls).not.toHaveBeenCalled();
  expect(publishDraftsBeforeLink).not.toHaveBeenCalled();
  expect(chat.startLinking).toHaveBeenCalledOnce();
});

it.each(["session", "account"])(
  "does not publish a source code after its %s changes during control preparation",
  async (scope) => {
    const pending = deferred<void>();
    vi.mocked(accountDocuments.publishLegacyControls).mockReturnValueOnce(
      pending.promise,
    );
    await render();
    await open();
    await chooseFullSync();
    await showCode();
    if (scope === "session") await replaceSession("owner-b", 2);
    else
      await act(async () =>
        useChat.setState({ myAccountId: "replacement-account" }),
      );
    await act(async () => pending.resolve());
    expect(publishDraftsBeforeLink).not.toHaveBeenCalled();
    expect(
      dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
    ).toBeNull();
  },
);

it.each(["myAccountId", "myId"] as const)(
  "requires %s even without history and for phone access",
  async (field) => {
    useChat.setState({ [field]: "" });
    const phone = vi.spyOn(chat, "startPhoneLinking");
    await render();
    await open();
    expect(dialog()!.textContent).toContain(
      i18n.t("contactVisibility.initializing"),
    );
    await showCode();
    expect(chat.startLinking).not.toHaveBeenCalled();
    await act(async () =>
      dialog()!.querySelector<HTMLButtonElement>("#link-view-web")!.click(),
    );
    const action = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-phone]",
    )!;
    expect(action.disabled).toBe(true);
    await act(async () => action.click());
    expect(phone).not.toHaveBeenCalled();
  },
);

it.each(["pending", "visible"])(
  "retires a %s code if only the source device ID changes",
  async (stage) => {
    const request = deferred<string>();
    vi.mocked(chat.startLinking).mockReturnValueOnce(request.promise);
    await render();
    await open();
    await showCode();
    if (stage === "visible") {
      await act(async () => request.resolve("a".repeat(32)));
      expect(
        dialog()!.querySelector("[data-testid=pairing-code]"),
      ).not.toBeNull();
    }
    await act(async () => useChat.setState({ myId: "different-device" }));
    if (stage === "pending")
      await act(async () => request.resolve("a".repeat(32)));
    expect(dialog()).toBeNull();
    await open();
    expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
    expect(
      dialog()!.querySelector<HTMLButtonElement>(
        "[data-testid=link-show-code]",
      )!.disabled,
    ).toBe(true);
    expect(chat.stopLinking).not.toHaveBeenCalled();
  },
);

it("does not show a pairing code when source preference preparation fails", async () => {
  vi.mocked(publishContactsBeforeLink).mockRejectedValue(
    new Error("Could not save contacts"),
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()!.textContent).toContain("Could not save contacts");
});

it.each(["cancel", "expiry"])(
  "retires unmatched draft feedback with the invitation on %s",
  async (action) => {
    vi.useFakeTimers();
    vi.mocked(publishDraftsBeforeLink).mockResolvedValueOnce({
      imported: 1,
      unmapped: 2,
    });
    await render();
    await open();
    await chooseFullSync();
    await showCode();
    const warning = i18n.t("linkDevice.draftsUnmapped", { count: 2 });
    expect(dialog()!.textContent).toContain(warning);
    if (action === "expiry")
      await act(async () => vi.advanceTimersByTimeAsync(120001));
    else
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
          .click(),
      );
    expect(dialog()!.textContent).not.toContain(warning);
  },
);

it("never reselects full sync just because the dialog was reopened", async () => {
  await render();
  await open();
  await chooseFullSync();
  await closePairing();
  await open();
  expect(
    dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!.checked,
  ).toBe(false);
  await showCode();
  expect(chat.startLinking).toHaveBeenCalledWith(
    false,
    expect.any(Function),
    expect.any(Function),
  );
  expect(publishContactsBeforeLink).not.toHaveBeenCalled();
  expect(publishAppearanceBeforeLink).not.toHaveBeenCalled();
});

it("retains explicit category choices when sync all is turned off", async () => {
  await render();
  await open();
  await chooseFullSync();
  await act(async () =>
    dialog()!.querySelector<HTMLInputElement>("#link-sync-all")!.click(),
  );
  await showCode();
  expect(chat.setDeviceSyncCategory).not.toHaveBeenCalled();
  expect(chat.startLinking).toHaveBeenCalled();
});

it.each([
  { name: "owner changes", owner: "owner-b", generation: 1 },
  {
    name: "the same owner starts a new generation",
    owner: "owner-a",
    generation: 2,
  },
])(
  "retires pending policy and status reads when $name",
  async ({ owner, generation }) => {
    const oldPolicy = deferred<DeviceSyncPolicy>();
    const oldStatus = deferred<DeviceSyncStatus[]>();
    vi.mocked(chat.getDeviceSyncPolicy).mockReturnValueOnce(oldPolicy.promise);
    vi.mocked(chat.getDeviceSyncStatus).mockReturnValueOnce(oldStatus.promise);
    await render();
    await open("sync");
    expect(historySwitch().disabled).toBe(true);
    expect(chat.getDeviceSyncPolicy).toHaveBeenLastCalledWith("owner-a");
    expect(chat.getDeviceSyncStatus).toHaveBeenLastCalledWith("owner-a");

    await replaceSession(owner, generation, "sync");
    expect(historySwitch().getAttribute("aria-checked")).toBe("false");
    expect(chat.getDeviceSyncPolicy).toHaveBeenLastCalledWith(owner);
    expect(chat.getDeviceSyncStatus).toHaveBeenLastCalledWith(owner);
    await act(async () => {
      oldPolicy.resolve(policy(true));
      oldStatus.resolve([status("old-device")]);
    });
    expect(historySwitch().getAttribute("aria-checked")).toBe("false");
    expect(dialog()?.textContent).toContain("new-devi");
    expect(dialog()?.textContent).not.toContain("old-devi");
  },
);

it.each(["resolve", "reject"] as const)(
  "retires a pending category save after remount when it later %ss",
  async (outcome) => {
    const oldSave = deferred<DeviceSyncPolicy>();
    vi.mocked(chat.setDeviceSyncCategory).mockReturnValueOnce(oldSave.promise);
    await render();
    await open();
    await act(async () => historySwitch().click());
    expect(chat.setDeviceSyncCategory).toHaveBeenCalledWith(
      "history",
      true,
      "owner-a",
    );
    expect(historySwitch().disabled).toBe(true);

    await replaceSession("owner-b", 2);
    expect(historySwitch().disabled).toBe(false);
    await act(async () => {
      if (outcome === "resolve") oldSave.resolve(policy(true));
      else oldSave.reject(new Error("old owner save failed"));
    });
    expect(historySwitch().getAttribute("aria-checked")).toBe("false");
    expect(dialog()?.textContent).not.toContain("old owner save failed");
    await act(async () => historySwitch().click());
    expect(chat.setDeviceSyncCategory).toHaveBeenLastCalledWith(
      "history",
      true,
      "owner-b",
    );
    expect(historySwitch().getAttribute("aria-checked")).toBe("true");
  },
);

it("ignores an old pairing-code failure after a new owner displays its own code", async () => {
  const oldCode = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(oldCode.promise);
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(publishAppearanceBeforeLink).not.toHaveBeenCalled();
  await replaceSession("owner-b", 2);
  await chooseFullSync();
  await showCode();
  expect(publishAppearanceBeforeLink).toHaveBeenLastCalledWith("owner-b");
  const newCode = dialog()?.querySelector(
    '[data-testid="pairing-code"]',
  )?.textContent;
  expect(newCode?.replace(/ /g, "")).toBe("new-code");
  await act(async () => oldCode.reject(new Error("old pairing failed")));
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]')?.textContent,
  ).toBe(newCode);
  expect(dialog()?.textContent).not.toContain("old pairing failed");
});

it("does not display a prepared pairing code after its owner retires", async () => {
  const oldAppearance = deferred<void>();
  vi.mocked(publishAppearanceBeforeLink).mockReturnValueOnce(
    oldAppearance.promise,
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  await replaceSession("owner-b", 2);
  await act(async () => oldAppearance.resolve());
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
  expect(
    dialog()?.querySelector('[data-testid="pairing-code"]') ?? null,
  ).toBeNull();
});

it.each([
  { name: "another owner", owner: "owner-b", generation: 1 },
  { name: "a newer generation", owner: "owner-a", generation: 2 },
])(
  "does not stop replacement pairing when an old code arrives for $name",
  async ({ owner, generation }) => {
    const oldCode = deferred<string>();
    vi.mocked(chat.startLinking).mockReturnValueOnce(oldCode.promise);
    await render();
    await open();
    await showCode();
    await replaceSession(owner, generation);
    await showCode();
    const currentCode = dialog()?.querySelector(
      '[data-testid="pairing-code"]',
    )?.textContent;
    expect(currentCode?.replace(/ /g, "")).toBe("new-code");
    await act(async () => oldCode.resolve("old-code"));
    expect(chat.stopLinking).not.toHaveBeenCalled();
    expect(
      dialog()?.querySelector('[data-testid="pairing-code"]')?.textContent,
    ).toBe(currentCode);
  },
);

it("distinguishes a pending account login from message history already being up to date", async () => {
  vi.spyOn(chat, "getAccountLoginSyncStatus").mockResolvedValue({
    account_id: "our-account",
    available_revision: 7,
    applied_revision: 6,
    devices: [
      {
        device_id: "new-device",
        phase: "retry_scheduled",
        revision: 6,
        failure: "timeout",
        attempts: 2,
        retry_delay_ms: 5000,
      },
    ],
  });
  await render();
  await open("sync");
  const login = dialog()!.querySelector(
    '[data-testid="account-login-sync-status"]',
  )!;
  expect(login.textContent).toContain("Applying the shared account login");
  expect(login.textContent).toContain("Keep both apps open");
  expect(login.textContent).not.toContain(
    "This device uses the shared login name and password",
  );
  expect(dialog()!.textContent).toContain("Up to date");
});

it("does not claim up to date while account documents are still catching up", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      ...status("new-device"),
      document_phase: "catching_up",
      document_error: null,
      document_requires_upgrade: false,
    },
  ]);
  await render();
  await open("sync");
  const device = dialog()!.querySelector('[data-sync-device="new-device"]');
  expect(device?.textContent).toContain("Catching up");
  expect(device?.textContent).not.toContain("Up to date");
});

it("keeps account document progress visible while file bytes are waiting", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      ...status("new-device"),
      phase: "waiting_for_files",
      pending_attachments: 9,
      document_phase: "catching_up",
    },
  ]);
  await render();
  await open("sync");
  const device = dialog()!.querySelector('[data-sync-device="new-device"]');
  expect(device?.textContent).toContain("Catching up");
  expect(device?.textContent).toContain("9 attachments pending");
  expect(device?.textContent).not.toContain("Up to date");
});

it("explains waiting file bytes without claiming messages or settings are blocked", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      ...status("new-device"),
      phase: "waiting_for_files",
      pending_attachments: 9,
      document_phase: "up_to_date",
    },
  ]);
  await render();
  await open("sync");
  const device = dialog()!.querySelector('[data-sync-device="new-device"]');
  expect(device?.textContent).toContain("Waiting for files");
  expect(device?.textContent).toContain("Messages and settings can still sync");
  expect(device?.textContent).toContain("9 attachments pending");
  expect(device?.textContent).not.toContain("Up to date");
  expect(device?.textContent).not.toContain("Sync error");
});

it.each<[Partial<DeviceSyncStatus>, string, string]>([
  [
    { document_phase: "error", document_error: "internal transfer failure" },
    "Sync error",
    "documentsError",
  ],
  [
    { document_phase: "up_to_date", document_requires_upgrade: true },
    "Sync error",
    "documentsUpgrade",
  ],
  [
    { document_phase: "disabled", document_error: "source_sync_off" },
    "Sync off",
    "documentsDisabled",
  ],
])(
  "prioritizes document readiness over waiting files for %j",
  async (change, caption, hint) => {
    vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
      {
        ...status("new-device"),
        phase: "waiting_for_files",
        pending_attachments: 9,
        ...change,
      },
    ]);
    await render();
    await open("sync");
    const device = dialog()!.querySelector('[data-sync-device="new-device"]');
    expect(device?.textContent).toContain(caption);
    expect(device?.textContent).toContain(i18n.t(`linkDevice.${hint}`));
    expect(device?.textContent).toContain("9 attachments pending");
    expect(device?.textContent).not.toContain("Waiting for files");
    expect(device?.textContent).not.toContain("Up to date");
  },
);

it("keeps waiting files readable when older status responses omit document fields", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      ...status("new-device"),
      phase: "waiting_for_files",
      pending_attachments: 9,
    },
  ]);
  await render();
  await open("sync");
  expect(dialog()!.textContent).toContain("Waiting for files");
  expect(dialog()!.textContent).toContain(
    "Messages and settings can still sync",
  );
  expect(dialog()!.textContent).not.toContain("Up to date");
});

it.each<[Partial<DeviceSyncStatus>, string, string]>([
  [
    {
      document_phase: "error",
      document_error: "internal document checksum failure",
    },
    "Sync error",
    "documentsError",
  ],
  [
    {
      document_phase: "error",
      document_error: "UNTRUSTED_DOCUMENT_ERROR_63",
      document_requires_upgrade: true,
    },
    "Sync error",
    "documentsUpgrade",
  ],
  [
    { document_phase: "disabled", document_error: "source_sync_off" },
    "Sync off",
    "documentsDisabled",
  ],
])(
  "shows document readiness and a localized explanation for %j",
  async (change, caption, hint) => {
    vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
      { ...status("new-device"), ...change },
    ]);
    await render();
    await open("sync");
    const device = dialog()!.querySelector('[data-sync-device="new-device"]');
    expect(device?.textContent).toContain(caption);
    expect(device?.textContent).toContain(i18n.t(`linkDevice.${hint}`));
    expect(device?.textContent).not.toContain(change.document_error);
  },
);

it("retains ordinary offline status while documents have not settled", async () => {
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    {
      ...status("new-device"),
      phase: "offline",
      document_phase: "catching_up",
    },
  ]);
  await render();
  await open("sync");
  const device = dialog()!.querySelector('[data-sync-device="new-device"]');
  expect(device?.closest("[data-idle-sync]")?.textContent).toContain(
    "No sync connection",
  );
  expect(device?.textContent).not.toContain("Catching up");
});

it("shows applied shared sign-in only when its available and applied revisions match", async () => {
  vi.spyOn(chat, "getAccountLoginSyncStatus").mockResolvedValue({
    account_id: "our-account",
    available_revision: 7,
    applied_revision: 7,
    devices: [],
  });
  await render();
  await open("sync");
  expect(
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')
      ?.textContent,
  ).toContain("This device uses the shared login name and password");
});

it("requires an upgrade for an unsupported login source without claiming history proves sign-in completion", async () => {
  vi.spyOn(chat, "getAccountLoginSyncStatus").mockResolvedValue({
    account_id: "our-account",
    available_revision: null,
    applied_revision: null,
    devices: [
      {
        device_id: "new-device",
        phase: "unsupported",
        revision: 0,
        failure: "unsupported_protocol",
        attempts: 1,
        retry_delay_ms: 60000,
      },
    ],
  });
  await render();
  await open("sync");
  expect(
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')
      ?.textContent,
  ).toContain("Update Mesh-Talk on both devices");
});

it("discards an old account-login status response after the authenticated session changes", async () => {
  const previous =
    deferred<Awaited<ReturnType<typeof chat.getAccountLoginSyncStatus>>>();
  vi.mocked(chat.getAccountLoginSyncStatus)
    .mockReturnValueOnce(previous.promise)
    .mockResolvedValue({
      account_id: "our-account",
      available_revision: 9,
      applied_revision: 9,
      devices: [],
    });
  await render();
  await open("sync");
  await replaceSession("owner-b", 2, "sync");
  expect(
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')
      ?.textContent,
  ).toContain("This device uses the shared login name and password");
  await act(async () =>
    previous.resolve({
      account_id: "our-account",
      available_revision: 7,
      applied_revision: null,
      devices: [],
    }),
  );
  expect(
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')
      ?.textContent,
  ).toContain("This device uses the shared login name and password");
});

it("keeps unavailable login progress actionable when an older host returns no status record", async () => {
  vi.mocked(chat.getAccountLoginSyncStatus).mockResolvedValue(null as never);
  await render();
  await open("sync");
  expect(
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')
      ?.textContent,
  ).toContain("Couldn’t check account sign-in");
});

it("refreshes device sync on its owner signal and retains the visible fallback", async () => {
  vi.useFakeTimers();
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  setPushStateSupport("owner-a");
  await render();
  await open("sync");
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(1);
  await act(async () => {
    notifySyncInvalidation({
      owner: "owner-b",
      kind: "state",
      scope: "sync_status",
    });
    notifySyncInvalidation({
      owner: "owner-a",
      kind: "state",
      scope: "read_receipts",
    });
    notifySyncInvalidation({
      owner: "owner-a",
      kind: "state",
      scope: "documents",
    });
  });
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(1);
  await act(async () => {
    notifySyncInvalidation({
      owner: "owner-a",
      kind: "state",
      scope: "sync_status",
    });
    notifySyncInvalidation({
      owner: "owner-a",
      kind: "state",
      scope: "sync_status",
    });
  });
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(3);
  expect(chat.getAccountLoginSyncStatus).toHaveBeenCalledTimes(1);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  await act(async () =>
    notifySyncInvalidation({ owner: "owner-a", kind: "account_profile" }),
  );
  expect(chat.getAccountLoginSyncStatus).toHaveBeenCalledTimes(2);
  await act(async () => vi.advanceTimersByTimeAsync(3000));
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(4);
  expect(chat.getAccountLoginSyncStatus).toHaveBeenCalledTimes(2);
  await act(async () => vi.advanceTimersByTimeAsync(2000));
  expect(chat.getAccountLoginSyncStatus).toHaveBeenCalledTimes(3);
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(4);
  // The one document change also refreshes the device directory.
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(2);
});

it("does not issue a phone invitation after changing sessions during QR loading", async () => {
  const issue = vi.spyOn(chat, "startPhoneLinking").mockResolvedValue("unused");
  const pending = deferred<void>();
  vi.spyOn(QRCodeSVG, "warm").mockReturnValueOnce(pending.promise);
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!
      .click(),
  );
  expect(issue).not.toHaveBeenCalled();
  await replaceSession("owner-b", 2);
  await act(async () => pending.resolve());
  expect(issue).not.toHaveBeenCalled();
});

it.each(["authentication-canceled", "offline"])(
  "shows QR progress without motion, then restores the action after %s",
  async (kind) => {
    await QRCodeSVG.warm();
    const pending = deferred<string>();
    vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(pending.promise);
    await render();
    await open("web");
    const action = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-phone]",
    )!;
    action.focus();
    await act(async () => action.click());
    // WebKit and Chromium can drop focus as soon as a button is disabled.
    action.blur();
    expect(action.textContent).toBe(i18n.t("linkDevice.creatingQr"));
    expect(action.disabled).toBe(true);
    await act(async () =>
      pending.reject({ kind, message: "Unable to create QR" }),
    );
    expect(action.textContent).toBe(i18n.t("linkDevice.phone"));
    expect(action.disabled).toBe(false);
    expect(document.activeElement).toBe(action);
    expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  },
);

it("keeps Dismiss focused after a delayed cancellation error", async () => {
  await QRCodeSVG.warm();
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
  const stop = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  const dismiss = dialog()!.querySelector<HTMLButtonElement>(
    "[data-dismiss-pending]",
  )!;
  dismiss.focus();
  await act(async () => stop.reject(new Error("offline")));
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.cancelFailed"));
  expect(document.activeElement).toBe(dismiss);
});

it.each(["issuance", "preparation"])(
  "restores keyboard retry after computer %s failure",
  async (stage) => {
    const failure = deferred<string>();
    if (stage === "issuance")
      vi.mocked(chat.startLinking).mockReturnValueOnce(failure.promise);
    else
      vi.mocked(publishDraftsBeforeLink).mockImplementationOnce(async () => {
        await failure.promise;
        return { imported: 0, unmapped: 0 };
      });
    await render();
    await open();
    if (stage === "preparation") await chooseFullSync();
    const action = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-show-code]",
    )!;
    action.focus();
    await showCode();
    action.blur();
    await act(async () => failure.reject(new Error("not available")));
    expect(dialog()!.textContent).toContain("not available");
    expect(document.activeElement).toBe(action);
  },
);

it("keeps phone linking retryable without issuing a code when QR loading fails", async () => {
  const issue = vi.spyOn(chat, "startPhoneLinking").mockResolvedValue("unused");
  vi.spyOn(QRCodeSVG, "warm").mockResolvedValueOnce(undefined);
  vi.spyOn(QRCodeSVG, "loaded").mockReturnValueOnce(false);
  await render();
  await open("web");
  const button = dialog()!.querySelector<HTMLButtonElement>(
    '[data-testid="link-phone"]',
  )!;
  await act(async () => button.click());
  expect(issue).not.toHaveBeenCalled();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.qrLoadFailed"));
  expect(dialog()!.textContent).not.toContain(i18n.t("common.loadFailed"));
  expect(button.disabled).toBe(false);
});

it("routes managed gateway troubleshooting to its launcher without assuming the desktop port", async () => {
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    enabled: true,
    running: false,
    restartRequired: false,
    managed: true,
    host: "desk.local:9443",
    origin: "https://example.test",
  });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const status = dialog()!.querySelector("[data-gateway-status]")!;
  expect(status.id).toBe("link-gateway-status");
  expect(
    dialog()!
      .querySelector("[data-testid=link-phone]")!
      .getAttribute("aria-describedby"),
  ).toContain(status.id);
  expect(status.textContent).not.toContain("8877");
  expect(status.textContent).toContain(
    i18n.t("linkDevice.gatewayManagedStopped"),
  );
  await act(async () => {
    panel.open = false;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(status.textContent).toContain(
    `${i18n.t("linkDevice.gateway")} → ${i18n.t("contactVisibility.retry")}`,
  );
});

it("issues only a phone certificate invitation and cancels it on back", async () => {
  const issue = vi
    .spyOn(chat, "startPhoneLinking")
    .mockResolvedValue(
      phoneInvitation +
        "&tls=1.u.1.2." +
        "abcd".repeat(16) +
        "&ca=" +
        "cdef".repeat(16) +
        ".privateDER".padEnd(501, "x"),
    );
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!
      .click(),
  );
  await act(async () => vi.dynamicImportSettled());
  expect(issue).toHaveBeenCalledOnce();
  expect(chat.startLinking).not.toHaveBeenCalled();
  expect(dialog()!.querySelector('svg[data-testid="phone-qr"]')).not.toBeNull();
  expect(document.activeElement).toBe(dialog()!.querySelector("h2"));
  expect(dialog()!.textContent).toContain("ABCD ABCD");
  expect(dialog()!.textContent).toContain("CDEFCDEF");
  expect(dialog()!.textContent).not.toContain("privateDER");
  expect(dialog()!.textContent).not.toContain("#link=");
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()!.querySelector('[data-testid="phone-qr"]')).toBeNull();
});

it("counts down the later host expiry on delayed issuance and failed cancellation", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  const pending = deferred<string>();
  vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(pending.promise);
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () => vi.advanceTimersByTimeAsync(55000));
  await act(async () => pending.resolve(phoneInvitation));
  const timer = () => dialog()!.querySelector('[role="timer"]')?.textContent;
  expect(timer()).toBe("1:05");
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  expect(timer()).toBe("2:00");
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.latestExpiry"));
  await act(async () => vi.advanceTimersByTimeAsync(64000));
  expect(timer()).toBe("0:56");
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  expect(timer()).toBe("0:55");
  expect(dialog()!.querySelector("[data-testid=link-phone]")).toBeNull();
  expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find(
        (button) => button.textContent === i18n.t("contactVisibility.retry"),
      )!
      .click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledTimes(2);
  expect(
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .disabled,
  ).toBe(false);
});

it.each([55000, 120001])(
  "counts %i ms of native issuance against the phone deadline",
  async (elapsed) => {
    await QRCodeSVG.warm();
    vi.useFakeTimers();
    const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
    const pending = deferred<string>();
    vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(pending.promise);
    await render();
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    await act(async () => vi.advanceTimersByTimeAsync(elapsed));
    await act(async () => pending.resolve(phoneInvitation));
    const qr = () => dialog()!.querySelector('[data-testid="phone-qr"]');
    if (elapsed < 120000) {
      expect(qr()).toBeTruthy();
      expect(dialog()!.querySelector('[role="timer"]')?.textContent).toBe(
        "1:05",
      );
      expect(dialog()!.textContent).toContain("app.test");
      hidden.mockReturnValue(true);
      document.dispatchEvent(new Event("visibilitychange"));
      await act(async () => vi.advanceTimersByTimeAsync(55000));
      hidden.mockReturnValue(false);
      document.dispatchEvent(new Event("visibilitychange"));
      expect(dialog()!.querySelector('[role="timer"]')?.textContent).toBe(
        "0:10",
      );
      await act(async () => vi.advanceTimersByTimeAsync(10000));
    }
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(
      dialog()!.querySelector('[data-testid="link-phone"]'),
    );
    expect(qr()).toBeNull();
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.phoneExpired"));
  },
);

it.each(["web", "computer"] as const)(
  "distinguishes failed cleanup from a pending stop after late %s issuance",
  async (pane) => {
    await QRCodeSVG.warm();
    vi.useFakeTimers();
    const issue = deferred<string>();
    const stop = deferred<void>();
    const phone = pane === "web";
    if (phone)
      vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issue.promise);
    else vi.mocked(chat.startLinking).mockReturnValueOnce(issue.promise);
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open(pane);
    const trigger = () =>
      dialog()!.querySelector<HTMLButtonElement>(
        phone ? "[data-testid=link-phone]" : "[data-testid=link-show-code]",
      )!;
    await act(async () => trigger().click());
    await act(async () => vi.advanceTimersByTimeAsync(120001));
    await act(async () =>
      issue.resolve(phone ? phoneInvitation : "private-code"),
    );
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.stopPending"));
    await act(async () => stop.reject(new Error("offline")));
    expect(trigger().disabled).toBe(true);
    expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
    expect(dialog()!.textContent).not.toContain("private-code");
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.stopPending"),
    );
    await act(async () => vi.advanceTimersByTimeAsync(120001));
    expect(trigger().disabled).toBe(false);
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.unconfirmed"),
    );
  },
);

it.each([
  ["web", "cancel"],
  ["computer", "cancel"],
  ["web", "expire"],
  ["computer", "expire"],
] as const)(
  "waits for host expiry when a delayed visible %s code fails to stop on %s",
  async (pane, action) => {
    await QRCodeSVG.warm();
    vi.useFakeTimers();
    const issue = deferred<string>();
    const phone = pane === "web";
    if (phone)
      vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issue.promise);
    else vi.mocked(chat.startLinking).mockReturnValueOnce(issue.promise);
    vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
    await render();
    await open(pane);
    const trigger = () =>
      dialog()!.querySelector<HTMLButtonElement>(
        phone ? "[data-testid=link-phone]" : "[data-testid=link-show-code]",
      )!;
    await act(async () => trigger().click());
    await act(async () => vi.advanceTimersByTimeAsync(55000));
    await act(async () =>
      issue.resolve(phone ? phoneInvitation : "private-code"),
    );
    if (action === "cancel") {
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
          .click(),
      );
      expect(dialog()!.textContent).toContain(
        i18n.t("linkDevice.cancelFailed"),
      );
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
        .focus();
    }
    await act(async () => vi.advanceTimersByTimeAsync(65001));
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    if (action === "cancel") {
      expect(trigger()).toBeNull();
      expect(
        dialog()!.querySelector(
          "[data-testid=pairing-code], [data-testid=phone-qr]",
        ),
      ).toBeNull();
      expect(document.activeElement?.textContent).toBe(
        i18n.t("contactVisibility.retry"),
      );
    } else {
      expect(trigger().disabled).toBe(true);
      expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
    }
    await act(async () => vi.advanceTimersByTimeAsync(55000));
    expect(trigger().disabled).toBe(false);
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.unconfirmed"),
    );
  },
);

it.each(["web", "computer"] as const)(
  "offers a way out when QR issuance hangs and the %s pane reopens",
  async (pane) => {
    await QRCodeSVG.warm();
    const issue = deferred<string>();
    vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issue.promise);
    await render();
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    await closePairing();
    await render(undefined, "replacement");
    await open(pane);
    const action = dialog()!.querySelector<HTMLButtonElement>(
      pane === "web"
        ? "[data-testid=link-phone]"
        : "[data-testid=link-show-code]",
    )!;
    expect(action.disabled).toBe(true);
    expect(
      dialog()!.querySelector("[data-stop-recovery] summary"),
    ).not.toBeNull();
    await act(async () => action.click());
    expect(chat.startPhoneLinking).toHaveBeenCalledOnce();
    expect(chat.startLinking).not.toHaveBeenCalled();
    await act(async () => issue.resolve(phoneInvitation));
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(dialog()!.querySelector("[data-stop-recovery]")).toBeNull();
    expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  },
);

it("blocks LAN changes while native QR issuance is in flight", async () => {
  await QRCodeSVG.warm();
  const issue = deferred<string>();
  vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issue.promise);
  const settings = vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    enabled: true,
    running: true,
    host: "desk.local",
    origin: "https://app.test",
  });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const writes = [...panel.querySelectorAll("button")].filter(
    (b) =>
      b.textContent === i18n.t("common.save") ||
      b.textContent === i18n.t("linkDevice.gatewayOff"),
  );
  expect(writes).toHaveLength(2);
  expect(writes.every((b) => !b.disabled)).toBe(true);
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  expect(writes.every((b) => b.disabled)).toBe(true);
  await act(async () => writes.forEach((b) => b.click()));
  expect(settings).toHaveBeenCalledOnce();
  await act(async () => issue.reject(new Error("Declined")));
  expect(writes.every((b) => !b.disabled)).toBe(true);
});

it("forgets stale LAN status and rejects a previous visit's delayed response", async () => {
  const stopped = {
    enabled: false,
    running: false,
    host: "pc.local",
    origin: "",
  };
  const pending = deferred<typeof stopped>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(stopped)
    .mockReturnValueOnce(pending.promise)
    .mockResolvedValue({ ...stopped, enabled: true, running: true });
  const expand = () =>
    act(async () => {
      const panel = dialog()!.querySelector<HTMLDetailsElement>(
        '[data-testid="phone-gateway"]',
      )!;
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
  const issue = () =>
    dialog()!.querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!;
  await render();
  await open("web");
  await expand();
  expect(issue().disabled).toBe(true);
  await closePairing();
  await open("web");
  expect(dialog()!.querySelector("[data-gateway-status]")).toBeNull();
  await expand();
  await closePairing();
  await open("web");
  await expand();
  expect(read).toHaveBeenCalledTimes(3);
  await act(async () => pending.resolve(stopped));
  expect(issue().disabled).toBe(false);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayReady"));
});

it("preserves focus on Close when a delayed computer code arrives", async () => {
  const issued = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(issued.promise);
  await render();
  await open();
  dialog()!
    .querySelector<HTMLButtonElement>("[data-testid=link-show-code]")!
    .focus();
  await showCode();
  const close = Array.from(dialog()!.querySelectorAll("button")).find(
    (button) => button.textContent === i18n.t("common.close"),
  )!;
  close.focus();
  expect(document.activeElement).toBe(close);
  await act(async () => issued.resolve("a".repeat(32)));
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).not.toBeNull();
  expect(document.activeElement).toBe(close);
});

it("preserves focus in connection help when a delayed QR request fails", async () => {
  await QRCodeSVG.warm();
  const request = deferred<string>();
  vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(request.promise);
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    managed: true,
    phones: [],
    host: "",
    origin: "",
    enabled: true,
    running: true,
  });
  await render();
  await open("web");
  const button = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  button.focus();
  await act(async () => button.click());
  const help = dialog()!.querySelector<HTMLElement>("[data-qr-help] summary")!;
  help.focus();
  expect(document.activeElement).toBe(help);
  await act(async () =>
    request.reject({ kind: "invalid-input", message: "gateway offline" }),
  );
  expect(
    dialog()!.querySelector("#link-pane-web [role=alert]")?.textContent,
  ).toContain("No QR code was created");
  expect(document.activeElement).toBe(help);
});

it.each([true, false])(
  "restores lost focus only after late computer issuance is cleaned up (moved=%s)",
  async (moved) => {
    vi.useFakeTimers();
    const issued = deferred<string>();
    const stop = deferred<void>();
    vi.mocked(chat.startLinking).mockReturnValueOnce(issued.promise);
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open();
    const action = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-show-code]",
    )!;
    action.focus();
    await showCode();
    action.blur();
    await act(async () => vi.advanceTimersByTimeAsync(120001));
    await act(async () => issued.resolve("expired"));
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(action.disabled).toBe(true);
    expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
    const other =
      dialog()!.querySelector<HTMLButtonElement>("#link-view-sync")!;
    if (moved) other.focus();
    await act(async () => stop.resolve());
    expect(document.activeElement).toBe(moved ? other : action);
  },
);

it("does not reclaim keyboard focus when a delayed computer expiry settles", async () => {
  vi.useFakeTimers();
  const issued = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(issued.promise);
  const stop = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
  await render();
  await open();
  await showCode();
  await act(async () => vi.advanceTimersByTimeAsync(5_000));
  await act(async () => issued.resolve("synthetic-code"));
  await act(async () => vi.advanceTimersByTimeAsync(115_000));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  const target = dialog()!.querySelector<HTMLButtonElement>("#link-view-sync")!;
  target.focus();
  expect(document.activeElement).toBe(target);
  await act(async () => stop.resolve());
  expect(document.activeElement).toBe(target);
});

it("keeps keyboard focus in the visible expiry pane across computer and phone invitations", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  const issued = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(issued.promise);
  const stopping = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stopping.promise);
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue({
    url: phoneInvitation,
    origins: ["https://app.test", "https://another.test"],
  });
  await render();
  await open();
  await showCode();
  await act(async () => vi.advanceTimersByTimeAsync(5000));
  await act(async () => issued.resolve("synthetic-code"));
  [...dialog()!.querySelectorAll("button")]
    .find((b) => b.textContent === "Cancel pairing code")!
    .focus();
  await act(async () => vi.advanceTimersByTimeAsync(115000));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(
    document.activeElement
      ?.closest("#link-pane-computer")
      ?.hasAttribute("hidden"),
  ).toBe(false);
  expect(document.activeElement?.getAttribute("role")).toBe("status");
  await act(async () => stopping.resolve());
  expect(document.activeElement).toBe(
    dialog()!.querySelector("[data-testid=link-show-code]"),
  );
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-web")!.click(),
  );
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  dialog()!
    .querySelector<HTMLSelectElement>(".phone-pairing-code select")!
    .focus();
  await act(async () => vi.advanceTimersByTimeAsync(120000));
  expect(
    document.activeElement?.closest("#link-pane-web")?.hasAttribute("hidden"),
  ).toBe(false);
  expect(document.activeElement?.textContent).toContain(
    i18n.t("linkDevice.phoneExpired"),
  );
});

it.each(["web", "computer"])(
  "does not steal focus after delayed phone cleanup on %s",
  async (pane) => {
    await QRCodeSVG.warm();
    vi.useFakeTimers();
    const issue = deferred<string>();
    const stop = deferred<void>();
    vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issue.promise);
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    await act(async () => issue.resolve(phoneInvitation));
    await act(async () => vi.advanceTimersByTimeAsync(119000));
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    const target = dialog()!.querySelector<HTMLButtonElement>(
      "#link-view-" + pane,
    )!;
    target.focus();
    await act(async () => target.click());
    await act(async () => stop.resolve());
    expect(document.activeElement).toBe(target);
  },
);

it("retains only the public root fingerprint through expiry and a canceled replacement", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(
    phoneInvitation + "&ca=" + "ab".repeat(32) + ".publicDER".padEnd(501, "x"),
  );
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!
      .click(),
  );
  expect(dialog()!.querySelector('svg[data-testid="phone-qr"]')).not.toBeNull();
  await act(async () => vi.advanceTimersByTimeAsync(120000));
  expect(dialog()!.querySelector('[data-testid="phone-qr"]')).toBeNull();
  expect(
    dialog()!.querySelector('[data-testid="phone-root"]')?.textContent,
  ).toContain("ABABABAB");
  expect(document.activeElement).toBe(
    dialog()!.querySelector('[data-testid="link-phone"]'),
  );
  vi.mocked(chat.startPhoneLinking).mockRejectedValueOnce({
    kind: "authentication-canceled",
    message: "Canceled",
  });
  const retry = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  await act(async () => retry.click());
  expect(chat.startPhoneLinking).toHaveBeenCalledTimes(2);
  expect(
    dialog()!.querySelector("[data-testid=phone-root]")?.textContent,
  ).toContain("ABABABAB");
  expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  expect(dialog()!.innerHTML).not.toContain("publicDER");
  vi.mocked(chat.startPhoneLinking).mockResolvedValueOnce(phoneInvitation);
  await act(async () => retry.click());
  expect(dialog()!.querySelector("[data-testid=phone-root]")).toBeNull();
  expect(dialog()!.querySelector("[data-testid=phone-qr]")).not.toBeNull();
});

it("drops the previous pane's LAN snapshot before verifying it again", async () => {
  const ready = {
    enabled: true,
    running: true,
    host: "desk.local",
    origin: "https://example.test",
  };
  const next = deferred<typeof ready>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(ready)
    .mockReturnValueOnce(next.promise);
  await render();
  await open("web");
  await act(async () => {
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayReady"));
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-computer")!.click(),
  );
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-web")!.click(),
  );
  expect(read).toHaveBeenCalledTimes(2);
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayReady"),
  );
  const trigger = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  expect(trigger.disabled).toBe(true);
  await act(async () => next.resolve({ ...ready, running: false }));
  expect(trigger.disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayRestart"));
});

it.each(["failed", "stopped", "unknown"])(
  "shows Retry on a %s LAN recheck without starting a second read",
  async (condition) => {
    const ready = {
      enabled: true,
      running: true,
      host: "desk.local",
      origin: "https://example.test",
    };
    const read = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockResolvedValueOnce({ ...ready, phones: [] });
    if (condition === "failed")
      read.mockRejectedValueOnce(new Error("offline"));
    else
      read.mockResolvedValueOnce({
        ...ready,
        running: condition === "unknown",
        restartRequired: false,
      });
    read.mockResolvedValueOnce({ ...ready, phones: [] });
    await render();
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    for (const id of ["computer", "web"])
      await act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("#link-view-" + id)!
          .click(),
      );
    expect(panel.open).toBe(true);
    await act(async () => {
      panel.dispatchEvent(new Event("toggle"));
    });
    expect(read).toHaveBeenCalledTimes(2);
    await act(async () =>
      [...panel.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
        .click(),
    );
    expect(read).toHaveBeenCalledTimes(3);
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayReady"));
  },
);

it("refreshes a stale ready status even when the gateway disclosure is open", async () => {
  await QRCodeSVG.warm();
  vi.spyOn(chat, "startPhoneLinking").mockRejectedValue({
    kind: "invalid-input",
    message:
      "Phone gateway unavailable. Configure the desktop HTTPS gateway first.",
  });
  const ready = {
    enabled: true,
    running: true,
    host: "desk.local",
    origin: "https://example.test",
  };
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(ready)
    .mockResolvedValue({ ...ready, running: false, restartRequired: true });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const button = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  expect(button.disabled).toBe(false);
  await act(async () => button.click());
  expect(read).toHaveBeenCalledTimes(2);
  expect(button.disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayRestart"));
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayReady"),
  );
});

it("guides a new user to the gateway when the host cannot issue an invitation", async () => {
  await QRCodeSVG.warm();
  vi.spyOn(chat, "startPhoneLinking").mockRejectedValue({
    kind: "invalid-input",
    message: "Local HTTPS access needs setup.",
  });
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    enabled: false,
    running: false,
    host: "pc.local",
    origin: "",
  });
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  expect(panel.open).toBe(true);
  await act(async () => {
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewaySetup"));
  expect(dialog()!.textContent).not.toContain("Phone gateway unavailable");
});

it.each(["ready", "error"])(
  "supersedes a late gateway %s after the host declines QR issuance",
  async (outcome) => {
    await QRCodeSVG.warm();
    const request = deferred<string>();
    vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(request.promise);
    const before =
      deferred<Awaited<ReturnType<typeof chat.phoneGatewaySettings>>>();
    const after =
      deferred<Awaited<ReturnType<typeof chat.phoneGatewaySettings>>>();
    const inventory = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockReturnValueOnce(before.promise)
      .mockReturnValueOnce(after.promise);
    await render();
    await open("web");
    const button = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-phone]",
    )!;
    await act(async () => button.click());
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    expect(inventory).toHaveBeenCalledOnce();
    if (outcome === "error")
      await act(async () => {
        panel.open = false;
        panel.dispatchEvent(new Event("toggle"));
      });
    await act(async () =>
      request.reject({ kind: "invalid-input", message: "gateway offline" }),
    );
    expect(panel.open).toBe(true);
    expect(inventory).toHaveBeenCalledOnce();
    const ready = {
      running: true,
      enabled: true,
      host: "pc.local",
      origin: "https://app.test",
    };
    await act(async () => {
      if (outcome === "ready")
        before.resolve({ ...ready, phones: ["obsolete"] });
      else before.reject(new Error("old response"));
    });
    expect(inventory).toHaveBeenCalledTimes(2);
    expect(button.disabled).toBe(true);
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.gatewayReady"),
    );
    expect(panel.textContent).not.toContain("old response");
    expect(panel.querySelector("[data-revoke-device]")).toBeNull();
    await act(async () => after.resolve({ ...ready, phones: ["current"] }));
    expect(
      panel
        .querySelector("[data-revoke-device]")
        ?.getAttribute("data-revoke-device"),
    ).toBe("current");
    expect(button.disabled).toBe(false);
    expect(
      dialog()!.querySelector("#link-pane-web [role=alert]")?.textContent,
    ).toContain("No QR code was created");
    expect(dialog()!.textContent).not.toContain("gateway offline");
    // Retry owns the alert even when its native reply misses the display deadline.
    vi.useFakeTimers();
    const replacement = deferred<string>();
    vi.mocked(chat.startPhoneLinking).mockReturnValueOnce(replacement.promise);
    await act(async () => button.click());
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.qrIssueFailed"),
    );
    await act(async () => vi.advanceTimersByTimeAsync(120_001));
    await act(async () => replacement.resolve(phoneInvitation));
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.phoneExpired"));
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.qrIssueFailed"),
    );
    expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  },
);

it.each([
  "https://app.test/mesh-talk/pwa/",
  "https://app.test/mesh-talk/pwa/#link=",
  "https://app.test/mesh-talk/pwa/#link=private",
  phoneInvitation.replace("https://desktop", "http://desktop"),
  phoneInvitation.replace("https://desktop", "https://user@desktop"),
  phoneInvitation + "a".repeat(2305),
  phoneInvitation + "&tls=1.u.4.1." + "ab".repeat(32),
  phoneInvitation + "&ca=invalid",
  phoneInvitation + "&to=" + "ab".repeat(16),
])(
  "rejects malformed desktop invitations before presenting a phone QR (%#)",
  async (url) => {
    await QRCodeSVG.warm();
    vi.spyOn(chat, "startPhoneLinking").mockResolvedValueOnce({
      url,
      origins: ["https://app.test"],
    });
    await render();
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(
      dialog()!.querySelector("[data-testid=phone-qr], [role=timer]"),
    ).toBeNull();
    expect(dialog()!.textContent).toContain(
      i18n.t("linkDevice.qrDisplayFailed"),
    );
    expect(dialog()!.textContent).not.toContain("#link=");
  },
);

it("blocks reissuance when an undisplayable invitation cannot be revoked", async () => {
  await QRCodeSVG.warm();
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValueOnce(
    "https://app.test/mesh-talk/pwa/#link=malformed",
  );
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
  await render();
  await open("web");
  const issue = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  await act(async () => issue.click());
  expect(issue.disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.qrDisplayFailed"));
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
  expect(dialog()!.textContent).not.toContain("malformed");
  expect(dialog()!.querySelector("[data-retry-stop]")).not.toBeNull();
});

it("revokes an invitation for an unlisted origin without rendering a code or exposing its fragment", async () => {
  await QRCodeSVG.warm();
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValueOnce({
    url: testPhoneInvitation("https://old.test"),
    origins: ["https://current.test"],
  });
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()!.querySelector("[data-testid=phone-qr]")).toBeNull();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.qrDisplayFailed"));
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayInvalid"),
  );
  expect(dialog()!.textContent).not.toContain("#link=");
});

it("offers only the active hosts for a single QR and keeps the original expiry", async () => {
  vi.mocked(openUrl).mockReset().mockResolvedValue();
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  const origins = ["https://app.test", "https://preview.test"];
  const issue = vi.spyOn(chat, "startPhoneLinking").mockResolvedValue({
    url: testPhoneInvitation(origins[1]),
    origins,
  });
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  const site = dialog()!.querySelector<HTMLSelectElement>("select")!;
  expect(site.value).toBe(origins[1]);
  expect(document.activeElement).toBe(dialog()!.querySelector("h2"));
  expect([...site.options].map((o) => o.value)).toEqual(origins);
  const qr = () => dialog()!.querySelector("[data-testid=phone-qr]")?.outerHTML;
  const original = qr();
  const openSite = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-open-pwa]")!.click();
  await act(async () => openSite());
  expect(openUrl).toHaveBeenLastCalledWith(origins[1] + "/mesh-talk/pwa/");
  act(() => {
    vi.advanceTimersByTime(60000);
  });
  act(() => {
    site.value = origins[0];
    site.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(qr()).toBeDefined();
  expect(qr()).not.toBe(original);
  await act(async () => openSite());
  expect(openUrl).toHaveBeenLastCalledWith(origins[0] + "/mesh-talk/pwa/");
  expect(openUrl).toHaveBeenCalledTimes(2);
  const first = deferred<void>();
  vi.mocked(openUrl).mockReturnValueOnce(first.promise);
  await act(async () => openSite());
  await act(async () => openSite());
  await act(async () => first.reject(new Error("earlier attempt")));
  expect(dialog()!.textContent).not.toContain(i18n.t("about.sourceFailed"));
  vi.mocked(openUrl).mockRejectedValueOnce(new Error("unavailable"));
  await act(async () => openSite());
  expect(dialog()!.textContent).toContain(i18n.t("about.sourceFailed"));
  expect(issue).toHaveBeenCalledOnce();
  expect(dialog()!.textContent).not.toContain("#link=");
  site.focus();
  act(() => {
    vi.advanceTimersByTime(60001);
  });
  expect(qr()).toBeUndefined();
  expect(document.activeElement?.textContent).toBe(
    i18n.t("linkDevice.phoneExpired"),
  );
});

it("never renders the old grant inventory while returning from a QR or awaiting a new read", async () => {
  await QRCodeSVG.warm();
  const snapshot = {
    enabled: true,
    running: true,
    host: "desk.local",
    origin: "https://app.test",
    phones: ["b".repeat(64)],
  };
  const next = deferred<typeof snapshot>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(snapshot)
    .mockReturnValueOnce(next.promise);
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
  await render();
  await open("web");
  const expand = () =>
    act(async () => {
      const panel = dialog()!.querySelector<HTMLDetailsElement>(
        "[data-testid=phone-gateway]",
      )!;
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
  await expand();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayReady"));
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayReady"),
  );
  await expand();
  expect(read).toHaveBeenCalledTimes(2);
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayReady"),
  );
  expect(dialog()!.textContent).not.toContain("bbbbbbbb");
  await act(async () => next.resolve({ ...snapshot, phones: [] }));
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.gatewayReady"));
});

it("retires an inventory read started during issuance before returning from the QR", async () => {
  await QRCodeSVG.warm();
  const issuance = deferred<string>();
  const inventory =
    deferred<Awaited<ReturnType<typeof chat.phoneGatewaySettings>>>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockReturnValueOnce(inventory.promise);
  vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issuance.promise);
  await render();
  await open("web");
  const trigger = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
  await act(async () => trigger().click());
  await act(async () => {
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(read).toHaveBeenCalledOnce();
  await act(async () => issuance.resolve(phoneInvitation));
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  expect(trigger().disabled).toBe(false);
  await act(async () =>
    inventory.resolve({
      enabled: true,
      running: true,
      host: "old.local",
      origin: "https://app.test",
      phones: ["b".repeat(64)],
    }),
  );
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.gatewayReady"),
  );
  expect(dialog()!.textContent).not.toContain("bbbbbbbb");
});

it.each(["web", "computer"] as const)(
  "stops a visible %s invitation before another launcher can issue",
  async (pane) => {
    const stop = deferred<void>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await QRCodeSVG.warm();
    vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
    await render(undefined, "sidebar");
    await open(pane);
    if (pane === "web") {
      await act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
          .click(),
      );
      expect(dialog()!.querySelector("[data-testid=phone-qr]")).not.toBeNull();
    } else {
      await showCode();
      expect(
        dialog()!.querySelector("[data-testid=pairing-code]"),
      ).not.toBeNull();
    }
    await render(undefined, "devices");
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    await open();
    const generate = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-show-code]",
    )!;
    expect(generate.disabled).toBe(true);
    await act(async () => stop.resolve());
    expect(generate.disabled).toBe(false);
    expect(chat.stopLinking).toHaveBeenCalledOnce();
  },
);

it.each(["late success", "late failure"])(
  "retires a stalled stop on a new login and ignores its %s",
  async (outcome) => {
    const oldStop = deferred<void>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(oldStop.promise);
    await render();
    await open();
    await showCode();
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find(
          (button) => button.textContent === i18n.t("linkDevice.cancelCode"),
        )!
        .click(),
    );
    await closePairing();
    await act(async () =>
      useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 }),
    );
    await open();
    expect(
      dialog()!.querySelector<HTMLButtonElement>(
        "[data-testid=link-show-code]",
      )!.disabled,
    ).toBe(true);
    await replaceSession("owner-a", 2);
    await showCode();
    const code = () =>
      dialog()!.querySelector("[data-testid=pairing-code]")?.textContent;
    const current = code();
    expect(current).toBeTruthy();
    await act(async () => {
      if (outcome === "late success") oldStop.resolve();
      else oldStop.reject(new Error("retired"));
    });
    expect(code()).toBe(current);
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.unconfirmed"),
    );
  },
);

it("never stops a replacement runtime when a visible code loses its owner", async () => {
  await render();
  await open();
  await showCode();
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).not.toBeNull();
  await act(async () =>
    useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 }),
  );
  expect(dialog()).toBeNull();
  expect(chat.stopLinking).not.toHaveBeenCalled();
});

it.each(["confirmed", "rejected"])(
  "shares a %s cancellation across replacement launchers",
  async (reply) => {
    vi.useFakeTimers();
    await QRCodeSVG.warm();
    const stop = deferred<void>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
    const mount = async (key: string) =>
      act(async () =>
        root.render(
          createElement(PairingFeedbackProvider, {
            children: createElement(LinkDeviceDialog, { key }),
          }),
        ),
      );
    await mount("sidebar");
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-cancel-phone]")!
        .click(),
    );
    await mount("devices");
    await open("computer");
    const button = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-show-code]",
    )!;
    expect(button.disabled).toBe(true);
    expect(chat.startLinking).not.toHaveBeenCalled();
    if (reply === "rejected") {
      await act(async () => stop.reject(new Error("offline")));
      expect(button.disabled).toBe(true);
      expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
      expect(dialog()!.textContent).not.toContain("#link=");
      await act(async () => vi.advanceTimersByTimeAsync(120001));
      expect(dialog()!.textContent).not.toContain(
        i18n.t("linkDevice.unconfirmed"),
      );
    } else await act(async () => stop.resolve());
    expect(button.disabled).toBe(false);
    await act(async () => button.click());
    expect(chat.startLinking).toHaveBeenCalledOnce();
  },
);

it("serializes issuance and cleanup across launchers before allowing a second invitation", async () => {
  await QRCodeSVG.warm();
  const issued = deferred<string>();
  const stopped = deferred<void>();
  const issue = vi
    .spyOn(chat, "startPhoneLinking")
    .mockReturnValueOnce(issued.promise)
    .mockResolvedValueOnce(phoneInvitation);
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stopped.promise);
  const mount = async (key: string) =>
    act(async () =>
      root.render(
        createElement(PairingFeedbackProvider, {
          children: createElement(LinkDeviceDialog, { key }),
        }),
      ),
    );
  const button = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
  await mount("menu");
  await open("web");
  await act(async () => button().click());
  await closePairing();
  await mount("devices");
  await open("web");
  expect(button().disabled).toBe(true);
  await act(async () => button().click());
  expect(issue).toHaveBeenCalledOnce();
  await act(async () => issued.resolve(phoneInvitation));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(button().disabled).toBe(true);
  await act(async () => stopped.resolve());
  expect(button().disabled).toBe(false);
  await act(async () => button().click());
  expect(issue).toHaveBeenCalledTimes(2);
  expect(dialog()!.querySelector("[data-testid=phone-qr]")).not.toBeNull();
  expect(chat.stopLinking).toHaveBeenCalledOnce();
});

it("keeps a late invitation blocked when closing during issuance and cleanup fails", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  const issued = deferred<string>();
  vi.spyOn(chat, "startPhoneLinking").mockReturnValueOnce(issued.promise);
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await closePairing();
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  await act(async () => issued.resolve(phoneInvitation));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  const warning = () => document.querySelector("[data-testid=pairing-notice]");
  expect(warning()?.textContent).toContain(i18n.t("linkDevice.cancelFailed"));
  expect(useChat.getState().error).toBeNull();
  await open("web");
  expect(warning()).toBeNull();
  const trigger = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-phone]",
  )!;
  expect(trigger.disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
  expect(dialog()!.textContent).not.toContain("#link=");
  await act(async () => vi.advanceTimersByTimeAsync(119999));
  expect(trigger.disabled).toBe(true);
  await act(async () => vi.advanceTimersByTimeAsync(2));
  expect(trigger.disabled).toBe(false);
});

it.each(["dismiss", "close"])(
  "can %s failed cancellation without retrying or losing the shared lock",
  async (how) => {
    await render();
    await open();
    vi.useFakeTimers();
    await showCode();
    vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find(
          (button) => button.textContent === i18n.t("linkDevice.cancelCode"),
        )!
        .click(),
    );
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.cancelFailed"));
    if (how === "close") await closePairing();
    else
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((button) => button.textContent === i18n.t("common.dismiss"))!
          .click(),
      );
    expect(dialog()).toBeNull();
    await open("web");
    const action = () =>
      dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
    expect(action().disabled).toBe(true);
    await act(async () => vi.advanceTimersByTimeAsync(120001));
    expect(action().disabled).toBe(false);
    expect(chat.stopLinking).toHaveBeenCalledOnce();
  },
);

it.each([true, false])(
  "retries a dismissed stop only on the issuing runtime (same=%s)",
  async (same) => {
    vi.useFakeTimers();
    vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
    await render();
    await open();
    await showCode();
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
        .click(),
    );
    await closePairing();
    if (!same)
      await act(async () =>
        useChat.setState({ runEpoch: useChat.getState().runEpoch + 1 }),
      );
    await open("web");
    const retry =
      dialog()!.querySelector<HTMLButtonElement>("[data-retry-stop]");
    expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
    expect(dialog()!.textContent).toContain(
      i18n.t(same ? "linkDevice.retryOrWait" : "linkDevice.waitForExpiry"),
    );
    if (same) {
      expect(retry).not.toBeNull();
      await act(async () => retry!.click());
      expect(chat.stopLinking).toHaveBeenCalledTimes(2);
      expect(
        dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
          .disabled,
      ).toBe(false);
    } else {
      expect(retry).toBeNull();
      expect(chat.stopLinking).toHaveBeenCalledOnce();
    }
  },
);

it.each(["success", "rejected", "moved"] as const)(
  "keeps focus through reopened cancellation retry with a %s result",
  async (outcome) => {
    const retry = deferred<void>();
    vi.mocked(chat.stopLinking)
      .mockRejectedValueOnce(new Error("offline"))
      .mockReturnValueOnce(retry.promise);
    await render();
    await open();
    await showCode();
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
        .click(),
    );
    await closePairing();
    await open("web");
    const action = () =>
      dialog()!.querySelector<HTMLButtonElement>("[data-retry-stop]")!;
    action().focus();
    await act(async () => action().click());
    expect(document.activeElement?.getAttribute("role")).toBe("status");
    const other = dialog()!.querySelector<HTMLButtonElement>(
      "#link-view-computer",
    )!;
    if (outcome === "moved")
      await act(async () => {
        other.focus();
        other.click();
      });
    await act(async () => {
      if (outcome === "rejected") retry.reject(Error("offline"));
      else retry.resolve();
    });
    expect(useChat.getState().error).toBeNull();
    expect(document.activeElement).toBe(
      outcome === "moved"
        ? other
        : outcome === "rejected"
          ? action()
          : dialog()!.querySelector("[data-testid=link-phone]"),
    );
    expect(chat.stopLinking).toHaveBeenCalledTimes(2);
  },
);

it("shows pending recovery when a retry is dismissed and keeps the deadline on another rejection", async () => {
  const retry = deferred<void>();
  vi.mocked(chat.stopLinking)
    .mockRejectedValueOnce(new Error("offline"))
    .mockReturnValueOnce(retry.promise);
  await render();
  await open();
  vi.useFakeTimers();
  await showCode();
  const press = async (key: string) =>
    act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t(key))!
        .click(),
    );
  await press("linkDevice.cancelCode");
  await act(async () => vi.advanceTimersByTimeAsync(30000));
  await press("contactVisibility.retry");
  await press("common.dismiss");
  await open("web");
  const action = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
  expect(action().disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.stopPending"));
  expect(dialog()!.querySelector("[data-stop-recovery]")).not.toBeNull();
  await act(async () => retry.reject(new Error("offline")));
  expect(action().disabled).toBe(true);
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.unconfirmed"));
  const remaining = () =>
    dialog()!.querySelector('[role="timer"]')?.textContent;
  expect(remaining()).toBe("1:30");
  expect(dialog()!.querySelector("[data-retry-stop]")?.textContent).toBe(
    i18n.t("linkDevice.retryCancel"),
  );
  await act(async () => vi.advanceTimersByTimeAsync(7000));
  expect(remaining()).toBe("1:23");
  await closePairing();
  await act(async () => vi.advanceTimersByTimeAsync(10000));
  await open("web");
  expect(remaining()).toBe("1:13");
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
  dialog()!.querySelector<HTMLButtonElement>("[data-retry-stop]")!.focus();
  await act(async () => vi.advanceTimersByTimeAsync(73001));
  expect(remaining()).toBeUndefined();
  expect(action().disabled).toBe(false);
  expect(document.activeElement).toBe(action());
  expect(chat.stopLinking).toHaveBeenCalledTimes(2);
});

it("restores keyboard focus if a rejected cancellation expires before retry", async () => {
  await render();
  await open();
  vi.useFakeTimers();
  await showCode();
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((button) => button.textContent === i18n.t("linkDevice.cancelCode"))!
      .click(),
  );
  const retry = [...dialog()!.querySelectorAll("button")].find(
    (button) => button.textContent === i18n.t("contactVisibility.retry"),
  )!;
  retry.focus();
  await act(async () => vi.advanceTimersByTimeAsync(120001));
  expect(document.activeElement).toBe(
    dialog()!.querySelector("[data-testid=link-show-code]"),
  );
});

it("keeps focus on the pending stop at computer code expiry and restores the available trigger", async () => {
  await render();
  await open();
  vi.useFakeTimers();
  await showCode();
  const stop = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((button) => button.textContent === i18n.t("linkDevice.cancelCode"))!
      .click(),
  );
  await act(async () => vi.advanceTimersByTimeAsync(120001));
  expect(document.activeElement?.textContent).toBe(
    i18n.t("linkDevice.stopPending"),
  );
  await act(async () => stop.resolve());
  expect(document.activeElement).toBe(
    dialog()!.querySelector("[data-testid=link-show-code]"),
  );
});

it.each(["dismiss", "escape", "close"])(
  "allows %s during pending cleanup but requires a deliberate choice to retire the login",
  async (how) => {
    const pending = deferred<void>();
    const signout = vi
      .spyOn(useAuth.getState(), "logout")
      .mockResolvedValue(undefined);
    vi.mocked(chat.stopLinking).mockReturnValueOnce(pending.promise);
    await render();
    await open();
    await showCode();
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find(
          (button) => button.textContent === i18n.t("linkDevice.cancelCode"),
        )!
        .click(),
    );
    if (how === "close") await closePairing();
    else if (how === "escape")
      await act(async () => {
        document.dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
        );
      });
    else
      await act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("[data-dismiss-pending]")!
          .click(),
      );
    expect(dialog()).toBeNull();
    await open("web");
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(
      dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .disabled,
    ).toBe(true);
    const help = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-stop-recovery]",
    )!;
    await act(async () => help.querySelector("summary")!.click());
    expect(signout).not.toHaveBeenCalled();
    const flush = vi
      .spyOn(useDrafts.getState(), "flush")
      .mockRejectedValueOnce(new Error("offline"));
    await act(async () => help.querySelector("button")!.click());
    expect(signout).not.toHaveBeenCalled();
    expect(dialog()!.textContent).toContain(i18n.t("drafts.saveFailed"));
    await act(async () => help.querySelector("button")!.click());
    expect(signout).toHaveBeenCalledOnce();
    flush.mockRestore();
    await act(async () => pending.resolve());
    expect(dialog()!.querySelector("[data-stop-recovery]")).toBeNull();
  },
);

it("does not queue another code behind a lost stop response after expiry", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const stop = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
  const issue = vi
    .spyOn(chat, "startPhoneLinking")
    .mockResolvedValue(phoneInvitation);
  await render();
  await open("web");
  const trigger = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
  await act(async () => trigger().click());
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-cancel-phone]")!.click(),
  );
  expect(dialog()!.querySelector('[role="timer"]')?.textContent).toBe("2:00");
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.stopPending"));
  await act(async () => vi.advanceTimersByTimeAsync(120001));
  expect(dialog()!.textContent).not.toContain(
    i18n.t("linkDevice.phoneExpired"),
  );
  expect(trigger().disabled).toBe(true);
  expect(trigger().getAttribute("aria-busy")).toBe("false");
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.stopPending"));
  await act(async () => trigger().click());
  const notice = document.activeElement;
  expect(notice?.textContent).toBe(i18n.t("linkDevice.stopPending"));
  await act(async () => stop.resolve());
  expect(document.activeElement).toBe(notice);
  expect(notice?.textContent).toBe(i18n.t("linkDevice.phoneExpired"));
  expect(issue).toHaveBeenCalledOnce();
  expect(trigger().disabled).toBe(false);
  expect(dialog()!.textContent).not.toContain(i18n.t("linkDevice.stopPending"));
});

it("offers production first, adds preview explicitly and keeps restart visible after collapsing", async () => {
  const host = "desk.local";
  const production = "https://octopusgarage.github.io";
  const preview = "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev";
  const settings = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce({ enabled: false, running: false, host, origin: "" })
    .mockResolvedValue({
      enabled: true,
      running: false,
      host,
      origin: production + "," + preview,
      restartRequired: true,
    });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  const toggle = (open: boolean) =>
    act(async () => {
      panel.open = open;
      panel.dispatchEvent(new Event("toggle"));
    });
  await toggle(true);
  const sites = () =>
    [...panel.querySelectorAll("input")].slice(1).map((e) => e.value);
  expect(sites()).toEqual([production]);
  await act(async () =>
    panel.querySelector<HTMLButtonElement>("[data-add-preview]")!.click(),
  );
  expect(sites()).toEqual([production, preview]);
  const draftHint = () => dialog()!.querySelector("#link-gateway-draft");
  expect(draftHint()?.textContent).toBe(i18n.t("linkDevice.gatewayDraft"));
  expect(
    dialog()!
      .querySelector('[data-testid="link-phone"]')
      ?.getAttribute("aria-describedby"),
  ).toContain("link-gateway-draft");
  expect(settings).toHaveBeenCalledTimes(1);
  const save = () =>
    [...panel.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("common.save"),
    )!;
  await act(async () =>
    panel.querySelector<HTMLButtonElement>("[data-add-origin]")!.click(),
  );
  expect(save().disabled).toBe(true);
  await act(async () =>
    panel
      .querySelectorAll<HTMLButtonElement>("[data-remove-origin]")[2]
      .click(),
  );
  await act(async () => save().click());
  expect(settings).toHaveBeenLastCalledWith("owner-a", [
    host,
    production + "," + preview,
  ]);
  expect(draftHint()).toBeNull();
  await toggle(false);
  expect(
    dialog()!.querySelector("[data-gateway-status]")!.textContent,
  ).toContain(i18n.t("linkDevice.gatewayRestart"));
  expect(
    dialog()!.querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!
      .disabled,
  ).toBe(true);
  expect(panel.textContent).not.toContain(i18n.t("linkDevice.gatewayUnknown"));
});

it("keeps LAN verification recovery visible across a launcher replacement", async () => {
  const ready = {
    host: "desk.local",
    origin: "https://example.test",
    enabled: true,
    running: true,
    phones: [],
  };
  const inventory = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(ready)
    .mockResolvedValueOnce({ ...ready, host: "unexpected.local" })
    .mockRejectedValueOnce(new Error("verification unavailable"))
    .mockResolvedValueOnce(ready);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const input = panel.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "new.local");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    [...panel.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("common.save"))!
      .click(),
  );
  await closePairing();
  await render(undefined, "other-launcher");
  await open("web");
  const issue = () =>
    dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
  expect(issue().disabled).toBe(true);
  const warning = dialog()!.querySelector<HTMLElement>("[data-check-gateway]")!;
  expect(warning).not.toBeNull();
  expect(warning.closest("details")).toBeNull();
  await act(async () => warning.querySelector("button")!.click());
  expect(inventory).toHaveBeenCalledTimes(4);
  expect(dialog()!.querySelector("[data-check-gateway]")).toBeNull();
  expect(issue().disabled).toBe(false);
  expect(
    dialog()!.querySelector<HTMLInputElement>(
      "[data-testid=phone-gateway] input",
    )!.value,
  ).toBe("new.local");
});

it.each(["host", "origin", "disabled"])(
  "keeps LAN edits when the saved %s differs from the request",
  async (field) => {
    const initial = {
      host: "desk.local",
      origin: "https://example.test",
      enabled: true,
      running: true,
    };
    const other = {
      ...initial,
      host: "new.local",
      origin: "https://preview.test",
    };
    if (field === "host") other.host = "another.local";
    if (field === "origin") other.origin = initial.origin;
    if (field === "disabled") other.enabled = false;
    const fresh =
      deferred<Awaited<ReturnType<typeof chat.phoneGatewaySettings>>>();
    const inventory = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockResolvedValueOnce({ ...initial, phones: ["obsolete-device"] })
      .mockResolvedValueOnce(other)
      .mockReturnValueOnce(fresh.promise)
      .mockResolvedValueOnce({ ...other, restartRequired: true, phones: [] });
    const revoke = vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
    await render();
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      '[data-testid="phone-gateway"]',
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    const inputs = () => [...panel.querySelectorAll("input")];
    const requested = ["NEW.local", "https://preview.test/mesh-talk/pwa/"];
    for (const [i, input] of inputs().entries())
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, requested[i]);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    await act(async () =>
      [...panel.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("common.save"))!
        .click(),
    );
    expect(inventory).toHaveBeenLastCalledWith("owner-a", undefined);
    expect(inventory).toHaveBeenCalledTimes(3);
    expect(dialog()!.querySelector("[data-gateway-status]")).toBeNull();
    expect(panel.querySelector("[data-revoke-device]")).toBeNull();
    const issue = () =>
      dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!;
    expect(issue().disabled).toBe(true);
    await act(async () =>
      fresh.resolve({
        ...other,
        running: false,
        restartRequired: true,
        phones: ["current-device"],
      }),
    );
    expect(issue().disabled).toBe(true);
    expect(inputs().map((i) => i.value)).toEqual(requested);
    expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayMismatch"));
    expect(panel.textContent).not.toContain(i18n.t("linkDevice.gatewaySaved"));
    const restart = i18n.t(
      other.enabled
        ? "linkDevice.gatewayRestart"
        : "linkDevice.gatewayRestartOff",
    );
    expect(dialog()!.textContent).toContain(restart);
    await act(async () =>
      panel.querySelector<HTMLButtonElement>("[data-revoke-device]")!.click(),
    );
    await act(async () =>
      [...panel.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.gatewayRevoke"))!
        .click(),
    );
    expect(revoke).toHaveBeenCalledWith("owner-a", "current-device");
    expect(panel.textContent).toContain(
      "current-device · " + i18n.t("linkDevice.gatewayRemoved"),
    );
    expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayMismatch"));
    expect(dialog()!.textContent).toContain(restart);
    expect(inputs().map((i) => i.value)).toEqual(requested);
    expect(issue().disabled).toBe(true);
  },
);

it("protects LAN edits before pairing sign-out and identity rotation", async () => {
  pairingPeer(true);
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    host: "desk.local",
    origin: "https://example.test",
    running: true,
    enabled: true,
  });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const input = panel.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "new.local");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  const switchTo = (id: string) =>
    act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("#link-view-" + id)!
        .click(),
    );
  await switchTo("computer");
  expect(signOutToPair().disabled).toBe(true);
  await switchTo("sync");
  const rotate = () =>
    dialog()!.querySelector<HTMLButtonElement>('[data-testid="review-rekey"]')!;
  expect(rotate().disabled).toBe(true);
  await switchTo("web");
  expect(panel.querySelector("input")!.value).toBe("new.local");
  await switchTo("sync");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-discard-gateway]")!
      .click(),
  );
  expect(rotate().disabled).toBe(false);
  await switchTo("computer");
  expect(dialog()!.querySelector("[data-discard-gateway]")).toBeNull();
});

it("drops reverted gateway edits before reopening without a stale snapshot", async () => {
  const gateway = {
    host: "desk.local",
    origin: "https://example.test",
    running: true,
    enabled: true,
  };
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue(gateway);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  for (const input of panel.querySelectorAll("input")) {
    const original = input.value;
    const type = (text: string) =>
      act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(input, text);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      });
    await type(original + "x");
    expect(dialog()!.querySelector("#link-gateway-draft")).not.toBeNull();
    await type(original);
    expect(dialog()!.querySelector("#link-gateway-draft")).toBeNull();
  }
  await closePairing();
  await open("web");
  expect(dialog()!.querySelector("#link-gateway-draft")).toBeNull();
});

it("never retains invitation material in either LAN editor, control names or gateway writes", async () => {
  const gateway = {
    host: "desk.local",
    enabled: true,
    running: true,
    origin: "https://app.test,https://preview.test",
    phones: [],
  };
  const settings = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValue(gateway);
  const secret = "synthetic-invitation-991";
  const inspect = async (key: string, inject: boolean) => {
    await render(undefined, key);
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    const fields = Array.from(panel.querySelectorAll("input"));
    expect(fields).toHaveLength(3);
    if (inject) {
      for (const field of [fields[0], fields[2]]) {
        const previous =
          field === fields[0] ? "edited.local" : "https://edited.test";
        await act(async () => {
          Object.getOwnPropertyDescriptor(
            HTMLInputElement.prototype,
            "value",
          )!.set!.call(field, previous);
          field.dispatchEvent(new Event("input", { bubbles: true }));
        });
        await act(async () => {
          Object.getOwnPropertyDescriptor(
            HTMLInputElement.prototype,
            "value",
          )!.set!.call(field, "https://app.test/mesh-talk/pwa/#link=" + secret);
          field.dispatchEvent(new Event("input", { bubbles: true }));
        });
        expect(field.value).toBe(previous);
        expect(panel.textContent).toContain(
          i18n.t("linkDevice.rejectPrivateLink"),
        );
      }
    }
    expect(fields.every((f) => !f.value.includes(secret))).toBe(true);
    expect(fields[0].value).toBe("edited.local");
    expect(fields[2].value).toBe("https://edited.test");
    expect(panel.innerHTML).not.toContain(secret);
    const save = [...panel.querySelectorAll("button")].find(
      (b) => b.textContent === i18n.t("common.save"),
    )!;
    if (inject) {
      expect(save.disabled).toBe(true);
      await act(async () => save.click());
    }
    await closePairing();
  };
  await inspect("one", true);
  await inspect("one", false);
  await inspect("two", false);
  expect(settings.mock.calls.every(([, change]) => change === undefined)).toBe(
    true,
  );
});

it("ignores a delayed LAN restart focus request after reopening the dialog", async () => {
  const current = {
    host: "desk.local",
    enabled: true,
    running: true,
    origin: "https://app.test",
  };
  const saved = deferred<typeof current & { restartRequired: boolean }>();
  const settings = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(current)
    .mockReturnValueOnce(saved.promise);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  await act(async () =>
    [...panel.querySelectorAll("button")]
      .find((button) => button.textContent === i18n.t("common.save"))!
      .click(),
  );
  expect(settings).toHaveBeenCalledTimes(2);
  await closePairing();
  await open("web");
  const help = dialog()!.querySelector<HTMLElement>("[data-qr-help] summary")!;
  const summary = dialog()!.querySelector<HTMLElement>(
    "[data-testid=phone-gateway] summary",
  )!;
  summary.scrollIntoView = vi.fn();
  help.focus();
  await act(async () => saved.resolve({ ...current, restartRequired: true }));
  expect(document.activeElement).toBe(help);
  expect(summary.scrollIntoView).not.toHaveBeenCalled();
});

it("normalizes trusted installation URLs and rejects duplicate, ambiguous or private links", async () => {
  const current = {
    host: "desk.local",
    enabled: true,
    running: true,
    origin: "https://app.test",
  };
  const settings = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(current)
    .mockResolvedValue({
      ...current,
      origin: current.origin + ",https://preview.test:8443",
      restartRequired: true,
    });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  await act(async () =>
    panel.querySelector<HTMLButtonElement>("[data-add-origin]")!.click(),
  );
  const input = panel.querySelectorAll("input")[2];
  const typeSite = (text: string) =>
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(input, text);
      input.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const save = [...panel.querySelectorAll("button")].find(
    (button) => button.textContent === i18n.t("common.save"),
  )!;
  for (const site of [
    "https://APP.test:443/mesh-talk/pwa/",
    testPhoneInvitation("https://preview.test"),
    "https://preview.test/other",
    "http://preview.test",
    "https://user@preview.test",
    "https://%2A.test",
    "https://preview.test:65536",
    // URL canonicalization maps these full-width characters to separators.
    "https://a＊.test",
    "https://a，b.test",
    "https://a.test,https://b.test",
  ]) {
    typeSite(site);
    expect(save.disabled, site).toBe(true);
  }
  const preview = "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev";
  const addPreview = () => panel.querySelector("[data-add-preview]");
  for (const site of [preview + ".example.org", preview + ":8443"]) {
    typeSite(site);
    expect(addPreview(), site).not.toBeNull();
  }
  typeSite(preview.toUpperCase() + ":443/mesh-talk/pwa/");
  expect(addPreview()).toBeNull();
  typeSite(preview + "/other");
  expect(save.disabled).toBe(true);
  expect(addPreview()).not.toBeNull();
  expect(settings).toHaveBeenCalledOnce();
  typeSite(" https://PREVIEW.test:8443/mesh-talk/pwa/ ");
  await act(async () => save.click());
  expect(settings).toHaveBeenLastCalledWith("owner-a", [
    current.host,
    "https://app.test,https://preview.test:8443",
  ]);
  expect(
    dialog()!.querySelector("[data-gateway-status]")!.textContent,
  ).toContain(i18n.t("linkDevice.gatewayRestart"));
});

it("keeps mobile, computer and sync tasks separate and starts sync reads only on demand", async () => {
  await render();
  await open("web");
  const pane = (id: string) =>
    dialog()!.querySelector<HTMLElement>("#link-pane-" + id)!;
  expect(pane("web").hidden).toBe(false);
  expect(pane("computer").hidden).toBe(true);
  expect(pane("sync").hidden).toBe(true);
  expect(chat.getDeviceSyncStatus).not.toHaveBeenCalled();
  const switchTo = async (id: string) =>
    act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("#link-view-" + id)!
        .click(),
    );
  await switchTo("computer");
  expect(pane("web").hidden).toBe(true);
  expect(pane("computer").hidden).toBe(false);
  expect(chat.getAccountLoginSyncStatus).not.toHaveBeenCalled();
  await switchTo("sync");
  expect(pane("sync").hidden).toBe(false);
  expect(pane("computer").hidden).toBe(true);
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledTimes(1);
  expect(chat.getAccountLoginSyncStatus).toHaveBeenCalledTimes(1);
});
it("hides stale phone access after a failed refresh and offers retry", async () => {
  const saved = {
    managed: true,
    phones: ["ac".repeat(16)],
    host: "",
    origin: "",
    enabled: true,
    running: true,
  };
  vi.spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(saved)
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(saved);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const refresh = async () =>
    act(async () =>
      Array.from(panel.querySelectorAll("button"))
        .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
        .click(),
    );
  expect(panel.querySelector("[data-revoke-device]")).not.toBeNull();
  for (const open of [false, true])
    await act(async () => {
      panel.open = open;
      panel.dispatchEvent(new Event("toggle"));
    });
  expect(panel.querySelector("[data-revoke-device]")).toBeNull();
  await refresh();
  expect(panel.querySelector("[data-revoke-device]")).not.toBeNull();
});

it("loads LAN access on demand and disables only this owner's listener on restart", async () => {
  const saved = {
    managed: false,
    enabled: true,
    host: "desk.local",
    origin: "https://app.test",
    running: true,
  };
  const settings = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(saved)
    .mockResolvedValueOnce({ ...saved, enabled: false, origin: "" });
  await render();
  await open("web");
  expect(settings).not.toHaveBeenCalled();
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(settings).toHaveBeenCalledWith("owner-a", undefined);
  const buttons = Array.from(panel.querySelectorAll("button"));
  expect(
    buttons.some(
      (button) => button.textContent === i18n.t("contactVisibility.retry"),
    ),
  ).toBe(true);
  const disable = buttons.find(
    (button) => button.textContent === i18n.t("linkDevice.gatewayOff"),
  )!;
  await act(async () =>
    panel.querySelector<HTMLButtonElement>("[data-add-preview]")!.click(),
  );
  const siteCount = panel.querySelectorAll("input").length;
  await act(async () => disable.click());
  expect(panel.querySelectorAll("input")).toHaveLength(siteCount);
  expect(settings).toHaveBeenLastCalledWith("owner-a", ["", ""]);
  const status = dialog()!.querySelector("[data-gateway-status]")!;
  expect(status.textContent).toContain("LAN access will turn off");
  await act(async () => {
    await i18n.changeLanguage("zh-Hans");
  });
  expect(status.textContent).toContain("局域网接入将关闭");
});

it("identifies each web grant without using a name or an abbreviated ID to revoke it", async () => {
  const a = "abcd1234" + "a".repeat(24);
  const b = "abcd1234" + "b".repeat(24);
  const ipad = {
    platform: "ipad",
    systemVersion: "18.3",
    channel: "dev",
    version: "1.0.0",
    client: "pwa",
  } as const;
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    names: { [a]: "Study", [b]: "Study" },
    info: { [a]: ipad, [b]: ipad },
    phones: [a, b, "not-in-this-gateway"],
    revoked: [],
  });
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    managed: true,
    enabled: true,
    running: true,
    host: "",
    origin: "",
    phones: [a, b],
  });
  const revoke = vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
  await render();
  await open("web");
  expect(chat.getDeviceDirectory).not.toHaveBeenCalled();
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(chat.getDeviceDirectory).toHaveBeenCalledWith(
    "owner-a",
    "our-account",
  );
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(1);
  expect(panel.textContent).toContain("Web devices");
  expect(panel.textContent).toContain("This device ID");
  expect(panel.textContent).toContain("Study");
  expect(panel.textContent).toContain("iPadOS 18.3");
  expect(panel.textContent).toContain("Development");
  expect(panel.textContent).not.toContain("not-in-this-gateway");
  const buttons = panel.querySelectorAll<HTMLButtonElement>(
    "[data-revoke-device]",
  );
  expect(buttons).toHaveLength(2);
  expect(buttons[0].getAttribute("aria-label")).not.toBe(
    buttons[1].getAttribute("aria-label"),
  );
  await act(async () => buttons[1].click());
  expect(revoke).not.toHaveBeenCalled();
  const confirmation = panel.querySelector(
    "[data-cancel-revoke]",
  )!.parentElement!;
  expect(confirmation.textContent).toContain(b);
  expect(confirmation.textContent).not.toContain(a);
  expect(confirmation.textContent).toContain("post office");
  await act(async () => confirmation.querySelector("button")!.click());
  expect(revoke).toHaveBeenCalledWith("owner-a", b);
});

it("separates web grants, idle sync and actionable failures without inventing presence", async () => {
  const idle = { ...status("tablet"), phase: "offline" as const };
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    names: {
      tablet: "Study iPad",
      laptop: "Family laptop",
      stale: "Old tablet",
      broken: "Work Mac",
    },
    info: {},
    phones: ["tablet"],
    revoked: ["stale"],
  });
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([
    idle,
    { ...idle, device_id: "laptop" },
    { ...idle, device_id: "stale" },
    {
      ...idle,
      device_id: "broken",
      pending_attachments: 2,
      error: "retry needed",
    },
  ]);
  await render();
  await open("sync");
  const pane = dialog()!.querySelector("#link-pane-sync")!;
  expect(pane.textContent).toContain("Sync with this computer");
  expect(pane.textContent).not.toContain("Old tablet");
  expect(pane.textContent).not.toContain("Offline");
  expect(pane.querySelector("[data-idle-sync]")?.textContent).toContain(
    "Family laptop",
  );
  expect(pane.querySelector("[data-idle-sync]")?.textContent).not.toContain(
    "Study iPad",
  );
  expect(pane.querySelector("[data-web-sync]")?.textContent).toContain(
    "Study iPad",
  );
  const issue = pane.querySelector('[data-sync-device="broken"]')!;
  expect(issue.textContent).toContain("Work Mac");
  expect(issue.textContent).toContain("2 attachments pending");
  expect(issue.textContent).toContain("retry needed");
  expect(issue.closest("details")).toBeNull();
});

it("discards retired names and keeps device IDs available when a directory read fails", async () => {
  const old = deferred<Awaited<ReturnType<typeof chat.getDeviceDirectory>>>();
  vi.mocked(chat.getDeviceDirectory)
    .mockReturnValueOnce(old.promise)
    .mockRejectedValueOnce(new Error("names unavailable"));
  await render();
  await open("sync");
  await replaceSession("owner-b", 2, "sync");
  await act(async () =>
    old.resolve({
      names: { "new-device": "Private name" },
      info: {},
      phones: [],
      revoked: [],
    }),
  );
  expect(dialog()!.textContent).not.toContain("Private name");
  expect(dialog()!.textContent).toContain("Linked device");
  expect(dialog()!.textContent).toContain("Device ID");
  expect(dialog()!.textContent).toContain("new-device");
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(2);
});

it("opens the requested phone's current grant without acting on a similarly named device", async () => {
  const device = "ad".repeat(16);
  vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    managed: true,
    enabled: true,
    running: true,
    host: "",
    origin: "",
    phones: ["aa".repeat(16), device],
  });
  const revoke = vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
  await render(device);
  await act(async () =>
    host
      .querySelector<HTMLButtonElement>('[data-testid="phone-access-link"]')!
      .click(),
  );
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  expect(panel.open).toBe(true);
  await act(async () => {
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(
    panel
      .querySelector("[data-cancel-revoke]")!
      .parentElement!.querySelector("code")!.textContent,
  ).toBe(device);
  expect(revoke).not.toHaveBeenCalled();
});
it.each(["reject", "verified"])(
  "reveals the delayed revocation result after collapse (%s)",
  async (outcome) => {
    const device = "da".repeat(16);
    const inventory = {
      managed: true,
      host: "",
      origin: "",
      enabled: true,
      running: true,
      phones: [device],
    };
    const read = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockResolvedValue(inventory);
    const result = deferred<boolean>();
    vi.spyOn(chat, "revokePhoneAccess").mockReturnValueOnce(result.promise);
    await render();
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    const toggle = (open: boolean) =>
      act(async () => {
        panel.open = open;
        panel.dispatchEvent(new Event("toggle"));
      });
    await toggle(true);
    await act(async () =>
      panel.querySelector<HTMLButtonElement>("[data-revoke-device]")!.click(),
    );
    await act(async () => panel.querySelector("button")!.click());
    await toggle(false);
    const summary = panel.querySelector("summary")!;
    summary.focus();
    read.mockResolvedValue({ ...inventory, phones: [] });
    await act(async () => {
      if (outcome === "reject") result.reject(new Error("revoke failed"));
      else result.resolve(true);
    });
    expect(panel.open).toBe(true);
    await act(async () => {
      panel.dispatchEvent(new Event("toggle"));
    });
    expect(panel.textContent).toContain(
      outcome === "reject"
        ? "revoke failed"
        : i18n.t("linkDevice.gatewayRemoved"),
    );
    expect(document.activeElement).toBe(summary);
    expect(read).toHaveBeenCalledTimes(outcome === "reject" ? 1 : 2);
    if (outcome === "reject")
      expect(panel.querySelector("[data-cancel-revoke]")).not.toBeNull();
  },
);

it("requires confirmation before revoking a launcher-managed phone", async () => {
  const device = "ac".repeat(16);
  const inventory = vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    managed: true,
    phones: [device],
    host: "",
    origin: "",
    enabled: true,
    running: true,
  });
  const revoke = vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const click = async () =>
    act(async () => panel.querySelector("button")!.click());
  await click();
  expect(revoke).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(
    panel.querySelector("[data-cancel-revoke]"),
  );
  await act(async () => {
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  expect(document.activeElement).toBe(
    panel.querySelector("[data-revoke-device]"),
  );
  await click();
  revoke.mockResolvedValueOnce(false);
  await click();
  expect(panel.textContent).toContain(device);
  expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayStillActive"));
  inventory.mockResolvedValue({
    managed: true,
    phones: [],
    host: "",
    origin: "",
    enabled: true,
    running: true,
  });
  await click();
  await click();
  expect(revoke).toHaveBeenCalledWith("owner-a", device);
  expect(panel.querySelector("[data-revoke-device]")).toBeNull();
  expect(panel.querySelector('[role="status"]')?.textContent).toContain(device);
});
it.each(["restored", "failed"])(
  "retires a prior removal notice when the next grant check is %s",
  async (outcome) => {
    const active = {
      managed: true,
      enabled: true,
      running: true,
      host: "",
      origin: "",
      phones: ["phone"],
    };
    const inventory = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockResolvedValueOnce(active)
      .mockResolvedValueOnce({ ...active, phones: [] });
    vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
    await render();
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    for (const selector of [
      "[data-revoke-device]",
      "[data-web-grants] button",
    ]) {
      await act(async () =>
        panel.querySelector<HTMLButtonElement>(selector)!.click(),
      );
    }
    expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayRemoved"));
    if (outcome === "restored") inventory.mockResolvedValueOnce(active);
    else inventory.mockRejectedValueOnce(new Error("offline"));
    await act(async () =>
      notifySyncInvalidation({
        owner: "owner-a",
        kind: "state",
        scope: "documents",
      }),
    );
    expect(panel.textContent).not.toContain(
      i18n.t("linkDevice.gatewayRemoved"),
    );
    if (outcome === "restored")
      expect(panel.querySelector("[data-revoke-device]")).not.toBeNull();
    else
      expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayUnknown"));
  },
);
it("clears a prior device's revocation result before confirming a different grant", async () => {
  const first = "ad".repeat(16),
    second = "be".repeat(16);
  const value = {
    managed: true,
    enabled: true,
    running: true,
    host: "pc.local",
    origin: "",
  };
  vi.spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce({ ...value, phones: [first, second] })
    .mockResolvedValueOnce({ ...value, phones: [second] });
  vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  const click = () => act(async () => panel.querySelector("button")!.click());
  await click();
  await click();
  expect(panel.querySelector('[role="status"]')?.textContent).toContain(first);
  await click();
  expect(panel.textContent).not.toContain(i18n.t("linkDevice.gatewayRemoved"));
  expect(panel.textContent).not.toContain(first);
  expect(panel.querySelector("[data-cancel-revoke]")).not.toBeNull();
});
it("recovers a failed phone inventory and saves the normalized endpoint only on request", async () => {
  const gateway = {
    managed: false,
    enabled: true,
    host: "desk.local",
    origin: "https://app.test",
    running: true,
    phones: ["phone"],
  };
  const inventory = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockRejectedValueOnce(new Error("unavailable"))
    .mockResolvedValueOnce(gateway)
    .mockResolvedValue({
      ...gateway,
      host: "office.local",
      origin: "https://new.test",
    });
  const revoke = vi
    .spyOn(chat, "revokePhoneAccess")
    .mockRejectedValueOnce(new Error("revoke failed"));
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  expect(panel.textContent).toContain("unavailable");
  const press = (text: string) =>
    act(async () =>
      Array.from(panel.querySelectorAll("button"))
        .find((b) => b.textContent === i18n.t(text))!
        .click(),
    );
  await press("contactVisibility.retry");
  const [host, origin] = panel.querySelectorAll("input");
  for (const [field, value] of [
    [host, " OFFICE.local "],
    [origin, " https://new.test "],
  ] as const) {
    act(() => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(field, value);
      field.dispatchEvent(new Event("input", { bubbles: true }));
    });
  }
  expect(inventory).toHaveBeenCalledTimes(2);
  await press("common.save");
  expect(inventory).toHaveBeenLastCalledWith("owner-a", [
    "office.local",
    "https://new.test",
  ]);
  expect(host.value).toBe("office.local");
  expect(origin.value).toBe("https://new.test");
  expect(panel.textContent).toContain(i18n.t("linkDevice.gatewaySaved"));
  const select = () =>
    act(async () =>
      panel.querySelector<HTMLButtonElement>("[data-revoke-device]")!.click(),
    );
  await select();
  await press("common.cancel");
  expect(revoke).not.toHaveBeenCalled();
  await select();
  await press("linkDevice.gatewayRevoke");
  expect(panel.textContent).toContain("revoke failed");
  expect(panel.textContent).toContain("phone");
});

async function closePairing() {
  const close = [...dialog()!.querySelectorAll("button")].find(
    (b) => b.textContent === "Close",
  )!;
  await act(async () => close.click());
  expect(dialog()).toBeNull();
}

it("holds a category write across launchers and prepares the next invitation with the saved choices", async () => {
  const save = deferred<DeviceSyncPolicy>();
  vi.mocked(chat.setDeviceSyncCategory).mockReturnValueOnce(save.promise);
  await render();
  await open("sync");
  await act(async () => historySwitch().click());
  await closePairing();
  await render(undefined, "other-launcher");
  await open("sync");
  expect(historySwitch().disabled).toBe(true);
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-computer")!.click(),
  );
  await showCode();
  expect(chat.startLinking).not.toHaveBeenCalled();
  vi.mocked(chat.getDeviceSyncPolicy).mockResolvedValue(policy(true));
  await act(async () => save.resolve(policy(true)));
  expect(historySwitch().getAttribute("aria-checked")).toBe("true");
  await showCode();
  expect(chat.startLinking).toHaveBeenCalledWith(
    false,
    expect.any(Function),
    expect.any(Function),
  );
  expect(publishDraftsBeforeLink).toHaveBeenCalledWith("owner-a");
});

it("reloads category policy when a write completes after reopening and clears a stale sync failure", async () => {
  const save = deferred<DeviceSyncPolicy>();
  vi.mocked(chat.getDeviceSyncStatus).mockRejectedValueOnce(
    new Error("status offline"),
  );
  vi.mocked(chat.setDeviceSyncCategory).mockReturnValueOnce(save.promise);
  await render();
  await open("sync");
  expect(dialog()!.textContent).toContain("status offline");
  await act(async () => historySwitch().click());
  await closePairing();
  await open("sync");
  expect(dialog()!.textContent).not.toContain("status offline");
  vi.mocked(chat.getDeviceSyncPolicy).mockResolvedValueOnce(policy(true));
  await act(async () => save.resolve(policy(true)));
  expect(chat.getDeviceSyncPolicy).toHaveBeenCalledTimes(3);
  expect(historySwitch().getAttribute("aria-checked")).toBe("true");
});

it("clears a departed contact and keeps cancellation failure and retry out of chat", async () => {
  pairingPeer(true);
  const peer = { ...useChat.getState().peers[0], user_id: "ab".repeat(16) };
  useChat.setState({ peers: [peer] });
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
  vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("cancel failed"));
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () => vi.dynamicImportSettled());
  const select = dialog()!.querySelector("select")!;
  await act(async () => {
    select.value = peer.user_id;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(select.value).toBe(peer.user_id);
  expect(
    dialog()!.querySelector("[data-phone-contact]")?.textContent,
  ).toContain(peer.user_id);
  await act(async () => useChat.setState({ peers: [] }));
  expect(dialog()!.querySelector("[data-phone-contact]")).toBeNull();
  expect(dialog()!.querySelector("select")).toBeNull();
  await act(async () => useChat.setState({ peers: [peer] }));
  expect(dialog()!.querySelector("select")!.value).toBe("");
  await act(async () => useChat.setState({ error: "unrelated send failure" }));
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === "Close")!
      .click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(useChat.getState().error).toBe("unrelated send failure");
  expect(dialog()!.querySelector('[data-testid="phone-qr"]')).toBeNull();
  expect(dialog()!.querySelector('[role="alert"]')?.textContent).toContain(
    i18n.t("linkDevice.cancelFailed"),
  );
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
      .click(),
  );
  expect(chat.stopLinking).toHaveBeenCalledTimes(2);
  expect(dialog()).toBeNull();
  expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
  expect(useChat.getState().error).toBe("unrelated send failure");
});

it("requires a feedback provider only for an authenticated pairing host", async () => {
  const { renderToStaticMarkup } = await import("react-dom/server");
  await expect(async () => {
    await act(async () => root.render(createElement(LinkDeviceDialog)));
  }).rejects.toThrow("requires PairingFeedbackProvider");
  useAuth.setState({ user: null });
  expect(renderToStaticMarkup(createElement(LinkDeviceDialog))).toBe("");
});

it("suppresses duplicate activation and retires a pairing code when snapshot preparation crosses its deadline", async () => {
  await render();
  await open();
  vi.useFakeTimers();
  await chooseFullSync();
  const pending = deferred<void>();
  vi.mocked(publishContactsBeforeLink).mockReturnValueOnce(pending.promise);
  const button = dialog()!.querySelector<HTMLButtonElement>(
    "[data-testid=link-show-code]",
  )!;
  await act(async () => {
    button.click();
    button.click();
  });
  expect(chat.startLinking).toHaveBeenCalledOnce();
  await act(async () => vi.advanceTimersByTimeAsync(120001));
  await act(async () => pending.resolve());
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.codeExpired"));
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
});

it("rechecks the invitation after confirmation even if the expiry timer cannot fire", async () => {
  const { useSettings } = await import("@/store/settings");
  const privacy = useSettings.getState().privacy;
  useSettings.setState({
    privacy: { ...privacy, confirm_sensitive_copy: true },
  });
  const clipboard = Object.getOwnPropertyDescriptor(navigator, "clipboard");
  const writeText = vi.fn();
  Object.defineProperty(navigator, "clipboard", {
    configurable: true,
    value: { writeText },
  });
  try {
    await render();
    await open();
    vi.useFakeTimers();
    await showCode();
    const confirm = vi.spyOn(window, "confirm").mockImplementation(() => {
      vi.setSystemTime(Date.now() + 120001);
      return true;
    });
    const button = dialog()!
      .querySelector("[data-testid=pairing-code]")!
      .closest("button")!;
    await act(async () => button.click());
    expect(confirm).toHaveBeenCalledOnce();
    expect(writeText).not.toHaveBeenCalled();
    expect(dialog()!.textContent).not.toContain(i18n.t("common.copied"));
  } finally {
    useSettings.setState({ privacy });
    if (clipboard) Object.defineProperty(navigator, "clipboard", clipboard);
    else Reflect.deleteProperty(navigator, "clipboard");
  }
});

it("allows copies only before the deadline even if the expiry timer is delayed", async () => {
  const clipboard = await import("@/lib/sensitiveClipboard");
  const copy = vi.spyOn(clipboard, "copySensitiveText").mockResolvedValue(true);
  await render();
  await open();
  vi.useFakeTimers();
  await showCode();
  const button = dialog()!
    .querySelector("[data-testid=pairing-code]")!
    .closest("button")!;
  await act(async () => button.click());
  expect(copy).toHaveBeenCalledWith(
    "new-code",
    expect.any(String),
    undefined,
    expect.any(Function),
  );
  vi.setSystemTime(Date.now() + 120001);
  await act(async () => button.click());
  expect(copy).toHaveBeenCalledOnce();
  await act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.codeExpired"));
});

it.each(["canceled", "rejected"] as const)(
  "conceals a computer invitation until cancellation is %s and allows a clean reopen",
  async (outcome) => {
    await render();
    await open();
    await showCode();
    const stop = deferred<void>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    const close = [...dialog()!.querySelectorAll("button")].find(
      (b) => b.textContent === "Close",
    )!;
    await act(async () => close.click());
    expect(dialog()!.querySelector('[data-testid="pairing-code"]')).toBeNull();
    expect(dialog()!.querySelector('[role="status"]')).toBeTruthy();
    await act(async () => {
      if (outcome === "rejected") stop.reject(new Error("offline"));
      else stop.resolve();
    });
    if (outcome === "rejected") {
      expect(dialog()!.textContent).toContain(
        i18n.t("linkDevice.cancelFailed"),
      );
      expect(
        dialog()!.querySelector('[data-testid="pairing-code"]'),
      ).toBeNull();
      await act(async () =>
        [...dialog()!.querySelectorAll("button")]
          .find((b) => b.textContent === i18n.t("contactVisibility.retry"))!
          .click(),
      );
    }
    expect(dialog()).toBeNull();
    await open();
    expect(dialog()!.textContent).not.toContain(
      i18n.t("linkDevice.cancelFailed"),
    );
    expect(
      dialog()!.querySelector("[data-testid=link-show-code]"),
    ).not.toBeNull();
  },
);

it("stops an issued phone code if the dialog closes while waiting for the host", async () => {
  await QRCodeSVG.warm();
  const pending = deferred<string>();
  const issue = vi
    .spyOn(chat, "startPhoneLinking")
    .mockReturnValueOnce(pending.promise);
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  expect(issue).toHaveBeenCalledOnce();
  await closePairing();
  await act(async () => pending.resolve(phoneInvitation));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()).toBeNull();
});
it("keeps phone revocation retryable after a canceled challenge, then reports a host failure", async () => {
  const phone = "aa".repeat(16);
  const cancel = {
    kind: "authentication-canceled",
    message: "canceled challenge",
  };
  const inventory = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockRejectedValueOnce(cancel)
    .mockResolvedValue({
      managed: true,
      phones: [phone],
      host: "",
      origin: "",
      enabled: true,
      running: true,
    });
  const revoke = vi
    .spyOn(chat, "revokePhoneAccess")
    .mockRejectedValueOnce(cancel)
    .mockRejectedValueOnce(new Error("host unavailable"));
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  const expand = (open: boolean) =>
    act(async () => {
      panel.open = open;
      panel.dispatchEvent(new Event("toggle"));
    });
  await expand(true);
  expect(panel.textContent).not.toContain("canceled challenge");
  await expand(false);
  await expand(true);
  expect(inventory).toHaveBeenCalledTimes(2);
  const click = () => act(async () => panel.querySelector("button")!.click());
  await click();
  await click();
  expect(panel.textContent).not.toContain("canceled challenge");
  await click();
  expect(revoke).toHaveBeenCalledTimes(2);
  expect(panel.textContent).toContain("host unavailable");
  expect(panel.textContent).toContain(phone);
});

it("clears an expired phone invitation without retaining an absent fingerprint", async () => {
  await QRCodeSVG.warm();
  vi.useFakeTimers();
  vi.spyOn(chat, "startPhoneLinking").mockResolvedValue(phoneInvitation);
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () => vi.advanceTimersByTimeAsync(120000));
  expect(dialog()!.querySelector("[data-testid=phone-root]")).toBeNull();
  expect(dialog()!.querySelector("[data-testid=link-phone]")).not.toBeNull();
});

it("checks LAN readiness only when the welcome shortcut opens and never issues a code during setup", async () => {
  const settings = vi.spyOn(chat, "phoneGatewaySettings").mockResolvedValue({
    enabled: false,
    running: false,
    host: "desk.local",
    origin: "",
  });
  const start = vi.spyOn(chat, "startPhoneLinking");
  await act(async () =>
    root.render(
      createElement(PairingFeedbackProvider, {
        children: createElement(LinkDeviceDialog, { welcome: true }),
      }),
    ),
  );
  expect(settings).not.toHaveBeenCalled();
  const trigger = host.querySelector<HTMLButtonElement>(
    '[data-testid="welcome-link-phone"]',
  )!;
  expect(trigger?.textContent).toBe("Connect a phone");
  await act(async () => trigger.click());
  expect(settings).toHaveBeenCalledExactlyOnceWith("owner-a", undefined);
  expect(
    dialog()!.querySelector<HTMLButtonElement>('[data-testid="link-phone"]')!
      .disabled,
  ).toBe(true);
  const setup =
    dialog()!.querySelector<HTMLButtonElement>("[data-setup-phone]")!;
  await act(async () => setup.click());
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  expect(panel.open).toBe(true);
  expect(document.activeElement).toBe(panel.querySelector("summary"));
  expect(start).not.toHaveBeenCalled();
  expect(settings.mock.calls.every(([, change]) => !change)).toBe(true);
});

it("reveals a rejected gateway save after collapse and guards recovery sign-out until edits are discarded", async () => {
  const gateway = {
    host: "desk.local",
    origin: "https://example.test",
    running: true,
    enabled: true,
  };
  const save = deferred<typeof gateway>();
  vi.spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(gateway)
    .mockReturnValueOnce(save.promise)
    .mockResolvedValue(gateway);
  const stop = deferred<void>();
  vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  const toggle = async (open: boolean) =>
    act(async () => {
      panel.open = open;
      panel.dispatchEvent(new Event("toggle"));
    });
  await toggle(true);
  const input = panel.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, "new.local");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () =>
    [...panel.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("common.save"))!
      .click(),
  );
  await toggle(false);
  await act(async () => save.reject(new Error("Save rejected")));
  expect(panel.open).toBe(true);
  expect(panel.textContent).toContain("Save rejected");
  expect(panel.querySelector("input")!.value).toBe("new.local");
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-computer")!.click(),
  );
  await showCode();
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
      .click(),
  );
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-dismiss-pending]")!
      .click(),
  );
  await open();
  const recovery = dialog()!.querySelector<HTMLButtonElement>(
    "[data-stop-recovery] button",
  )!;
  expect(recovery.disabled).toBe(true);
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-discard-gateway]")!
      .click(),
  );
  expect(recovery.disabled).toBe(false);
  await act(async () => stop.resolve());
});

it.each([
  "conflict",
  "load",
  "files",
  "rejected",
  "pending",
  "transfer",
  "sendFailed",
])(
  "keeps the active login when a draft flush leaves %s to resolve",
  async (reason) => {
    const initial = useDrafts.getState();
    const logout = vi
      .spyOn(useAuth.getState(), "logout")
      .mockResolvedValue(undefined);
    try {
      await render();
      await open();
      useDrafts.setState({
        error: reason === "load" || reason === "conflict" ? reason : null,
        pending: reason === "pending" ? { chat: true } : {},
        recovery: new Map([
          [
            "chat",
            {
              files:
                reason === "files"
                  ? [{ file: new File([], "example.txt"), key: 1 }]
                  : [],
              transfer: reason === "transfer" ? Symbol("upload") : undefined,
              sendFailed: reason === "sendFailed",
              rejected: reason === "rejected" ? [{ text: "unsent" }] : [],
            },
          ],
        ]),
      });
      await act(async () => signOutToPair().click());
      expect(logout).not.toHaveBeenCalled();
      expect(dialog()!.textContent).toContain(
        i18n.t(
          reason === "load" || reason === "conflict"
            ? "linkDevice.resolveDrafts"
            : "linkDevice.pendingMessages",
        ),
      );
      useDrafts.setState({ error: null, pending: {}, recovery: new Map() });
      await act(async () => signOutToPair().click());
      expect(logout).toHaveBeenCalledExactlyOnceWith("pair");
    } finally {
      logout.mockRestore();
      useDrafts.setState(initial);
    }
  },
);

it.each(["computer", "web"] as const)(
  "dismisses only a consumed %s invitation and never revokes it on unmount",
  async (pane) => {
    await QRCodeSVG.warm();
    const phone = vi
      .spyOn(chat, "startPhoneLinking")
      .mockResolvedValue(phoneInvitation);
    await render();
    await open(pane);
    if (pane === "computer") await showCode();
    else
      await act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
          .click(),
      );
    const receipt =
      pane === "computer"
        ? vi.mocked(chat.startLinking).mock.calls[0][1]!
        : phone.mock.calls[0][0]!;
    expect(
      dialog()!.querySelector(
        pane === "computer"
          ? "[data-testid=pairing-code]"
          : "[data-testid=phone-qr]",
      ),
    ).not.toBeNull();
    await act(async () => receipt(true));
    expect(dialog()).toBeNull();
    expect(
      document.querySelector("[data-testid=pairing-notice]")?.textContent,
    ).toBe(
      i18n.t(
        pane === "computer"
          ? "linkDevice.computerAccepted"
          : "linkDevice.phoneAccepted",
      ),
    );
    await open();
    expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
    await showCode();
    await act(async () => receipt(true));
    expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
    expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeTruthy();
    expect(chat.stopLinking).not.toHaveBeenCalled();
    await act(async () =>
      vi.mocked(chat.startLinking).mock.calls.slice(-1)[0][1]!(true),
    );
    await act(async () => root.render(null));
    expect(chat.stopLinking).not.toHaveBeenCalled();
  },
);

it("never renders a consumed code when the receipt beats the invoke reply", async () => {
  const pending = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(pending.promise);
  await render();
  await open();
  await showCode();
  await act(async () => vi.mocked(chat.startLinking).mock.calls[0][1]!(true));
  expect(dialog()).toBeNull();
  await open();
  await act(async () => pending.resolve("already-used"));
  expect(dialog()!.textContent).not.toContain("already-used");
  expect(chat.stopLinking).not.toHaveBeenCalled();
});

it("ignores late receipts after cancel and login replacement, even in the same dialog visit", async () => {
  await render();
  await open();
  await showCode();
  const first = vi.mocked(chat.startLinking).mock.calls[0][1]!;
  await act(async () =>
    [...dialog()!.querySelectorAll("button")]
      .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
      .click(),
  );
  await showCode();
  const second = vi.mocked(chat.startLinking).mock.calls[1][1]!;
  await act(async () => first(true));
  expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeTruthy();
  await replaceSession("owner-a", 2);
  await showCode();
  await act(async () => second(true));
  expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeTruthy();
  expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
});

it.each(["computer", "web"] as const)(
  "removes an invalidated %s code immediately and offers a fresh one",
  async (pane) => {
    await QRCodeSVG.warm();
    const phone = vi
      .spyOn(chat, "startPhoneLinking")
      .mockResolvedValue(phoneInvitation);
    await render();
    await open(pane);
    const generate = () =>
      dialog()!.querySelector<HTMLButtonElement>(
        pane === "computer"
          ? "[data-testid=link-show-code]"
          : "[data-testid=link-phone]",
      )!;
    await act(async () => generate().click());
    const receipt =
      pane === "computer"
        ? vi.mocked(chat.startLinking).mock.calls[0][1]!
        : phone.mock.calls[0][0]!;
    await act(async () => receipt(false));
    expect(
      dialog()?.querySelector(
        "[data-testid=phone-qr],[data-testid=pairing-code],[data-testid=computer-qr],[role=timer]",
      ),
    ).toBeNull();
    expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
    expect(dialog()!.textContent).toContain(i18n.t("linkDevice.invalidated"));
    expect(generate().disabled).toBe(false);
    expect(chat.stopLinking).not.toHaveBeenCalled();
    await act(async () => generate().click());
    await act(async () => receipt(false));
    expect(
      dialog()!.querySelector(
        "[data-testid=phone-qr],[data-testid=pairing-code]",
      ),
    ).toBeTruthy();
  },
);

it("distinguishes same-name sync devices before expansion and keeps the full ID inside", async () => {
  const ids = ["aa".repeat(13) + "cccccc", "bb".repeat(13) + "cccccc"];
  vi.mocked(chat.getDeviceDirectory).mockResolvedValue({
    names: Object.fromEntries(ids.map((id) => [id, "Work PC"])),
    info: {},
    phones: [],
    revoked: [],
  });
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue(
    ids.map((id) => status(id)),
  );
  await render();
  await open("sync");
  for (const id of ids) {
    const row = dialog()!.querySelector(`[data-sync-device="${id}"]`)!;
    expect(row.querySelector("summary")!.textContent).toContain("Work PC");
    expect(row.querySelector("summary")!.textContent).toContain(id);
    expect(row.querySelector("code")!.textContent).toBe(id);
  }
});

it.each([true, false])(
  "retires the receipt before cleaning up an unpublished code (%s)",
  async (authorized) => {
    vi.mocked(chat.getDeviceSyncPolicy).mockResolvedValue({
      ...policy(),
      appearance: true,
    });
    vi.mocked(publishAppearanceBeforeLink).mockRejectedValueOnce(
      new Error("failed snapshot"),
    );
    await render();
    await open();
    await showCode();
    const stale = vi.mocked(chat.startLinking).mock.calls[0][1]!;
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeNull();
    await showCode();
    const qr = dialog()!.querySelector("[data-testid=computer-qr]");
    expect(qr).not.toBeNull();
    const focus = document.activeElement;
    await act(async () => stale(authorized));
    expect(dialog()?.querySelector("[data-testid=computer-qr]")).toBe(qr);
    expect(document.activeElement).toBe(focus);
    expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
  },
);

it.each(["receipt first", "stop reply first", "withdrawn"] as const)(
  "settles concurrent authorization and withdrawal once (%s)",
  async (order) => {
    const stop = deferred<boolean>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open();
    await showCode();
    const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
        .click(),
    );
    expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeNull();
    if (order === "receipt first") await act(async () => receipt(true));
    if (order === "stop reply first") vi.useFakeTimers();
    await act(async () => stop.resolve(order === "withdrawn"));
    if (order === "stop reply first") {
      await act(async () => vi.advanceTimersByTimeAsync(9_000));
      expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
      expect(
        dialog()?.querySelector("[data-testid=link-show-code]"),
      ).toBeNull();
      expect(dialog()?.textContent).toContain(
        i18n.t("linkDevice.reviewDevices"),
      );
      expect(dialog()?.textContent).not.toContain(
        i18n.t("linkDevice.cancelProgress"),
      );
    }
    await act(async () => receipt(true));
    if (order === "withdrawn") {
      expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
      expect(
        dialog()?.querySelector("[data-testid=link-show-code]"),
      ).toBeTruthy();
    } else {
      expect(dialog()).toBeNull();
      expect(
        document.querySelectorAll("[data-testid=pairing-notice]"),
      ).toHaveLength(1);
    }
    expect(chat.stopLinking).toHaveBeenCalledOnce();
  },
);

it("preserves phone invalidation advice across an attempted computer issuance", async () => {
  await QRCodeSVG.warm();
  const phone = vi
    .spyOn(chat, "startPhoneLinking")
    .mockResolvedValue(phoneInvitation);
  vi.mocked(chat.startLinking).mockRejectedValueOnce({
    kind: "authentication-canceled",
  });
  await render();
  await open("web");
  await act(async () =>
    dialog()!
      .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
      .click(),
  );
  await act(async () => phone.mock.calls[0][0]!(false));
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-computer")!.click(),
  );
  await showCode();
  await act(async () =>
    dialog()!.querySelector<HTMLButtonElement>("#link-view-web")!.click(),
  );
  expect(dialog()!.textContent).toContain(i18n.t("linkDevice.invalidated"));
});

it.each([true, false])(
  "finishes authenticated snapshots before issuing a code (ready %s)",
  async (ready) => {
    const issued = vi.fn();
    const pending = deferred<void>();
    vi.mocked(publishAppearanceBeforeLink).mockReturnValueOnce(pending.promise);
    vi.mocked(chat.startLinking).mockImplementationOnce(
      async (_all, _receipt, prepare) => {
        await prepare!();
        issued();
        return "new-code";
      },
    );
    await render();
    await open();
    await chooseFullSync();
    await showCode();
    expect(publishAppearanceBeforeLink).toHaveBeenCalledOnce();
    expect(issued).not.toHaveBeenCalled();
    expect(dialog()!.querySelector("[data-testid=pairing-code]")).toBeNull();
    await act(async () => {
      if (ready) pending.resolve();
      else pending.reject(new Error("snapshot failed"));
    });
    expect(issued).toHaveBeenCalledTimes(ready ? 1 : 0);
    expect(publishAppearanceBeforeLink).toHaveBeenCalledOnce();
    expect(publishContactsBeforeLink).toHaveBeenCalledTimes(ready ? 1 : 0);
    expect(!!dialog()!.querySelector("[data-testid=pairing-code]")).toBe(ready);
    expect(chat.stopLinking).not.toHaveBeenCalled();
  },
);

it.each([false, true])(
  "hides the QR at expiry and honors a delayed authorization only if withdrawal lost (%s)",
  async (withdrawn) => {
    vi.useFakeTimers();
    const reply = deferred<string>();
    vi.mocked(chat.startLinking).mockReturnValueOnce(reply.promise);
    vi.mocked(chat.stopLinking).mockResolvedValueOnce(withdrawn);
    await render();
    await open();
    await showCode();
    const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    await act(async () => reply.resolve("new-code"));
    expect(dialog()!.querySelector("[data-testid=computer-qr]")).not.toBeNull();
    await act(async () => vi.advanceTimersByTimeAsync(119000));
    expect(dialog()!.querySelector("[data-testid=computer-qr]")).toBeNull();
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    await act(async () => {
      receipt(true);
      receipt(true);
    });
    expect(!!dialog()).toBe(withdrawn);
    expect(
      document.querySelectorAll("[data-testid=pairing-notice]"),
    ).toHaveLength(withdrawn ? 0 : 1);
    expect(chat.stopLinking).toHaveBeenCalledOnce();
  },
);

it("keeps the new pane and its keyboard focus when authorization arrives after expiry", async () => {
  vi.useFakeTimers();
  const reply = deferred<string>();
  vi.mocked(chat.startLinking).mockReturnValueOnce(reply.promise);
  vi.mocked(chat.stopLinking).mockResolvedValueOnce(false);
  await render();
  await open();
  await showCode();
  const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
  await act(async () => vi.advanceTimersByTimeAsync(1000));
  await act(async () => reply.resolve("new-code"));
  await act(async () => vi.advanceTimersByTimeAsync(119000));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  const sync = dialog()!.querySelector<HTMLButtonElement>("#link-view-sync")!;
  sync.focus();
  await act(async () => sync.click());
  await act(async () => receipt(true));
  expect(sync.isConnected).toBe(true);
  expect(sync.getAttribute("aria-pressed")).toBe("true");
  expect(document.activeElement).toBe(sync);
  const notice = document.querySelector("[data-testid=pairing-notice]")!;
  expect(notice.textContent).toContain(i18n.t("linkDevice.computerAccepted"));
  expect(notice.querySelector(".action-success")).toBeNull();
});

it("refreshes names and revocations without changing IDs and discards a superseded directory read", async () => {
  const id = "aa".repeat(16);
  const snapshot = (name: string, revoked: string[] = []) => ({
    names: { [id]: name },
    revoked,
    phones: [],
    info: {},
  });
  const late = deferred<ReturnType<typeof snapshot>>();
  vi.mocked(chat.getDeviceSyncStatus).mockResolvedValue([status(id)]);
  vi.mocked(chat.getAccountLoginSyncStatus).mockResolvedValue({
    account_id: "our-account",
    available_revision: 7,
    applied_revision: 6,
    devices: [
      {
        device_id: id,
        phase: "retry_scheduled",
        revision: 6,
        failure: "timeout",
        attempts: 2,
        retry_delay_ms: 5000,
      },
    ],
  });
  vi.mocked(chat.getDeviceDirectory)
    .mockResolvedValueOnce(snapshot("Home"))
    .mockReturnValueOnce(late.promise)
    .mockResolvedValueOnce(snapshot("Work"))
    .mockResolvedValueOnce(snapshot("Work", [id]))
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce(snapshot("Restored"));
  const invalidate = (owner = "owner-a") =>
    notifySyncInvalidation({ owner, kind: "state", scope: "documents" });
  await render();
  await open("sync");
  const row = () => dialog()!.querySelector(`[data-sync-device="${id}"]`);
  expect(row()?.textContent).toContain("Home");
  await act(async () => invalidate("owner-b"));
  expect(chat.getDeviceDirectory).toHaveBeenCalledOnce();
  await act(async () => {
    invalidate();
    invalidate();
    invalidate();
  });
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(2);
  await act(async () => late.resolve(snapshot("Obsolete")));
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(3);
  expect(row()?.textContent).toContain("Work");
  await act(async () => invalidate());
  const login = () =>
    dialog()!.querySelector('[data-testid="account-login-sync-status"]')!
      .textContent;
  expect(row()).toBeNull();
  expect(login()).not.toContain("Keep both apps open");
  await act(async () => invalidate());
  expect(row()).toBeNull();
  expect(login()).not.toContain("Keep both apps open");
  await act(async () => invalidate());
  expect(row()?.textContent).toContain("Restored");
  expect(login()).toContain("Keep both apps open");
  expect(chat.getDeviceSyncStatus).toHaveBeenCalledOnce();
});

it.each([
  "receipt first",
  "stop first",
  "retry",
  "withdrawn",
  "denied",
  "replaced",
] as const)(
  "keeps the exact authorization result after dismissal (%s)",
  async (order) => {
    const stop = deferred<boolean>();
    if (order === "retry")
      vi.mocked(chat.stopLinking).mockRejectedValueOnce(new Error("offline"));
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open();
    await showCode();
    const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
        .click(),
    );
    await closePairing();
    expect(dialog()).toBeNull();
    await open("web");
    if (order === "retry")
      await act(async () =>
        dialog()!
          .querySelector<HTMLButtonElement>("[data-retry-stop]")!
          .click(),
      );
    const view = dialog();
    const notice = () => document.querySelector("[data-testid=pairing-notice]");
    if (order === "replaced")
      await act(async () => useAuth.setState({ generation: 2 }));
    if (order === "receipt first") await act(async () => receipt(true));
    await act(async () => stop.resolve(order === "withdrawn"));
    if (order === "stop first" || order === "retry") {
      expect(notice()?.textContent).toContain(
        i18n.t("linkDevice.reviewDevices"),
      );
      expect(
        dialog()!.querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
          .disabled,
      ).toBe(true);
    }
    await act(async () => receipt(order !== "denied"));
    if (order === "replaced" || order === "withdrawn" || order === "denied")
      expect(notice()).toBeNull();
    else {
      expect(dialog()).toBe(view);
      expect(notice()?.textContent).toContain(
        i18n.t("linkDevice.computerAccepted"),
      );
      await act(async () => notice()!.querySelector("button")!.click());
      await act(async () => receipt(true));
      expect(notice()).toBeNull();
    }
  },
);

it("explains possible sync changes after a prepared issuance fails", async () => {
  vi.mocked(chat.startLinking).mockImplementationOnce(
    async (_all, _receipt, prepare) => {
      await prepare!();
      throw Error("private host detail");
    },
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  expect(dialog()?.textContent).toContain(
    i18n.t("linkDevice.syncMayHaveChanged"),
  );
  expect(dialog()?.textContent).not.toContain("private host detail");
  expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeNull();
});

it("suspends web grant confirmation and drops revoked or unverified inventory on external changes", async () => {
  const current = {
    managed: true,
    enabled: true,
    running: true,
    host: "",
    origin: "",
    phones: ["old", "keep"],
  };
  const late = deferred<typeof current>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(current)
    .mockReturnValueOnce(late.promise)
    .mockResolvedValueOnce({ ...current, phones: ["keep"] })
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue({ ...current, phones: [] });
  const revoke = vi.spyOn(chat, "revokePhoneAccess").mockResolvedValue(true);
  const invalidate = (owner = "owner-a") =>
    notifySyncInvalidation({ owner, kind: "state", scope: "documents" });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    '[data-testid="phone-gateway"]',
  )!;
  const review = () =>
    panel.querySelector<HTMLButtonElement>("[data-revoke-device]");
  const confirmation = () =>
    panel.querySelector<HTMLButtonElement>("[data-cancel-revoke]");
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  await act(async () => review()!.click());
  expect(confirmation()).toBe(document.activeElement);
  const remove = confirmation()!.previousElementSibling as HTMLButtonElement;
  await act(async () => invalidate("someone-else"));
  expect(read).toHaveBeenCalledOnce();
  await act(async () => {
    invalidate();
    invalidate();
    invalidate();
  });
  expect(read).toHaveBeenCalledTimes(2);
  expect(remove.disabled).toBe(true);
  await act(async () => remove.click());
  expect(revoke).not.toHaveBeenCalled();
  await act(async () => late.resolve({ ...current, phones: ["obsolete"] }));
  expect(read).toHaveBeenCalledTimes(3);
  expect(confirmation()).toBeNull();
  expect(review()?.dataset.revokeDevice).toBe("keep");
  expect(document.activeElement).toBe(panel.querySelector("summary"));
  await act(async () => review()!.click());
  await act(async () => invalidate());
  expect(confirmation()).toBeNull();
  expect(review()).toBeNull();
  expect(document.activeElement).toBe(panel.querySelector("summary"));
  expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayUnknown"));
  const retry = Array.from(panel.querySelectorAll("button")).find(
    (b) => b.textContent === i18n.t("contactVisibility.retry"),
  )!;
  await act(async () => retry.click());
  expect(read).toHaveBeenCalledTimes(5);
  expect(panel.textContent).toContain(i18n.t("linkDevice.noGrants"));
  await act(async () => {
    panel.open = false;
    panel.dispatchEvent(new Event("toggle"));
  });
  await act(async () => invalidate());
  expect(read).toHaveBeenCalledTimes(5);
  expect(revoke).not.toHaveBeenCalled();
});

it.each([true, false])(
  "invalidates a held first gateway read before any web grant rows exist (second wake=%s)",
  async (again) => {
    const state = {
      managed: true,
      enabled: true,
      running: true,
      host: "",
      origin: "",
      phones: ["revoked"],
    };
    const first = deferred<typeof state>();
    const next = deferred<typeof state>();
    const read = vi
      .spyOn(chat, "phoneGatewaySettings")
      .mockReturnValueOnce(first.promise)
      .mockReturnValueOnce(next.promise);
    const invalidate = () =>
      notifySyncInvalidation({
        owner: "owner-a",
        kind: "state",
        scope: "documents",
      });
    await render();
    await open("web");
    const panel = dialog()!.querySelector<HTMLDetailsElement>(
      "[data-testid=phone-gateway]",
    )!;
    await act(async () => {
      panel.open = true;
      panel.dispatchEvent(new Event("toggle"));
    });
    expect(read).toHaveBeenCalledOnce();
    await act(async () => {
      invalidate();
      invalidate();
    });
    expect(read).toHaveBeenCalledOnce();
    await act(async () => first.resolve(state));
    expect(read).toHaveBeenCalledTimes(2);
    expect(panel.querySelector("[data-revoke-device]")).toBeNull();
    if (again) await act(async () => invalidate());
    await act(async () => next.resolve({ ...state, phones: ["current"] }));
    const control = panel.querySelector<HTMLButtonElement>(
      "[data-revoke-device]",
    );
    expect(control?.dataset.revokeDevice).toBe(again ? undefined : "current");
    if (again)
      expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayUnknown"));
    expect(read).toHaveBeenCalledTimes(2);
  },
);

it.each([true, false])(
  "recovers focus when phone invalidation beats its stop reply (moved=%s)",
  async (moved) => {
    await QRCodeSVG.warm();
    const phone = vi
      .spyOn(chat, "startPhoneLinking")
      .mockResolvedValue(phoneInvitation);
    const stop = deferred<boolean>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open("web");
    await act(async () =>
      dialog()!
        .querySelector<HTMLButtonElement>("[data-testid=link-phone]")!
        .click(),
    );
    await act(async () =>
      [...dialog()!.querySelectorAll("button")]
        .find((b) => b.textContent === i18n.t("linkDevice.cancelCode"))!
        .click(),
    );
    await act(async () => phone.mock.calls[0][0]!(false));
    const action = dialog()!.querySelector<HTMLButtonElement>(
      "[data-testid=link-phone]",
    )!;
    const other =
      dialog()!.querySelector<HTMLButtonElement>("#link-view-sync")!;
    expect(action.disabled).toBe(true);
    if (moved) other.focus();
    await act(async () => stop.resolve(true));
    expect(action.disabled).toBe(false);
    expect(document.activeElement).toBe(moved ? other : action);
  },
);

it("delivers one authorization after launcher cleanup without disturbing the replacement", async () => {
  const mount = (key: string) =>
    act(async () =>
      root.render(
        createElement(PairingFeedbackProvider, {
          children: createElement(LinkDeviceDialog, { key }),
        }),
      ),
    );
  vi.mocked(chat.stopLinking).mockResolvedValueOnce(false);
  await mount("sidebar");
  await open("computer");
  await showCode();
  const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
  await mount("devices");
  await open("web");
  const view = dialog();
  const focus = document.activeElement;
  await act(async () => receipt(true));
  expect(chat.stopLinking).toHaveBeenCalledOnce();
  expect(dialog()).toBe(view);
  expect(document.activeElement).toBe(focus);
  const notices = document.querySelectorAll("[data-testid=pairing-notice]");
  expect(notices).toHaveLength(1);
  expect(notices[0].textContent).toContain(
    i18n.t("linkDevice.computerAccepted"),
  );
  await act(async () => notices[0].querySelector("button")!.click());
  await act(async () => receipt(true));
  expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
});

it.each(["moments", "forum"])(
  "protects unsaved %s work before signing out to pair",
  async (workspace) => {
    const logout = vi
      .spyOn(useAuth.getState(), "logout")
      .mockResolvedValue(undefined);
    const panel = document.createElement("div");
    panel.dataset.activeWorkspace = "";
    panel.dataset.unsavedWorkspace = workspace;
    document.body.append(panel);
    try {
      await render();
      await open();
      await act(async () => signOutToPair().click());
      expect(logout).not.toHaveBeenCalled();
      expect(dialog()?.textContent).toContain(
        i18n.t("linkDevice.unfinishedWorkspace", {
          workspace: i18n.t(
            workspace === "moments"
              ? "moments.title"
              : "earlyAccess.forumAlias",
          ),
        }),
      );
      delete panel.dataset.unsavedWorkspace;
      await act(async () => signOutToPair().click());
      expect(logout).toHaveBeenCalledExactlyOnceWith("pair");
    } finally {
      panel.remove();
      logout.mockRestore();
    }
  },
);

it.each(["denied", "offline"])(
  "keeps expiry final when a late stop reports %s",
  async (outcome) => {
    vi.useFakeTimers();
    const issued = deferred<string>();
    vi.mocked(chat.startLinking).mockReturnValueOnce(issued.promise);
    const stop = deferred<boolean>();
    vi.mocked(chat.stopLinking).mockReturnValueOnce(stop.promise);
    await render();
    await open();
    await showCode();
    const receipt = vi.mocked(chat.startLinking).mock.calls[0][1]!;
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    await act(async () => issued.resolve("new-code"));
    await act(async () => vi.advanceTimersByTimeAsync(119001));
    expect(chat.stopLinking).toHaveBeenCalledOnce();
    await act(async () => {
      if (outcome === "denied") stop.resolve(false);
      else stop.reject(new Error("offline"));
    });
    await act(async () => receipt(false));
    expect(dialog()?.textContent).toContain(i18n.t("linkDevice.codeExpired"));
    expect(document.querySelector("[data-testid=pairing-notice]")).toBeNull();
    expect(dialog()?.querySelector("[data-testid=pairing-code]")).toBeNull();
    expect(chat.stopLinking).toHaveBeenCalledOnce();
  },
);

it("reports a possible sync change if issuance fails after dismissal", async () => {
  const hostReply = deferred<string>();
  vi.mocked(chat.startLinking).mockImplementationOnce(
    async (_, _receipt, prepare) => {
      await prepare!();
      return hostReply.promise;
    },
  );
  await render();
  await open();
  await chooseFullSync();
  await showCode();
  await closePairing();
  await act(async () => hostReply.reject(new Error("private host detail")));
  expect(dialog()).toBeNull();
  const notice = document.querySelector("[data-testid=pairing-notice]");
  expect(notice?.textContent).toContain(
    i18n.t("linkDevice.syncMayHaveChanged"),
  );
  expect(notice?.textContent).not.toContain("private host detail");
});

it("rechecks visible web grants on resume and never restores grants from a timed-out read", async () => {
  vi.useFakeTimers();
  const current = {
    enabled: true,
    running: true,
    host: "",
    origin: "",
    phones: ["old"],
  };
  const held = deferred<typeof current>();
  const read = vi
    .spyOn(chat, "phoneGatewaySettings")
    .mockResolvedValueOnce(current)
    .mockResolvedValueOnce({ ...current, phones: ["old"] })
    .mockReturnValueOnce(held.promise);
  const hidden = vi.spyOn(document, "hidden", "get").mockReturnValue(false);
  const invalidate = () =>
    notifySyncInvalidation({
      owner: "owner-a",
      kind: "state",
      scope: "documents",
    });
  await render();
  await open("web");
  const panel = dialog()!.querySelector<HTMLDetailsElement>(
    "[data-testid=phone-gateway]",
  )!;
  await act(async () => {
    panel.open = true;
    panel.dispatchEvent(new Event("toggle"));
  });
  hidden.mockReturnValue(true);
  await act(async () => invalidate());
  expect(read).toHaveBeenCalledOnce();
  hidden.mockReturnValue(false);
  await act(async () => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
  expect(read).toHaveBeenCalledTimes(2);
  expect(chat.getDeviceDirectory).toHaveBeenCalledTimes(2);
  expect(panel.querySelector("[data-revoke-device]")).not.toBeNull();
  await act(async () => invalidate());
  await act(async () => vi.advanceTimersByTimeAsync(10001));
  expect(panel.textContent).toContain(i18n.t("linkDevice.gatewayUnknown"));
  await act(async () => held.resolve(current));
  expect(panel.querySelector("[data-revoke-device]")).toBeNull();
  expect(read).toHaveBeenCalledTimes(3);
});
