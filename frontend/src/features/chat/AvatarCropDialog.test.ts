// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { AvatarCropDialog } from "./AvatarCropDialog";
const images = vi.hoisted(() => ({
  loadImage: vi.fn(),
  extractAvatar: vi.fn(),
}));
vi.mock("@/lib/avatarImage", () => images);
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (s: string) => s }),
}));
it("ignores a stale decode and retries extraction of the centered replacement", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const revokeObjectURL = vi.fn();
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = (file: File) => "blob:" + file.name;
      static revokeObjectURL = revokeObjectURL;
    },
  );
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const onCancel = vi.fn(),
    onConfirm = vi.fn();
  function show(name: string) {
    const file = new File(["image"], name);
    return act(async () =>
      root.render(
        createElement(AvatarCropDialog, { file, onCancel, onConfirm }),
      ),
    );
  }
  const confirm = () =>
    Array.from(document.querySelectorAll("button")).find(
      (b) => b.textContent === "avatar.crop.confirm",
    )!;
  const image = { naturalWidth: 640, naturalHeight: 320 };
  let resolve!: (value: typeof image) => void;
  images.loadImage
    .mockImplementationOnce(
      () =>
        new Promise((r) => {
          resolve = r;
        }),
    )
    .mockRejectedValueOnce(Error("decode"))
    .mockResolvedValueOnce(image);
  try {
    await show("stale");
    await show("bad");
    await act(async () => resolve(image));
    expect(confirm().disabled).toBe(true);
    expect(document.querySelector("[role=alert]")?.textContent).toBe(
      "avatar.decodeFailed",
    );
    await show("wide");
    expect(revokeObjectURL).toHaveBeenCalledWith("blob:bad");
    images.extractAvatar
      .mockImplementationOnce(() => {
        throw Error("canvas");
      })
      .mockReturnValueOnce("data:image/jpeg;base64,AA");
    act(() => confirm().click());
    expect(document.querySelector("[role=alert]")?.textContent).toBe(
      "avatar.saveFailed",
    );
    expect(onConfirm).not.toHaveBeenCalled();
    act(() => confirm().click());
    expect(images.extractAvatar).toHaveBeenLastCalledWith(image, {
      x: 160,
      y: -0,
      size: 320,
    });
    expect(onConfirm).toHaveBeenCalledWith("data:image/jpeg;base64,AA");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  }
  expect(revokeObjectURL).toHaveBeenCalledTimes(3);
});
