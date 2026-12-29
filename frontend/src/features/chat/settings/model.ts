import { earlyFeatures, featureStages } from "../featureStages";

export const earlyAccessTargets = earlyFeatures.map((feature) => ({
  feature,
  id: "setting-early-access-" + feature,
  entry: featureStages[feature],
}));

/** Navigation and control destinations share one owner; stored preference keys stay stable. */
export const SETTINGS_GROUPS = [
  {
    id: "experience",
    categories: ["general", "appearance", "notifications", "shortcuts"],
  },
  {
    id: "privacyData",
    categories: ["privacy", "permissions", "files", "history"],
  },
  {
    id: "connectionExtensions",
    categories: ["connection", "delivery", "assistance", "integrations"],
  },
] as const;
export type SettingsCategory =
  (typeof SETTINGS_GROUPS)[number]["categories"][number];
export const SETTINGS_CATEGORIES: readonly SettingsCategory[] =
  SETTINGS_GROUPS.flatMap((group) => [...group.categories]);

/** Search only translated labels. Never mount a page or inspect account values to build results. */
export const SETTINGS_CONTROLS: Record<
  SettingsCategory,
  Record<string, string>
> = {
  general: {
    "setting-launch-at-login": "settings.launchAtLogin",
    "setting-speech-auto": "voiceCapture.auto",
    "setting-speech-language": "voiceCapture.language",
    "setting-close-to-tray": "settings.closeToTray",
    "setting-early-access": "earlyAccess.title",
    ...Object.fromEntries(
      earlyAccessTargets.map(({ id, entry }) => [id, entry.title]),
    ),
  },
  appearance: {
    "setting-language": "settings.language",
    "setting-navigation": "workspace.navigation",
    "setting-chat-translation": "translation.title",
    "setting-theme": "settings.theme",
    "setting-wallpaper": "redesign.wallpaper",
    "setting-app-icon": "settings.appIcon",
    "setting-chat-layout": "settings.chatLayout.title",
  },
  notifications: {
    "setting-notifications": "settings.notifications",
    "setting-message-sound": "settings.messageSound",
    "setting-notification-preview": "settings.notificationPreview",
    "setting-calls": "settings.calls",
    "setting-ringtone": "settings.ringtone",
    "setting-media-device-check": "mediaCheck.title",
  },
  shortcuts: {
    "setting-draft-translation": "translation.draftAction",
    "setting-screenshot-capture": "screenshot.now",
    "setting-screenshot-hidden": "screenshot.hidden",
    "setting-screenshot-global": "screenshot.shortcuts.globalTitle",
  },
  permissions: {
    "permission-screen": "permissions.screen",
    "permission-accessibility": "permissions.input",
    "permission-notifications": "settings.notifications",
    "permission-network": "permissions.network",
    "permission-camera": "permissions.camera",
    "permission-microphone": "permissions.microphone",
    "permission-speech": "permissions.speech",
    "permission-photos": "permissions.photos",
  },
  privacy: {
    "setting-privacy-level": "settings.privacyLevel",
    "setting-auto-lock": "settings.autoLock",
    "setting-lock-when-hidden": "settings.lockWhenHidden",
    "setting-stay-signed-in": "settings.staySignedIn",
    "setting-startup-verification": "settings.startupVerification",
    "setting-authenticator": "totp.title",
    "setting-confirm-copy": "settings.confirmCopy",
    "setting-clipboard-clear": "settings.clipboardClear",
    "setting-hidden-contacts": "contactVisibility.title",
  },
  files: {
    "setting-attachment-receive": "files.globalReceiveMode",
    "setting-personal-download-limit": "deviceSettings.limit",
    "setting-download-folder": "settings.downloadFolder",
  },
  history: {
    "setting-retention": "settings.retention",
    "setting-backup": "recovery.createBackup",
  },
  connection: {
    "invisible-switch": "privacy.title",
    "contacts-only-switch": "privacy.contactsOnly",
    "setting-discover-peers": "settings.discoverPeers",
    "setting-announce-device": "settings.announceDevice",
    "setting-discovery-scope": "settings.discoveryScope",
    "setting-discovery-port": "settings.discoveryPort",
    "setting-bridge-discovery": "settings.bridgeDiscovery",
    "setting-origin-sharing": "settings.originSharing",
  },
  delivery: {
    "setting-post-office": "settings.postOffice",
    "setting-post-office-send": "settings.postOfficeSend",
    "setting-post-office-receive": "settings.postOfficeReceive",
    "setting-bridge-hub": "settings.bridgeHub",
    "setting-mailbox-send": "settings.mailbox.send",
    "setting-mailbox-receive": "settings.mailbox.receive",
    "setting-assistance-receive_messages": "settings.assist.receive_messages",
    "setting-assistance-receive_files": "settings.assist.receive_files",
    "setting-assistance-receive_calls": "settings.assist.receive_calls",
  },
  assistance: {
    "setting-mailbox-host": "settings.mailbox.host",
    "setting-assistance-enabled": "settings.assist.enabled",
    "setting-assistance-messages": "settings.assist.messages",
    "setting-assistance-files": "settings.assist.files",
    "setting-assistance-sharers-only": "settings.assist.sharersOnly",
    "setting-voice-relay": "settings.assist.calls",
  },
  integrations: {
    "setting-external-selection-tool": "smartAssistant.title",
    "setting-local-agent-access": "agentAccess.title",
  },
};
/** Additional labels lead to their owning editor, including nested choices. */
export const SETTINGS_SUBITEMS: Record<string, string[]> = {
  "permission-accessibility": ["permissions.remoteInput"],
  "setting-speech-auto": ["voiceCapture.input"],
  ...Object.fromEntries(
    earlyAccessTargets.map(({ id, entry }) => [
      id,
      [
        ...("alias" in entry ? [entry.alias] : []),
        "earlyAccess." + entry.stage,
      ],
    ]),
  ),
  "setting-privacy-level": ["settings.sections.privacyPreset"],
  "setting-chat-translation": [
    "translation.relay",
    "translation.relaySearch",
    "translation.google",
    "translation.apple",
  ],
  "setting-chat-layout": [
    "settings.chatLayout.side",
    "settings.chatLayout.spacing",
    "settings.chatLayout.size",
  ],
  "setting-discovery-scope": [
    "settings.discoveryScopeLocal",
    "settings.discoveryScopeRouted",
  ],
  "setting-bridge-discovery": ["settings.sections.crossNetwork"],
  "setting-post-office": ["settings.sections.offlineDelivery"],
  "setting-local-agent-access": [
    "agentAccess.duration",
    "agentAccess.conversations",
    "agentAccess.activityTitle",
    "agentAccess.setupTitle",
  ],
};
export function appIconSurface(native: boolean, userAgent: string) {
  if (!native) return null;
  if (/Macintosh|Mac OS X/i.test(userAgent)) return "dock";
  if (/Windows NT/i.test(userAgent)) return "shortcut";
  if (/Linux/i.test(userAgent)) return "tray";
  return null;
}

