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
import { eligibleText, TranslationQueue } from "./translationQueue";
import {
  alternatives,
  services,
  refreshDefaults,
  useTranslationSession,
  type Display,
  type Profiles,
  type RelaySlot,
  isRelay,
  profile,
  revisions,
  MAX_EXTRA,
  type RelayChange,
  type Policy,
  type Service,
  type TranslationCache,
} from "./translationSession";

type Scope = {
  owner: string;
  account: string;
  peer: string;
  generation: number;
};
type Effective = Policy &
  Profiles & {
    inherited: boolean;
    native_available?: boolean;
    device_defaults?: Policy;
  };
const queues = {
  system: new TranslationQueue(),
  google: new TranslationQueue(),
  profiles: new Map<RelaySlot, TranslationQueue>(),
};
type ComparisonPurpose =
  | { compare: { primary: Service; provider: Service } }
  | { parallel: { primary: Service; outgoing: boolean } };
export const TranslationRestoreContext = createContext<{
  cache: TranslationCache;
  scope: string;
  display: Display | undefined;
} | null>(null);

export function useConversationTranslation(scope: Scope | null) {
  const session = useTranslationSession(scope);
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
        // A historical result cannot be restored until the live policy
        // and the visible preceding messages have both been revalidated.
        (isRelay(value.provider) && !!value.history_limit) ||
        (isRelay(value.provider)
          ? !profile(value, value.provider)
          : value.provider !== "google" && value.native_available === false)
      )
        return;
      if (displays.size >= 512) displays.delete(displays.keys().next().value!);
      const { provider, target, direction } = value;
      displays.set(key, {
        provider,
        target,
        direction,
        compare: value.compare,
        relay: value.relay,
        relays: value.relays,
      });
    },
    [displays, key],
  );
  const [setting, set] = useState<(Effective & { scope: string }) | null>(null);
  const [recent, remember] = useState<string[]>([]);
  // Only mounted failures hold a token. Session hide choices retain IDs, never message text.
  const [missing, markMissing] = useState(new Set<symbol>());
  const [reload, retry] = useState(0);
  const [installation, installed] = useState(0);
  const prepared = useCallback(() => installed((n) => n + 1), []);
  const pickerReturn = useRef<(() => void) | undefined>(undefined);
  const relayReturn = useRef<(() => void) | undefined>(undefined);
  const [relayEditor, editRelay] = useState("");
  const [editorSlot, setEditorSlot] = useState<RelaySlot>("relay");
  const [picker, setPicker] = useState("");
  const [draftPicker, setDraftPicker] = useState(false);
  const [preferred, setPreferred] = useState<Service[]>();
  const [loadError, setLoadError] = useState("");
  const [saving, save] = useState(false);
  const [failedSave, setFailedSave] = useState<{
    revision: number;
    patch: Partial<Policy> | null;
  }>();
  const [visible, show] = useState(true);
  const lifetime = useRef(0);
  useEffect(() => {
    pickerReturn.current = undefined;
    setPicker("");
    relayReturn.current = undefined;
    editRelay("");
    setPreferred(undefined);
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
    const load = (relayChanged = false) => {
      if (relayChanged) {
        displays?.delete(key);
        set((current) => (current?.relay || current?.relays ? null : current));
      }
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
            set(null);
            setLoadError(key);
          }
        })
        .catch(() => {
          if (revision === lifetime.current) {
            save(false);
            displays?.delete(key);
            set(null);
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
        relayRevisions: revisions(setting),
        ...(patch
          ? {
              policy: {
                enabled,
                target,
                draft_target: setting.draft_target,
                manual_draft: setting.manual_draft,
                history_limit: setting.history_limit,
                direction,
                preview,
                provider,
                ...(setting.compare && { compare: setting.compare }),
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
          if (preferred) {
            pickerReturn.current = undefined;
            setPicker("");
            setPreferred(undefined);
          }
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
  const configureRelay = async (
    change: RelayChange,
    slot: RelaySlot = "relay",
  ) => {
    if (!key || saving || setting?.scope !== key || scope?.peer !== "defaults")
      throw new Error();
    const current = ++lifetime.current;
    save(true);
    setFailedSave(undefined);
    try {
      const value = await invoke<Effective>("configure_translation_relay", {
        owner: scope.owner,
        account: scope.account,
        slot,
        revision: profile(setting, slot)?.revision,
        change,
      });
      refreshDefaults.forEach((load) => load(true));
      if (current === lifetime.current) set({ ...value, scope: key });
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
        pickingDraft: picker === key && draftPicker,
        editingRelay: relayEditor === key,
        editorSlot,
        relayReturn,
        editRelay: (open: boolean, focus?: () => void, slot?: RelaySlot) => {
          if (open)
            setEditorSlot(
              slot ?? (isRelay(active?.provider) ? active.provider : "relay"),
            );
          if (open) relayReturn.current = focus;
          editRelay(open ? key : "");
        },
        preferred: picker === key ? preferred : undefined,
        pickPreferred: (options: Service[], returnFocus: () => void) => {
          pickerReturn.current = returnFocus;
          setDraftPicker(false);
          setPreferred(options);
          setPicker(key);
        },
        pickTarget: (
          open: boolean,
          returnFocus?: () => void,
          draft = false,
        ) => {
          setDraftPicker(open && draft);
          if (open) pickerReturn.current = returnFocus;
          setPreferred(undefined);
          setPicker(open ? key : "");
        },
        pickerReturn,
        saving,
        failed: !!failedSave,
        attempted: failedSave?.patch,
        update,
        ...(scope?.peer === "defaults" && { configureRelay }),
        visible,
        recent,
        missing: missing.size > 0,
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
  purpose?:
    | ComparisonPurpose
    | { selection: { provider: "google" | RelaySlot } }
    | "draft"
    | "draft_retry"
    | "draft_once"
    | "manual"
    | "incoming"
    | "outgoing",
  reuse?: { cache: TranslationCache; key: string; row?: string },
  relayRevision?: string,
  slot: RelaySlot = "relay",
  history?: string,
) {
  let live = true;
  const epoch = reuse?.cache.epoch;
  let queue = purpose ? queues.google : queues.system;
  if (purpose && relayRevision) {
    queue = queues.profiles.get(slot) ?? new TranslationQueue();
    queues.profiles.set(slot, queue);
  }
  const remove = queue.add(async () => {
    if (reuse && reuse.cache.epoch !== epoch) return;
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
        ...(purpose
          ? {
              online: {
                peer: args.peer,
                purpose,
                ...(history && { history: JSON.parse(history) }),
                ...(relayRevision && {
                  relay_revision: relayRevision,
                  ...(slot !== "relay" && { relay_slot: slot }),
                }),
              },
            }
          : {}),
        target,
        text,
        mode,
      });
      if (
        !Array.isArray(result) ||
        result.length !== 2 ||
        !Number.isInteger(result[0]) ||
        typeof result[1] !== "string"
      )
        result = [3, ""];
    } catch {
      result = [3, ""];
    }
    // An already dispatched request may finish offscreen. Only its original
    // session can reuse the result. Never update a detached row.
    if (reuse && reuse.cache.epoch !== epoch) return;
    reuse?.cache.remember(reuse.key, ...result, reuse.row, text);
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
  kind: "message" | "restricted" | "draft" | "draft_once" = "message",
  comparison?: {
    service: Service;
    once: boolean;
    visible: boolean;
  },
  readHistory?: import("./translationQueue").HistoryReader,
) {
  const explicitDraft = kind === "draft_once";
  const draft = kind === "draft" || explicitDraft;
  const context = useContext(TranslationContext);
  const restore = useContext(TranslationRestoreContext);
  const ref = useRef<HTMLSpanElement>(null);
  const [inView, show] = useState<string | null>(null);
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
    target =
      (draft && context?.draft_target) || (context?.target ?? display?.target);
  const source = context ?? display;
  const enabled =
    comparison?.once ||
    (draft
      ? explicitDraft || context?.preview
      : source &&
        (context?.enabled ?? true) &&
        (source.direction === "both" ||
          source.direction === (mine ? "outgoing" : "incoming")));
  const provider = comparison?.service ?? source?.provider ?? "system";
  const relay = isRelay(provider);
  const relayRevision = profile(source, provider)?.revision;
  const service = relay ? provider + ":" + relayRevision : provider;
  const online = relay || service === "google";
  const row = !draft && scope && id ? JSON.stringify([scope, id]) : "";
  // One observer per message, shared by every comparison service. Overscan
  // does not inspect fresh text. Keep mounted results stable as a row leaves.
  const anchorVisible = comparison?.visible;
  const visible = inView === row && anchorVisible !== false;
  const observe =
    kind !== "restricted" && !comparison && !draft && !!source && !!text;
  useEffect(() => {
    // Wait for the comparison row to commit before starting billable work.
    // Replayed mount effects must not consume a failed request as a retry.
    if (anchorVisible !== undefined) {
      show(anchorVisible ? row : null);
      return;
    }
    const el = ref.current;
    if (!observe || !el) return;
    const observer = new IntersectionObserver((entries) => {
      // One target per observer. Scrolling may batch both enter and leave.
      show(entries[entries.length - 1]?.isIntersecting ? row : null);
    });
    observer.observe(el);
    return () => {
      observer.disconnect();
      show(null);
    };
  }, [observe, row, anchorVisible]);
  // A completed response is display-only. It must never reconstitute a request.
  const [completedOnce, rememberOnce] = useState<{
    snapshot: string;
    value: Result;
  }>();
  const [single, setSingle] = useState<string>();
  const canReadHistory = !!(
    context &&
    relay &&
    relayRevision &&
    !comparison &&
    kind === "message" &&
    readHistory &&
    text &&
    id
  );
  const limit = canReadHistory ? context?.history_limit : undefined;
  // Keep a completed manual result dormant while offscreen. Recompute the
  // exact key from visible history before displaying it again.
  const dormant = !!(
    !visible &&
    limit &&
    choice?.show &&
    result?.key === choice.key &&
    result.status === 0
  );
  const candidates =
    visible &&
    canReadHistory &&
    (limit || single || completedOnce) &&
    eligibleText(text)
      ? readHistory(limit || 5)
      : [];
  const singleKey = (lines: ReturnType<NonNullable<typeof readHistory>>) =>
    JSON.stringify([scope, service, target, id, text, mine, lines]);
  // A click cannot authorize a different snapshot after an edit, recall or scroll.
  const singleActive =
    !!single &&
    !!context?.visible &&
    !limit &&
    visible &&
    canReadHistory &&
    eligibleText(text) &&
    single === singleKey(candidates);
  useEffect(() => {
    if (single && !singleActive) setSingle(undefined);
  }, [single, singleActive]);
  const previousOnce =
    completedOnce &&
    !single &&
    !limit &&
    canReadHistory &&
    visible &&
    context?.visible &&
    completedOnce.snapshot === singleKey(candidates)
      ? completedOnce.value
      : undefined;
  if (
    completedOnce &&
    (!canReadHistory ||
      limit ||
      (visible &&
        context?.visible &&
        completedOnce.snapshot !== singleKey(candidates)))
  )
    rememberOnce(undefined);
  const lines = limit || singleActive ? candidates : [];
  const history = lines.length
    ? JSON.stringify({ once: singleActive, outgoing: mine, lines })
    : undefined;
  const identityFor = (includeOnce: boolean) =>
    kind !== "restricted" &&
    source &&
    (relay ? !!relayRevision : online || context?.native_available !== false) &&
    !context?.retryLoad
      ? JSON.stringify([
          scope,
          service,
          target,
          enabled,
          mine,
          kind,
          id,
          ...(limit || (includeOnce && singleActive) ? [limit, history] : []),
        ])
      : "";
  const identity = identityFor(true);
  const savedKey =
    kind === "message" && identity
      ? (context?.cache ?? restore?.cache)?.keyFor(identity, text)
      : undefined;
  // Retain a committed row's presentation without rescanning its text when
  // scrolling away. An edit or a policy change invalidates it immediately.
  const [last, retain] = useState<{
    identity: string;
    text: string;
    key: string;
  }>();
  const prior =
    last?.identity === identity && last.text === text ? last.key : undefined;
  const inspect = !!identity && (draft || visible);
  const fresh = useMemo(
    () =>
      inspect && !savedKey && !prior && eligibleText(text)
        ? JSON.stringify([identity, text])
        : "",
    [inspect, savedKey, prior, identity, text],
  );
  const lookup = savedKey ?? prior ?? fresh;
  useEffect(() => {
    if (!draft && lookup && !prior) retain({ identity, text, key: lookup });
    else if (!lookup && last) retain(undefined);
  }, [draft, lookup, prior, identity, text, last]);
  const hidden =
    !draft &&
    scope &&
    id &&
    (context?.cache ?? restore?.cache)?.isHidden(scope, id);
  const restored =
    display && enabled && lookup && !hidden
      ? restore?.cache.get(lookup)
      : undefined;
  const key = context ? lookup : "";
  // One manual request belongs to one exact message, provider and target.
  // Returning to a previous combination must not resurrect permission to send.
  useEffect(() => {
    if (dormant) return;
    choose((previous) => (previous?.key === key ? previous : undefined));
    if (draft)
      setPendingDraft((previous) => (previous === key ? previous : ""));
  }, [key, draft, dormant]);
  // Carry an explicit retry across a target correction only for the initiating
  // message. A new service, edit, dismissal or chat change retires the intent.
  const correcting = useRef<{
    scope: string;
    service: string;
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
      service !== prior.service ||
      id !== prior.id ||
      text !== prior.text
    ) {
      correcting.current = null;
    } else if (target !== prior.target) {
      correcting.current = null;
      choose({ key, show: true });
    }
  }, [context?.picking, key, scope, service, id, text, target]);
  const manual = singleActive || (choice?.key === key && choice.show);
  const download = manual && !online ? choice?.download : undefined;
  const consumed = useRef<symbol | undefined>(undefined);
  const wanted =
    singleActive || (choice?.key === key ? choice.show : enabled && !hidden);
  const cache =
    kind === "message" && id && key && wanted ? context?.cache : undefined;
  const cached = cache?.get(key);
  useEffect(() => {
    if (dormant) return;
    const stored = cache?.get(key);
    set(
      (previous) =>
        stored ??
        (wanted && previous?.key === key && previous.status === 0
          ? previous
          : undefined),
    );
  }, [key, wanted, cache, dormant]);
  const markMissing = context?.markMissing;
  const installation = online ? undefined : context?.installation;
  const prepared = context?.prepared;
  const current =
    result?.key === key &&
    (result.status !== 2 || result.installation === installation)
      ? result
      : cached;
  const primary = source?.provider ?? "system";
  const once = comparison?.once;
  // Keep the listener for an already submitted preview. Hiding the window
  // still cancels the debounce, and editing or changing recipients cancels both.
  const mayRun =
    context?.visible || (kind === "draft" && !!key && pendingDraft === key);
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
      !mayRun ||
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
          const response = { key, status, text: value, installation };
          if (singleActive && single && status === 0)
            rememberOnce({ snapshot: single, value: response });
          set(response);
        },
        manual || draft || once,
        online
          ? once !== undefined
            ? once || manual
              ? { compare: { primary, provider } }
              : {
                  parallel: {
                    primary,
                    outgoing: mine,
                  },
                }
            : explicitDraft
              ? "draft_once"
              : draft
                ? manual && relayRevision
                  ? "draft_retry"
                  : "draft"
                : manual
                  ? "manual"
                  : mine
                    ? "outgoing"
                    : "incoming"
          : undefined,
        cache ? { cache, key, row: identity } : undefined,
        relayRevision,
        relay ? provider : undefined,
        history,
      );
    };
    if (!draft || explicitDraft) return run();
    let cancel: (() => void) | undefined;
    const timer = setTimeout(() => {
      if (document.hidden) return;
      setPendingDraft(key);
      cancel = run();
    }, 450);
    return () => {
      clearTimeout(timer);
      cancel?.();
    };
  }, [
    key,
    singleActive,
    single,
    history,
    cache,
    identity,
    visible,
    wanted,
    mayRun,
    current,
    scope,
    target,
    text,
    manual,
    mine,
    download,
    online,
    primary,
    provider,
    once,
    relayRevision,
    relay,
    installation,
    prepared,
    draft,
    explicitDraft,
  ]);
  return {
    ref,
    source,
    scope,
    visible,
    entry: cached ?? restored,
    wanted: !!previousOnce || (!!lookup && !!wanted),
    automatic: !!enabled,
    setupRelay: () =>
      context?.editRelay(true, undefined, relay ? provider : undefined),
    relaySlot: relay ? provider : undefined,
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
        correcting.current = { scope, service, id, text, target };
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
    relay,
    downloading: !!download && !current,
    target,
    manual,
    result: previousOnce ?? (key && wanted ? current : restored),
    historyCount: previousOnce ? candidates.length : lines.length,
    oneTimeHistory: singleActive,
    historyWindow: singleActive || previousOnce ? 5 : limit,
    withHistory:
      canReadHistory && context?.visible && !limit && !singleActive && visible
        ? () => {
            const selected = readHistory(5);
            context.cache?.setHidden(context.scope, id, false);
            rememberOnce(undefined);
            setSingle(singleKey(selected));
          }
        : undefined,
    request: (show: boolean) => {
      rememberOnce(undefined);
      // Only withHistory can consent to a new contextual request.
      setSingle(undefined);
      if (!draft && id && context)
        context.cache?.setHidden(context.scope, id, !show);
      choose({
        key: singleActive ? JSON.stringify([identityFor(false), text]) : key,
        show,
        download:
          show && current?.status === 2 && !online ? Symbol() : undefined,
      });
      set(undefined);
    },
  };
}

