import { useEffect, useState } from "react";
import type { PersonalStickers } from "@/lib/personalStickers";
type Action = { lib: PersonalStickers; pack?: string; notice?: string };
const listeners = new Set<(a: Action) => void>();
export function signal(a: Action) {
  if (!a.lib.current() || !listeners.size) return false;
  listeners.forEach((f) => f(a));
  return true;
}
export function useStickerActions(open: (id: string) => void) {
  const [notice, set] = useState<Action>();
  useEffect(() => {
    const listener = (action: Action) => {
      if (action.pack) open(action.pack);
      else set(action);
    };
    listeners.add(listener);
    return () => {
      listeners.delete(listener);
    };
  }, [open]);
  useEffect(() => {
    if (notice) {
      const timer = setTimeout(() => set(undefined), 2500);
      return () => clearTimeout(timer);
    }
  }, [notice]);
  return notice?.lib.current() ? notice.notice : null;
}
