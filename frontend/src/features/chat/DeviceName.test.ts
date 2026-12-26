// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { DeviceName } from "./DeviceName";
import { FileSettings, PersonalDownloadLimit } from "./settings/FileSettings";
const { invoke } = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("./AttachmentReceiveSettings", () => ({
  AttachmentReceiveSettings: () => null,
}));
vi.mock("@/store/auth", () => ({
  useAuth: (select: (state: unknown) => unknown) =>
    select({ user: { id: "me" } }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: (state: unknown) => unknown) => select({ myId: "pc" }),
}));
let root: Root, host: HTMLDivElement;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  vi.resetAllMocks();
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
async function choose(value: string) {
  await act(async () => {
    const select = host.querySelector("select")!;
    select.value = value;
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

const scope = { owner: "me", device: "pc" };
async function type(value: string) {
  await act(async () => {
    const input = host.querySelector("input")!;
    Object.getOwnPropertyDescriptor(
      HTMLInputElement.prototype,
      "value",
    )!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}
it("keeps a failed rename editable and saves only this device’s identity", async () => {
  const saved = vi.fn();
  invoke.mockResolvedValueOnce({ label: "Mac", shareLabel: false });
  await act(async () =>
    root.render(createElement(DeviceName, { ...scope, saved })),
  );
  await act(async () => host.querySelector("button")!.click());
  expect(document.activeElement).toBe(host.querySelector("input"));
  await type(" Desk ");
  await act(async () =>
    host.querySelector<HTMLInputElement>('[type="checkbox"]')!.click(),
  );
  const submit = () =>
    act(async () => host.querySelectorAll("button")[1].click());
  invoke.mockRejectedValueOnce(new Error("locked"));
  await submit();
  expect(saved).not.toHaveBeenCalled();
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  const value = { label: "Desk", shareLabel: true };
  invoke.mockResolvedValueOnce(value);
  await submit();
  expect(invoke).toHaveBeenLastCalledWith("owner_device_setting", {
    ...scope,
    action: { kind: "rename", value },
  });
  expect(document.activeElement).toBe(host.querySelector("button"));
  expect(saved).toHaveBeenCalledWith("Desk");
  expect(host.textContent).toContain("Desk");
});
it("waits for a retired limit write before reloading the same device", async () => {
  let finish!: (value: number) => void;
  invoke
    .mockResolvedValueOnce(50)
    .mockImplementationOnce(
      () =>
        new Promise<number>((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce(10);
  const show = () =>
    act(async () => root.render(createElement(PersonalDownloadLimit, scope)));
  await show();
  await choose("10");
  await act(async () => root.render(null));
  await show();
  expect(invoke).toHaveBeenCalledTimes(2);
  await act(async () => finish(10));
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(host.querySelector("select")?.value).toBe("10");
});

it("saves only the download threshold and validates custom sizes", async () => {
  invoke.mockImplementation(async (_, { action }) =>
    action.kind === "downloadLimit" ? 50 : action.mib,
  );
  await act(async () =>
    root.render(createElement(PersonalDownloadLimit, scope)),
  );
  await choose("custom");
  await type("0");
  expect(host.querySelector("button")!.disabled).toBe(true);
  await choose("0");
  await choose("custom");
  await act(async () => host.querySelectorAll("button")[1].click());
  await choose("custom");
  expect(host.querySelector("input")!.value).toBe("50");
  await type("37");
  await choose("10");
  await choose("custom");
  expect(host.querySelector("input")!.value).toBe("37");
  await type("25");
  await act(async () => host.querySelector("button")!.click());
  for (const [choice, mib] of [
    ["custom", 25],
    ["all", null],
    ["0", 0],
    ["10", 10],
  ] as const) {
    if (choice !== "custom") await choose(choice);
    expect(invoke).toHaveBeenLastCalledWith("owner_device_setting", {
      ...scope,
      action: { kind: "setDownloadLimit", mib },
    });
  }
});

it("retries profile reads and discards a canceled edit without publishing it", async () => {
  invoke
    .mockRejectedValueOnce(new Error("locked"))
    .mockResolvedValueOnce({ label: "Laptop", shareLabel: false });
  await act(async () => root.render(createElement(DeviceName, scope)));
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
  );
  await act(async () => host.querySelector("button")!.click());
  await type("Private draft");
  await act(async () => host.querySelector("button")!.click());
  expect(document.activeElement).toBe(host.querySelector("button"));
  expect(host.textContent).toContain("Laptop");
  expect(invoke).toHaveBeenCalledTimes(2);
});
it("retries a failed Files read and keeps the last saved limit after a rejected update", async () => {
  invoke
    .mockRejectedValueOnce(new Error("locked"))
    .mockResolvedValueOnce(null)
    .mockRejectedValueOnce(new Error("locked"));
  await act(async () =>
    root.render(
      createElement(FileSettings, {
        controller: { settings: null } as unknown as Parameters<
          typeof FileSettings
        >[0]["controller"],
      }),
    ),
  );
  expect(invoke).toHaveBeenCalledWith("owner_device_setting", {
    ...scope,
    action: { kind: "downloadLimit" },
  });
  await act(async () =>
    host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
  );
  await choose("10");
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(host.querySelector("select")!.value).toBe("all");
  await choose("custom");
  expect(host.querySelector("input")!.value).toBe("50");
});
it.each([true, false])(
  "ignores late settings reads from a retired device (success=%s)",
  async (success) => {
    let finish!: () => void;
    const old = new Promise((resolve, reject) => {
      finish = () =>
        success ? resolve({ label: "Old" }) : reject(new Error("retired"));
    });
    invoke.mockReturnValueOnce(old).mockReturnValueOnce(old);
    await act(async () =>
      root.render([
        createElement(DeviceName, { ...scope, key: "old" }),
        createElement(PersonalDownloadLimit, { ...scope, key: "limit" }),
      ]),
    );
    invoke
      .mockResolvedValueOnce({ label: "New", shareLabel: false })
      .mockResolvedValueOnce(10);
    await act(async () =>
      root.render([
        createElement(DeviceName, { owner: "me", device: "new", key: "new" }),
        createElement(PersonalDownloadLimit, {
          owner: "me",
          device: "new",
          key: "newLimit",
        }),
      ]),
    );
    await act(async () => finish());
    expect(host.textContent).toContain("New");
    expect(host.querySelector("select")!.value).toBe("10");
    expect(host.querySelector('[role="alert"]')).toBeNull();
  },
);
