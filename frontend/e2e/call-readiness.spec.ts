import { test, expect } from "./tauri-mock";
import { BOB, CHANNEL, enterChat, openBobDm } from "./helpers/session";
import type { PeerInfo } from "../src/lib/types";

/** The real header and call dialogs with a controlled backend roster. */
async function prepare(
  page: import("@playwright/test").Page,
  direct: boolean | null,
) {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(
    async ({ account, direct }) => {
      const chatPath = "/src/store/chat.ts",
        settingsPath = "/src/store/settings.ts";
      const { useChat } = await import(/* @vite-ignore */ chatPath);
      const { useSettings } = await import(/* @vite-ignore */ settingsPath);
      const state = { capture: 0, signals: 0 };
      (window as unknown as { __callReadiness: typeof state }).__callReadiness =
        state;
      navigator.mediaDevices.getUserMedia = async () => {
        state.capture++;
        throw new DOMException("Test microphone denied", "NotAllowedError");
      };
      const internals = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (cmd: string, args: unknown) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      const projectRoutes = (peers: PeerInfo[]) =>
        peers.map((peer) =>
          peer.account_id === account
            ? {
                ...peer,
                directly_reachable: direct === null ? undefined : direct,
                discovered_on_lan: false,
              }
            : peer,
        );
      internals.invoke = async (cmd, args) => {
        if (cmd === "send_call_signal") state.signals++;
        const result = await invoke(cmd, args);
        return cmd === "list_peers"
          ? projectRoutes(result as PeerInfo[])
          : result;
      };
      await useSettings.getState().load();
      await useChat.getState().refreshRoster();
    },
    { account: BOB.account, direct },
  );
}

test("relay-only voice and video explain the limitation before requesting capture", async ({
  page,
}) => {
  await prepare(page, false);
  for (const kind of ["voice", "video"]) {
    // Exercise the real refresh path so a fast local run cannot hide a fixture
    // whose backend route disagrees with the displayed roster.
    await page.evaluate(async () => {
      const path = "/src/store/chat.ts";
      const { useChat } = await import(/* @vite-ignore */ path);
      await useChat.getState().refreshRoster();
    });
    await page.getByTestId(`conversation-call-${kind}`).click();
    await expect(page.getByRole("dialog")).toContainText(
      "Calling unavailable on this connection",
    );
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(page.getByTestId(`conversation-call-${kind}`)).toBeFocused();
  }
  expect(
    await page.evaluate(
      () =>
        (
          window as unknown as {
            __callReadiness: { capture: number; signals: number };
          }
        ).__callReadiness,
    ),
  ).toEqual({ capture: 0, signals: 0 });
});

for (const direct of [true, null]) {
  test(`${direct ? "routed direct" : "legacy unknown"} route attempts a call and keeps capture failure actionable`, async ({
    page,
  }) => {
    await prepare(page, direct);
    await page.getByTestId("conversation-call-voice").click();
    await expect(page.getByRole("dialog")).toContainText(
      "Couldn’t use the microphone",
    );
    await expect(page.getByTestId("call-retry")).toBeVisible();
    const before = await page.evaluate(
      () =>
        (window as unknown as { __callReadiness: { capture: number } })
          .__callReadiness.capture,
    );
    await page.getByTestId("call-retry").click();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { __callReadiness: { capture: number } })
              .__callReadiness.capture,
        ),
      )
      .toBeGreaterThan(before);
    await page.getByTestId("call-check-connection").click();
    await expect(page.getByTestId("diagnostics-dialog")).toBeVisible();
    await expect(
      page.getByRole("tab", { name: "Troubleshoot" }),
    ).toHaveAttribute("data-state", "active");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("diagnostics-dialog")).toBeHidden();
    await expect(page.getByTestId("call-retry")).toBeVisible();
  });
}

test("group voice keeps one start action and dismisses manual options without capture", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await prepare(page, true);
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  const header = page.getByTestId("conversation-header");
  const start = header.getByRole("button", {
    name: "Start group voice",
    exact: true,
  });
  await expect(start).toHaveCount(1);
  await expect(
    header.getByRole("button", { name: "Meeting options" }),
  ).toHaveCount(0);
  await start.focus();
  await start.click({ button: "right" });
  const options = page.getByRole("menuitem");
  await expect(options).toHaveText([
    "Start a group call · Up to 8 devices",
    "Call with older clients · Up to 4 devices",
  ]);
  await expect(options.last()).toBeInViewport();
  await page.keyboard.press("End");
  await expect(options.last()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(options).toHaveCount(0);
  await expect(start).toBeFocused();
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { __callReadiness: { capture: number } })
          .__callReadiness.capture,
    ),
  ).toBe(0);
});
