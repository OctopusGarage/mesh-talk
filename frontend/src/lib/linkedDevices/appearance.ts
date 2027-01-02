import {
  appearanceRequest,
  useAppearanceWrites,
  nativeAppearance,
  publicAppearanceReady,
  publicChoice,
  restoringPublicAppearance,
  projectPublicAppearance,
  savedPublicAppearance,
} from "../appearancePersistence";
import { errorMessage } from "../error";
import { startRecoveryRefresh } from "../recoveryRefresh";
import { readLinkedSyncPolicy, type LinkedPolicyTrigger } from "./syncPolicy";
import {
  startLinkedCustomizationPacks,
  publishCustomizationPacksBeforeLink,
} from "./customizationPacks";
import {
  startLinkedAvatarOverrides,
  publishAvatarOverridesBeforeLink,
} from "./avatarOverrides";
import { reconcileAccountSettings } from "../api/settings";
import { useSettings } from "@/store/settings";
import { usePacks } from "@/store/packs";
import { privacyFromSettings } from "../privacySettings";
import { asRingtoneId } from "../ringtones";
import { captureRuntimeOwner } from "@/store/ownership";
import { useAppLock } from "@/store/appLock";
import { useChat } from "@/store/chat";
import { readWithDeadline } from "../readDeadline";
import { subscribeDocumentInvalidation } from "../syncInvalidation";
import { chat } from "@/lib/api/chat";
import {
  appearanceValues,
  savedAppearanceValues,
  legacyPackChoices,
  applyLinkedAppearance,
  useTheme,
} from "@/lib/theme";
import { createLinkedPreferencePublisher } from "./preferencePublisher";
import {
  applyAccountLanguage,
  prepareAccountLanguage,
  savedLanguage,
  subscribeLanguageChanges,
} from "../i18n";

/** Preserve the existing device's saved look before it issues a pairing code. */
export async function publishAppearanceBeforeLink(
  owner: string,
): Promise<void> {
  const lease = captureRuntimeOwner();
  const accountId = useChat.getState().myAccountId;
  if (!accountId) throw new Error("Account identity is not ready");
  const requireCurrent = () => {
    if (
      lease.owner !== owner ||
      !lease.current() ||
      useChat.getState().myAccountId !== accountId
    )
      throw new Error("Account changed during settings preparation");
  };
  requireCurrent();
  await reconcileAccountSettings(owner, accountId, true);
  requireCurrent();
  await publishCustomizationPacksBeforeLink(owner);
  requireCurrent();
  await publishAvatarOverridesBeforeLink(owner);
  requireCurrent();
  const existing = new Set(
    (await chat.getAccountPreferences("appearance", owner)).map(
      (record) => record.key,
    ),
  );
  requireCurrent();
  let saved = savedAppearanceValues();
  const language = savedLanguage();
  if (language) saved.language = language;
  if (nativeAppearance()) {
    await publicAppearanceReady();
    requireCurrent();
    const installed = new Set(
      usePacks
        .getState()
        .packs.filter((pack) => pack.kind === "theme")
        .map((pack) => pack.id),
    );
    const local = await appearanceRequest(
      { owner, account: accountId },
      { kind: "import", values: legacyPackChoices(installed) },
    );
    requireCurrent();
    saved = {
      ...Object.fromEntries(
        Object.entries(saved).filter(([key, value]) =>
          publicChoice(key, value),
        ),
      ),
      ...savedPublicAppearance(),
      ...local.values,
    };
  }
  for (const [key, value] of Object.entries(saved)) {
    if (!existing.has(key)) {
      if (
        lease.owner !== owner ||
        !lease.current() ||
        useChat.getState().myAccountId !== accountId
      )
        throw new Error("Account changed during appearance preparation");
      await chat.seedAccountPreference(
        "appearance",
        key,
        value,
        owner,
        accountId,
      );
    }
  }
  requireCurrent();
}

