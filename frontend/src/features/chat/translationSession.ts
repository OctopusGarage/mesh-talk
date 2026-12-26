import { createContext, useContext } from "react";

export const relaySlots = [
  "relay",
  "relay2",
  "relay3",
  "relay4",
  "relay5",
  "relay6",
  "relay7",
  "relay8",
  "relay9",
  "relay10",
] as const;
export type RelaySlot = (typeof relaySlots)[number];
export type Service = "system" | "google" | RelaySlot;
export const MAX_EXTRA = 2;
export function isRelay(service?: Service): service is RelaySlot {
  return !!service && service !== "google" && service !== "system";
}
export type Policy = {
  provider?: Service;
  compare?: Partial<Record<Service, number>>;
  enabled: boolean;
  target: string;
  draft_target?: string | null;
  direction: "both" | "incoming" | "outgoing";
  history_limit?: number | null;
  manual_draft?: boolean;
  preview: boolean;
};

export function draftMode(policy: Partial<Policy>) {
  return policy.preview
    ? "autoPreview"
    : policy.manual_draft
      ? "manual"
      : "off";
}

export type RelayInfo = {
  name?: string;
  endpoint: string;
  model: string;
  revision: string;
};
export type Profiles = {
  relay?: RelayInfo | null;
  relays?: Partial<Record<RelaySlot, RelayInfo>>;
};
export function profile(source: Profiles | undefined, slot?: Service) {
  return slot === "relay"
    ? source?.relay
    : isRelay(slot)
      ? source?.relays?.[slot]
      : undefined;
}
export function isLoopbackEndpoint(url: URL) {
  return ["localhost", "127.0.0.1", "[::1]"].includes(url.hostname);
}

export function remoteTranslation(source: Profiles, service?: Service) {
  const config = profile(source, service);
  return (
    service === "google" ||
    (!!config && !isLoopbackEndpoint(new URL(config.endpoint)))
  );
}

export function translationAvailable(
  source: Profiles & { provider?: Service; native_available?: boolean },
) {
  const provider = source.provider ?? "system";
  return isRelay(provider)
    ? !!profile(source, provider)
    : provider === "google" || source.native_available !== false;
}
export function profileLabel(
  source: Profiles,
  slot: RelaySlot,
  t: (key: string) => string,
) {
  const fallback = t("translation.relay");
  const reserved = new Set(
    [
      t("translation.google"),
      t("translation.apple"),
      t("translation.off"),
      fallback,
      "Google",
      "Google Translate",
      "Apple",
    ].map((label) => label.toLowerCase()),
  );
  // Reserve generated labels even before a profile is configured. A user
  // name can also collide with a disambiguated label from an earlier slot.
  const used = new Set(
    relaySlots.map((_, i) =>
      (i ? fallback + " " + (i + 1) : fallback).toLowerCase(),
    ),
  );
  for (const [i, other] of relaySlots.entries()) {
    const name = profile(source, other)?.name?.trim();
    if (!name) {
      if (other === slot) return i ? fallback + " " + (i + 1) : fallback;
      continue;
    }
    const key = name.toLowerCase();
    let label = name;
    if (reserved.has(key) || used.has(key))
      label += " · " + fallback + " " + (i + 1);
    else if (
      relaySlots.some(
        (candidate) =>
          candidate !== other &&
          profile(source, candidate)?.name?.trim().toLowerCase() === key,
      )
    )
      label += " · " + (i + 1);
    while (used.has(label.toLowerCase())) label += " · " + (i + 1);
    if (other === slot) return label;
    used.add(label.toLowerCase());
  }
  return fallback;
}
export function revisions(source?: Profiles) {
  return Object.fromEntries(
    relaySlots.flatMap((slot) => {
      const config = profile(source, slot);
      return config ? [[slot, config.revision]] : [];
    }),
  );
}
export const services: Service[] = ["system", "google", ...relaySlots];
export function alternatives(
  state: Profiles & {
    provider?: Service;
    native_available?: boolean;
  },
) {
  return services.filter(
    (s) =>
      s !== (state.provider ?? "system") &&
      (s !== "system" || state.native_available !== false) &&
      (!isRelay(s) || profile(state, s)),
  );
}
export type RelayChange =
  | {
      action: "save";
      name?: string;
      endpoint: string;
      model: string;
      key: string;
    }
  | { action: "remove" };
export type Display = Pick<
  Policy,
  "provider" | "target" | "direction" | "compare"
> &
  Profiles;
export const refreshDefaults = new Set<(relayChanged?: boolean) => void>();

export type Identity = { owner: string; account: string; generation: number };
type Session = Identity & {
  cache: TranslationCache;
  displays: Map<string, Display>;
};
export const SessionContext = createContext<Session | undefined>(undefined);

export function useTranslationSession(scope: Identity | null) {
  const session = useContext(SessionContext);
  return scope &&
    session &&
    scope.owner === session.owner &&
    scope.account === session.account &&
    scope.generation === session.generation
    ? session
    : undefined;
}

// One unlocked chat session. Bound both short-message count and retained
// UTF-16 payload. Reads during render must not change eviction order.
export class TranslationCache {
  private entries = new Map<
    string,
    {
      key: string;
      status: number;
      text: string;
      installation: undefined;
      row?: string;
      size: number;
    }
  >();
  // A bounded hint for synchronous restoration before the first intersection.
  // Only an exact full-key hit can ever supply a translation.
  private rows = new Map<string, { key: string; original: string }>();
  keyFor(row: string, original: string) {
    const saved = this.rows.get(row);
    return saved?.original === original ? saved.key : undefined;
  }
  private revision = 0;
  get epoch() {
    return this.revision;
  }
  private units = 0;
  private hidden = new Set<string>();

  isHidden(scope: string, id: string) {
    return this.hidden.has(JSON.stringify([scope, id]));
  }

  setHidden(scope: string, id: string, hide: boolean) {
    const key = JSON.stringify([scope, id]);
    this.hidden.delete(key);
    if (!hide) return;
    if (this.hidden.size >= 2048)
      this.hidden.delete(this.hidden.values().next().value!);
    this.hidden.add(key);
  }

  clear() {
    this.revision++;
    this.entries.clear();
    this.rows.clear();
    this.hidden.clear();
    this.units = 0;
  }

  get(key: string) {
    return this.entries.get(key);
  }

  remember(
    key: string,
    status: number,
    text: string,
    row?: string,
    original = "",
  ) {
    // 1 means unchanged / no language detected. Errors and downloads must retry.
    if ((status !== 0 && status !== 1) || this.entries.has(key)) return;
    const size =
      key.length + text.length + (row?.length ?? 0) + original.length;
    if (size > 1_048_576) return;
    while (this.entries.size >= 512 || this.units + size > 1_048_576) {
      const oldest = this.entries.values().next().value!;
      this.units -= oldest.size;
      if (oldest.row && this.rows.get(oldest.row)?.key === oldest.key)
        this.rows.delete(oldest.row);
      this.entries.delete(oldest.key);
    }
    if (row) this.rows.set(row, { key, original });
    this.entries.set(key, {
      key,
      status,
      text,
      installation: undefined,
      row,
      size,
    });
    this.units += size;
  }
}
