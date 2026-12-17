import { createContext, useContext, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";

import { isMacOverlay } from "@/lib/platform";
import { useAppLock } from "@/store/appLock";
import { eligibleText, TranslationQueue } from "./translationQueue";

type Scope = {
  owner: string;
  account: string;
  peer: string;
  generation: number;
};
type Setting = { scope: string; enabled: boolean };
const queue = new TranslationQueue();
export function useConversationTranslation(scope: Scope | null) {
  const locked = useAppLock((s) => s.locked);
  const key = scope && !locked && isMacOverlay() ? JSON.stringify(scope) : "";
  const [setting, set] = useState<Setting | null>(null);
  const [saving, save] = useState(false);
  const [failed, fail] = useState(false);
  const [visible, show] = useState(true);
  const lifetime = useRef(0);
  useEffect(() => {
    const current = ++lifetime.current;
    set(null);
    save(false);
    fail(false);
    if (!key) return;
    let active = true;
    const changed = () => show(!document.hidden);
    changed();
    document.addEventListener("visibilitychange", changed);
    void invoke<boolean | null>("conversation_translation", JSON.parse(key))
      .then((enabled) => {
        if (active && enabled !== null) set({ scope: key, enabled });
      })
      .catch(() => {
        if (active) fail(true);
      });
    return () => {
      lifetime.current = current + 1;
      active = false;
      document.removeEventListener("visibilitychange", changed);
    };
  }, [key]);
  const toggle = async () => {
    if (!key || saving) return;
    const current = lifetime.current;
    save(true);
    try {
      const enabled = await invoke<boolean | null>("conversation_translation", {
        ...JSON.parse(key),
        enabled: !setting?.enabled,
      });
      if (current !== lifetime.current) return;
      if (enabled !== null) set({ scope: key, enabled });
      fail(false);
    } catch {
      if (current === lifetime.current) fail(true);
    } finally {
      if (current === lifetime.current) save(false);
    }
  };
  return key && setting?.scope === key
    ? { ...setting, saving, failed, toggle, visible }
    : null;
}
export const TranslationContext =
  createContext<ReturnType<typeof useConversationTranslation>>(null);
type Result = { key: string; status: number; text: string };
export function useMessageTranslation(id: string, text: string) {
  const context = useContext(TranslationContext);
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, show] = useState(false);
  const [choice, choose] = useState<{ key: string; show: boolean }>();
  const [result, set] = useState<Result>();
  const enabled = context?.enabled;
  const key =
    context && eligibleText(text)
      ? JSON.stringify([context.scope, enabled, id, text])
      : "";
  const scope = context?.scope;
  const wanted = choice?.key === key ? choice.show : enabled;
  useEffect(() => {
    const el = ref.current;
    if (!key || !el || !wanted) return;
    const observer = new IntersectionObserver(([entry]) =>
      show(entry.isIntersecting),
    );
    observer.observe(el);
    return () => {
      observer.disconnect();
      show(false);
    };
  }, [key, wanted]);
  const current = result?.key === key ? result : undefined;
  useEffect(() => {
    if (!scope || !key || !visible || !wanted || !context?.visible || current)
      return;
    let live = true;
    const remove = queue.add(async () => {
      try {
        const [status, translated] = await invoke<[number, string]>(
          "translate_message",
          { ...JSON.parse(scope), text },
        );
        if (live) set({ key, status, text: translated });
      } catch {
        if (live) set({ key, status: 3, text: "" });
      }
    });
    return () => {
      live = false;
      remove();
    };
  }, [key, visible, wanted, context?.visible, current, scope, text]);
  return {
    ref,
    available: !!key,
    result: key && wanted ? current : undefined,
    request: (show: boolean) => {
      choose({ key, show });
      set(undefined);
    },
  };
}
