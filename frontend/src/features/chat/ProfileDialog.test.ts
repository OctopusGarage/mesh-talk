// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { ProfileDialog } from "./ProfileDialog";

const account = vi.hoisted(() => ({
  user: { username: "alice", display_name: "Alice" },
  rename: vi.fn(),
}));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (s: typeof account) => unknown) => select(account),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (s: object) => unknown) => select({}),
}));
vi.mock("@/store/accountProfiles", () => ({}));
vi.mock("./AccountProfilePanel", () => ({ AccountProfilePanel: () => null }));
vi.mock("@/components/identity/AvatarEditMenu", () => ({
  AvatarEditMenu: () => null,
}));
vi.mock("@/components/identity/IdentityGlyph", () => ({
  IdentityGlyph: () => null,
}));

it("cancels inline editing and keeps a rejected nickname available for retry", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const close = vi.fn();
  const edit = () =>
    act(async () =>
      document
        .querySelector<HTMLButtonElement>('[data-testid="profile-name"]')!
        .click(),
    );
  const field = () =>
    document.querySelector<HTMLInputElement>(
      '[data-testid="profile-name-input"]',
    )!;
  const key = (key: string, isComposing = false) =>
    act(async () => {
      field().dispatchEvent(
        new KeyboardEvent("keydown", {
          key,
          isComposing,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  const keyOnDialog = () =>
    act(async () => {
      document.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  try {
    await act(async () =>
      root.render(
        createElement(ProfileDialog, { open: true, onOpenChange: close }),
      ),
    );
    await keyOnDialog();
    expect(close).toHaveBeenCalledWith(false);
    close.mockClear();
    await edit();
    await key("Escape");
    expect(close).not.toHaveBeenCalled();
    expect(field()).toBeNull();
    await edit();
    await key("Enter");
    expect(field()).toBeNull();
    await edit();
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(field(), "   ");
      field().dispatchEvent(new Event("input", { bubbles: true }));
    });
    await key("Enter");
    expect(account.rename).not.toHaveBeenCalled();
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(field(), " Ally ");
      field().dispatchEvent(new Event("input", { bubbles: true }));
    });
    account.user.display_name = "Remote";
    await act(async () =>
      root.render(
        createElement(ProfileDialog, { open: true, onOpenChange: close }),
      ),
    );
    expect(field().value).toBe(" Ally ");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Remote",
    );
    account.user.display_name = "Alice";
    await act(async () =>
      root.render(
        createElement(ProfileDialog, { open: true, onOpenChange: close }),
      ),
    );
    await key("Enter", true);
    expect(account.rename).not.toHaveBeenCalled();
    let finish!: (ok: boolean) => void;
    account.rename
      .mockReturnValueOnce(
        new Promise<boolean>((resolve) => {
          finish = resolve;
        }),
      )
      .mockResolvedValueOnce(true);
    await key("Enter");
    await key("Enter");
    await key("Escape");
    await act(async () => field().blur());
    await keyOnDialog();
    expect(close).not.toHaveBeenCalled();
    expect(field().readOnly).toBe(true);
    expect(account.rename).toHaveBeenCalledOnce();
    await act(async () => finish(false));
    expect(account.rename).toHaveBeenCalledWith("Ally");
    expect(field().value).toBe(" Ally ");
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "Try again",
    );
    await key("Enter");
    expect(field()).toBeNull();
    expect(document.querySelector('[role="alert"]')).toBeNull();
    await edit();
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLInputElement.prototype,
        "value",
      )!.set!.call(field(), "Unsaved");
      field().dispatchEvent(new Event("input", { bubbles: true }));
      field().blur();
    });
    await keyOnDialog();
    expect(close).not.toHaveBeenCalled();
    await act(async () =>
      [...document.querySelectorAll("button")]
        .find((b) => b.textContent === "Discard")!
        .click(),
    );
    expect(close).toHaveBeenCalledWith(false);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
