import { languageName } from "./translationQueue";
import {
  useState,
  useEffect,
  useContext,
  type ComponentProps,
  useEffectEvent,
} from "react";
import { ChevronDown, Ellipsis, Download, Languages } from "lucide-react";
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
  const [languages, set] = useState<Record<string, boolean>>({});
  const [prepare, select] = useState("");
  const [error, fail] = useState(false);
  const [reload, retry] = useState(0);
  const { scope, target, update } = state;
  const accept = useEffectEvent(
    (code: string) => void update({ target: code }),
  );
  useEffect(() => {
    return nativeRequest(
      scope,
      prepare || target,
      "",
      prepare ? 2 : 1,
      (status, value) => {
        if (prepare) {
          select("");
          if (!status) accept(prepare);
          else fail(true);
        } else {
          try {
            set(JSON.parse(value));
          } catch {
            fail(true);
          }
        }
      },
    );
  }, [scope, prepare, target, reload]);
  const chooseLanguage = (code: string) => {
    fail(false);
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
      <p className="mb-2 text-xs text-muted-foreground">
        {t("translation.local")}
      </p>
      <label className={row}>
        {t("translation.auto")}
        <Switch
          checked={state.enabled}
          onCheckedChange={(enabled) => void update({ enabled })}
        />
      </label>
      <label className={row}>
        {t("translation.target")}
        <select
          className={control}
          value={prepare || target}
          disabled={!names.length}
          onChange={(e) => {
            const code = e.target.value;
            if (languages[code]) {
              fail(false);
              void update({ target: code });
            } else chooseLanguage(code);
          }}
        >
          {!(target in languages) && (
            <option value={target}>
              {languageName(target, i18n.language)}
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
            void update({ direction: e.target.value as Policy["direction"] })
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
          checked={state.preview}
          onCheckedChange={(preview) => void update({ preview })}
        />
      </label>
      {!defaults && !state.inherited && (
        <Button size="sm" variant="ghost" onClick={() => void update(null)}>
          {t("translation.reset")}
        </Button>
      )}
      {(state.failed || error) && (
        <p role="alert" className="text-xs text-destructive">
          {t("translation.failed")}{" "}
          {error && (
            <button
              onClick={() => {
                fail(false);
                retry(reload + 1);
              }}
            >
              {t("translation.retry")}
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
export function TranslationToggle({ status = false }: { status?: boolean }) {
  const state = useContext(TranslationContext);
  const { t, i18n } = useTranslation();
  if (!state || (status && !state.enabled)) return null;
  const name = languageName(state.target, i18n.language);
  const label = t("translation.translate", { language: name });
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="sm"
          title={label}
          aria-label={status ? label : t("translation.title")}
          className={
            status
              ? "max-w-36 gap-1 truncate text-xs text-signal"
              : "w-full justify-start gap-3"
          }
        >
          <Languages className="size-4" />
          {status ? (
            <>
              <span className="hidden truncate @[480px]:inline">{label}</span>
              {state.missing ? (
                <Download className="size-3" />
              ) : (
                <ChevronDown className="size-3" />
              )}
            </>
          ) : (
            <>
              {t("translation.title")}
              <span className="ml-auto truncate text-xs text-muted-foreground">
                {state.enabled ? name : ""}
              </span>
            </>
          )}
        </Button>
      </PopoverTrigger>
      <PopoverContent align="end" className="w-80 p-4">
        <Options key={state.scope} state={state} />
      </PopoverContent>
    </Popover>
  );
}
export function ConversationMore({ children }: { children: React.ReactNode }) {
  const { t } = useTranslation();
  return (
    <Popover>
      <PopoverTrigger asChild>
        <Button
          variant="ghost"
          size="icon"
          data-testid="conversation-more"
          aria-label={t("sidebar.moreActions")}
          title={t("sidebar.moreActions")}
        >
          <Ellipsis className="size-5" />
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        className="flex w-64 flex-col [&_button]:w-full [&_button]:justify-start [&_button]:gap-3 [&_button]:px-3"
      >
        <TranslationToggle />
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
  const { result, target } = useMessageTranslation("draft", text, true, true);
  const { t } = useTranslation();
  if (result && result.status > 1)
    return (
      <p role="status" className="px-3 py-2 text-xs text-muted-foreground">
        {t(
          result.status === 2
            ? "translation.pack"
            : result.status === 4
              ? "translation.unsupported"
              : "translation.failed",
        )}
      </p>
    );
  if (!result?.text || result.status !== 0 || result.text === text) return null;
  return (
    <div className="flex items-center gap-2 border-b px-3 py-2 text-sm">
      <Languages className="size-4 shrink-0 text-muted-foreground" />
      <span
        lang={target}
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
