import { languageName } from "./translationQueue";
import {
  useState,
  useId,
  useRef,
  useEffect,
  useContext,
  type ComponentProps,
  useEffectEvent,
} from "react";
import { Ellipsis, Download, Languages } from "lucide-react";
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
  useConversationTranslation,
  nativeRequest,
  useMessageTranslation,
  type Policy,
} from "./useConversationTranslation";

import { useTranslation } from "react-i18next";
import { Button } from "@/components/ui/button";

export function ConversationMain({
  scope,
  ...props
}: ComponentProps<"main"> & {
  scope: Parameters<typeof useConversationTranslation>[0];
}) {
  const translation = useConversationTranslation(scope);
  return (
    <TranslationContext.Provider value={translation}>
      <main {...props} />
    </TranslationContext.Provider>
  );
}
type State = NonNullable<ReturnType<typeof useConversationTranslation>>;
function Options({
  state,
  defaults = false,
}: {
  state: State;
  defaults?: boolean;
}) {
  const { t, i18n } = useTranslation();
  const visibilityId = useId();
  const restoreProviderFocus = useRef(false);
  const [languages, set] = useState<Record<string, boolean>>({});
  const [prepare, select] = useState("");
  const [error, fail] = useState<string | null>(null);
  const [reload, retry] = useState(0);
  const { scope, target, update } = state;
  const online = state.provider === "google";
  const native = state.native_available !== false;
  const available = online || native;
  useEffect(() => {
    set({});
    fail(null);
    select("");
  }, [online]);
  const accept = useEffectEvent((code: string) => {
    state.prepared();
    if (code !== target) void update({ target: code });
  });
  useEffect(() => {
    if (state.retryLoad || !available) return;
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
          } catch {
            fail("");
          }
        }
      },
      true,
      online ? "manual" : undefined,
    );
  }, [scope, prepare, target, reload, state.retryLoad, online, available]);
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
  const chooseLanguage = (code: string) => {
    fail(null);
    select(code);
  };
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
  const row = "flex items-center justify-between gap-3 py-1.5";
  const control =
    "max-w-[60%] rounded-md border bg-background px-2 py-1 focus-visible:outline-signal";
  return (
    <fieldset
      disabled={state.saving || !!prepare}
      className="min-w-0 space-y-1 text-sm"
    >
      <legend className="font-medium">{t("translation.title")}</legend>
      <label className={row}>
        {t("translation.provider")}
        <select
          className={control}
          ref={(node) => {
            if (node && !state.saving && restoreProviderFocus.current) {
              restoreProviderFocus.current = false;
              node.focus();
            }
          }}
          aria-describedby={visibilityId}
          data-testid="translation-provider"
          value={online ? "google" : "system"}
          onChange={(e) => {
            restoreProviderFocus.current = true;
            void update({
              provider: e.target.value as Policy["provider"],
              enabled: false,
              preview: false,
            });
          }}
        >
          <option value="system">
            {t(native ? "translation.apple" : "translation.off")}
          </option>
          <option value="google">{t("translation.google")}</option>
        </select>
      </label>
      <p id={visibilityId} className="mb-2 text-xs text-muted-foreground">
        {available && t("translation.local") + " "}
        {t("translation.onlineNotice")}
      </p>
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
            <select
              className={control}
              title={languageName(prepare || target, i18n.language)}
              value={prepare || target}
              aria-busy={!names.length && error === null}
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
                  {languages[code] ? "" : " ↓"}
                </option>
              ))}
            </select>
          </label>
          {prepare ? (
            <p role="status" className="text-xs">
              {t("translation.download")}…
            </p>
          ) : (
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
            <p role="status" className="text-xs text-muted-foreground">
              {t("translation.pack")}
            </p>
          )}
          <label className={row}>
            {t("translation.direction")}
            <select
              className={control}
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
            </select>
          </label>
          <label className={row}>
            {t("translation.preview")}
            <Switch
              aria-describedby={visibilityId}
              checked={state.preview}
              onCheckedChange={(preview) => void update({ preview })}
            />
          </label>
        </>
      )}
      {!defaults && !state.inherited && (
        <Button
          size="sm"
          variant="ghost"
          className="block h-auto max-w-full text-left px-0 py-1.5 text-xs text-muted-foreground whitespace-normal hover:bg-transparent hover:text-foreground"
          onClick={() => void update(null)}
        >
          {t("translation.reset")}
          {state.device_defaults?.provider === "google" && (
            <span className="block">
              Google · {t("translation.auto")}{" "}
              {t(
                state.device_defaults.enabled
                  ? "translation.on"
                  : "translation.off",
              )}{" "}
              · {t("translation.preview")}{" "}
              {t(
                state.device_defaults.preview
                  ? "translation.on"
                  : "translation.off",
              )}
            </span>
          )}
        </Button>
      )}
      {(state.failed || error !== null) && (
        <p role="alert" className="text-xs text-destructive">
          {t("translation.failed")}{" "}
          {state.retrySave && (
            <button
              className="mr-2 underline"
              type="button"
              onClick={state.retrySave}
            >
              {t("common.save")}
            </button>
          )}
          {error !== null && (
            <button
              type="button"
              onClick={() => {
                fail(null);
                if (error) select(error);
                else retry(reload + 1);
              }}
            >
              {t(error ? "translation.download" : "translation.retry")}
            </button>
          )}
        </p>
      )}
    </fieldset>
  );
}
export function TranslationDefaults() {
  const owner = useAuth((s) => s.user?.id);
  const generation = useAuth((s) => s.generation);
  const account = useChat((s) => s.myAccountId);
  const state = useConversationTranslation(
    owner && account ? { owner, account, generation, peer: "defaults" } : null,
  );
  return state ? (
    <div className="border-t py-4">
      <Options key={state.scope} state={state} defaults />
    </div>
  ) : null;
}
function TranslationMenuItem() {
  const state = useContext(TranslationContext);
  const { t, i18n } = useTranslation();
  if (!state) return null;
  const name = languageName(state.target, i18n.language);
  const label = t("translation.translate", { language: name });
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          data-testid="translation-menu"
          aria-description={state.missing ? t("translation.pack") : undefined}
          title={state.enabled ? label : t("translation.title")}
          aria-label={
            state.enabled
              ? t("translation.title") + " · " + label
              : t("translation.title")
          }
        >
          <Languages className="size-4" />
          <span className="min-w-0">{t("translation.title")}</span>
          {state.missing && (
            <Download className="size-3 text-muted-foreground" />
          )}
          {state.enabled && (
            <span
              className="ml-auto min-w-0 text-xs font-medium text-muted-foreground"
              aria-hidden="true"
            >
              {state.target.toUpperCase()}
            </span>
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        data-testid="translation-options"
        className="w-80 max-w-[calc(100vw-1rem)] max-h-[var(--radix-popover-content-available-height)] overflow-y-auto p-4"
      >
        <Options key={state.scope} state={state} />
      </PopoverContent>
    </Popover>
  );
}
export function ConversationMore({
  children,
  triggerRef,
}: {
  children: React.ReactNode;
  triggerRef?: React.Ref<HTMLButtonElement>;
}) {
  const state = useContext(TranslationContext);
  const { t } = useTranslation();
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          ref={triggerRef}
          data-testid="conversation-more"
          aria-description={state?.missing ? t("translation.pack") : undefined}
          aria-label={t("sidebar.moreActions")}
          title={t("sidebar.moreActions")}
        >
          <Ellipsis className="size-5" />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        data-testid="conversation-actions"
        className="flex w-60 flex-col [&_button]:h-auto [&_button]:min-h-9 [&_button]:w-full [&_button]:min-w-0 [&_button]:shrink-0 [&_button]:justify-start [&_button]:gap-2.5 [&_button]:px-2.5 [&_button]:py-2 [&_button]:text-left [&_button]:leading-snug [&_button]:whitespace-normal [&_button]:[overflow-wrap:anywhere]"
      >
        <TranslationMenuItem />
        {children}
      </PopoverContent>
    </Popover>
  );
}
export function DraftTranslation({
  text,
  apply,
}: {
  text: string;
  apply: (v: string) => void;
}) {
  const { result, target, request, pending } = useMessageTranslation(
    "draft",
    text,
    true,
    true,
  );
  const { t } = useTranslation();
  if (pending)
    return (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t("translation.translating")}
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
        {result.status !== 4 && (
          <button
            type="button"
            className="text-signal underline"
            onClick={() => request(true)}
          >
            {t("translation.retry")}
          </button>
        )}
      </p>
    );
  if (!result?.text || result.status !== 0 || result.text === text) return null;
  return (
    <div className="flex items-center gap-2 border-b px-3 py-2 text-sm">
      <Languages className="size-4 shrink-0 text-muted-foreground" />
      <span
        lang={target}
        tabIndex={0}
        dir="auto"
        className="max-h-24 flex-1 overflow-auto whitespace-pre-wrap break-words"
      >
        {result.text}
      </span>
      <Button
        type="button"
        size="sm"
        variant="ghost"
        className="text-signal"
        onClick={() => apply(result.text)}
      >
        {t("translation.apply")}
      </Button>
    </div>
  );
}
