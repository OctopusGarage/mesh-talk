import { AppSelect } from "@/components/ui/app-select";
import { ComparisonSettings, ServiceName } from "./TranslationComparison";
import { isTauri } from "@/lib/platform";
import { SettingsDialog } from "./SettingsDialog";
import { RelayProfiles, TranslationPrivacyNotice } from "./RelaySettings";
import {
  remoteTranslation,
  draftMode,
  translationAvailable,
  services,
  relaySlots,
  profile,
  profileLabel,
  isRelay,
  type RelaySlot,
  type Profiles,
  useTranslationSession,
  type Policy,
} from "./translationSession";
import { languageName } from "./translationQueue";
import {
  createContext,
  useState,
  useLayoutEffect,
  useId,
  useRef,
  useEffect,
  useContext,
  type ComponentProps,
  useEffectEvent,
} from "react";
import {
  RotateCcw,
  Settings2,
  TriangleAlert,
  ChevronDown,
  Ellipsis,
  Download,
  Languages,
  PencilLine,
  MessageSquare,
} from "lucide-react";
import {
  Popover,
  PopoverTrigger,
  PopoverContent,
} from "@/components/ui/popover";
import { Switch } from "@/components/ui/switch";
import { useAuth } from "@/store/auth";
import { useChat } from "@/store/chat";
import {
  TranslationContext,
  TranslationRestoreContext,
  useConversationTranslation,
  nativeRequest,
  useMessageTranslation,
} from "./useConversationTranslation";

import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

const ConversationRoot =
  createContext<React.RefObject<HTMLElement | null> | null>(null);
