import { useEffect, useMemo, type ReactNode } from "react";
import { isTauri } from "@/lib/platform";
import {
  TranslationCache,
  SessionContext,
  refreshDefaults,
  type Display,
  type Identity,
} from "./translationSession";

// App mounts this above all signed-in pages. Only an identity change or
// leaving the unlocked app retires results, never page navigation.
export function TranslationSessionProvider({
  owner,
  account,
  generation,
  children,
}: Omit<Identity, "account"> & {
  account: string | null;
  children?: ReactNode;
}) {
  const session = useMemo(
    () =>
      account && isTauri()
        ? {
            owner,
            account,
            generation,
            cache: new TranslationCache(),
            displays: new Map<string, Display>(),
          }
        : undefined,
    [owner, account, generation],
  );
  useEffect(() => {
    if (!session) return;
    const invalidate = () => session.displays.clear();
    refreshDefaults.add(invalidate);
    return () => {
      refreshDefaults.delete(invalidate);
      invalidate();
      session.cache.clear();
    };
  }, [session]);
  return (
    <SessionContext.Provider value={session}>
      {children}
    </SessionContext.Provider>
  );
}
