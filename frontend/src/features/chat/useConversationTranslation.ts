import {
  useCallback,
  createContext,
  useContext,
  useEffect,
  useRef,
  useMemo,
  useState,
} from "react";
import { invoke } from "@tauri-apps/api/core";
import { isTauri } from "@/lib/platform";
import { useAppLock } from "@/store/appLock";
import {
  eligibleText,
  TranslationCache,
  TranslationQueue,
} from "./translationQueue";

type Scope = {
  owner: string;
  account: string;
  peer: string;
  generation: number;
};
export type Policy = {
  provider?: "system" | "google";
  enabled: boolean;
  target: string;
  direction: "both" | "incoming" | "outgoing";
  preview: boolean;
};
type Effective = Policy & {
  inherited: boolean;
  native_available?: boolean;
  device_defaults?: Policy;
};
const queue = new TranslationQueue();
const refreshDefaults = new Set<() => void>();

// The unlocked conversation pane survives empty views, personal storage and
// history navigation. None of those destinations may read message results.
type Display = Pick<Policy, "provider" | "target" | "direction">;
export function useTranslationSession(
  owner: string | null,
  account: string | null,
  generation: number,
) {
  const locked = useAppLock((s) => s.locked);
  const identity =
    owner && account && !locked && isTauri()
      ? JSON.stringify([owner, account, generation])
      : "";
  const session = useMemo(
    () =>
      identity
        ? {
            cache: new TranslationCache(),
            displays: new Map<string, Display>(),
          }
        : undefined,
    [identity],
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
  return session;
}
type Session = ReturnType<typeof useTranslationSession>;
export const TranslationRestoreContext = createContext<{
  cache: TranslationCache;
  scope: string;
  display: Display;
} | null>(null);

export function useConversationTranslation(
  scope: Scope | null,
  session?: Session,
) {
  const locked = useAppLock((s) => s.locked);
  const key = scope && !locked && isTauri() ? JSON.stringify(scope) : "";
  const cache = session?.cache;
  const displays = session?.displays;
  const acknowledge = useCallback(
    (value: Effective) => {
      if (!displays) return;
      displays.delete(key);
      if (
        !value.enabled ||
        (value.provider !== "google" && value.native_available === false)
      )
        return;
      if (displays.size >= 512) displays.delete(displays.keys().next().value!);
      const { provider, target, direction } = value;
      displays.set(key, { provider, target, direction });
    },
    [displays, key],
  );
  const [setting, set] = useState<(Effective & { scope: string }) | null>(null);
  const [recent, remember] = useState<string[]>([]);
  // Only mounted failures hold a token. Session hide choices retain IDs, never message text.
  const [missing, markMissing] = useState(new Set<symbol>());
  const [hidden, setHidden] = useState(new Set<string>());
  const [reload, retry] = useState(0);
  const [installation, installed] = useState(0);
  const prepared = useCallback(() => installed((n) => n + 1), []);
  const [picker, setPicker] = useState("");
  const [loadError, setLoadError] = useState("");
  const [saving, save] = useState(false);
  const [failedSave, setFailedSave] = useState<{
    revision: number;
    patch: Partial<Policy> | null;
  }>();
  const [visible, show] = useState(true);
  const lifetime = useRef(0);
  useEffect(() => {
    setHidden(new Set());
    setPicker("");
  }, [key]);
  useEffect(() => {
    const invalidate = () => {
      ++lifetime.current;
    };
    invalidate();
    set(null);
    setLoadError((old) => (old === key ? old : ""));
    setFailedSave(undefined);
    remember([]);
    save(!!key && reload > 0);
    if (!key) return;
    const changed = () => show(!document.hidden);
    changed();
    document.addEventListener("visibilitychange", changed);
    const load = () => {
      // A refreshed policy may use a different service. Never replay a failed
      // consent decision, even through a previously rendered retry callback.
      const revision = ++lifetime.current;
      setFailedSave(undefined);
      void invoke<Effective | null>("conversation_translation", JSON.parse(key))
        .then((value) => {
          if (revision !== lifetime.current) return;
          save(false);
          if (value) {
            acknowledge(value);
            setLoadError("");
            set({ ...value, scope: key });
          } else {
            displays?.delete(key);
            setLoadError(key);
          }
        })
        .catch(() => {
          if (revision === lifetime.current) {
            save(false);
            displays?.delete(key);
            setLoadError(key);
          }
        });
    };
    load();
    if (JSON.parse(key).peer !== "defaults") refreshDefaults.add(load);
    return () => {
      invalidate();
      refreshDefaults.delete(load);
      document.removeEventListener("visibilitychange", changed);
    };
  }, [key, reload, displays, acknowledge]);
  const update = async (patch: Partial<Policy> | null) => {
    if (!key || saving || setting?.scope !== key) return;
    const current = ++lifetime.current;
    displays?.delete(key);
    save(true);
    const { enabled, target, direction, preview, provider } = setting;
    const args = JSON.parse(key);
    try {
      const value = await invoke<Effective | null>("conversation_translation", {
        ...args,
        ...(patch
          ? {
              policy: {
                enabled,
                target,
                direction,
                preview,
                provider,
                ...patch,
              },
            }
          : { reset: true }),
      });
      if (args.peer === "defaults") refreshDefaults.forEach((load) => load());
      if (current !== lifetime.current) return;
      if (value) {
        acknowledge(value);
        if (value.provider !== provider) {
          remember([]);
        } else if (value.target !== target) {
          remember((previous) =>
            [
              target,
              ...previous.filter(
                (code) => code !== target && code !== value.target,
              ),
            ].slice(0, 3),
          );
        }
        set({ ...value, scope: key });
      }
      setFailedSave(undefined);
    } catch {
      if (current === lifetime.current)
        setFailedSave({ revision: current, patch });
    } finally {
      if (current === lifetime.current) save(false);
    }
  };
  const active = setting?.scope === key ? setting : null;
  const fallback: Effective = {
    enabled: false,
    target: "en",
    preview: false,
    direction: "both",
    inherited: true,
  };
  return key && (active || loadError === key)
    ? {
        ...(active ?? fallback),
        scope: key,
        ...(cache && { cache }),
        retryLoad: loadError === key ? () => retry((n) => n + 1) : undefined,
        retrySave: failedSave
          ? () => {
              if (failedSave.revision === lifetime.current)
                void update(failedSave.patch);
            }
          : undefined,
        installation,
        prepared,
        picking: picker === key,
        pickTarget: (open: boolean) => setPicker(open ? key : ""),
        saving,
        failed: !!failedSave,
        attempted: failedSave?.patch,
        update,
        visible,
        recent,
        missing: active?.provider !== "google" && missing.size > 0,
        hidden,
        setHidden,
        markMissing,
      }
    : null;
}
export const TranslationContext =
  createContext<ReturnType<typeof useConversationTranslation>>(null);
type Result = {
  installation: number | undefined;
  key: string;
  status: number;
  text: string;
};
export function nativeRequest(
  scope: string,
  target: string,
  text: string,
  mode: number,
  done: (status: number, value: string) => void,
  priority = true,
  purpose?: "draft" | "manual" | "incoming" | "outgoing",
  reuse?: { cache: TranslationCache; key: string },
) {
  let live = true;
  const remove = queue.add(async () => {
    // A remount can queue behind its own still-running request. Check again
    // at dispatch before sending the same text to the service a second time.
    const hit = reuse?.cache.get(reuse.key);
    if (hit && mode === 0) {
      if (live) done(hit.status, hit.text);
      return;
    }
    let result: [number, string];
    try {
      const args = JSON.parse(scope);
      result = await invoke<[number, string]>("translate_message", {
        ...args,
        ...(purpose ? { online: { peer: args.peer, purpose } } : {}),
        target,
        text,
        mode,
      });
    } catch {
      result = [3, ""];
    }
    // An already dispatched request may finish offscreen. Only its original
    // session can reuse the result. Never update a detached row.
    reuse?.cache.remember(reuse.key, ...result);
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
  kind: "message" | "expiring" | "draft" = "message",
) {
  const draft = kind === "draft";
  const context = useContext(TranslationContext);
  const restore = useContext(TranslationRestoreContext);
  const ref = useRef<HTMLSpanElement>(null);
  const [visible, show] = useState(false);
  const [choice, choose] = useState<{
    key: string;
    show: boolean;
    download?: symbol;
  }>();
  const [result, set] = useState<Result>();
  const [pendingDraft, setPendingDraft] = useState("");
  // During a policy read, only paint an exact previous automatic result.
  // No settings, draft preview, pending state or request can use this hint.
  const display =
    !context && kind === "message" && id ? restore?.display : undefined;
  const scope = context?.scope ?? (display && restore?.scope),
    target = context?.target ?? display?.target;
  const source = context ?? display;
  const enabled = draft
    ? context?.preview
    : source &&
      (context?.enabled ?? true) &&
      (source.direction === "both" ||
        source.direction === (mine ? "outgoing" : "incoming"));
  const online = source?.provider === "google";
  const lookup =
    source &&
    (online || context?.native_available !== false) &&
    !context?.retryLoad &&
    eligibleText(text)
      ? JSON.stringify([scope, online, target, enabled, mine, kind, id, text])
      : "";
  const restored =
    display && enabled && lookup ? restore?.cache.get(lookup) : undefined;
  const key = context ? lookup : "";
  // One manual request belongs to one exact message, provider and target.
  // Returning to a previous combination must not resurrect permission to send.
  useEffect(() => {
    choose((previous) => (previous?.key === key ? previous : undefined));
  }, [key]);
  // Carry an explicit retry across a target correction only for the initiating
  // message. A new service, edit, dismissal or chat change retires the intent.
  const correcting = useRef<{
    scope: string;
    online: boolean;
    id: string;
    text: string;
    target: string;
  } | null>(null);
  useEffect(() => {
    const prior = correcting.current;
    if (!prior) return;
    if (
      !context?.picking ||
      !key ||
      scope !== prior.scope ||
      online !== prior.online ||
      id !== prior.id ||
      text !== prior.text
    ) {
      correcting.current = null;
    } else if (target !== prior.target) {
      correcting.current = null;
      choose({ key, show: true });
    }
  }, [context?.picking, key, scope, online, id, text, target]);
  const manual = choice?.key === key && choice.show;
  const download = manual && !online ? choice.download : undefined;
  const consumed = useRef<symbol | undefined>(undefined);
  const wanted =
    choice?.key === key
      ? choice.show
      : enabled && (draft || !context?.hidden.has(id));
  const cache =
    kind === "message" && id && key && wanted ? context?.cache : undefined;
  const cached = cache?.get(key);
  useEffect(() => {
    set(cache?.get(key));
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
  }, [key, wanted, draft, cache]);
  const markMissing = context?.markMissing;
  const installation = context?.installation;
  const prepared = context?.prepared;
  const current =
    result?.key === key &&
    (result.status !== 2 || result.installation === installation)
      ? result
      : cached;
  const needsLanguage = current?.status === 2 && wanted;
  useEffect(() => {
    if (!needsLanguage || !markMissing) return;
    const token = Symbol();
    markMissing((old) => new Set(old).add(token));
    return () =>
      markMissing((old) => {
        const next = new Set(old);
        next.delete(token);
        return next;
      });
  }, [needsLanguage, markMissing]);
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
    const run = () => {
      // Consume the click once, even if visibility changes or the job is cancelled.
      const prepare = download && consumed.current !== download;
      if (prepare) consumed.current = download;
      return nativeRequest(
        scope,
        target,
        text,
        prepare ? 2 : 0,
        (status, value) => {
          if (prepare && status === 0) prepared?.();
          if (download)
            choose((previous) =>
              previous?.download === download ? { key, show: true } : previous,
            );
          set({ key, status, text: value, installation });
        },
        manual || draft,
        online
          ? draft
            ? "draft"
            : manual
              ? "manual"
              : mine
                ? "outgoing"
                : "incoming"
          : undefined,
        cache ? { cache, key } : undefined,
      );
    };
    if (!draft) return run();
    let cancel: (() => void) | undefined;
    const timer = setTimeout(() => {
      setPendingDraft(key);
      cancel = run();
    }, 450);
    return () => {
      clearTimeout(timer);
      cancel?.();
    };
  }, [
    key,
    cache,
    visible,
    wanted,
    context?.visible,
    current,
    scope,
    target,
    text,
    manual,
    mine,
    download,
    online,
    installation,
    prepared,
    draft,
  ]);
  return {
    ref,
    pending:
      draft &&
      !!key &&
      pendingDraft === key &&
      !!wanted &&
      context?.visible &&
      !current,
    available: !!key,
    changeTarget: () => {
      if (manual && !draft && scope && target)
        correcting.current = { scope, online, id, text, target };
      context?.pickTarget(true);
    },
    autoPending:
      !draft &&
      !manual &&
      !!key &&
      !!wanted &&
      visible &&
      context?.visible &&
      !current,
    online,
    downloading: !!download && !current,
    target,
    manual,
    result: key && wanted ? current : restored,
    request: (show: boolean) => {
      if (!draft && id)
        context?.setHidden((old) => {
          if (old.has(id) === !show) return old;
          const next = new Set(old);
          if (show) next.delete(id);
          else {
            if (next.size >= 2048) next.delete(next.values().next().value!);
            next.add(id);
          }
          return next;
        });
      choose({
        key,
        show,
        download:
          show && current?.status === 2 && !online ? Symbol() : undefined,
      });
      set(undefined);
    },
  };
}