export function ConversationMain({
  scope,
  ...props
}: ComponentProps<"main"> & {
  scope: Parameters<typeof useConversationTranslation>[0];
}) {
  const root = useRef<HTMLElement>(null);
  const session = useTranslationSession(scope);
  const translation = useConversationTranslation(scope);
  const key = scope && !translation && session ? JSON.stringify(scope) : "";
  const display = session?.displays.get(key);
  return (
    <TranslationContext.Provider value={translation}>
      <TranslationRestoreContext.Provider
        value={
          key && session ? { scope: key, cache: session.cache, display } : null
        }
      >
        <ConversationRoot.Provider value={root}>
          <main ref={root} {...props} />
        </ConversationRoot.Provider>
      </TranslationRestoreContext.Provider>
    </TranslationContext.Provider>
  );
}
type State = NonNullable<ReturnType<typeof useConversationTranslation>>;
// Let the selected label wrap while retaining the shared picker.
function Choice({
  display,
  ...props
}: ComponentProps<"select"> & { display: string }) {
  return (
    <span className="choice-display relative inline-flex max-w-[62%] min-w-0 items-center gap-1 rounded-md border bg-background px-2 py-1 forced-colors:has-[:focus-visible]:outline-2 has-[:disabled]:opacity-60">
      <span
        aria-hidden="true"
        className="min-w-0 whitespace-normal [overflow-wrap:anywhere]"
      >
        {display}
      </span>
      <ChevronDown aria-hidden="true" className="size-3 shrink-0" />
      <AppSelect
        {...props}
        style={{ opacity: 0 }}
        className="absolute inset-0 h-full w-full cursor-pointer opacity-0 disabled:cursor-default"
      />
    </span>
  );
}
function restoreControl(control: HTMLElement | null) {
  if (!control) return;
  control.focus({ preventScroll: true });
  control.scrollIntoView?.({ block: "nearest", inline: "nearest" });
}
const OpenRelayEditor = createContext<RelaySlot | undefined>(undefined);
function Options({
  onSetup,
  onRecover,
  state,
  defaults = false,
}: {
  state: State;
  defaults?: boolean;
  onSetup?: () => void;
  onRecover?: (button: HTMLElement) => void;
}) {
  const { t, i18n } = useTranslation();
  const conversation = useContext(ConversationRoot);
  const visibilityId = useId();
  const historyId = useId();
  const defaultsId = useId();
  const openRelayEditor = useContext(OpenRelayEditor);
  const restoreProviderFocus = useRef(false);
  const provider = useRef<HTMLSelectElement | null>(null);
  const lastControl = useRef<HTMLElement | null>(null);
  const wasBusy = useRef(false);
  const [languages, set] = useState<Record<string, boolean>>({});
  const [prepare, select] = useState("");
  const [preparingDraft, setPreparingDraft] = useState(false);
  const [error, fail] = useState<string | null>(null);
  const [packHint, showPackHint] = useState("");
  const [reload, retry] = useState(0);
  const [reloading, setReloading] = useState(false);
  const targetControl = useRef<HTMLSelectElement>(null);
  const draftControl = useRef<HTMLSelectElement>(null);
  const retryControl = useRef<HTMLButtonElement>(null);
  const returnToLanguage = useRef(false);
  const focusInitialTarget = useRef(state.picking && !state.preferred);
  useLayoutEffect(() => {
    if (!focusInitialTarget.current || !Object.keys(languages).length) return;
    focusInitialTarget.current = false;
    if (
      document.activeElement === provider.current ||
      document.activeElement === document.body
    )
      restoreControl(
        state.pickingDraft ? draftControl.current : targetControl.current,
      );
  }, [languages, state.pickingDraft]);
  const { scope, target, update } = state;
  const group = !defaults && JSON.parse(scope).peer.startsWith("group:");
  const relay = isRelay(state.provider);
  const config = profile(state, state.provider);
  const relayLabel = isRelay(state.provider)
    ? profileLabel(state, state.provider, t)
    : "";
  const configured = relaySlots.filter((slot) => profile(state, slot));
  const online = relay || state.provider === "google";
  const native = state.native_available !== false;
  const available = translationAvailable(state);
  useEffect(() => {
    set({});
    setReloading(false);
    fail(null);
    select("");
  }, [state.provider]);
  const busy = state.saving || !!prepare;
  useLayoutEffect(() => {
    // A retry renders the error button again before the host starts loading.
    // Keep the focus request until the service selector is mounted.
    if (state.retryLoad) return;
    if (!busy && !reloading && returnToLanguage.current) {
      if (
        document.activeElement === document.body ||
        document.activeElement === lastControl.current
      ) {
        restoreControl(
          retryControl.current ??
            (preparingDraft ? draftControl.current : targetControl.current),
        );
      }
      returnToLanguage.current = false;
    } else if (!busy && (restoreProviderFocus.current || wasBusy.current)) {
      const previous = lastControl.current;
      if (
        document.activeElement === document.body ||
        document.activeElement === previous
      ) {
        const destination =
          previous?.isConnected && !previous.matches(":disabled")
            ? previous
            : provider.current;
        restoreControl(destination);
      }
      restoreProviderFocus.current = false;
    }
    wasBusy.current = busy;
  }, [busy, reloading, state.retryLoad, preparingDraft]);
  const accept = useEffectEvent((code: string) => {
    state.prepared();
    if (preparingDraft) void update({ draft_target: code });
    else if (code !== target) void update({ target: code });
  });
  useEffect(() => {
    if (state.retryLoad || !available || state.preferred) return;
    return nativeRequest(
      scope,
      prepare || target,
      "",
      prepare ? 2 : 1,
      (status, value) => {
        if (prepare) {
          select("");
          if (!status) accept(prepare);
          else fail(prepare);
        } else {
          try {
            const list = JSON.parse(value);
            if (status || !Object.keys(list).length) throw new Error();
            set(list);
            fail((current) => (current === "" ? null : current));
          } catch {
            fail("");
          } finally {
            setReloading(false);
          }
        }
      },
      true,
      online ? "manual" : undefined,
    );
  }, [
    scope,
    prepare,
    target,
    reload,
    state.retryLoad,
    state.preferred,
    online,
    available,
    state.provider,
  ]);
  if (state.retryLoad)
    return (
      <div
        role="alert"
        className="flex items-center justify-between gap-2 text-sm"
      >
        {t("translation.failed")}
        <Button
          size="sm"
          variant="ghost"
          aria-busy={state.saving}
          onClick={() => {
            if (!state.saving) {
              restoreProviderFocus.current = true;
              state.retryLoad?.();
            }
          }}
        >
          {t(state.saving ? "common.loading" : "translation.retry")}
        </Button>
      </div>
    );
  const chooseLanguage = (code: string, draft = false) => {
    setPreparingDraft(draft);
    returnToLanguage.current = lastControl.current === document.activeElement;
    fail(null);
    select(code);
  };
  const readingLanguage = (!preparingDraft && prepare) || target;
  const mode = draftMode(state);
  const draftLanguage = (preparingDraft && prepare) || state.draft_target;
  const rank = (code: string) =>
    state.recent.includes(code) ? state.recent.indexOf(code) : 3;
  const names = Object.keys(languages)
    .map((code) => ({ code, label: languageName(code, i18n.language) }))
    .sort(
      (a, b) =>
        Number(languages[b.code]) - Number(languages[a.code]) ||
        rank(a.code) - rank(b.code) ||
        a.label.localeCompare(b.label, i18n.language),
    );
  if (state.preferred)
    return (
      <fieldset
        disabled={busy}
        aria-busy={busy}
        onFocusCapture={(event) => {
          lastControl.current = event.target;
        }}
        className="min-w-0 space-y-2 text-sm"
      >
        <legend className="font-medium">{t("translation.preferred")}</legend>
        <p className="text-xs text-muted-foreground">
          {t("translation.switchHint")}
        </p>
        {state.preferred.some((service) =>
          remoteTranslation(state, service),
        ) && <TranslationPrivacyNotice />}
        {state.preferred.map((service) => {
          const active = service === (state.provider ?? "system");
          return (
            <Button
              type="button"
              key={service}
              disabled={active}
              aria-describedby={
                state.failed && state.attempted?.provider === service
                  ? visibilityId
                  : undefined
              }
              variant="outline"
              className="w-full min-h-9 h-auto whitespace-normal [overflow-wrap:anywhere]"
              onClick={() =>
                void update({
                  provider: service,
                  enabled: false,
                  preview: false,
                  manual_draft: false,
                  compare: {},
                })
              }
            >
              <span>
                {active ? "✓ " : ""}
                <ServiceName service={service} source={state} />
              </span>
            </Button>
          );
        })}

        {state.failed && (
          <p
            role="alert"
            id={visibilityId}
            className="text-xs text-destructive"
          >
            {t("translation.notSaved")}{" "}
            <ServiceName service={state.provider ?? "system"} source={state} />
          </p>
        )}
      </fieldset>
    );
  const attempted = state.attempted;
  function describeChange() {
    if (!attempted) return t("translation.reset");
    if (isRelay(attempted.provider))
      return profileLabel(state, attempted.provider, t);
    if (attempted.provider)
      return t(
        attempted.provider === "google"
          ? "translation.google"
          : native
            ? "translation.apple"
            : "translation.off",
      );
    if (attempted.history_limit !== undefined)
      return (
        t("translation.history") +
        " · " +
        (attempted.history_limit ?? t("translation.off"))
      );
    if (attempted.compare) {
      const compare = attempted.compare;
      const changed = services.filter(
        (service) => service in compare !== service in (state.compare ?? {}),
      );
      return (
        <>
          {t("translation.compare")}
          {changed.map((service) => (
            <span key={service}>
              {" "}
              · <ServiceName service={service} source={state} /> ·{" "}
              {t(service in compare ? "translation.on" : "translation.off")}
            </span>
          ))}
        </>
      );
    }
    if ("draft_target" in attempted)
      return (
        t("translation.draftTarget") +
        " · " +
        (attempted.draft_target
          ? languageName(attempted.draft_target, i18n.language)
          : t("translation.followTarget"))
      );
    if (attempted.target)
      return t("translation.translate", {
        language: languageName(attempted.target, i18n.language),
      });
    if (attempted.direction)
      return (
        t("translation.direction") +
        " · " +
        t("translation." + attempted.direction)
      );
    if (attempted.preview !== undefined || attempted.manual_draft !== undefined)
      return (
        t("translation.inputMode") +
        " · " +
        t("translation." + draftMode(attempted))
      );
    return (
      t("translation.auto") +
      " · " +
      t(attempted.enabled ? "translation.on" : "translation.off")
    );
  }
  const row = "flex items-center justify-between gap-3 py-1.5";

  return (
    <fieldset
      disabled={busy}
      aria-busy={busy}
      onFocusCapture={(event) => {
        lastControl.current = event.target;
      }}
      className="min-w-0 space-y-1 text-sm"
    >
      <legend className={defaults ? "sr-only" : "font-medium"}>
        {t("translation.title")}
      </legend>
      <label className={row}>
        {t("translation.provider")}
        <Choice
          display={
            relay
              ? relayLabel
              : t(
                  online
                    ? "translation.google"
                    : native
                      ? "translation.apple"
                      : "translation.off",
                )
          }
          ref={provider}
          aria-describedby={visibilityId}
          data-testid="translation-provider"
          value={state.provider ?? "system"}
          onChange={(e) => {
            restoreProviderFocus.current = true;
            void update({
              provider: e.target.value as Policy["provider"],
              enabled: false,
              preview: false,
              manual_draft: false,
            });
          }}
        >
          <option value="system">
            {t(native ? "translation.apple" : "translation.off")}
          </option>
          <option value="google">{t("translation.google")}</option>
          {configured.map((slot) => (
            <option key={slot} value={slot}>
              {profileLabel(state, slot, t)} ·{" "}
              {new URL(profile(state, slot)!.endpoint).host}
            </option>
          ))}
          {(!configured.length || (relay && !config)) && (
            <option value={relay ? state.provider : "relay"}>
              {relayLabel || t("translation.relay")}
            </option>
          )}
        </Choice>
      </label>
      <div
        id={visibilityId}
        className="mb-2 text-xs text-muted-foreground [overflow-wrap:anywhere]"
      >
        {remoteTranslation(state, state.provider) ? (
          <TranslationPrivacyNotice>
            {config
              ? t("translation.relayNotice", {
                  host: new URL(config.endpoint).host,
                }) +
                " " +
                t("translation.privacyContext")
              : t("translation.onlineNotice")}
          </TranslationPrivacyNotice>
        ) : (
          config && (
            <p>
              {t("translation.relayNotice", {
                host: new URL(config.endpoint).host,
              })}
            </p>
          )
        )}
        {available && <p>{t("translation.local")}</p>}
      </div>
      {relay && !config && !defaults && onSetup && (
        <Button
          type="button"
          size="sm"
          className="w-full min-h-9 h-auto py-2 whitespace-normal leading-snug"
          onClick={onSetup}
        >
          <Settings2 aria-hidden />
          {t("translation.relaySetup")}
        </Button>
      )}
      {defaults && state.configureRelay && (
        <RelayProfiles
          source={state}
          selected={
            openRelayEditor ??
            (isRelay(state.provider) && !config ? state.provider : undefined)
          }
          configure={state.configureRelay}
        />
      )}
      {available && (
        <>
          <label className={row}>
            {t("translation.auto")}
            <Switch
              aria-describedby={visibilityId}
              checked={state.enabled}
              onCheckedChange={(enabled) => void update({ enabled })}
            />
          </label>
          <label className={row}>
            {t("translation.target")}
            <Choice
              display={
                !names.length && error === null
                  ? t("common.loading")
                  : languageName(readingLanguage, i18n.language)
              }
              data-translation-target=""
              ref={targetControl}
              title={languageName(readingLanguage, i18n.language)}
              value={readingLanguage}
              aria-busy={reloading || (!names.length && error === null)}
              disabled={!names.length}
              onChange={(e) => {
                const code = e.target.value;
                if (languages[code]) {
                  fail(null);
                  void update({ target: code });
                } else chooseLanguage(code);
              }}
            >
              {!(target in languages) && (
                <option value={target}>
                  {!names.length && error === null
                    ? t("common.loading")
                    : languageName(target, i18n.language)}
                </option>
              )}
              {names.map(({ code, label }) => (
                <option key={code} value={code}>
                  {label}
                  {languages[code] ? "" : " ↓ " + t("translation.download")}
                </option>
              ))}
            </Choice>
          </label>
          {prepare ? (
            <p role="status" className="text-xs">
              {t("translation.download")}…
            </p>
          ) : (
            !state.missing &&
            error !== target &&
            languages[target] === false && (
              <Button
                variant="ghost"
                size="sm"
                onClick={() => chooseLanguage(target)}
              >
                <Download />
                {t("translation.download")}
              </Button>
            )
          )}
          {state.missing && (
            <>
              <Button
                type="button"
                size="sm"
                variant="outline"
                className="h-auto w-full whitespace-normal py-2"
                onClick={() => {
                  const recoveries = Array.from(
                    conversation?.current?.querySelectorAll<HTMLElement>(
                      "[data-language-recovery]:enabled",
                    ) ?? [],
                  ).filter((el) => {
                    if (
                      el.dataset.languageRecovery !== target &&
                      (!state.draft_target ||
                        el.dataset.languageRecovery !== state.draft_target)
                    )
                      return false;
                    const rect = el.getBoundingClientRect();
                    const viewport =
                      el
                        .closest("[data-virtuoso-scroller]")
                        ?.getBoundingClientRect() ??
                      conversation?.current?.getBoundingClientRect();
                    return (
                      viewport &&
                      rect.width > 0 &&
                      rect.height > 0 &&
                      rect.bottom > viewport.top &&
                      rect.top < viewport.bottom
                    );
                  });
                  const button = recoveries.length === 1 ? recoveries[0] : null;
                  if (!button) {
                    showPackHint(target);
                    return;
                  }
                  showPackHint("");
                  onRecover?.(button);
                }}
              >
                <Download />
                {t("translation.pack")} →
              </Button>
              {packHint && packHint === target && (
                <p role="status" className="text-xs text-muted-foreground">
                  {t("translation.pairHelp", {
                    action: t("translation.download"),
                  })}
                </p>
              )}
            </>
          )}
          <label className={row}>
            {t("translation.direction")}
            <Choice
              display={t("translation." + state.direction)}
              value={state.direction}
              onChange={(e) =>
                void update({
                  direction: e.target.value as Policy["direction"],
                })
              }
            >
              {(["both", "incoming", "outgoing"] as const).map((dir) => (
                <option key={dir} value={dir}>
                  {t("translation." + dir)}
                </option>
              ))}
            </Choice>
          </label>
          {relay && config && (
            <div className="space-y-1">
              <label className={row}>
                {t("translation.history")}
                <Choice
                  display={
                    state.history_limit
                      ? String(state.history_limit)
                      : t("translation.off")
                  }
                  aria-describedby={historyId}
                  value={String(state.history_limit ?? 0)}
                  onChange={(e) =>
                    void update({
                      history_limit: Number(e.target.value) || null,
                    })
                  }
                >
                  <option value="0">{t("translation.off")}</option>
                  {[3, 5, 10, 20].map((n) => (
                    <option key={n} value={n}>
                      {n}
                    </option>
                  ))}
                </Choice>
              </label>
              <p id={historyId} className="text-xs text-muted-foreground">
                {t(
                  group
                    ? "translation.groupHistoryNotice"
                    : "translation.historyNotice",
                )}{" "}
                {t("translation.historyWindow")}
              </p>
            </div>
          )}
          {!defaults && state.enabled && <ComparisonSettings state={state} />}
          <label className={row + " border-t pt-3"}>
            {t("translation.inputMode")}
            <Choice
              data-draft-mode=""
              aria-describedby={visibilityId}
              display={t("translation." + mode)}
              value={mode}
              onChange={(event) => {
                const value = event.target.value;
                void update({
                  manual_draft: value === "manual",
                  preview: value === "autoPreview",
                });
              }}
            >
              {(["off", "manual", "autoPreview"] as const).map((value) => (
                <option key={value} value={value}>
                  {t("translation." + value)}
                </option>
              ))}
            </Choice>
          </label>
          {(mode !== "off" || state.pickingDraft) && (
            <label className={row}>
              {t("translation.draftTarget")}
              <Choice
                data-draft-target=""
                ref={draftControl}
                disabled={!names.length}
                display={
                  draftLanguage
                    ? languageName(draftLanguage, i18n.language)
                    : t("translation.followTarget")
                }
                value={draftLanguage ?? ""}
                onChange={(e) => {
                  const code = e.target.value;
                  if (!code || languages[code]) {
                    fail(null);
                    void update({ draft_target: code || null });
                  } else chooseLanguage(code, true);
                }}
              >
                <option value="">{t("translation.followTarget")}</option>
                {state.draft_target && !(state.draft_target in languages) && (
                  <option value={state.draft_target}>
                    {languageName(state.draft_target, i18n.language)}
                  </option>
                )}
                {names.map(({ code, label }) => (
                  <option key={code} value={code}>
                    {label}
                    {languages[code] ? "" : " ↓ " + t("translation.download")}
                  </option>
                ))}
              </Choice>
            </label>
          )}
        </>
      )}
      {!defaults && (
        <p role="status" className="text-xs text-muted-foreground empty:hidden">
          {state.inherited ? t("translation.inherited") : ""}
        </p>
      )}
      {!defaults && !state.inherited && (
        <div className="mt-3 space-y-2 border-t pt-3">
          <Button
            type="button"
            size="sm"
            variant="outline"
            className="h-auto min-h-9 w-full whitespace-normal py-2 leading-snug focus-visible:ring-2 focus-visible:ring-ring"
            aria-describedby={state.device_defaults ? defaultsId : undefined}
            onClick={() => {
              restoreProviderFocus.current = true;
              void update(null);
            }}
          >
            <RotateCcw aria-hidden />
            {t("translation.reset")}
          </Button>
          {state.device_defaults && (
            <DefaultSummary
              id={defaultsId}
              policy={state.device_defaults}
              native={native}
              profiles={state}
              current={state.provider}
            />
          )}
        </div>
      )}
      {(state.failed || error !== null) && (
        <p role="alert" className="text-xs text-destructive">
          {state.failed ? (
            <>
              {t("translation.notSaved")}{" "}
              {t("translation.translate", {
                language: languageName(target, i18n.language),
              })}{" "}
              · {t("translation." + state.direction)} ·{" "}
              {relay
                ? relayLabel
                : t(
                    online
                      ? "translation.google"
                      : native
                        ? "translation.apple"
                        : "translation.off",
                  )}{" "}
              · {t("translation.auto")}{" "}
              {t(state.enabled ? "translation.on" : "translation.off")} ·{" "}
              {state.draft_target && (
                <>
                  {t("translation.draftTarget")} ·{" "}
                  {languageName(state.draft_target, i18n.language)} ·{" "}
                </>
              )}
              {t("translation.inputMode")}{" "}
              {t("translation." + draftMode(state))}
            </>
          ) : (
            t(reloading ? "common.loading" : "translation.failed")
          )}{" "}
          {state.retrySave && (
            <button
              className="block max-w-full text-left underline [overflow-wrap:anywhere]"
              type="button"
              onClick={state.retrySave}
            >
              {t("translation.retry")} · {describeChange()}
            </button>
          )}
          {error !== null && (
            <button
              type="button"
              ref={retryControl}
              className="max-w-full text-left underline [overflow-wrap:anywhere]"
              aria-busy={reloading}
              aria-disabled={reloading}
              onClick={(event) => {
                if (reloading) return;
                if (error) chooseLanguage(error, preparingDraft);
                else {
                  returnToLanguage.current =
                    event.currentTarget === document.activeElement;
                  setReloading(true);
                  retry(reload + 1);
                }
              }}
            >
              {error
                ? t("translation.retryDownload", {
                    language: languageName(error, i18n.language),
                  })
                : t("translation.retry")}
            </button>
          )}
        </p>
      )}
    </fieldset>
  );
}
function DefaultSummary({
  id,
  policy,
  native,
  profiles,
  current,
}: {
  id: string;
  policy: Policy;
  native: boolean;
  profiles: Profiles;
  current: Policy["provider"];
}) {
  const { t, i18n } = useTranslation();
  const relay = isRelay(policy.provider);
  const config = profile(profiles, policy.provider);
  const host = config && new URL(config.endpoint).host;
  const google = policy.provider === "google";
  const active = policy.enabled || draftMode(policy) !== "off";
  const service = isRelay(policy.provider)
    ? profileLabel(profiles, policy.provider, t)
    : google
      ? "Google"
      : native
        ? t("translation.apple")
        : null;
  return (
    <div
      id={id}
      className="space-y-1 text-xs leading-relaxed text-muted-foreground [overflow-wrap:anywhere]"
    >
      <p>
        {service ?? t("translation.provider") + " · " + t("translation.off")} ·{" "}
        {languageName(policy.target, i18n.language)} ·{" "}
        {t("translation." + policy.direction)}
        {service && !active && " · " + t("translation.off")}
      </p>
      {(active || policy.draft_target) && (
        <p>
          {t("translation.auto")}{" "}
          {t(policy.enabled ? "translation.on" : "translation.off")} ·{" "}
          {policy.draft_target && (
            <>
              {t("translation.draftTarget")} ·{" "}
              {languageName(policy.draft_target, i18n.language)} ·{" "}
            </>
          )}
          {t("translation.inputMode")} {t("translation." + draftMode(policy))}
        </p>
      )}
      {relay && (
        <p>
          {t("translation.history")} ·{" "}
          {policy.history_limit ?? t("translation.off")}
        </p>
      )}
      {remoteTranslation(profiles, policy.provider) &&
      current !== policy.provider ? (
        <TranslationPrivacyNotice>
          {google
            ? t("translation.onlineNotice")
            : t("translation.relayNotice", { host })}
        </TranslationPrivacyNotice>
      ) : (
        relay && host && <p>{t("translation.relayNotice", { host })}</p>
      )}
    </div>
  );
}

