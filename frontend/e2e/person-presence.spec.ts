import { expect, test } from "./tauri-mock";
import { enterChat, openBobDm, seedThemeBeforeLoad } from "./helpers/session";
import type { PresenceMap } from "../src/lib/types";

const BOB = "acc_bob_bbbb2222";
const GROUP = "chan_team_dddd4444";

test("idle discovery shows its status without continuously animating the sidebar", async ({
  page,
}) => {
  await page.goto("/");
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: { online: false, last_seen_secs: 120, devices: [] },
    });
  }, BOB);
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();

  const status = page.getByTestId("connection-status");
  await expect(status).toHaveText("Searching this network");
  await expect
    .poll(() =>
      status.evaluate(
        (label) =>
          label
            .parentElement!.getAnimations({ subtree: true })
            .filter(
              (animation) =>
                animation.effect?.getTiming().iterations === Infinity,
            ).length,
      ),
    )
    .toBe(0);
  await openBobDm(page);
  await expect(
    page
      .getByTestId("conversation-member-profile")
      .getByText("Offline · Seen by this client 2m ago"),
  ).toBeVisible();
});

test("registration office survives a different introducer and expires during IPC failure", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              {
                source: "directory",
                last_seen_secs: 0,
                expires_in_secs: 30,
                post_office: {
                  user_id: "office-mac",
                  name: "Mac forwarding office",
                  endpoint: "100.64.0.2:47479",
                },
                registration_origin: {
                  user_id: "office-windows",
                  name: "Windows 10 office",
                  expires_in_secs: 6,
                },
              },
            ],
          },
        ],
      },
    });
  }, BOB);
  await page.getByTestId("conversation-member-profile").click();
  const origin = page.getByTestId("member-registration-origins");
  const source = page.getByTestId("member-discovery-sources");
  await expect(origin).toContainText("Windows 10 office");
  await expect(source).toContainText("Mac forwarding office");
  await expect(origin).not.toContainText("Mac forwarding office");
  await origin.scrollIntoViewIfNeeded();
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (value: boolean) => void }
    ).__mockPresenceFailure(true);
  });
  await expect(origin).toContainText("No shared registration information", {
    timeout: 12000,
  });
  await expect(source).toContainText("Mac forwarding office");
});

test("group header counts accepted people and each row has its own state", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId(`conversation-row-${GROUP}`).click();
  await expect(page.getByTestId("conversation-header")).toContainText(
    "3 members · 2 known online",
  );
  await page.getByTestId("members-trigger").click();
  const dialog = page.getByRole("dialog");
  await expect(
    dialog.getByTestId("member-profile-device_bob_2222"),
  ).toContainText("Online");
  await expect(
    dialog.getByTestId("member-profile-device_carol_3333"),
  ).toContainText("Offline");
});

