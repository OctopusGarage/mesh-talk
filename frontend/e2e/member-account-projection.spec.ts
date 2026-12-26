import { test, expect } from "./tauri-mock";
import { BOB, CHANNEL, enterChat } from "./helpers/session";

for (const result of ["pending", "not_admitted"] as const) {
  test(`Leave ${result} survives navigation without duplicate or endless submission`, async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await page.getByTestId("members-trigger").click();
    await page.getByRole("button", { name: "Transfer ownership bob" }).click();
    await page
      .getByRole("button", { name: "Transfer ownership", exact: true })
      .click();
    await page.evaluate(
      ({ result }) => {
        const host = window as unknown as {
          __leaveCalls: number;
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        };
        const original = host.__TAURI_INTERNALS__.invoke;
        let pending: Record<string, unknown> | undefined;
        host.__leaveCalls = 0;
        host.__TAURI_INTERNALS__.invoke = async (command, args) => {
          if (
            command === "owner_submit_account_group_control" &&
            (args.operation as { kind?: string }).kind === "leave_account"
          ) {
            host.__leaveCalls++;
            if (result === "not_admitted")
              throw {
                kind: "invalid-input",
                message:
                  "group account-membership format update required for this operation",
              };
            pending = {
              id: args.operationId,
              account_id: args.expectedAccount,
              group: args.channelId,
              kind: "leave_account",
              phase: { kind: "waiting_for_executor" },
              executions: [],
              committed_events: [],
              primary_event: null,
            };
            return pending;
          }
          if (
            pending &&
            command === "owner_account_group_operation_status" &&
            args.operationId === pending.id
          )
            return pending;
          if (pending && command === "owner_list_account_group_operations")
            return [pending];
          return original(command, args);
        };
      },
      { result },
    );
    const dialog = page.getByRole("dialog");
    await page.keyboard.press("Escape");
    await page.getByTestId("conversation-more").click();
    await page.getByTestId("group-settings-trigger").click();
    await dialog
      .getByRole("button", { name: "Leave channel", exact: true })
      .click();
    const confirm = dialog.getByRole("button", {
      name: "Leave channel",
      exact: true,
    });
    await confirm.click();
    if (result === "not_admitted") {
      await expect(dialog.getByRole("alert")).toContainText(
        "account-membership format update required",
      );
      await expect(confirm).toBeEnabled();
      await expect(
        page.getByText(
          "The result is unconfirmed. Check this operation before retrying.",
        ),
      ).toHaveCount(0);
    } else {
      await expect(confirm).toBeDisabled();
      await page.keyboard.press("Escape");
      await page.getByTestId(`conversation-row-${BOB.account}`).click();
      await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
      await page.getByTestId("conversation-more").click();
      await page.getByTestId("group-settings-trigger").click();
      await expect(confirm).toBeDisabled();
      await expect(
        dialog.getByRole("status").filter({
          hasText:
            "Waiting for one of your linked devices to execute this account action.",
        }),
      ).toBeVisible();
    }
    expect(
      await page.evaluate(
        () => (window as unknown as { __leaveCalls: number }).__leaveCalls,
      ),
    ).toBe(1);
  });
}

test.use({ viewport: { width: 1100, height: 800 } });