export function TranslationDefaults() {
  const { t } = useTranslation();
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const account = useChat((s) => s.myAccountId);
  const state = useConversationTranslation(
    owner && account ? { owner, account, generation, peer: "defaults" } : null,
  );
  return owner && account && isTauri() ? (
    <details className="group/translation border-b py-2">
      <summary
        id="setting-chat-translation"
        className="flex cursor-pointer list-none items-center gap-2 py-1 text-sm font-medium [&::-webkit-details-marker]:hidden"
      >
        <Languages className="size-4 text-muted-foreground" aria-hidden />
        {t("translation.title")}
        <ChevronDown
          className="ml-auto size-4 text-muted-foreground group-open/translation:rotate-180"
          aria-hidden
        />
      </summary>
      {state ? (
        <Options key={state.scope} state={state} defaults />
      ) : (
        <p role="status" className="text-xs">
          {t("common.loading")}
        </p>
      )}
    </details>
  ) : null;
}
// A closing popover must not reclaim focus after another control opened a new one.
function preserveMovedFocus(event: Event) {
  const focused = document.activeElement;
  if (
    focused &&
    focused !== document.body &&
    event.target instanceof HTMLElement &&
    !event.target.contains(focused)
  )
    event.preventDefault();
}
function TranslationMenuItem({
  onSetup,
  onRecover,
}: {
  onSetup: () => void;
  onRecover: (button: HTMLElement) => void;
}) {
  const state = useContext(TranslationContext);
  const { t, i18n } = useTranslation();
  const loading = useContext(TranslationRestoreContext);
  if (!state)
    return loading ? (
      <Button
        variant="ghost"
        size="sm"
        data-testid="translation-menu"
        disabled
        aria-busy="true"
        aria-description={t("common.loading")}
      >
        <Languages className="size-4" />
        <span className="min-w-0">{t("translation.title")}</span>
        <span aria-hidden="true" className="ml-auto">
          …
        </span>
      </Button>
    ) : null;
  const available = translationAvailable(state);
  const mode = available ? draftMode(state) : "off";
  const reading = available && state.enabled;
  const menuLanguage =
    (!reading && mode !== "off" && state.draft_target) || state.target;
  const name = languageName(menuLanguage, i18n.language);
  const label = t("translation.translate", { language: name });
  const active = !state.retryLoad && (reading || mode !== "off");
  const description = state.retryLoad
    ? t("translation.failed")
    : [
        t("translation.auto") +
          " · " +
          t(reading ? "translation.on" : "translation.off"),
        t("translation.inputMode") + " · " + t("translation." + mode),
        state.draft_target && state.draft_target !== state.target
          ? [
              t("translation.target"),
              languageName(state.target, i18n.language),
              t("translation.draftTarget"),
              languageName(state.draft_target, i18n.language),
            ].join(" · ")
          : "",
        state.missing
          ? t("translation.pairHelp", { action: t("translation.download") })
          : "",
      ]
        .filter(Boolean)
        .join(". ");
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-testid="translation-menu"
          aria-description={description}
          title={
            (active ? label : t("translation.title")) + " · " + description
          }
          aria-label={
            active
              ? t("translation.title") + " · " + label
              : t("translation.title")
          }
        >
          <Languages className="size-4" />
          <span className="min-w-0">{t("translation.title")}</span>
          {state.retryLoad && (
            <TriangleAlert
              aria-hidden="true"
              className="ml-auto size-3.5 text-destructive"
            />
          )}
          {!state.retryLoad && (active || state.missing) && (
            <span
              className="ml-auto flex min-w-0 max-w-[48%] flex-wrap items-center justify-end gap-1 text-xs font-medium text-muted-foreground"
              aria-hidden="true"
            >
              {state.missing && <Download className="size-3" />}
              {reading && (
                <MessageSquare data-translation-auto="" className="size-3.5" />
              )}
              {mode !== "off" && <PencilLine className="size-3.5" />}
              {active && (
                <span className="min-w-0 [overflow-wrap:anywhere]">
                  {menuLanguage.toUpperCase()}
                </span>
              )}
            </span>
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        onCloseAutoFocus={preserveMovedFocus}
        data-testid="translation-options"
        className="translation-options w-80 p-4"
      >
        <Options
          key={state.scope}
          state={state}
          onSetup={onSetup}
          onRecover={onRecover}
        />
      </PopoverContent>
    </Popover>
  );
}
export function ConversationMore({
  children,
  triggerRef,
}: {
  children: React.ReactNode;
  triggerRef?: React.RefObject<HTMLButtonElement | null>;
}) {
  const state = useContext(TranslationContext);
  const { t } = useTranslation();
  const internal = useRef<HTMLButtonElement>(null);
  const more = triggerRef ?? internal;
  const destination = useRef<HTMLElement | null>(null);
  function onRecover(button: HTMLElement) {
    destination.current = button;
    setOpen(false);
    if (state?.picking) state.pickTarget(false);
  }
  function closePicker(event: Event) {
    const button = destination.current;
    if (button) {
      destination.current = null;
      if (state) state.pickerReturn.current = undefined;
      event.preventDefault();
      restoreControl(button.isConnected ? button : more.current);
      return;
    }
    preserveMovedFocus(event);
    const focus = state?.pickerReturn?.current;
    if (!focus || !state) {
      if (!event.defaultPrevented && document.activeElement === document.body) {
        event.preventDefault();
        more.current?.focus({ preventScroll: true });
      }
      return;
    }
    state.pickerReturn.current = undefined;
    if (!event.defaultPrevented) {
      event.preventDefault();
      focus();
    }
  }
  const [open, setOpen] = useState(false);
  const [setup, showSetup] = useState(false);
  const [editorSlot, setEditorSlot] = useState<RelaySlot>("relay");
  const returnFromSetup = useRef<(() => void) | undefined>(undefined);
  // Consume the request once. Reloading host policy may temporarily clear
  // the context while the settings dialog is still saving.
  useLayoutEffect(() => {
    if (!state?.editingRelay) return;
    returnFromSetup.current = state.relayReturn.current;
    state.relayReturn.current = undefined;
    setEditorSlot(state.editorSlot ?? "relay");
    state.editRelay(false);
    showSetup(true);
  }, [state]);
  function onSetup() {
    setEditorSlot(isRelay(state?.provider) ? state.provider : "relay");
    setOpen(false);
    if (state?.picking) state.pickTarget(false);
    showSetup(true);
  }
  return (
    <>
      <Popover
        open={open || !!state?.picking}
        onOpenChange={(next) => {
          setOpen(next);
          if (!next && state?.picking) state.pickTarget(false);
        }}
      >
        <PopoverTrigger asChild>
          <Button
            variant="ghost"
            size="icon"
            ref={more}
            data-testid="conversation-more"
            aria-description={
              state?.missing
                ? t("translation.pairHelp", {
                    action: t("translation.download"),
                  })
                : undefined
            }
            aria-label={t("sidebar.moreActions")}
            title={t("sidebar.moreActions")}
          >
            <Ellipsis className="size-5" />
          </Button>
        </PopoverTrigger>
        {state?.picking ? (
          <PopoverContent
            align="end"
            onCloseAutoFocus={closePicker}
            data-testid="translation-options"
            onOpenAutoFocus={(event) => {
              const panel = event.target as HTMLElement;
              const first =
                panel.querySelector<HTMLElement>(
                  state.pickingDraft
                    ? "[data-draft-target]:enabled"
                    : "[data-translation-target]:enabled",
                ) ??
                panel.querySelector<HTMLElement>(
                  "select:enabled,button:enabled",
                );
              if (first) {
                event.preventDefault();
                first.focus();
              }
            }}
            className="translation-options w-80 p-4"
          >
            <Options
              key={state.scope}
              state={state}
              onSetup={onSetup}
              onRecover={onRecover}
            />
          </PopoverContent>
        ) : (
          <PopoverContent
            align="end"
            onCloseAutoFocus={closePicker}
            data-testid="conversation-actions"
            className="flex w-60 flex-col [&_button]:h-auto [&_button]:min-h-9 [&_button]:w-full [&_button]:min-w-0 [&_button]:shrink-0 [&_button]:justify-start [&_button]:gap-2.5 [&_button]:px-2.5 [&_button]:py-2 [&_button]:text-left [&_button]:leading-snug [&_button]:whitespace-normal [&_button]:[overflow-wrap:anywhere]"
          >
            <TranslationMenuItem onSetup={onSetup} onRecover={onRecover} />
            {children}
          </PopoverContent>
        )}
      </Popover>
      {setup && (
        <OpenRelayEditor.Provider value={editorSlot}>
          <SettingsDialog
            open
            onOpenChange={showSetup}
            initialTarget={{
              category: "appearance",
              controlId: "setting-chat-translation",
            }}
            onCloseAutoFocus={(event) => {
              event.preventDefault();
              const focus = returnFromSetup.current;
              returnFromSetup.current = undefined;
              if (focus) focus();
              else more.current?.focus({ preventScroll: true });
            }}
          />
        </OpenRelayEditor.Provider>
      )}
    </>
  );
}
export function DraftTranslation({
  showTab = false,
  tx,
  unsafe,
  text,
  apply,
  focusEditor,
}: {
  tx: ReturnType<typeof useMessageTranslation>;
  unsafe?: boolean;
  showTab?: boolean;
  text: string;
  focusEditor?: () => void;
  apply: (v: string) => void;
}) {
  const context = useContext(TranslationContext);
  const { result, target, request, pending, downloading } = tx;
  const { t, i18n } = useTranslation();
  const recovery = useRef<HTMLButtonElement>(null);
  const restore = useRef(false);
  useLayoutEffect(() => {
    restore.current = false;
  }, [text, target]);
  useLayoutEffect(() => {
    if (!restore.current || !result) return;
    restore.current = false;
    if (document.activeElement === document.body) {
      if (recovery.current) recovery.current.focus({ preventScroll: true });
      else focusEditor?.();
    }
  }, [result, focusEditor]);
  if (unsafe)
    return (
      <p role="alert" className="px-3 py-2 text-xs">
        {t("translation.unsafeDraft")}
      </p>
    );
  if (pending || downloading)
    return (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t(downloading ? "translation.download" : "translation.translating")}
      </p>
    );
  if (
    result &&
    (result.status === 1 ||
      (result.status === 0 && result.text.trim() === text.trim()))
  )
    return (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t("translation.unchanged")}
      </p>
    );
  if (result?.status === 5)
    return (
      <p role="alert" className="px-3 py-2 text-xs">
        {t("translation.relayError_rejectedModel")}{" "}
        <button
          type="button"
          ref={recovery}
          className="text-signal underline"
          onClick={() => context?.editRelay(true, focusEditor)}
        >
          {t("translation.relaySetup")}
        </button>
      </p>
    );
  if (result && result.status > 1)
    return (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t(
          result.status === 2
            ? "translation.pack"
            : result.status === 4
              ? "translation.unsupported"
              : "translation.failed",
        )}{" "}
        {result.status === 4 ? (
          <button
            ref={recovery}
            type="button"
            className="text-signal underline"
            onClick={() =>
              context?.pickTarget(true, focusEditor, !!context.draft_target)
            }
          >
            {t("translation.target")}
          </button>
        ) : (
          <button
            type="button"
            className="text-signal underline"
            ref={recovery}
            data-language-recovery={result.status === 2 ? target : undefined}
            onClick={(event) => {
              restore.current = event.currentTarget === document.activeElement;
              if (restore.current && focusEditor) {
                focusEditor();
                restore.current = false;
              }
              request(true);
            }}
          >
            {t(
              result.status === 2
                ? "translation.download"
                : "translation.retry",
            )}
          </button>
        )}
      </p>
    );
  if (
    !result?.text ||
    result.status !== 0 ||
    result.text.trim() === text.trim()
  )
    return null;
  return (
    <div className="flex flex-wrap items-center gap-2 border-b px-3 py-2 text-sm">
      <Languages className="size-4 shrink-0 text-muted-foreground" />
      <span
        role="status"
        aria-atomic="true"
        lang={target}
        tabIndex={0}
        dir="auto"
        className="max-h-24 min-w-0 flex-[1_1_12rem] overflow-auto whitespace-pre-wrap break-words"
      >
        {result.text}
        <span className="sr-only" lang={i18n.language}>
          {" "}
          · {t("translation.apply")}
        </span>
      </span>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="h-auto min-h-8 max-w-full whitespace-normal py-1 text-signal [overflow-wrap:anywhere]"
        ref={recovery}
        onClick={() => apply(result.text)}
      >
        {t("translation.apply")}{" "}
        {showTab && (
          <kbd aria-hidden="true" className="text-xs">
            Tab
          </kbd>
        )}
      </Button>
    </div>
  );
}