test("unchanged groups reuse their projection while fresh people update the header", async ({
  page,
}) => {
  await page.addInitScript(
    ({ bob, group }) => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
        __mockEmit: (event: string, payload: unknown) => void;
        __presenceDelta: {
          full: number;
          omitted: number;
          offline: boolean;
          refresh: () => Promise<void>;
        };
      };
      const original = host.__TAURI_INTERNALS__.invoke;
      const revision = "a".repeat(64);
      host.__presenceDelta = {
        full: 0,
        omitted: 0,
        offline: false,
        refresh: async () => {
          const identity = (await original("owner_node_identity", {
            owner: "u_self",
          })) as Record<string, unknown>;
          host.__mockEmit("node-state-changed", {
            ...identity,
            kind: "roster",
          });
        },
      };
      const updatePeople = (people: PresenceMap): PresenceMap => {
        if (!host.__presenceDelta.offline) return people;
        return {
          ...people,
          [bob]: {
            online: false,
            last_seen_secs: 0,
            devices: [],
            online_expires_in_secs: 0,
            reconnect_expires_in_secs: 0,
          },
        };
      };
      host.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
        if (
          cmd === "owner_presence_if_groups_changed" &&
          args?.knownGroupRevision === revision
        ) {
          host.__presenceDelta.omitted++;
          return { unchanged: true };
        }
        const result = await original(cmd, args);
        if (cmd === "owner_node_identity")
          return { ...(result as object), supports_push_state: true };
        if (cmd === "owner_roster_observation") {
          const observation =
            result as import("../src/lib/types").RosterObservation;
          return { ...observation, people: updatePeople(observation.people) };
        }
        if (cmd === "owner_presence_if_groups_changed") {
          const delta = result as import("../src/lib/types").PresenceDelta;
          host.__presenceDelta.full++;
          return {
            ...delta,
            people: updatePeople(delta.people),
            groups_revision: revision,
          };
        }
        if (cmd !== "get_presence") return result;
        const all = result as PresenceMap;
        const { [group]: projection, ...people } = all;
        const observedPeople = updatePeople(people);
        if (args?.knownGroupRevision === revision) {
          host.__presenceDelta.omitted++;
          return { people: observedPeople, groups_revision: revision };
        }
        host.__presenceDelta.full++;
        return {
          people: observedPeople,
          groups: { [group]: projection },
          groups_revision: revision,
        };
      };
    },
    { bob: BOB, group: GROUP },
  );
  await enterChat(page);
  await page.getByTestId(`conversation-row-${GROUP}`).click();
  const header = page.getByTestId("conversation-header");
  await expect(header).toContainText("3 members · 2 known online");
  const counts = () =>
    page.evaluate(() => {
      const state = (
        window as unknown as {
          __presenceDelta: { full: number; omitted: number };
        }
      ).__presenceDelta;
      return { full: state.full, omitted: state.omitted };
    });
  const before = await counts();
  for (let i = 0; i < 3; i++) {
    const previous = await counts();
    await page.evaluate(async () => {
      const state = (
        window as unknown as {
          __presenceDelta: { offline: boolean; refresh: () => Promise<void> };
        }
      ).__presenceDelta;
      state.offline = true;
      await state.refresh();
    });
    await expect
      .poll(async () => (await counts()).omitted)
      .toBeGreaterThan(previous.omitted);
  }
  await expect(header).toContainText("3 members · 1 known online");
  expect((await counts()).full).toBe(before.full);
});

