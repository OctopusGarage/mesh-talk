import type { AppSettings } from "@/lib/types";
import type { ComponentType } from "react";
import type { SettingsCategory } from "./model";
import type { SettingsController } from "./useSettingsController";

export type SettingsPageProps = {
  controller: SettingsController;
  limitDraft?: string;
  onLimitSaving?: (saving: boolean) => void;
  onLimitDraft?: (value: string | undefined) => void;
  presetDraft: AppSettings["privacy_level"] | null;
  onDraftChange: (draft: AppSettings["privacy_level"] | null) => void;
  onAgentSettings: () => void;
  onVisibility: () => void;
  onNotifications: () => void;
};
type Page = ComponentType<SettingsPageProps>;
const loaders: Record<SettingsCategory, () => Promise<Page>> = {
  general: () => import("./GeneralSettings").then((m) => m.GeneralSettings),
  appearance: () =>
    import("./AppearanceSettings").then((m) => m.AppearanceSettings),
  shortcuts: () =>
    import("./ScreenshotShortcutSettings").then(
      (m) => m.ScreenshotShortcutSettings,
    ),
  permissions: () =>
    import("../DevicePermissions").then((m) => m.PermissionsPage),
  notifications: () =>
    import("./NotificationSettings").then((m) => m.NotificationSettings),
  connection: () =>
    import("./NetworkSettings").then((m) => m.DiscoverySettings),
  delivery: () => import("./NetworkSettings").then((m) => m.DeliverySettings),
  assistance: () =>
    import("./NetworkSettings").then((m) => m.AssistanceSettings),
  privacy: () => import("./SecuritySettings").then((m) => m.SecuritySettings),
  integrations: () =>
    import("./LocalAgentSettings").then((m) => m.LocalAgentSettings),
  files: () => import("./FileSettings").then((m) => m.FileSettings),
  history: () => import("./HistorySettings").then((m) => m.HistorySettings),
};

// Importing a category never mounts its editors or reads account state.
export function loadSettingsPage(category: SettingsCategory) {
  const ready = loadedSettingsPage(category);
  if (ready) return Promise.resolve(ready);
  const pending = imports.get(category);
  if (pending) return pending;
  const request = loaders[category]()
    .then((page) => {
      pages.set(category, page);
      return page;
    })
    .finally(() => imports.delete(category));
  imports.set(category, request);
  return request;
}
const imports = new Map<SettingsCategory, Promise<Page>>();
const pages = new Map<SettingsCategory, Page>();
export function loadedSettingsPage(category: SettingsCategory) {
  return pages.get(category);
}
export function settingsIntent(category: SettingsCategory) {
  const warm = () => {
    void loadSettingsPage(category).catch(() => {});
  };
  return { onPointerEnter: warm, onFocus: warm, onPointerDown: warm };
}
