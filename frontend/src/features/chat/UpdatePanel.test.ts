// @vitest-environment jsdom
import i18n from "@/lib/i18n";
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type {
  DownloadedUpdate,
  DownloadProgress,
  UpdateCheck,
} from "@/lib/types";
import { useUpdates } from "@/store/updates";
import { UpdateIndicator } from "./UpdateIndicator";
import { UpdatePanel } from "./UpdatePanel";

const mocks = vi.hoisted(() => ({
  check: vi.fn(),
  channelPreference: vi.fn(),
  mode: vi.fn(),
  download: vi.fn(),
  cancel: vi.fn(),
  prepare: vi.fn(),
  install: vi.fn(),
  openUrl: vi.fn(),
  revealItemInDir: vi.fn(),
}));
vi.mock("@/store/updateRestart", () => ({
  assertNoActiveWork: vi.fn(),
  prepareUpdateRestart: vi.fn(async () => () => {}),
}));
vi.mock("@/lib/api", () => ({ updates: mocks }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  openUrl: mocks.openUrl,
  revealItemInDir: mocks.revealItemInDir,
}));
const candidate: UpdateCheck = {
  channel: "nightly",
  current_version: "0.4.4-nightly.41.1",
  latest_version: "0.4.4-nightly.42.1",
  is_newer: true,
  release_url:
    "https://github.com/OctopusGarage/mesh-talk/releases/tag/v0.4.4-nightly.42.1",
  notes: "Preview feature for early feedback",
  edition: "default",
  package_name: "mesh-talk_v0.4.4-nightly.42.1_linux_x86_64.zip",
  package_size: 10485760,
};
let root: Root;
let host: HTMLDivElement;
const select = () => host.querySelector<HTMLSelectElement>("select")!;
function button(text: string) {
  const element = Array.from(host.querySelectorAll("button")).find(
    (item) => item.textContent === text,
  );
  if (!element) throw new Error(`Missing button: ${text}`);
  return element;
}
async function click(text: string) {
  await act(async () => button(text).click());
}
async function choose(value: string) {
  await act(async () => {
    select().value = value;
    select().dispatchEvent(new Event("change", { bubbles: true }));
  });
}
beforeEach(async () => {
  (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
  vi.resetAllMocks();
  mocks.channelPreference.mockImplementation(
    async (channel, legacy) => channel ?? legacy ?? "stable",
  );
  localStorage.clear();
  await i18n.changeLanguage("en");
  useUpdates.setState({
    mode: null,
    phase: "idle",
    channelLoaded: false,
    channel: "stable",
    currentVersion: null,
    release: null,
    download: null,
    progress: null,
    error: null,
    canceling: false,
  });
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  await act(async () => root.render(createElement(UpdatePanel)));
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
});

it("offers an accessible opt-in channel, persists choice and clears an obsolete release without checking implicitly", async () => {
  expect(select().value).toBe("stable");
  expect(host.querySelector("label")?.htmlFor).toBe(select().id);
  expect(host.textContent).toContain(
    "Switching channels never automatically downgrades",
  );
  await choose("nightly");
  expect(mocks.channelPreference).toHaveBeenLastCalledWith("nightly", null);
  expect(host.textContent).toContain("Experimental builds may contain bugs");
  expect(mocks.check).not.toHaveBeenCalled();
  expect(mocks.download).not.toHaveBeenCalled();
  mocks.check.mockResolvedValue(candidate);
  await click("Check for updates");
  expect(mocks.check).toHaveBeenCalledWith("nightly");
  expect(host.textContent).toContain(`Installed: ${candidate.current_version}`);
  expect(host.textContent).toContain(candidate.notes);
  await choose("stable");
  expect(host.textContent).not.toContain(candidate.notes);
  expect(host.querySelector('[data-testid="download-update"]')).toBeNull();
  expect(host.textContent).toContain(`Installed: ${candidate.current_version}`);
  expect(mocks.check).toHaveBeenCalledTimes(1);
  await act(async () => root.render(null));
  await act(async () => root.render(createElement(UpdatePanel)));
  expect(select().value).toBe("stable");
});

it("keeps channel selection disabled during checks and verified downloads, then reveals the downloaded file", async () => {
  let checked!: (release: UpdateCheck) => void;
  let downloaded!: (download: DownloadedUpdate) => void;
  let progress!: (value: DownloadProgress) => void;
  mocks.check.mockReturnValue(
    new Promise((resolve) => {
      checked = resolve;
    }),
  );
  mocks.download.mockImplementation((_version, callback) => {
    progress = callback;
    return new Promise((resolve) => {
      downloaded = resolve;
    });
  });
  await choose("nightly");
  await click("Check for updates");
  expect(select().disabled).toBe(true);
  expect(button("Checking…").disabled).toBe(true);
  await act(async () => checked(candidate));
  expect(select().disabled).toBe(false);
  await click("Download update");
  expect(mocks.download).toHaveBeenCalledWith(
    candidate.latest_version,
    expect.any(Function),
    "nightly",
  );
  expect(select().disabled).toBe(true);
  const cancel = button("Cancel download");
  cancel.focus();
  await act(async () => progress({ downloaded: 5242880, total: 10485760 }));
  expect(document.activeElement).toBe(cancel);
  await act(async () => useUpdates.setState({ canceling: true }));
  expect(cancel.textContent).toContain("Canceling…");
  expect(cancel.disabled).toBe(true);
  await act(async () => useUpdates.setState({ canceling: false }));
  expect(host.querySelector("progress")?.value).toBe(5242880);
  expect(host.textContent).toContain("50% · 5.24 MB / 10.49 MB");
  await act(async () =>
    progress({
      downloaded: 0,
      total: 0,
      phase: "preparing",
    } as DownloadProgress),
  );
  expect(host.textContent).toContain("Preparing update");
  expect(host.querySelector("progress")?.hasAttribute("value")).toBe(false);
  expect(select().disabled).toBe(true);
  await act(async () =>
    progress({
      downloaded: 0,
      total: 10485760,
      phase: "fallback",
    } as DownloadProgress),
  );
  expect(host.textContent).toContain("Downloading full update");
  expect(host.querySelector("progress")?.value).toBe(0);
  await act(async () =>
    downloaded({
      path: "/Downloads/nightly.zip",
      file_name: "nightly.zip",
    }),
  );
  expect(select().disabled).toBe(false);
  expect(host.textContent).toContain("Download verified");
  expect(host.textContent).toContain("DEB or RPM");
  await click("Show in Downloads");
  expect(mocks.revealItemInDir).toHaveBeenCalledWith("/Downloads/nightly.zip");
  mocks.revealItemInDir.mockRejectedValueOnce(
    new Error("Downloads unavailable"),
  );
  await click("Show in Downloads");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Downloads unavailable",
  );
  await click("Show in Downloads");
  expect(host.textContent).not.toContain("Downloads unavailable");
});