// Presentation lives only as long as the exact unlocked result. No source
// text, manual grant or draft can be restored from this table.
export type ComparisonVote = {
  names: Service[];
  // Keep only identities, never retain the translated text on another result.
  participants: WeakMap<object, Service>;
};
const blindViews = new WeakMap<
  object,
  { signature: string; order: Service[]; vote?: ComparisonVote }
>();
export function useComparison(
  tx: ReturnType<typeof useMessageTranslation>,
  id: string,
  text: string,
  mine: boolean,
  restricted: boolean,
) {
  const state = useContext(TranslationContext);
  const source = tx.source;
  const primary = source?.provider ?? "system";
  const available = !!(state && tx.available && alternatives(state).length);
  // Retained rows need edit invalidation without serializing the message body.
  const [revision, setRevision] = useState({ text, version: 0 });
  if (revision.text !== text)
    setRevision({ text, version: revision.version + 1 });
  const identity = (target = tx.target) =>
    JSON.stringify([
      tx.scope,
      primary,
      revisions(source),
      target,
      id,
      revision.version,
      mine,
      restricted,
      state?.enabled,
      state?.direction,
      state?.compare,
    ]);
  const [choice, set] = useState<{
    key: string;
    services?: Service[];
    editing?: boolean;
    blindOrder?: Service[];
    grouped?: boolean;
    correcting?: string;
  }>();
  // A target correction carries only this message's confirmed recipients.
  const key = choice && available ? identity() : "";
  const current =
    choice &&
    (choice.key === key ||
      (available &&
        state?.picking &&
        choice.correcting &&
        choice.key === identity(choice.correcting)))
      ? choice
      : undefined;
  useEffect(() => {
    if (choice && !current) set(undefined);
    else if (
      current?.correcting &&
      (!state?.picking || current.correcting !== tx.target)
    )
      set({ key, services: current.services, blindOrder: current.blindOrder });
  }, [choice, current, key, state?.picking, tx.target]);
  const once = current?.services;
  const extra =
    once ??
    (tx.wanted && tx.automatic
      ? services
          .filter((s) => s !== primary && source?.compare?.[s] !== undefined)
          .slice(0, MAX_EXTRA)
      : []);
  const active = !!source && !!extra.length && !!tx.wanted;
  const entry = active && !once ? tx.entry : undefined;
  const signature = entry
    ? JSON.stringify([source?.compare, revisions(source), extra])
    : "";
  const saved = entry && blindViews.get(entry);
  const view = saved?.signature === signature ? saved : undefined;
  const order = current ? current.blindOrder : view?.order;
  const participants = [primary, ...extra];
  const blindOrder =
    order?.length === participants.length &&
    participants.every((s) => order.includes(s))
      ? order
      : undefined;
  const grouped = current?.grouped ?? !!view;
  return {
    available,
    active,
    open: () =>
      set({
        key: identity(),
        services: once,
        grouped,
        blindOrder,
        editing: true,
      }),
    close: () => {
      if (entry) blindViews.delete(entry);
      set(undefined);
    },
    dialog:
      current?.editing && state
        ? {
            state,
            initial: extra,
            hidden: !!current.blindOrder,
            close: () =>
              set(
                once || current.blindOrder
                  ? { ...current, editing: false }
                  : undefined,
              ),
            confirm: (selected: Service[], blindOrder?: Service[]) => {
              if (
                !selected.length ||
                selected.length > MAX_EXTRA ||
                new Set(selected).size !== selected.length ||
                !selected.every((s) => alternatives(state).includes(s))
              )
                return;
              if (entry) blindViews.delete(entry);
              set({ key: current.key, services: [...selected], blindOrder });
              if (!tx.wanted) tx.request(true);
            },
          }
        : null,
    results:
      active && source
        ? {
            tx,
            id,
            version: revision.version,
            text,
            mine,
            restricted,
            extra,
            primary,
            source,
            once: !!once,
            blindOrder,
            grouped,
            restoredVote: view?.vote,
            saveVote: (vote: ComparisonVote) => {
              if (view) view.vote = vote;
            },
            shuffle: (blindOrder?: Service[]) => {
              if (entry) {
                if (blindOrder)
                  blindViews.set(entry, { signature, order: blindOrder });
                else blindViews.delete(entry);
              }
              set({
                key: identity(),
                services: once,
                blindOrder,
                grouped: true,
              });
            },
            correctTarget: () => {
              if (once && current) set({ ...current, correcting: tx.target });
              tx.changeTarget();
            },
          }
        : null,
  };
}
