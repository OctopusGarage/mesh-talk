import { createContext, useContext } from "react";

export type Service = "system" | "google" | "relay";
export type Policy = {
  provider?: Service;
  compare?: Partial<Record<Service, number>>;
  enabled: boolean;
  target: string;
  direction: "both" | "incoming" | "outgoing";
  preview: boolean;
};

export type RelayInfo = { endpoint: string; model: string; revision: string };
export const services: Service[] = ["system", "google", "relay"];
export function alternatives(state: {
  provider?: Service;
  native_available?: boolean;
  relay?: RelayInfo | null;
}) {
  return services.filter(
    (s) =>
      s !== (state.provider ?? "system") &&
      (s !== "system" || state.native_available !== false) &&
      (s !== "relay" || state.relay),
  );
}
export type RelayChange =
  | { action: "save"; endpoint: string; model: string; key: string }
  | { action: "remove" };
export type Display = Pick<
  Policy,
  "provider" | "target" | "direction" | "compare"
> & {
  relay?: RelayInfo | null;
};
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
    }
  >();
  // A bounded hint for synchronous restoration before the first intersection.
  // Only an exact full-key hit can ever supply a translation.
  private rows = new Map<string, number>();
  hasRow(row: string) {
    return this.rows.has(row);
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

  remember(key: string, status: number, text: string, row?: string) {
    // 1 means unchanged / no language detected. Errors and downloads must retry.
    if ((status !== 0 && status !== 1) || this.entries.has(key)) return;
    const size = key.length + text.length + (row?.length ?? 0);
    if (size > 1_048_576) return;
    while (this.entries.size >= 512 || this.units + size > 1_048_576) {
      const oldest = this.entries.values().next().value!;
      this.units -=
        oldest.key.length + oldest.text.length + (oldest.row?.length ?? 0);
      if (oldest.row) {
        const remaining = this.rows.get(oldest.row)! - 1;
        if (remaining) this.rows.set(oldest.row, remaining);
        else this.rows.delete(oldest.row);
      }
      this.entries.delete(oldest.key);
    }
    if (row) this.rows.set(row, (this.rows.get(row) ?? 0) + 1);
    this.entries.set(key, { key, status, text, installation: undefined, row });
    this.units += size;
  }
}