it("opens the chosen release and a manual Stable return, surfacing opener failures", async () => {
  await click("Download Stable manually");
  expect(mocks.openUrl).toHaveBeenCalledWith(
    "https://github.com/OctopusGarage/mesh-talk/releases/latest",
  );
  mocks.check.mockResolvedValue(candidate);
  await click("Check for updates");
  await click("View release page");
  expect(mocks.openUrl).toHaveBeenLastCalledWith(candidate.release_url);
  mocks.openUrl.mockRejectedValueOnce(new Error("Browser unavailable"));
  await click("Download Stable manually");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Browser unavailable",
  );
  await click("Download Stable manually");
  expect(host.textContent).not.toContain("Browser unavailable");
});

it("reports a retryable check failure and an up-to-date installed identity", async () => {
  mocks.check.mockRejectedValueOnce(new Error("Network unavailable"));
  await click("Check for updates");
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "Network unavailable",
  );
  mocks.check.mockResolvedValueOnce({ ...candidate, is_newer: false });
  await click("Check for updates");
  expect(host.textContent).toContain(
    `You're up to date (${candidate.current_version}).`,
  );
  expect(host.querySelector('[role="alert"]')).toBeNull();
  expect(host.querySelector('[data-testid="download-update"]')).toBeNull();
});

it("requires explicit restart only for eligible signed releases and shows native installation progress", async () => {
  mocks.check.mockResolvedValue({
    ...candidate,
    automatic_install: true,
    estimated_patch_size: 3842139,
  });
  mocks.prepare.mockResolvedValue({
    path: "/private/payload",
    file_name: "app.tar.gz",
    installable: true,
  });
  let finish!: () => void;
  let progress!: (value: "installing" | "restarting") => void;
  mocks.install.mockImplementation((_version, callback) => {
    progress = callback;
    return new Promise<void>((resolve) => {
      finish = resolve;
    });
  });
  await click("Check for updates");
  expect(host.textContent).toContain("Estimated incremental download: 3.84 MB");
  expect(host.textContent).not.toContain("10.49 MB");
  expect(button("Download update").disabled).toBe(false);
  await click("Download update");
  expect(mocks.install).not.toHaveBeenCalled();
  await click("Restart to update");
  expect(host.textContent).toContain("Installing update");
  expect(select().disabled).toBe(true);
  expect(
    host.querySelector('button[data-testid="download-update"]'),
  ).toBeNull();
  await act(async () => progress("restarting"));
  expect(host.textContent).toContain("Restarting Mesh-Talk");
  await act(async () => finish());
});

