// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import "@/lib/i18n";
import mark from "@/assets/default-icons/mark.svg";

const { openUrl } = vi.hoisted(() => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl }));
vi.mock("@/lib/api", () => ({
  obs: { envInfo: vi.fn(async () => ({ app_version: "0.4.6-dev" })) },
}));
vi.mock("./UpdatePanel", () => ({ UpdatePanel: () => null }));
import { obs } from "@/lib/api";
import { useAppBrand } from "@/lib/appIconTheme";
import { AboutDialog } from "./AboutDialog";

const catalog = {
  project: "MIT License — project text",
  packages: [
    {
      name: "Example",
      version: "1.0",
      license: "MIT",
      source: "https://example.org",
      texts: [0],
    },
  ],
  texts: ["Upstream notice text"],
};

it("loads local notices on request, retries failures, and returns focus to About", async () => {
  const fetchLocal = vi
    .fn()
    .mockResolvedValueOnce({ ok: false, status: 404 })
    .mockResolvedValue({ ok: true, json: async () => catalog });
  vi.stubGlobal("fetch", fetchLocal);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const dialog = () => document.querySelector('[data-testid="about-dialog"]')!;
  const button = (label: string) => {
    const match = [...dialog().querySelectorAll("button")].find(
      (el) => el.textContent?.trim() === label,
    );
    if (!match) throw Error("Missing button: " + label);
    return match;
  };
  const click = async (el: HTMLElement) => {
    await act(async () => el.click());
  };
  try {
    await act(async () =>
      root.render(
        createElement(AboutDialog, { open: true, hideTrigger: true }),
      ),
    );
    await act(async () =>
      useAppBrand.setState({
        text: "Ball Talk",
        brandSrc: "data:image/png;base64,YQ==",
      }),
    );
    expect(dialog().textContent).toContain("Ball Talk");
    expect(dialog().textContent).toContain("0.4.6-dev");
    expect(
      dialog().querySelector('img[alt="Ball Talk"]')?.getAttribute("src"),
    ).toBe("data:image/png;base64,YQ==");
    await act(async () => useAppBrand.setState({ text: null, brandSrc: null }));
    expect(
      dialog().querySelector('img[alt="Mesh-Talk"]')?.getAttribute("src"),
    ).toBe(mark);
    expect(fetchLocal).not.toHaveBeenCalled();
    await click(button("Licenses and notices"));
    expect(dialog().querySelector('[role="alert"]')).toBeTruthy();
    await click(button("Retry"));
    expect(fetchLocal).toHaveBeenCalledWith("./licenses/desktop.json", {
      signal: expect.any(AbortSignal),
    });
    expect(dialog().querySelector("details")?.textContent).toContain(
      catalog.project,
    );
    const search = dialog().querySelector<HTMLInputElement>(
      'input[type="search"]',
    )!;
    const filter = async (value: string) => {
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLInputElement.prototype,
          "value",
        )!.set!.call(search, value);
        search.dispatchEvent(new Event("input", { bubbles: true }));
      });
    };
    await filter("no such component");
    expect(dialog().textContent).toContain("No matching components.");
    await filter("EXAMPLE");
    const entry = dialog().querySelector<HTMLButtonElement>(
      "button[aria-expanded]",
    )!;
    expect(entry.getAttribute("aria-expanded")).toBe("false");
    await click(entry);
    expect(dialog().textContent).toContain(catalog.texts[0]);
    openUrl.mockRejectedValueOnce(new Error("offline"));
    await click(button("https://example.org"));
    expect(dialog().querySelector('[role="alert"]')?.textContent).toContain(
      "https://example.org",
    );
    await click(button("Retry"));
    expect(dialog().querySelector('[role="alert"]')).toBeNull();
    expect(openUrl).toHaveBeenCalledWith("https://example.org");
    await click(entry);
    expect(dialog().textContent).not.toContain(catalog.texts[0]);
    await click(button("About"));
    expect(document.activeElement).toBe(button("Licenses and notices"));
    expect(fetchLocal.mock.calls[1][1].signal.aborted).toBe(true);
    await click(button("Source repository"));
    expect(openUrl).toHaveBeenCalledWith(
      "https://github.com/OctopusGarage/mesh-talk",
    );
  } finally {
    await act(async () => root.unmount());
    useAppBrand.setState({ text: null, brandSrc: null });
    vi.unstubAllGlobals();
    host.remove();
  }
});

it("shows loading before envInfo resolves, falls back on failure, and ignores late settlements after unmount", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  type EnvInfo = Awaited<ReturnType<typeof obs.envInfo>>;
  const envInfo = vi.mocked(obs.envInfo);
  const dialog = () => document.querySelector('[data-testid="about-dialog"]')!;
  try {
    let rejectPending!: (error: Error) => void;
    envInfo.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectPending = reject;
        }),
    );
    await act(async () =>
      root.render(
        createElement(AboutDialog, { open: true, hideTrigger: true }),
      ),
    );
    expect(dialog().textContent).toContain("Loading…");
    await act(async () => rejectPending(new Error("unavailable")));
    expect(dialog().textContent).toContain("Version unavailable");

    let resolveLate!: (value: EnvInfo) => void;
    let rejectLate!: (error: Error) => void;
    envInfo.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          resolveLate = resolve;
        }),
    );
    await act(async () =>
      root.render(
        createElement(AboutDialog, { open: false, hideTrigger: true }),
      ),
    );
    await act(async () =>
      root.render(
        createElement(AboutDialog, { open: true, hideTrigger: true }),
      ),
    );
    await act(async () => root.unmount());
    await act(async () => resolveLate({ app_version: "9.9.9" } as EnvInfo));

    const secondRoot = createRoot(host);
    envInfo.mockImplementationOnce(
      () =>
        new Promise((_, reject) => {
          rejectLate = reject;
        }),
    );
    await act(async () =>
      secondRoot.render(
        createElement(AboutDialog, { open: true, hideTrigger: true }),
      ),
    );
    await act(async () => secondRoot.unmount());
    await act(async () => rejectLate(new Error("late")));
  } finally {
    envInfo.mockReset();
    envInfo.mockImplementation(
      async () => ({ app_version: "0.4.6-dev" }) as EnvInfo,
    );
    host.remove();
  }
});