for (const variant of [
  { theme: "dark", width: 1280, height: 800 },
  { theme: "light", width: 760, height: 520 },
  { theme: "cat-acrylic", width: 1280, height: 800 },
]) {
  test(`presence warning stays in the footer with readable details: ${variant.theme}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({
      width: variant.width,
      height: variant.height,
    });
    await seedThemeBeforeLoad(page, variant.theme);
    await enterChat(page);
    await openBobDm(page);
    const header = page.getByTestId("conversation-header");
    const before = await header.boundingBox();
    await page.evaluate(() => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (command: string, args: unknown) => Promise<unknown>;
        };
        __mockPresenceFailure: (failed: boolean) => void;
      };
      const original = host.__TAURI_INTERNALS__.invoke;
      host.__TAURI_INTERNALS__.invoke = async (command, args) => {
        try {
          return await original(command, args);
        } catch (error) {
          if (command === "get_presence")
            throw {
              kind: "io",
              message: "snapshot read failed: " + "endpoint".repeat(100),
            };
          throw error;
        }
      };
      host.__mockPresenceFailure(true);
    });
    const notice = page
      .getByTestId("sidebar")
      .getByTestId("presence-availability");
    await expect(notice).toBeVisible();
    await expect(notice.getByRole("status")).toHaveText(
      "Presence updates unavailable",
    );
    const summary = notice.locator("summary");
    const detail = notice.getByTestId("presence-failure-detail");
    await expect(detail).toBeHidden();
    await page.screenshot({
      path: testInfo.outputPath("presence-collapsed.png"),
    });
    await summary.focus();
    await page.keyboard.press("Enter");
    await expect(detail).toContainText("snapshot read failed:");
    await expect(detail).toBeVisible();
    expect(await header.boundingBox()).toEqual(before);
    const bounds = await notice.evaluate((element) => {
      const box = element.getBoundingClientRect();
      const sidebar = element
        .closest('[data-testid="sidebar"]')!
        .getBoundingClientRect();
      return {
        overflow: element.scrollWidth - element.clientWidth,
        left: box.left - sidebar.left,
        right: box.right - sidebar.right,
        bottom: box.bottom,
      };
    });
    expect(bounds.overflow).toBeLessThanOrEqual(1);
    expect(bounds.left).toBeGreaterThanOrEqual(0);
    expect(bounds.right).toBeLessThanOrEqual(0);
    expect(bounds.bottom).toBeLessThanOrEqual(variant.height);
    const nav = page.getByTestId("conversation-nav");
    const rowHeight = await nav
      .locator("[data-conv-option]")
      .first()
      .evaluate((row) => row.getBoundingClientRect().height);
    expect(
      await nav.evaluate((element) => element.clientHeight),
    ).toBeGreaterThanOrEqual(rowHeight);
    await expect(page.getByTestId("composer-input")).toBeVisible();
    await page.screenshot({
      path: testInfo.outputPath("presence-expanded.png"),
    });
    await page.keyboard.press("Space");
    await expect(detail).toBeHidden();
    await page.evaluate(() => {
      (
        window as unknown as {
          __mockPresenceFailure: (failed: boolean) => void;
        }
      ).__mockPresenceFailure(false);
    });
    await expect(notice).toBeHidden();
    await page.evaluate(() => {
      (
        window as unknown as {
          __mockPresenceFailure: (failed: boolean) => void;
        }
      ).__mockPresenceFailure(true);
    });
    await expect(notice).toBeVisible();
    await expect(notice).not.toHaveAttribute("open", "");
  });
}

test("profile deduplicates a device with overlapping discovery sources", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "local", last_seen_secs: 0, expires_in_secs: 30 },
              { source: "routed", last_seen_secs: 0, expires_in_secs: 120 },
              { source: "directory", last_seen_secs: 0, expires_in_secs: 10 },
            ],
          },
        ],
      },
    });
  }, BOB);
  await page.getByTestId("conversation-member-profile").click();
  const details = page.getByTestId("presence-device-details");
  await expect(details).toContainText("Freshly observed devices: 1");
  for (const label of [
    "Local network discovery",
    "Cross-network discovery",
    "Discovered through a post office",
  ])
    await expect(details).toContainText(label);
  await expect(page.getByRole("dialog")).toContainText(
    "Offline means this client",
  );
});

test("profile separates immediate introducers from unshared registration origin and expires sources during refresh failure", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "local", last_seen_secs: 0, expires_in_secs: 4 },
              {
                source: "directory",
                last_seen_secs: 0,
                expires_in_secs: 30,
                origin_hops: 0,
                post_office: {
                  user_id: "office-mini",
                  name: "mac-mini-post-office",
                  endpoint: "100.109.255.49:47479",
                },
              },
              {
                source: "directory",
                last_seen_secs: 0,
                expires_in_secs: 30,
                origin_hops: 1,
                post_office: {
                  user_id: "office-2015",
                  name: "mac2015-post-office",
                  endpoint: "192.168.3.72:47479",
                },
              },
            ],
          },
        ],
      },
    });
  }, BOB);
  await page.getByTestId("conversation-member-profile").click();
  const sources = page.getByTestId("member-discovery-sources");
  const origin = page.getByTestId("member-registration-origins");
  await expect(sources).toContainText("Local LAN · UDP multicast");
  await expect(sources).toContainText("Post office · mac-mini-post-office");
  await expect(sources).toContainText("Post office · mac2015-post-office");
  await expect(sources).toContainText(
    "How this client discovered the member; message routes may differ.",
  );
  await expect(sources).toContainText("100.109.255.49:47479");
  await expect(sources).toContainText("192.168.3.72:47479");
  await expect(sources.getByRole("listitem")).toHaveCount(3);
  // Legacy hop distances cannot substitute for a participant-consented origin.
  await expect(origin).toContainText("No shared registration information");
  await expect(origin).not.toContainText("mac-mini-post-office");
  await expect(origin).not.toContainText("mac2015-post-office");
  await sources.scrollIntoViewIfNeeded();
  await page.screenshot({
    path: testInfo.outputPath("member-discovery-sources.png"),
  });
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(true);
  });
  await expect(sources).not.toContainText("Local LAN · UDP multicast", {
    timeout: 10000,
  });
  await expect(sources.getByRole("listitem")).toHaveCount(2);
  await expect(sources).toContainText("mac-mini-post-office");
  await expect(sources).toContainText("mac2015-post-office");
  await expect(origin).toContainText("No shared registration information");
});

test("failed refresh announces unavailability, expires evidence, and recovers", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        last_seen_secs: 0,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "directory", last_seen_secs: 0, expires_in_secs: 4 },
            ],
          },
        ],
      },
    });
  }, BOB);
  // Observe the new directory lease before failing reads; a timer tick can be
  // delayed and the previous local lease has a different expiry.
  await page.getByTestId("conversation-member-profile").click();
  await expect(page.getByTestId("member-discovery-sources")).toContainText(
    "Post office · name unavailable",
  );
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("member-discovery-sources")).toHaveCount(0);
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(true);
  });
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Presence updates unavailable" }),
  ).toBeVisible();
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Offline/,
    { timeout: 10000 },
  );
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(false);
  });
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    "Online",
  );
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: "Presence updates unavailable" }),
  ).toBeHidden();
});

test("expired presence reconnects without green status or an offline prompt, then reaches its fixed bound", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: false,
        last_seen_secs: 20,
        reconnect_expires_in_secs: 10,
        devices: [],
      },
    });
  }, BOB);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    "Slow connection",
  );
  await expect(page.getByTestId("connection-status")).toContainText(
    "Slow connection",
  );
  await expect(
    page.getByTestId(`contact-profile-${BOB}`).getByRole("status"),
  ).toHaveAttribute("aria-label", "Slow connection");
  await expect(page.getByTestId("stranded-prompt")).toHaveCount(0);
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(true);
  });
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Offline/,
    { timeout: 12000 },
  );
  await page.evaluate((account) => {
    const mock = window as unknown as {
      __mockSetPresence: (map: PresenceMap) => void;
      __mockPresenceFailure: (failed: boolean) => void;
    };
    mock.__mockSetPresence({
      [account]: {
        online: true,
        last_seen_secs: 0,
        reconnect_expires_in_secs: 30,
      },
    });
    mock.__mockPresenceFailure(false);
  }, BOB);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    "Online",
  );
  await expect(page.getByTestId("connection-status")).toContainText(
    "Ready to find people",
  );
});

test("cross-network presence stays online for two minutes with one concise quality label", async ({
  page,
}) => {
  await page.clock.install();
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        connection_weak: true,
        last_seen_secs: 0,
        reconnect_expires_in_secs: 120,
        online_expires_in_secs: 120,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "routed", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
        ],
      },
    });
  }, BOB);
  await page.clock.runFor(2100);
  await page.evaluate(() => {
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(true);
  });
  // Exercise elapsed-time expiry without replaying every background poll.
  await page.clock.fastForward(31_000);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Online/,
  );
  await expect(page.getByTestId("connection-status")).not.toContainText(
    "Searching",
  );
  await expect(page.getByTestId("stranded-prompt")).toHaveCount(0);
  await page.clock.fastForward(86_000);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Online/,
  );
  await expect(page.getByTestId("stranded-prompt")).toHaveCount(0);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    "Online · slow connection",
  );
  await expect(page.getByTestId("connection-quality")).toHaveCount(0);
  await expect(
    page.getByText("Messages and delivery confirmations may take longer", {
      exact: false,
    }),
  ).toHaveCount(0);
  await page.screenshot({ path: "test-results/cross-network-two-minutes.png" });
  await page.clock.runFor(4000);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Offline/,
  );
});

test("pure LAN presence expires promptly without a long network-quality notice", async ({
  page,
}) => {
  await page.clock.install();
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        connection_weak: false,
        last_seen_secs: 0,
        online_expires_in_secs: 15,
        reconnect_expires_in_secs: 15,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "local", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
        ],
      },
    });
  }, BOB);
  await page.clock.runFor(2100);
  await page.evaluate(() =>
    (
      window as unknown as { __mockPresenceFailure: (failed: boolean) => void }
    ).__mockPresenceFailure(true),
  );
  await page.clock.runFor(13_000);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    "Online",
  );
  await page.clock.runFor(2100);
  await expect(page.getByTestId("conversation-member-profile")).toHaveAttribute(
    "aria-description",
    /^Offline/,
  );
  await expect(page.getByTestId("connection-quality")).toHaveCount(0);
});

test("a fresh LAN observation clears the routed slow hint without a thirty-second wait", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  const profile = page.getByTestId("conversation-member-profile");
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        connection_weak: true,
        last_seen_secs: 20,
        online_expires_in_secs: 100,
        reconnect_expires_in_secs: 100,
        devices: [],
      },
    });
  }, BOB);
  await expect(profile).toHaveAttribute(
    "aria-description",
    "Online · slow connection",
  );
  await page.evaluate((account) => {
    (
      window as unknown as { __mockSetPresence: (map: PresenceMap) => void }
    ).__mockSetPresence({
      [account]: {
        online: true,
        connection_weak: false,
        last_seen_secs: 0,
        online_expires_in_secs: 120,
        reconnect_expires_in_secs: 120,
        devices: [
          {
            user_id: "device_bob_2222",
            evidence: [
              { source: "local", last_seen_secs: 0, expires_in_secs: 15 },
            ],
          },
        ],
      },
    });
  }, BOB);
  await expect(profile).toHaveAttribute("aria-description", "Online", {
    timeout: 5000,
  });
  await expect(profile.getByText("Online", { exact: true })).toBeVisible();
});

test("offline disclosure keeps the five most recently seen chats and orders the rest before new contacts", async ({
  page,
}) => {
  await page.goto("/");
  await page.evaluate(() => {
    const host = window as unknown as {
      __mockAddPeer: (device: string, id: string, name: string) => void;
      __mockInject: (key: string, text: string, device: string) => void;
      __mockSetPresence: (map: PresenceMap) => void;
    };
    for (const seconds of [750, 60, 20, 40, 10, 30, 50]) {
      const id = "recent_" + seconds;
      const device = "device_" + seconds;
      host.__mockAddPeer(device, id, id);
      host.__mockInject("acc:" + id, "Hi", device);
      host.__mockSetPresence({
        [id]: { online: false, last_seen_secs: seconds },
      });
    }
  });
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  const toggle = page.getByTestId("offline-contacts-toggle");
  const ids = () =>
    page
      .locator("[data-conv-option]")
      .evaluateAll((rows) =>
        rows.map((row) =>
          row.getAttribute("data-testid")?.replace("conversation-row-", ""),
        ),
      );
  const shown = [
    "acc_self_aaaa1111",
    BOB,
    "recent_10",
    "recent_20",
    "recent_30",
    "recent_40",
    "recent_50",
  ];
  await expect(toggle).toHaveAccessibleName("3 offline contacts");
  await expect.poll(ids).toEqual([...shown, GROUP]);
  await toggle.click();
  await expect
    .poll(ids)
    .toEqual([
      ...shown,
      "recent_60",
      "recent_750",
      "acc_carol_cccc3333",
      GROUP,
    ]);
  await toggle.click();
  await expect.poll(ids).toEqual([...shown, GROUP]);
});
