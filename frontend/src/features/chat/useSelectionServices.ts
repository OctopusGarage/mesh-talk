import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import { isTauri } from "@/lib/platform";
import { languageName } from "./translationQueue";
import {
  profile,
  profileLabel,
  refreshDefaults,
  relaySlots,
  type Profiles,
  type RelaySlot,
  type Service,
} from "./translationSession";

type Choice = {
  label: string;
  host: string;
  request: {
    owner: string;
    account: string;
    online: {
      peer: "defaults";
      purpose: { selection: { provider: "google" | RelaySlot } };
      relay_slot?: RelaySlot;
      relay_revision?: string;
    };
  };
};
type Options = {
  scope: string;
  preferred: Service;
  loadFailed?: boolean;
  choices: Choice[];
  languages: Record<string, string>;
};

// The mounted native bridge needs the new preference even when the composer closes.
const nativeBridges = new Set<() => void>();
export function refreshSelectionRecipients() {
  nativeBridges.forEach((refresh) => refresh());
}
let saving = Promise.resolve();
export function rememberSelectionService(options: Options, choice?: Choice) {
  const { owner, account } = options.choices[0].request;
  const online = choice?.request.online;
  const selection = {
    provider: online?.purpose.selection.provider ?? "system",
    revision: online?.relay_revision,
  };
  const write = saving.then(async () => {
    await invoke("conversation_translation", {
      owner,
      account,
      peer: "defaults",
      selection,
    });
    nativeBridges.forEach((refresh) => refresh());
  });
  saving = write.catch(() => {});
  return write;
}

// Share display metadata only. Rust resolves credentials and checks the
// selected revision again when the user explicitly requests translation.
export function useSelectionServices(
  enabled = true,
  nativeBridge = false,
  recipientOnly = false,
) {
  const { t, i18n } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const account = useChat((s) => s.myAccountId);
  const locale = i18n.language;
  const scope =
    enabled && isTauri() && owner && account
      ? JSON.stringify([owner, account, generation])
      : "";
  const [options, setOptions] = useState<Options>();
  // A new activation must resolve the current profile inventory before observation.
  if (options && options.scope !== scope) setOptions(undefined);
  useEffect(() => {
    if (!scope || !owner || !account) return;
    let revision = 0;
    const load = async () => {
      const ticket = ++revision;
      await saving;
      if (ticket !== revision) return;
      const args = { owner, account, peer: "defaults" as const };
      const google = {
        peer: args.peer,
        purpose: { selection: { provider: "google" as const } },
      };
      const choices: Choice[] = [
        {
          label: t("translation.google"),
          host: "Google",
          request: { owner, account, online: google },
        },
      ];
      const languages: Record<string, string> = {};
      const [profiles, inventory] = await Promise.all([
        invoke<Profiles & { selection_provider?: Service }>(
          "conversation_translation",
          args,
        ).catch(() => null),
        recipientOnly
          ? null
          : invoke<[number, string]>("translate_message", {
              owner,
              account,
              online: google,
              mode: 1,
              text: "",
              target: "en",
            }).catch(() => null),
      ]);
      if (ticket !== revision) return;
      if (inventory?.[0] === 0) {
        for (const code of Object.keys(JSON.parse(inventory[1]))) {
          if (code === "zh-CN" || code === "zh-TW") continue;
          languages[code] = languageName(code, locale);
        }
      }
      if (profiles)
        for (const slot of relaySlots) {
          const config = profile(profiles, slot);
          if (!config?.revision) continue;
          choices.push({
            label: profileLabel(profiles, slot, t),
            host: new URL(config.endpoint).host,
            request: {
              owner,
              account,
              online: {
                peer: args.peer,
                purpose: { selection: { provider: slot } },
                relay_slot: slot,
                relay_revision: config.revision,
              },
            },
          });
        }
      setOptions({
        scope,
        choices,
        languages,
        preferred: profiles?.selection_provider ?? "system",
        loadFailed: !profiles,
      });
    };
    const refresh = (changed = false) => {
      if (changed) void load();
    };
    void load();
    refreshDefaults.add(refresh);
    if (nativeBridge || recipientOnly) nativeBridges.add(load);
    return () => {
      ++revision;
      refreshDefaults.delete(refresh);
      nativeBridges.delete(load);
    };
  }, [owner, account, scope, t, locale, nativeBridge, recipientOnly]);
  return {
    retry: () => refreshDefaults.forEach((refresh) => refresh(true)),
    scope,
    options: options?.scope === scope ? options : undefined,
    loading: !!scope && options?.scope !== scope,
  };
}