test("linked devices render as one member and native owner-account authority applies on a sibling", async ({
  page,
}, testInfo) => {
  await enterChat(page);
  await page.evaluate(
    ({ account, device, channel }) => {
      const win = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      const original = win.__TAURI_INTERNALS__.invoke;
      win.__TAURI_INTERNALS__.invoke = async (command, args) => {
        if (command === "channel_members")
          return {
            owner: "original-owner-device",
            owner_account_id: "acc_self_aaaa1111",
            can_manage: true,
            history_policy: "off",
            members: [
              {
                user_id: "device_self_linked",
                account_id: "acc_self_aaaa1111",
                name: "Messi10",
              },
              {
                user_id: "device_self_0001",
                account_id: "acc_self_aaaa1111",
                name: "Old owner name",
              },
              { user_id: device, account_id: account, name: "Ronaldo" },
            ],
          };
        const result = await original(command, args);
        if (command === "list_accounts")
          return [
            ...(result as object[]),
            {
              account_id: "acc_self_aaaa1111",
              names: ["Canonical owner"],
              device_count: 2,
            },
          ];
        if (command === "get_presence")
          return {
            ...(result as object),
            [channel]: {
              online: true,
              last_seen_secs: null,
              devices: [],
              member_count: 2,
              online_count: 2,
            },
          };
        return result;
      };
    },
    { ...BOB, channel: CHANNEL.id },
  );
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await page.getByTestId("members-trigger").click();
  const dialog = page.getByRole("dialog");
  await expect(dialog.locator("[data-member-row]")).toHaveCount(2);
  await expect(dialog.getByRole("heading", { level: 2 })).toContainText(
    "2 members",
  );
  await expect(dialog.getByTestId("member-owner-badge")).toHaveCount(1);
  await expect(
    dialog.getByTestId("member-profile-device_self_0001"),
  ).toContainText("Canonical owner");
  await expect(dialog.getByText("Messi10")).toHaveCount(0);
  await expect(dialog.getByTestId("member-dm-device_self_linked")).toHaveCount(
    0,
  );
  await expect(dialog.getByTestId(`member-dm-${BOB.device}`)).toHaveCount(1);
  await expect(dialog.locator('[data-testid^="member-devices-"]')).toHaveCount(
    0,
  );
  await expect(dialog.getByText(/Devices \(/)).toHaveCount(0);
  await expect(
    dialog.getByText(/device_self_linked|device_self_0001/),
  ).toHaveCount(0);
  await expect(
    dialog.getByRole("combobox", { name: "History for new members" }),
  ).toHaveCount(0);
  await expect(dialog.getByTestId("dissolve-channel-trigger")).toHaveCount(0);
  await page.screenshot({ path: testInfo.outputPath("members-desktop.png") });
  await page.setViewportSize({ width: 620, height: 700 });
  await page.screenshot({ path: testInfo.outputPath("members-narrow.png") });
  await page.keyboard.press("Escape");
  await page.getByTestId("conversation-more").click();
  await page.getByTestId("group-settings-trigger").click();
  await expect(dialog.getByTestId("dissolve-channel-trigger")).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "Group settings", exact: true }),
  ).toBeVisible();
  await expect(dialog.locator('[data-testid^="member-devices-"]')).toHaveCount(
    0,
  );
  await page.keyboard.press("Escape");
  await page.getByTestId("members-trigger").click();
  await expect(dialog.getByTestId("group-settings-trigger")).toHaveCount(0);
  await expect(
    dialog.getByTestId("member-remove-account-acc_self_aaaa1111"),
  ).toHaveCount(0);
});

for (const allowed of [true, false]) {
  test(`sidebar rename uses native account authority ${allowed}`, async ({
    page,
  }) => {
    await page.addInitScript((canManage) => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      const original = host.__TAURI_INTERNALS__.invoke;
      host.__TAURI_INTERNALS__.invoke = async (command, args) => {
        const result = await original(command, args);
        if (command !== "list_channels") return result;
        return (result as Array<Record<string, unknown>>).map((channel) => ({
          ...channel,
          owner: canManage ? "original-owner-device" : "device_self_0001",
          owner_account_id: "acc_self_aaaa1111",
          can_manage: canManage,
        }));
      };
    }, allowed);
    await enterChat(page);
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).hover();
    await page.getByTestId(`conversation-actions-${CHANNEL.id}`).click();
    await page.getByTestId(`conversation-rename-${CHANNEL.id}`).click();
    await expect(page.getByRole("dialog").getByRole("heading")).toHaveText(
      allowed ? "Rename channel" : "Personal channel alias",
    );
  });
}

for (const width of [1300, 1000]) {
  test(`previous-account groups preserve history without current-account actions at ${width}px`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize({ width, height: 800 });
    const previousName = "此前账号的历史群聊：保留本机记录与较长的群名称";
    const previousId = "chan_previous_account";
    await page.addInitScript(
      ({ id, name }) => {
        const host = window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        };
        const original = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command, args) => {
          const result = await original(command, args);
          if (command !== "list_channels") return result;
          const channels = result as Array<Record<string, unknown>>;
          return [
            ...channels,
            {
              ...channels[0],
              channel_id: id,
              name,
              previous_account: "acc_previous",
              left: true,
              pending_invite: true,
              can_manage: false,
            },
          ];
        };
      },
      { id: previousId, name: previousName },
    );
    await enterChat(page);
    await expect(
      page.getByTestId(`conversation-row-${CHANNEL.id}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`conversation-row-${previousId}`),
    ).toHaveCount(0);
    const history = page.getByTestId("previous-account-groups");
    await expect(history).toBeVisible();
    await expect(history).not.toHaveAttribute("open", "");
    const summary = history.locator("summary");
    await summary.focus();
    await page.keyboard.press("Enter");
    const group = history.getByRole("button", { name: previousName });
    await expect(group).toBeVisible();
    await expect(group).toHaveAttribute("title", previousName);
    await group.click();
    await expect(page.getByTestId("conversation-header")).toContainText(
      "Previous account",
    );
    await expect(page.getByTestId("conversation-header")).not.toContainText(
      "Left channel",
    );
    await expect(page.getByTestId("conversation-empty")).toHaveText(
      "No messages are kept on this device.",
    );
    await expect(
      page.getByText(
        "This group belongs to a previous account. You can read the history kept on this device.",
      ),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Accept invitation" }),
    ).toHaveCount(0);
    await expect(
      page.getByTestId("pending-invite-decline-trigger"),
    ).toHaveCount(0);
    await expect(page.getByTestId("composer-more-tools")).toHaveCount(0);
    await page.screenshot({
      path: testInfo.outputPath(`previous-account-${width}.png`),
    });
  });
}