export function settingsCategoryForControl(
  controlId?: string,
): SettingsCategory | undefined {
  if (!controlId) return undefined;
  return SETTINGS_CATEGORIES.find((category) =>
    Object.prototype.hasOwnProperty.call(
      SETTINGS_CONTROLS[category],
      controlId,
    ),
  );
}
export type InactiveReason =
  | "loading"
  | "saving"
  | "relayOff"
  | "physicalOnly"
  | "discoveryPaused"
  | "invisible"
  | "privacyUnknown";

export function retentionTightens(previous: number, next: number): boolean {
  return (
    Number.isFinite(next) && next > 0 && (previous === 0 || next < previous)
  );
}

/** Saved preferences are retained; this projection explains effective availability. */
export function networkControlState(input: {
  loaded: boolean;
  saving: boolean;
  relayEnabled: boolean;
  physicalOnly: boolean;
  discoverPeers: boolean;
  announceDevice: boolean;
  invisible: boolean | null;
  send: boolean;
  receive: boolean;
}) {
  const base: InactiveReason | null = !input.loaded
    ? "loading"
    : input.saving
      ? "saving"
      : null;
  const relayReason: InactiveReason | null =
    base ?? (!input.relayEnabled ? "relayOff" : null);
  const privacyReason: InactiveReason | null =
    input.invisible === null
      ? "privacyUnknown"
      : input.invisible
        ? "invisible"
        : null;
  const directoryReason: InactiveReason | null =
    relayReason ??
    (input.physicalOnly ? "physicalOnly" : null) ??
    privacyReason ??
    (!input.discoverPeers || !input.announceDevice ? "discoveryPaused" : null);
  return {
    privacyReason,
    relay: { disabled: relayReason !== null, reason: relayReason },
    directory: { disabled: directoryReason !== null, reason: directoryReason },
    partialReceive: input.relayEnabled && !input.send && input.receive,
  };
}