it("announces installation and restart ahead of an already verified download", async () => {
  await act(async () => {
    useUpdates.setState({
      release: candidate,
      download: {
        path: "/private/payload",
        file_name: "app.tar.gz",
        installable: true,
      },
      phase: "installing",
    });
    root.render(createElement(UpdateIndicator));
  });
  const indicator = host.querySelector('[data-testid="sidebar-update"]')!;
  expect(indicator.getAttribute("aria-label")).toContain("Installing update");
  await act(async () => useUpdates.setState({ phase: "restarting" }));
  expect(indicator.getAttribute("aria-label")).toContain("Restarting");
});

it("keeps native install failures recoverable with retry and a manual release link", async () => {
  mocks.check.mockResolvedValue({ ...candidate, automatic_install: true });
  mocks.prepare.mockResolvedValue({
    path: "/private/payload",
    file_name: "app.tar.gz",
    installable: true,
  });
  let rejectInstall!: (e: Error) => void;
  mocks.install.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        rejectInstall = reject;
      }),
  );
  await click("Check for updates");
  await click("Download update");
  expect(mocks.install).not.toHaveBeenCalled();
  button("Restart to update").focus();
  await click("Restart to update");
  await act(async () => rejectInstall(new Error("Authorization canceled")));
  expect(document.activeElement).toBe(button("Restart to update"));
  expect(button("Restart to update").disabled).toBe(false);
  expect(host.textContent).toContain("Authorization canceled");
  expect(host.textContent).not.toContain("DEB or RPM");
  expect(host.textContent).not.toContain("Show in Downloads");
  await click("Download manually");
  expect(mocks.openUrl).toHaveBeenLastCalledWith(candidate.release_url);
});

it("keeps update actions disabled until the native channel save settles and allows a retry", async () => {
  let fail!: (error: Error) => void;
  mocks.channelPreference.mockReturnValueOnce(
    new Promise((_, reject) => {
      fail = reject;
    }),
  );
  await choose("nightly");
  expect(select().disabled).toBe(true);
  expect(button("Check for updates").disabled).toBe(true);
  await click("Check for updates");
  expect(mocks.check).not.toHaveBeenCalled();

  await act(async () => fail(new Error("Preferences unavailable")));
  expect(select().value).toBe("stable");
  expect(select().disabled).toBe(false);
  expect(host.textContent).toContain("Preferences unavailable");
  await choose("nightly");
  expect(select().value).toBe("nightly");
  expect(button("Check for updates").disabled).toBe(false);
  expect(host.textContent).not.toContain("Preferences unavailable");
});

it("keeps notices visible, expands ordinary changes on demand and resets for the next release", async () => {
  const notes = [
    "### Before you update",
    "- Back up your profile.",
    "### What's new",
    "- Save a file.",
    "- Send a photo.",
    "### Improvements",
    "- Resume a transfer.",
    "### Fixes",
    "- Restore the last draft.",
    "###  Known issues  ",
    "- Older peers show less detail.",
  ].join("\n");
  mocks.check.mockResolvedValue({ ...candidate, notes });
  await click("Check for updates");
  const summary = () => host.querySelector('[data-testid="update-notes"]')!;
  expect(summary().querySelectorAll("li")).toHaveLength(5);
  expect(summary().textContent).toContain("Back up your profile.");
  expect(summary().textContent).toContain("Older peers show less detail.");
  expect(summary().textContent).not.toContain("Restore the last draft.");
  await click("Show more changes");
  expect(button("Show fewer changes").getAttribute("aria-expanded")).toBe(
    "true",
  );
  expect(summary().textContent).toContain("Restore the last draft.");
  await click("Show fewer changes");
  expect(summary().textContent).not.toContain("Restore the last draft.");
  await click("Show more changes");
  await act(async () =>
    useUpdates.setState({
      release: { ...candidate, notes, latest_version: "0.5.0" },
    }),
  );
  expect(button("Show more changes").getAttribute("aria-expanded")).toBe(
    "false",
  );
  expect(mocks.check).toHaveBeenCalledTimes(1);
  expect(mocks.openUrl).not.toHaveBeenCalled();
});

