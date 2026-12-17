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
export type Policy = {
  enabled: boolean;
  target: string;
  direction: "both" | "incoming" | "outgoing";
  preview: boolean;
};
type Effective = Policy & { inherited: boolean };
const queue = new TranslationQueue();
const refreshDefaults = new Set<() => void>();

export function useConversationTranslation(scope: Scope | null) {
  const locked = useAppLock((s) => s.locked);
  const key = scope && !locked && isMacOverlay() ? JSON.stringify(scope) : "";
  const [setting, set] = useState<(Effective & { scope: string }) | null>(null);
  const [recent, remember] = useState<string[]>([]);
  const [missing, markMissing] = useState("");
  const [saving, save] = useState(false);
  const [failed, fail] = useState(false);
  const [visible, show] = useState(true);
  const lifetime = useRef(0);
  useEffect(() => {
    const invalidate = () => {
      ++lifetime.current;
    };
    invalidate();
    set(null);
    remember([]);
    markMissing("");
    save(false);
    fail(false);
    if (!key) return;
    const changed = () => show(!document.hidden);
    changed();
    document.addEventListener("visibilitychange", changed);
    let read = 0;
    const load = () => {
      const ticket = ++read;
      const revision = lifetime.current;
      void invoke<Effective | null>("conversation_translation", JSON.parse(key))
        .then((value) => {
          if (ticket === read && revision === lifetime.current && value)
            set({ ...value, scope: key });
        })
        .catch(() => {
          if (ticket === read && revision === lifetime.current) fail(true);
        });
    };
    load();
    if (JSON.parse(key).peer !== "defaults") refreshDefaults.add(load);
    return () => {
      invalidate();
      refreshDefaults.delete(load);
      document.removeEventListener("visibilitychange", changed);
    };
  }, [key]);
  const update = async (patch: Partial<Policy> | null) => {
    if (!key || saving || setting?.scope !== key) return;
    const current = ++lifetime.current;
    save(true);
    const { enabled, target, direction, preview } = setting;
    const args = JSON.parse(key);
    try {
      const value = await invoke<Effective | null>("conversation_translation", {
        ...args,
        ...(patch
          ? { policy: { enabled, target, direction, preview, ...patch } }
          : { reset: true }),
      });
      if (args.peer === "defaults") refreshDefaults.forEach((load) => load());
      if (current !== lifetime.current) return;
      if (value) {
        if (value.target !== target) {
          remember((previous) =>
            [
              target,
              ...previous.filter(
                (code) => code !== target && code !== value.target,
              ),
            ].slice(0, 3),
          );
          markMissing("");
        }
        set({ ...value, scope: key });
      }
      fail(false);
    } catch {
      if (current === lifetime.current) fail(true);
    } finally {
      if (current === lifetime.current) save(false);
    }
  };
  return key && setting?.scope === key
    ? {
        ...setting,
        saving,
        failed,
        update,
        visible,
        recent,
        missing: missing === setting.target,
        markMissing,
      }
    : null;
}
export const TranslationContext =
  createContext<ReturnType<typeof useConversationTranslation>>(null);
type Result = { key: string; status: number; text: string };
export function nativeRequest(
  scope: string,
  target: string,
  text: string,
  mode: number,
  done: (status: number, value: string) => void,
  priority = true,
) {
  let live = true;
  const remove = queue.add(async () => {
    let result: [number, string];
    try {
      result = await invoke<[number, string]>("translate_message", {
        ...JSON.parse(scope),
        target,
        text,
        mode,
      });
    } catch {
      result = [3, ""];
    }
    if (live) done(...result);
  }, priority);
  return () => {
    live = false;
    remove();
  };
}

export function useMessageTranslation(
  id: string,
  text: string,
  mine = false,
  draft = false,
) {
  const context = useContext(TranslationContext);
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, show] = useState(false);
  const [choice, choose] = useState<{ key: string; show: boolean }>();
  const [result, set] = useState<Result>();
  const scope = context?.scope,
    target = context?.target;
  const enabled = draft
    ? context?.preview
    : context?.enabled &&
      (context.direction === "both" ||
        context.direction === (mine ? "outgoing" : "incoming"));
  const key =
    context && eligibleText(text)
      ? JSON.stringify([scope, target, enabled, id, text])
      : "";
  const manual = choice?.key === key && choice.show;
  const wanted = choice?.key === key ? choice.show : enabled;
  useEffect(() => {
    set(undefined);
    if (!key) choose(undefined);
    const el = ref.current;
    if (!key || draft || !el || !wanted) return;
    const observer = new IntersectionObserver(([entry]) =>
      show(entry.isIntersecting),
    );
    observer.observe(el);
    return () => {
      observer.disconnect();
      show(false);
    };
  }, [key, wanted, draft]);
  const markMissing = context?.markMissing;
  const current = result?.key === key ? result : undefined;
  useEffect(() => {
    if (
      !scope ||
      !target ||
      !key ||
      (!draft && !visible) ||
      !wanted ||
      !context?.visible ||
      current
    )
      return;
    const run = () =>
      nativeRequest(
        scope,
        target,
        text,
        0,
        (status, value) => {
          if (status === 2) markMissing?.(target);
          set({ key, status, text: value });
        },
        manual || draft,
      );
    if (!draft) return run();
    let cancel: (() => void) | undefined;
    const timer = setTimeout(() => {
      cancel = run();
    }, 450);
    return () => {
      clearTimeout(timer);
      cancel?.();
    };
  }, [
    key,
    visible,
    wanted,
    context?.visible,
    current,
    scope,
    target,
    text,
    manual,
    markMissing,
    draft,
  ]);
  return {
    ref,
    available: !!key,
    target,
    manual,
    result: key && wanted ? current : undefined,
    request: (show: boolean) => {
      choose({ key, show });
      set(undefined);
    },
  };
}
