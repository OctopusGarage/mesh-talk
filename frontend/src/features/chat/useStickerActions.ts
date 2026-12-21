import { useEffect, useState } from "react";
import type { PersonalStickers } from "@/lib/personalStickers";
type Action = { lib: PersonalStickers; pack?: string; notice?: string };
const listeners = new Set<(a: Action) => boolean>();
export function signal(a: Action) {
  if (!a.lib.current() || !listeners.size) return false;
  for (const accept of listeners) if (accept(a)) return true;
  return false;
}
export function useStickerActions(open: (id: string) => void, enabled = true) {
  const [notice, set] = useState<Action>();
  useEffect(() => {
    if (!enabled) return;
    const listener = (action: Action) => {
      if (action.pack) open(action.pack);
      else set(action);
      return true;
    };
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, [open, enabled]);
  useEffect(() => {
    if (notice) {
      const timer = setTimeout(() => set(undefined), 2500);
      return () => clearTimeout(timer);
    }
  }, [notice]);
  return notice?.lib.current() ? notice.notice : null;
}