it("renders supplied text inertly and keeps the release link for empty Nightly notes", async () => {
  mocks.check.mockResolvedValue({
    ...candidate,
    notes: "### Chat\n- <a href='x'>Text</a>",
  });
  await click("Check for updates");
  expect(host.querySelector('[data-testid="update-notes"] a')).toBeNull();
  expect(host.textContent).toContain("<a href='x'>Text</a>");
  await act(async () =>
    useUpdates.setState({ release: { ...candidate, notes: "" } }),
  );
  expect(host.querySelector('[data-testid="update-notes"]')).toBeNull();
  await click("View release page");
  expect(mocks.openUrl).toHaveBeenCalledWith(candidate.release_url);
});

it.each(["manual", "check", "download"] as const)(
  "schedules %s without ever installing in the background",
  async (mode) => {
    vi.useFakeTimers();
    try {
      mocks.check.mockResolvedValue({ ...candidate, automatic_install: true });
      mocks.prepare.mockResolvedValue({
        installable: true,
        file_name: "payload",
        path: "private",
      });
      await act(async () => {
        useUpdates.setState({ mode });
        root.render(createElement(UpdateIndicator));
      });
      await act(async () => {
        await vi.advanceTimersByTimeAsync(14999);
      });
      expect(mocks.check).not.toHaveBeenCalled();
      await act(async () => {
        await vi.advanceTimersByTimeAsync(1);
      });
      expect(mocks.check).toHaveBeenCalledTimes(mode === "manual" ? 0 : 1);
      expect(mocks.prepare).toHaveBeenCalledTimes(mode === "download" ? 1 : 0);
      if (mode === "download")
        expect(
          host
            .querySelector('[data-testid="sidebar-update"]')
            ?.getAttribute("title"),
        ).toContain("verified");
      await act(async () => {
        await vi.advanceTimersByTimeAsync(3600000);
      });
      expect(mocks.install).not.toHaveBeenCalled();
      expect(mocks.prepare).toHaveBeenCalledTimes(mode === "download" ? 1 : 0);
      await act(async () => root.render(null));
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      vi.useRealTimers();
    }
  },
);

it("skips background work while offline and drops a late check after unmount", async () => {
  vi.useFakeTimers();
  const online = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
  try {
    let finish!: (release: UpdateCheck) => void;
    mocks.check.mockImplementation(
      () =>
        new Promise<UpdateCheck>((resolve) => {
          finish = resolve;
        }),
    );
    await act(async () => {
      useUpdates.setState({ mode: "download" });
      root.render(createElement(UpdateIndicator));
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(15000);
    });
    expect(mocks.check).not.toHaveBeenCalled();
    online.mockReturnValue(true);
    await act(async () => {
      await vi.advanceTimersByTimeAsync(3600000);
    });
    expect(mocks.check).toHaveBeenCalledOnce();
    await act(async () => root.render(null));
    await act(async () => finish({ ...candidate, automatic_install: true }));
    expect(mocks.prepare).not.toHaveBeenCalled();
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    online.mockRestore();
    vi.useRealTimers();
  }
});

it("announces a compact retry and follows keyboard focus to the download", async () => {
  let finish!: (candidate: UpdateCheck) => void;
  mocks.check.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  await act(async () => {
    useUpdates.setState({ error: "offline" });
    root.render(
      createElement<{ compact: boolean }>(UpdatePanel, { compact: true }),
    );
  });
  const retry = host.querySelector<HTMLButtonElement>("[role=alert] button")!;
  retry.focus();
  await act(async () => retry.click());
  expect(host.querySelector("[role=status]")?.textContent).toBe(
    i18n.t("about.updates.checking"),
  );
  await act(async () => finish(candidate));
  expect(document.activeElement).toBe(
    host.querySelector("[data-testid=download-update]"),
  );
});

it("persists background mode and forwards cancellation only once to the active download", async () => {
  mocks.mode.mockResolvedValueOnce("check");
  await act(async () => useUpdates.setState({ mode: "manual" }));
  const mode = Array.from(host.querySelectorAll("select")).find(
    (s) => s.value === "manual",
  )!;
  await act(async () => {
    mode.value = "check";
    mode.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(mocks.mode).toHaveBeenCalledWith("check");
  expect(useUpdates.getState().mode).toBe("check");
  mocks.check.mockResolvedValueOnce(candidate);
  await choose("nightly");
  await click("Check for updates");
  let fail!: (cause: Error) => void;
  mocks.download.mockImplementationOnce(
    () =>
      new Promise((_, reject) => {
        fail = reject;
      }),
  );
  await click("Download update");
  await click("Cancel download");
  expect(mocks.cancel).toHaveBeenCalledOnce();
  await act(async () => fail(Error("cancelled")));
  expect(useUpdates.getState().download).toBeNull();
  expect(mocks.install).not.toHaveBeenCalled();
});