/** Reconcile the signed-in account's appearance with the local theme store. */
export function startLinkedAppearance(owner: string): () => void {
  if (nativeAppearance()) {
    projectPublicAppearance(() => {
      if (!publicChoice("theme", useTheme.getState().theme))
        applyLinkedAppearance("theme", savedPublicAppearance().theme ?? "dark");
      applyLinkedAppearance("pack_wallpaper_ids", "{}");
    });
  }
  const stopPacks = startLinkedCustomizationPacks(
    owner,
    useTheme.getState().theme,
  );
  const installedPackScope = usePacks.getState().scope;
  const stopAvatars = startLinkedAvatarOverrides(owner);
  let active = true;
  const lease = captureRuntimeOwner();
  const accountId = useChat.getState().myAccountId;
  const current = () =>
    active &&
    !useAppLock.getState().locked &&
    lease.owner === owner &&
    lease.current() &&
    Boolean(accountId) &&
    useChat.getState().myAccountId === accountId;
  let polling = false;
  let dirty = false;
  let applying = false;
  const native = nativeAppearance();
  const scope = { owner, account: accountId! };
  const edits = new Set<string>();
  let writes = Promise.resolve();
  const save = (operation: Parameters<typeof appearanceRequest>[1]) => {
    const task = writes.then(async () => {
      if (!current()) throw new Error("Appearance owner changed");
      return appearanceRequest(scope, operation);
    });
    writes = task.then(
      () => {},
      (error) => {
        if (
          current() &&
          (operation.kind !== "edit" ||
            pendingWrites.get(operation.key) === task)
        )
          useChat.setState({ error: errorMessage(error) });
      },
    );
    return task;
  };
  const feedback = new Map<string, object>();
  const pendingWrites = new Map<string, Promise<unknown>>();
  const failedWrites = new Map<string, string>();
  const persistEdit = (key: string, value: string) => {
    failedWrites.delete(key);
    const task = save({ kind: "edit", key, value });
    pendingWrites.set(key, task);
    const latest = () => current() && pendingWrites.get(key) === task;
    const report = (
      state: NonNullable<
        ReturnType<typeof useAppearanceWrites.getState>["theme"]
      >,
    ) => {
      if ((key === "theme" || key === "language") && latest()) {
        feedback.set(key, state);
        useAppearanceWrites.setState({ [key]: state });
      }
    };
    report({ value, state: "saving" });
    void task.then(
      () => report({ value, state: "saved" }),
      (error) => {
        if (!latest()) return;
        failedWrites.set(key, value);
        report({
          value,
          state: "failed",
          error: errorMessage(error),
          retry: () => {
            if (latest() && failedWrites.get(key) === value) edit(key, value);
          },
        });
      },
    );
  };
  const publisher = createLinkedPreferencePublisher(
    async (key, value) => {
      if (!current())
        return Promise.reject(
          new Error("Account changed during appearance synchronization"),
        );
      if (native) {
        await pendingWrites.get(key);
        if (!current()) throw new Error("Appearance owner changed");
      }
      const result = await chat.setAccountPreference(
        "appearance",
        key,
        value,
        owner,
        accountId,
      );
      if (native && current() && value !== null) {
        await save({ kind: "acknowledge", key, value });
      }
      return result;
    },
    (error) => console.warn("Could not save linked appearance", error),
  );
  const edit = (key: string, value: string) => {
    if (native) {
      edits.add(key);
      persistEdit(key, value);
    }
    publisher.publish(key, value);
  };
  let previous = appearanceValues();
  const unsubscribeLanguage = subscribeLanguageChanges((language) => {
    if (current() && !applying && !restoringPublicAppearance())
      edit("language", language);
  });
  const unsubscribe = useTheme.subscribe(() => {
    const next = appearanceValues();
    if (current() && !applying && !restoringPublicAppearance()) {
      for (const [key, value] of Object.entries(next)) {
        if (previous[key] !== value) edit(key, value);
      }
    }
    previous = next;
  });
  let installedPacks = usePacks.getState().packs;
  let selectedPack = usePacks.getState().selectedTheme;
  const unsubscribePacks = usePacks.subscribe((state) => {
    if (state.packs === installedPacks && state.selectedTheme === selectedPack)
      return;
    installedPacks = state.packs;
    selectedPack = state.selectedTheme;
    if (
      !current() ||
      ["dark", "light", "oled"].includes(useTheme.getState().theme)
    )
      return;
    applying = true;
    try {
      // A matching theme can arrive after its small preference record. Missing
      // assets use fallback CSS while retaining the account's selected ID.
      useTheme.getState().refresh(true);
    } finally {
      applying = false;
      previous = appearanceValues();
    }
  });
  let restored = false;
  const restore = async () => {
    await readWithDeadline(publicAppearanceReady);
    if (!current()) return;
    const local = await readWithDeadline(() =>
      appearanceRequest(scope, { kind: "read" }),
    );
    for (const [key, value] of Object.entries(local.values)) {
      if (!current()) return;
      if (edits.has(key)) continue;
      if (
        key === "theme" &&
        !publicChoice(key, value) &&
        !(await usePacks.getState().prepareTheme(value))
      )
        continue;
      if (key === "language" && !(await prepareAccountLanguage(value)))
        continue;
      if (!current() || edits.has(key)) continue;
      applying = true;
      try {
        projectPublicAppearance(() => {
          if (key === "language") applyAccountLanguage(value);
          else applyLinkedAppearance(key, value);
        });
        if (local.pending.includes(key)) publisher.publish(key, value);
      } finally {
        applying = false;
        previous = appearanceValues();
      }
    }
    if (current()) {
      restored = true;
      useTheme.setState({ restoredScope: installedPackScope });
    }
  };
  const reconcile = async (trigger?: LinkedPolicyTrigger) => {
    if (!current()) return;
    if (polling) {
      // A queued invalidation can revoke sync permission while a read or
      // theme load is pending. Hold edits and re-read before applying more.
      publisher.setEnabled(false);
      dirty = true;
      return;
    }
    polling = true;
    try {
      for (const [key, value] of [...failedWrites]) persistEdit(key, value);
      if (native && !restored) {
        await restore();
        if (!current()) return;
        trigger = undefined;
      }
      // A failed policy refresh must not leave the last opt-in in effect.
      // Native settings still reconcile local runtime state while sync is off.
      publisher.setEnabled(false);
      const [policy, settings] = await Promise.all([
        readLinkedSyncPolicy(owner, accountId!, trigger),
        readWithDeadline(() => reconcileAccountSettings(owner, accountId!)),
      ]);
      if (!current()) return;
      if (settings && useSettings.getState().owner === owner) {
        const store = useSettings.getState();
        store.setCallsEnabled(settings.calls_enabled);
        store.setNotificationsEnabled(settings.notifications);
        store.setRingtone(asRingtoneId(settings.ringtone));
        store.setPrivacy(privacyFromSettings(settings));
      }
      if (policy.appearance && !dirty) {
        publisher.setEnabled(true);
        const records = await readWithDeadline(() =>
          chat.getAccountPreferences("appearance", owner),
        );
        if (!current() || dirty) return;
        for (const record of records) {
          if (!current() || dirty) return;
          if (
            !publisher.shouldApply(
              record.key,
              record.revision,
              record.device_id,
            )
          )
            continue;
          if (
            record.key === "theme" &&
            record.value &&
            !["dark", "light", "oled"].includes(record.value)
          ) {
            // Hydration observes remote state; local edits retain publication
            // authority throughout this await and can invalidate this revision.
            const prepared = await usePacks
              .getState()
              .prepareTheme(record.value);
            if (!prepared) continue;
          }
          if (
            record.key === "language" &&
            !(await prepareAccountLanguage(record.value))
          ) {
            continue;
          }
          if (!current() || dirty) return;
          if (
            !publisher.shouldApply(
              record.key,
              record.revision,
              record.device_id,
            )
          )
            continue;
          applying = true;
          try {
            if (record.key === "language") applyAccountLanguage(record.value);
            else applyLinkedAppearance(record.key, record.value);
          } finally {
            applying = false;
            previous = appearanceValues();
          }
          if (native) {
            const value =
              record.key === "language"
                ? (record.value ?? "en")
                : appearanceValues()[record.key];
            if (value !== undefined)
              await save({ kind: "project", key: record.key, value });
          }
          if (!current() || dirty) return;
          publisher.markApplied(record.key, record.revision, record.device_id);
        }
      }
    } catch (error) {
      // The browser preview has no native node; a later poll retries desktop failures.
      if (import.meta.env.PROD)
        console.warn("Could not reconcile linked appearance", error);
    } finally {
      polling = false;
      if (current() && dirty) {
        dirty = false;
        queueMicrotask(() => void reconcile());
      }
    }
  };
  const unlisten = subscribeDocumentInvalidation(owner, (change) => {
    void reconcile(change);
  });
  void reconcile();
  const stopRecovery = startRecoveryRefresh(() => void reconcile("recovery"));
  return () => {
    active = false;
    for (const key of ["theme", "language"] as const) {
      if (
        feedback.has(key) &&
        useAppearanceWrites.getState()[key] === feedback.get(key)
      )
        useAppearanceWrites.setState({ [key]: undefined });
    }
    publisher.stop();
    const ownsPackScope = usePacks.getState().scope === installedPackScope;
    stopPacks();
    // The subscriber is already inactive: explicitly revoke private CSS when
    // this lifecycle retires, without clearing a replacement account's theme.
    if (ownsPackScope) {
      if (native) {
        const publicTheme = savedPublicAppearance().theme ?? "dark";
        projectPublicAppearance(() => {
          applyLinkedAppearance("theme", publicTheme);
          applyLinkedAppearance("pack_wallpaper_ids", "{}");
        });
      }
      useTheme.getState().refresh(true);
    }
    stopAvatars();
    unsubscribe();
    unsubscribeLanguage();
    unsubscribePacks();
    unlisten();
    stopRecovery();
  };
}
